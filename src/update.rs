//! Updates: find a newer release, prove it is ours, and install it.
//!
//! A release carries `update.json` (its version and the SHA-256 of every
//! download) and `update.json.sig`, an Ed25519 signature over that file made
//! with a key that never leaves the release workflow. The public half is
//! compiled in. Nothing is fetched, and nothing is run, unless the signature
//! holds, the version is newer than the one running, and the download has the
//! digest the signed file names.
//!
//! Only a copy the setup program installed replaces itself; a portable copy
//! is only told that a newer version exists. (The same scheme as Ferrite's.)

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ring::digest::{SHA256, digest};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;

use crate::config::Updates;

/// Where releases live.
pub const RELEASES: &str = "https://github.com/antnsn/rectwin/releases";

/// The public key updates are checked against, as PEM. Empty: this build
/// accepts no updates at all.
const PUBLIC_KEY_PEM: &str = include_str!("update.pub");

const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// A manifest is a few hundred bytes; a download is a few megabytes.
const MANIFEST_LIMIT: usize = 64 * 1024;
const DOWNLOAD_LIMIT: usize = 64 * 1024 * 1024;

/// The raw 32-byte key inside a PEM `PUBLIC KEY` block.
fn key_from_pem(pem: &str) -> Option<[u8; 32]> {
    let body: String = pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .flat_map(|l| l.trim().chars())
        .collect();
    let der = base64(&body)?;
    // SubjectPublicKeyInfo for Ed25519 is a fixed 12-byte header and the key.
    (der.len() == 44)
        .then(|| der[12..].try_into().ok())
        .flatten()
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u8);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The key this build trusts, if it has one.
pub fn public_key() -> Option<[u8; 32]> {
    key_from_pem(PUBLIC_KEY_PEM)
}

/// What a signed `update.json` says.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    /// File name to lowercase hex SHA-256.
    pub files: HashMap<String, String>,
}

/// Parse `manifest` only if `signature` over exactly those bytes verifies.
pub fn verified(manifest: &[u8], signature: &[u8], key: &[u8; 32]) -> Result<Manifest, String> {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(manifest, signature)
        .map_err(|_| "the update's signature does not match".to_string())?;
    let v: Value = serde_json::from_slice(manifest)
        .map_err(|e| format!("the update manifest is not valid: {e}"))?;
    let version = v["version"]
        .as_str()
        .filter(|s| parse_version(s).is_some())
        .ok_or("the update manifest names no version")?;
    let files = v["files"]
        .as_object()
        .ok_or("the update manifest lists no files")?
        .iter()
        .filter_map(|(name, sum)| Some((name.clone(), sum.as_str()?.to_ascii_lowercase())))
        .collect();
    Ok(Manifest {
        version: version.to_string(),
        files,
    })
}

fn parse_version(v: &str) -> Option<[u64; 3]> {
    let mut parts = v.trim_start_matches('v').split('.');
    let mut out = [0; 3];
    for slot in &mut out {
        *slot = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Whether `candidate` is a later version than `current`. Anything that is
/// not `major.minor.patch` is never newer.
pub fn newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    use std::fmt::Write;
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// GET a URL, refusing a body larger than the limit.
pub type Fetch = Box<dyn Fn(&str, usize) -> Result<Vec<u8>, String> + Send + Sync>;
/// Installs a verified download.
pub type Apply = Box<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
/// Called after the state or the pending error changed.
pub type Notify = Box<dyn Fn() + Send + Sync>;

/// What this build downloads and what it does with it.
pub struct Target {
    /// The release file for this platform, e.g. `rectwin-setup-x64.exe`.
    pub asset: &'static str,
    /// Where the download is kept until it is applied.
    pub dir: PathBuf,
    /// Install the verified file at this path. `None`: this copy cannot
    /// replace itself, so it only reports that a newer version exists.
    pub apply: Option<Apply>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Nothing newer is known.
    Idle,
    /// The user asked for a look, and it is under way.
    Checking,
    /// A newer version exists and waits for the user.
    Available { version: String },
    /// Being downloaded and installed.
    Working { version: String },
    /// The setup program ran; the new version is taking over.
    Ready { version: String },
}

/// The tray menu line for a state, and whether it can be clicked.
pub fn notice(state: &State, can_install: bool) -> Option<(String, bool)> {
    match state {
        State::Idle => Some(("Check for updates".into(), true)),
        State::Checking => Some(("Checking for updates…".into(), false)),
        State::Available { version } if can_install => Some((format!("Update to {version}"), true)),
        State::Available { version } => Some((format!("rectwin {version} is out"), true)),
        State::Working { version } => Some((format!("Updating to {version}…"), false)),
        State::Ready { version } => Some((format!("Restarting as {version}…"), false)),
    }
}

struct Inner {
    state: State,
    error: Option<String>,
    /// A look the user asked for found nothing newer.
    up_to_date: bool,
    /// A version that did not install. It is not tried again by itself:
    /// a copy that can never take it would fetch it at every look.
    failed: Option<String>,
}

pub struct Updater {
    inner: Mutex<Inner>,
    target: Target,
    key: Option<[u8; 32]>,
    base: String,
    current: String,
    fetch: Fetch,
    notify: Notify,
}

impl Updater {
    /// Start looking for updates on a background thread. `mode` is read
    /// before every look, so a changed setting takes effect without a restart.
    pub fn start(
        mode: impl Fn() -> Updates + Send + 'static,
        target: Target,
        fetch: Fetch,
        notify: Notify,
    ) -> Arc<Updater> {
        let base = std::env::var("RECTWIN_UPDATE_URL").unwrap_or_else(|_| RELEASES.to_string());
        let current = env!("CARGO_PKG_VERSION");
        let updater = Arc::new(Updater::new(
            target,
            public_key(),
            base,
            current,
            fetch,
            notify,
        ));
        let this = updater.clone();
        std::thread::spawn(move || {
            std::thread::sleep(FIRST_CHECK);
            loop {
                let mode = mode();
                if mode != Updates::Off {
                    // A failed look is not the user's problem: try again later.
                    if let Ok(Some(manifest)) = this.check() {
                        this.found(manifest, mode == Updates::Auto);
                    }
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
        updater
    }

    fn new(
        target: Target,
        key: Option<[u8; 32]>,
        base: String,
        current: &str,
        fetch: Fetch,
        notify: Notify,
    ) -> Updater {
        Updater {
            inner: Mutex::new(Inner {
                state: State::Idle,
                error: None,
                up_to_date: false,
                failed: None,
            }),
            target,
            key,
            base,
            current: current.to_string(),
            fetch,
            notify,
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn state(&self) -> State {
        self.inner().state.clone()
    }

    /// The version that is running.
    pub fn current(&self) -> &str {
        &self.current
    }

    /// Whether the user asked and nothing newer exists, once.
    pub fn take_up_to_date(&self) -> bool {
        std::mem::take(&mut self.inner().up_to_date)
    }

    /// Why the last install or requested look failed, once.
    pub fn take_error(&self) -> Option<String> {
        self.inner().error.take()
    }

    /// Whether this copy can install an update itself.
    pub fn can_install(&self) -> bool {
        self.target.apply.is_some()
    }

    fn set(&self, state: State) {
        self.inner().state = state;
        (self.notify)();
    }

    /// The version that will run after the next start.
    fn installed(&self) -> String {
        match self.state() {
            State::Ready { version } => version,
            _ => self.current.clone(),
        }
    }

    /// The latest release's manifest, if it is signed by us and newer than
    /// what is installed.
    fn check(&self) -> Result<Option<Manifest>, String> {
        let Some(key) = self.key else {
            return Ok(None);
        };
        let url = format!("{}/latest/download/update.json", self.base);
        let manifest = (self.fetch)(&url, MANIFEST_LIMIT)?;
        let signature = (self.fetch)(&format!("{url}.sig"), MANIFEST_LIMIT)?;
        let manifest = verified(&manifest, &signature, &key)?;
        Ok(newer(&manifest.version, &self.installed()).then_some(manifest))
    }

    fn found(&self, manifest: Manifest, install: bool) {
        if matches!(self.state(), State::Working { .. }) {
            return;
        }
        let failed_before = self.inner().failed.as_deref() == Some(manifest.version.as_str());
        if install && self.can_install() && !failed_before {
            self.install_manifest(manifest);
        } else {
            self.set(State::Available {
                version: manifest.version,
            });
        }
    }

    /// The user asked for a look now. Unlike the regular looks, its outcome
    /// is always reported. Returns at once; follow [`Updater::state`].
    pub fn check_now(self: &Arc<Self>, install: bool) {
        {
            let mut inner = self.inner();
            if inner.state != State::Idle {
                return;
            }
            inner.state = State::Checking;
        }
        (self.notify)();
        let this = self.clone();
        std::thread::spawn(move || this.finish_check(install));
    }

    fn finish_check(&self, install: bool) {
        let outcome = if self.key.is_some() {
            self.check()
        } else {
            Err("this build has no update key".into())
        };
        match outcome {
            Ok(Some(manifest)) => self.found(manifest, install),
            outcome => {
                {
                    let mut inner = self.inner();
                    // A regular look may have found something meanwhile.
                    if inner.state == State::Checking {
                        inner.state = State::Idle;
                        match outcome {
                            Err(e) => {
                                inner.error = Some(format!("Could not check for updates: {e}"));
                            }
                            Ok(_) => inner.up_to_date = true,
                        }
                    }
                }
                (self.notify)();
            }
        }
    }

    /// The user asked for the available update. Returns at once; follow
    /// [`Updater::state`].
    pub fn install(self: &Arc<Self>) {
        if !matches!(self.state(), State::Available { .. }) || !self.can_install() {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            // Look again: what is offered may have been replaced since.
            match this.check() {
                Ok(Some(manifest)) => this.install_manifest(manifest),
                Ok(None) => this.set(State::Idle),
                Err(e) => {
                    this.inner().error = Some(e);
                    (this.notify)();
                }
            }
        });
    }

    fn install_manifest(&self, manifest: Manifest) {
        let version = manifest.version.clone();
        self.set(State::Working {
            version: version.clone(),
        });
        let result = self
            .download_and_apply(&manifest)
            .map_err(|e| format!("rectwin {version} was not installed: {e}"));
        {
            let mut inner = self.inner();
            match result {
                Ok(()) => inner.state = State::Ready { version },
                Err(e) => {
                    inner.failed = Some(version.clone());
                    inner.state = State::Available { version };
                    inner.error = Some(e);
                }
            }
        }
        (self.notify)();
    }

    fn download_and_apply(&self, manifest: &Manifest) -> Result<(), String> {
        let asset = self.target.asset;
        let expected = manifest
            .files
            .get(asset)
            .ok_or_else(|| format!("the release has no {asset}"))?;
        let url = format!("{}/download/v{}/{asset}", self.base, manifest.version);
        let data = (self.fetch)(&url, DOWNLOAD_LIMIT)?;
        if sha256_hex(&data) != *expected {
            return Err("the download does not match its signed checksum".into());
        }
        let path = self.target.dir.join(asset);
        std::fs::create_dir_all(&self.target.dir)
            .and_then(|_| std::fs::write(&path, &data))
            .map_err(|e| format!("could not save the download: {e}"))?;
        let result = match &self.target.apply {
            Some(apply) => apply(&path),
            None => Err("this copy cannot update itself".into()),
        };
        let _ = std::fs::remove_file(&path);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn keypair() -> (Ed25519KeyPair, [u8; 32]) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public = pair.public_key().as_ref().try_into().unwrap();
        (pair, public)
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0.0", "0.99.99"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        assert!(!newer("latest", "0.1.0"));
        assert!(!newer("1.0", "0.1.0"));
    }

    #[test]
    fn a_pem_public_key_is_read() {
        // RFC 8410, section 10.1.
        let pem = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=\n-----END PUBLIC KEY-----\n";
        let key = key_from_pem(pem).unwrap();
        assert_eq!(key[..4], [0x19, 0xbf, 0x44, 0x09]);
        assert_eq!(key_from_pem(""), None);
        assert_eq!(
            key_from_pem("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----"),
            None
        );
    }

    /// A key file that does not parse would silently turn updates off.
    #[test]
    fn the_key_this_build_carries_is_readable() {
        assert_eq!(public_key().is_some(), !PUBLIC_KEY_PEM.trim().is_empty());
    }

    #[test]
    fn only_a_manifest_we_signed_is_read() {
        let (pair, public) = keypair();
        let manifest = br#"{"version":"0.2.0","files":{"a.zip":"ABCD"}}"#;
        let sig = pair.sign(manifest);
        let m = verified(manifest, sig.as_ref(), &public).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.files["a.zip"], "abcd");

        let tampered = br#"{"version":"0.3.0","files":{"a.zip":"ABCD"}}"#;
        assert!(verified(tampered, sig.as_ref(), &public).is_err());
        assert!(verified(manifest, sig.as_ref(), &[1; 32]).is_err());
        assert!(verified(manifest, &[0; 64], &public).is_err());
        let no_version = br#"{"files":{}}"#;
        assert!(verified(no_version, pair.sign(no_version).as_ref(), &public).is_err());
    }

    #[test]
    fn the_menu_line_follows_the_state() {
        let v = || "0.3.0".to_string();
        assert_eq!(
            notice(&State::Idle, true),
            Some(("Check for updates".into(), true))
        );
        assert!(!notice(&State::Checking, true).unwrap().1);
        assert_eq!(
            notice(&State::Available { version: v() }, true),
            Some(("Update to 0.3.0".into(), true))
        );
        assert_eq!(
            notice(&State::Available { version: v() }, false),
            Some(("rectwin 0.3.0 is out".into(), true))
        );
        assert!(!notice(&State::Working { version: v() }, true).unwrap().1);
        assert!(!notice(&State::Ready { version: v() }, true).unwrap().1);
    }

    const BASE: &str = "https://updates.test";

    /// A release server: answers each URL with the given bytes.
    fn release(version: &str, asset: &[u8], listed_sum: &str) -> HashMap<String, Vec<u8>> {
        let (pair, _) = keypair();
        let manifest = format!(r#"{{"version":"{version}","files":{{"app.bin":"{listed_sum}"}}}}"#)
            .into_bytes();
        let sig = pair.sign(&manifest).as_ref().to_vec();
        HashMap::from([
            (format!("{BASE}/latest/download/update.json"), manifest),
            (format!("{BASE}/latest/download/update.json.sig"), sig),
            (
                format!("{BASE}/download/v{version}/app.bin"),
                asset.to_vec(),
            ),
        ])
    }

    struct Rig {
        updater: Arc<Updater>,
        applied: Arc<AtomicUsize>,
        notified: Arc<AtomicUsize>,
        dir: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn rig(name: &str, files: HashMap<String, Vec<u8>>, can_apply: bool, key: bool) -> Rig {
        let dir =
            std::env::temp_dir().join(format!("rectwin-update-{name}-{}", std::process::id()));
        let (applied, notified) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let count = applied.clone();
        let apply: Apply = Box::new(move |path| {
            assert_eq!(std::fs::read(path).unwrap(), b"new build");
            count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        let fetch: Fetch = Box::new(move |url, limit| match files.get(url) {
            Some(body) if body.len() <= limit => Ok(body.clone()),
            Some(_) => Err("the download is larger than an update can be".into()),
            None => Err("the update server answered 404".into()),
        });
        let seen = notified.clone();
        let notify: Notify = Box::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        let target = Target {
            asset: "app.bin",
            dir: dir.clone(),
            apply: can_apply.then_some(apply),
        };
        let key = key.then(|| keypair().1);
        let updater = Arc::new(Updater::new(
            target,
            key,
            BASE.into(),
            "0.1.0",
            fetch,
            notify,
        ));
        Rig {
            updater,
            applied,
            notified,
            dir,
        }
    }

    fn good_release() -> HashMap<String, Vec<u8>> {
        release("0.2.0", b"new build", &sha256_hex(b"new build"))
    }

    #[test]
    fn a_newer_signed_release_is_downloaded_checked_and_applied() {
        let r = rig("apply", good_release(), true, true);
        let u = &r.updater;
        let manifest = u.check().unwrap().expect("0.2.0 is newer than 0.1.0");
        u.found(manifest, true);
        assert_eq!(
            u.state(),
            State::Ready {
                version: "0.2.0".into()
            }
        );
        assert_eq!(r.applied.load(Ordering::SeqCst), 1);
        assert!(
            r.notified.load(Ordering::SeqCst) >= 2,
            "working, then ready"
        );
        assert!(
            !r.dir.join("app.bin").exists(),
            "the download is removed once applied"
        );
        // What is installed is no longer news.
        assert_eq!(u.check().unwrap(), None);
    }

    #[test]
    fn notify_mode_and_portable_copies_only_report() {
        let r = rig("notify", good_release(), true, true);
        let manifest = r.updater.check().unwrap().unwrap();
        r.updater.found(manifest, false);
        assert_eq!(
            r.updater.state(),
            State::Available {
                version: "0.2.0".into()
            }
        );
        assert_eq!(r.applied.load(Ordering::SeqCst), 0);

        let portable = rig("portable", good_release(), false, true);
        let manifest = portable.updater.check().unwrap().unwrap();
        portable.updater.found(manifest, true);
        assert_eq!(
            portable.updater.state(),
            State::Available {
                version: "0.2.0".into()
            }
        );
        assert!(!portable.updater.can_install());
        // Asking a portable copy to install does nothing.
        portable.updater.install();
        assert_eq!(
            portable.updater.state(),
            State::Available {
                version: "0.2.0".into()
            }
        );
    }

    #[test]
    fn the_user_can_take_an_available_update() {
        let r = rig("click", good_release(), true, true);
        let manifest = r.updater.check().unwrap().unwrap();
        r.updater.found(manifest, false);
        r.updater.install();
        for _ in 0..200 {
            if matches!(r.updater.state(), State::Ready { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            r.updater.state(),
            State::Ready {
                version: "0.2.0".into()
            }
        );
        assert_eq!(r.applied.load(Ordering::SeqCst), 1);
    }

    fn wait_for_check(u: &Updater) {
        for _ in 0..200 {
            if !matches!(u.state(), State::Checking | State::Working { .. }) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still {:?}", u.state());
    }

    #[test]
    fn a_requested_check_always_reports_back() {
        let version = || "0.2.0".to_string();

        let r = rig("now-install", good_release(), true, true);
        r.updater.check_now(true);
        wait_for_check(&r.updater);
        assert_eq!(r.updater.state(), State::Ready { version: version() });
        assert_eq!(r.applied.load(Ordering::SeqCst), 1);

        let r = rig("now-offer", good_release(), true, true);
        r.updater.check_now(false);
        wait_for_check(&r.updater);
        assert_eq!(r.updater.state(), State::Available { version: version() });
        assert_eq!(r.applied.load(Ordering::SeqCst), 0);
        assert!(!r.updater.take_up_to_date());

        let same = release("0.1.0", b"new build", &sha256_hex(b"new build"));
        let r = rig("now-same", same, true, true);
        r.updater.check_now(true);
        wait_for_check(&r.updater);
        assert_eq!(r.updater.state(), State::Idle);
        assert!(r.updater.take_up_to_date());
        assert!(!r.updater.take_up_to_date(), "reported once");
        assert_eq!(r.updater.take_error(), None);

        // Offline, and a build that can verify nothing: not "up to date".
        for (name, key) in [("now-offline", true), ("now-keyless", false)] {
            let r = rig(name, HashMap::new(), true, key);
            r.updater.check_now(true);
            wait_for_check(&r.updater);
            assert_eq!(r.updater.state(), State::Idle);
            assert!(!r.updater.take_up_to_date());
            assert!(r.updater.take_error().unwrap().contains("Could not check"));
        }
    }

    /// The release on GitHub verifies with the key this build carries.
    #[test]
    #[ignore = "needs the network"]
    fn the_published_release_is_signed_for_us() {
        let target = Target {
            asset: "rectwin-setup-x64.exe",
            dir: std::env::temp_dir(),
            apply: None,
        };
        let u = Updater::new(
            target,
            public_key(),
            RELEASES.into(),
            "0.0.1",
            Box::new(crate::http::get),
            Box::new(|| {}),
        );
        let manifest = u.check().unwrap().expect("newer than 0.0.1");
        assert!(manifest.files.contains_key("rectwin-setup-x64.exe"));
    }

    #[test]
    fn a_download_that_is_not_the_signed_one_is_refused() {
        let files = release("0.2.0", b"something else", &sha256_hex(b"new build"));
        let r = rig("checksum", files, true, true);
        let u = &r.updater;
        let manifest = u.check().unwrap().unwrap();
        u.found(manifest, true);
        assert_eq!(
            u.state(),
            State::Available {
                version: "0.2.0".into()
            }
        );
        assert!(u.take_error().unwrap().contains("checksum"));
        assert_eq!(r.applied.load(Ordering::SeqCst), 0);

        // The next look does not fetch the same version again by itself:
        // it waits for the user, or for a newer release.
        let manifest = u.check().unwrap().unwrap();
        u.found(manifest, true);
        assert_eq!(
            u.state(),
            State::Available {
                version: "0.2.0".into()
            }
        );
        assert_eq!(u.take_error(), None, "nothing was tried, so nothing failed");
    }

    #[test]
    fn old_unsigned_and_keyless_are_all_ignored() {
        // The same version, or an older one, is not an update.
        let same = release("0.1.0", b"new build", &sha256_hex(b"new build"));
        assert_eq!(rig("same", same, true, true).updater.check().unwrap(), None);

        // A manifest changed after signing.
        let mut files = good_release();
        files
            .get_mut(&format!("{BASE}/latest/download/update.json"))
            .unwrap()
            .push(b' ');
        assert!(rig("tampered", files, true, true).updater.check().is_err());

        // A build without a key trusts nothing.
        assert_eq!(
            rig("keyless", good_release(), true, false)
                .updater
                .check()
                .unwrap(),
            None
        );

        // No release yet (or a private repository): a failed look, no state.
        let none = rig("none", HashMap::new(), true, true);
        assert!(none.updater.check().is_err());
        assert_eq!(none.updater.state(), State::Idle);
    }
}
