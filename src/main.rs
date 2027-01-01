//! rectwin: hotkey window snapping for Windows.
//! A Rust port of RectangleWin (https://github.com/ahmetb/RectangleWin).
//!
//! `rectwin`      the tray app
//! `rectwin mcp`  an MCP server on stdin/stdout (see mcp.rs)

#![deny(warnings)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autorun;
mod config;
mod geometry;
mod hook;
mod hotkeys;
mod http;
mod mcp;
mod ops;
mod tray;
mod update;
mod win;

use std::mem::zeroed;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SW_SHOWNORMAL, SetTimer, TranslateMessage, WM_APP,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows_sys::w;

use config::Config;
use geometry::Fraction;
use hotkeys::{Action, Cycle, Hotkey, MOD_NOREPEAT};
use update::Updater;

/// How often the config file is checked for changes.
const RELOAD_TIMER_MS: u32 = 2000;

struct State {
    config: Config,
    /// The config file in use and its modification time; `None` = built-in.
    source: Option<(PathBuf, SystemTime)>,
    cycle: Cycle,
}

static STATE: Mutex<State> = Mutex::new(State {
    config: Config::empty(),
    source: None,
    cycle: Cycle::new(),
});

/// Broadcast by Explorer when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Posted by the updater thread when its state changed.
const WM_UPDATE: u32 = WM_APP + 2;
/// The release file an installed copy updates itself with.
const SETUP_ASSET: &str = "rectwin-setup-x64.exe";

static UPDATER: OnceLock<Arc<Updater>> = OnceLock::new();
/// The version the "update available" balloon was last shown for.
static ANNOUNCED: Mutex<Option<String>> = Mutex::new(None);

/// Never held across a message box or a window move: those pump messages and
/// would re-enter.
fn state() -> MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Trace to stderr in debug builds; release builds have no console.
macro_rules! trace {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn message_box(text: &str, flags: u32) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            w!("rectwin"),
            flags | MB_OK,
        )
    };
}

fn on_hotkey(id: usize) {
    let Some(hwnd) = win::foreground() else {
        return;
    };
    let (action, size, gap) = {
        let mut guard = state();
        let State { config, cycle, .. } = &mut *guard;
        if !config.ignore.is_empty() && config.ignores(&win::process_name(hwnd)) {
            trace!("{hwnd:?} belongs to an ignored program");
            return;
        }
        let Some(hotkey) = config.keys.get(id) else {
            return;
        };
        let size = match hotkey.action {
            Action::Snap { target, size: None } => cycle.next(hwnd as isize, target, &config.cycle),
            _ => {
                cycle.reset();
                Fraction::HALF
            }
        };
        (hotkey.action, size, config.gap)
    };
    match ops::apply(hwnd, action, size, gap, None) {
        Ok(changed) => trace!("{action} ({size}) on {hwnd:?}: changed={changed}"),
        Err(err) => trace!("{action} on {hwnd:?}: {err}"),
    }
}

/// Swap the registered hotkeys for `keys`. Combinations Windows or another
/// program owns go to the keyboard hook. Returns those that could not be
/// bound at all.
fn bind(hwnd: HWND, old_count: usize, keys: &[Hotkey]) -> Vec<String> {
    for id in 0..old_count {
        unsafe { UnregisterHotKey(hwnd, id as i32) };
    }
    let taken: Vec<(usize, &Hotkey)> = keys
        .iter()
        .enumerate()
        .filter(|(id, hk)| unsafe {
            RegisterHotKey(hwnd, *id as i32, hk.mods | MOD_NOREPEAT, hk.vk) == 0
        })
        .collect();
    let entries = taken.iter().map(|(id, hk)| (hk.mods, hk.vk, *id)).collect();
    let hooked = hook::set(hwnd, entries);
    trace!(
        "hotkeys: {} registered, {} taken ({})",
        keys.len() - taken.len(),
        taken.len(),
        match (taken.is_empty(), hooked) {
            (true, _) => "none need the hook",
            (false, true) => "hooked",
            (false, false) => "hook failed",
        }
    );
    if hooked {
        Vec::new()
    } else {
        taken.iter().map(|(_, hk)| hk.describe()).collect()
    }
}

fn use_config(hwnd: HWND, config: Config) {
    let old_count = state().config.keys.len();
    let unbound = bind(hwnd, old_count, &config.keys);
    {
        let mut guard = state();
        guard.config = config;
        guard.cycle.reset();
    }
    if !unbound.is_empty() {
        message_box(
            &format!(
                "These shortcuts are in use by another program:\n\n  {}\n\n\
                 Close or reconfigure that program, or pick other keys in the config.",
                unbound.join("\n  ")
            ),
            MB_ICONWARNING,
        );
    }
}

fn config_stamp() -> Option<(PathBuf, SystemTime)> {
    let path = config::find()?;
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    Some((path, modified))
}

/// Load the config if the file appeared, changed or went away. On an error
/// the settings in effect stay (at startup: the built-in ones).
fn reload(hwnd: HWND, startup: bool) {
    let stamp = config_stamp();
    {
        let mut guard = state();
        if !startup && guard.source == stamp {
            return;
        }
        guard.source = stamp.clone();
    }
    let loaded = match &stamp {
        Some((path, _)) => config::read(path),
        None => Ok(Config::default()),
    };
    match loaded {
        Ok(config) => {
            trace!("config: {:?}", stamp.as_ref().map(|(path, _)| path));
            use_config(hwnd, config);
        }
        Err(err) => {
            let fallback = if startup {
                use_config(hwnd, Config::default());
                "The built-in shortcuts are used until it is fixed."
            } else {
                "The previous settings stay in effect until it is fixed."
            };
            message_box(
                &format!("The config file has an error.\n\n{err}\n\n{fallback}"),
                MB_ICONWARNING,
            );
        }
    }
}

fn shell_open(file: &str, args: Option<&str>) -> bool {
    let (file, args) = (wide(file), args.map(wide));
    let args = args.as_ref().map_or(null(), |a| a.as_ptr());
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            file.as_ptr(),
            args,
            null(),
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

fn create_default_config(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, config::DEFAULT_TOML)
}

/// Open the config in the editor registered for .toml (Notepad otherwise),
/// creating it with the defaults first if there is none.
fn edit_config() {
    let Some(path) = config::find().or_else(config::default_path) else {
        message_box(
            "Could not work out where the config file goes.",
            MB_ICONWARNING,
        );
        return;
    };
    let created = if path.exists() {
        Ok(())
    } else {
        create_default_config(&path)
    };
    if let Err(err) = created {
        message_box(
            &format!("Could not create {}:\n{err}", path.display()),
            MB_ICONWARNING,
        );
        return;
    }
    let file = path.display().to_string();
    if !shell_open(&file, None) && !shell_open("notepad.exe", Some(&format!("\"{file}\""))) {
        message_box(&format!("Could not open {file}"), MB_ICONWARNING);
    }
}

fn show_shortcuts() {
    let (sheet, source) = {
        let guard = state();
        let source = guard
            .source
            .as_ref()
            .map(|(path, _)| path.display().to_string());
        (hotkeys::cheat_sheet(&guard.config.keys), source)
    };
    let source = source.unwrap_or_else(|| "built-in defaults (no config file)".into());
    message_box(&format!("{sheet}\n\nConfig: {source}"), MB_ICONINFORMATION);
}

/// Whether the setup program put this copy here: its uninstaller sits next
/// to it. Only such a copy updates itself; a portable one may be anywhere.
fn installed_by_setup() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("unins000.exe").is_file()))
        .unwrap_or(false)
}

/// Run the downloaded setup program silently and wait for it. It closes this
/// instance, replaces the files and starts the new version, so on success
/// this rarely returns.
fn run_setup(setup: &Path) -> Result<(), String> {
    let status = std::process::Command::new(setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .status()
        .map_err(|e| format!("the setup program did not start: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the setup program failed ({status})"))
    }
}

fn start_updater(hwnd: HWND) {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = PathBuf::from(local).join("rectwin").join("update");
    // A download left behind by the update that started this instance.
    let _ = std::fs::remove_dir_all(&dir);
    let apply = installed_by_setup().then(|| Box::new(run_setup) as update::Apply);
    trace!("updates: can install = {}", apply.is_some());
    let target = update::Target {
        asset: SETUP_ASSET,
        dir,
        apply,
    };
    let window = hwnd as isize;
    let notify = Box::new(move || unsafe {
        PostMessageW(window as HWND, WM_UPDATE, 0, 0);
    });
    let mode = || state().config.updates;
    let _ = UPDATER.set(Updater::start(mode, target, Box::new(http::get), notify));
}

/// The updater has news: an error to show, or a version to announce.
fn on_update_event(hwnd: HWND) {
    let Some(updater) = UPDATER.get() else {
        return;
    };
    trace!("updates: {:?}", updater.state());
    if let Some(err) = updater.take_error() {
        message_box(&err, MB_ICONWARNING);
        return;
    }
    if updater.take_up_to_date() {
        let text = format!("{} is the latest version.", updater.current());
        tray::balloon(hwnd, "rectwin is up to date", &text);
        return;
    }
    if let update::State::Available { version } = updater.state() {
        {
            let mut announced = ANNOUNCED.lock().unwrap_or_else(|p| p.into_inner());
            if announced.as_deref() == Some(version.as_str()) {
                return;
            }
            *announced = Some(version.clone());
        }
        let text = if updater.can_install() {
            "Click here, or the tray icon, to install it."
        } else {
            "Click to open the download page."
        };
        tray::balloon(hwnd, &format!("rectwin {version} is available"), text);
    }
}

/// The update line in the menu was clicked, or the balloon.
fn update_clicked(balloon: bool) {
    let Some(updater) = UPDATER.get() else {
        return;
    };
    match updater.state() {
        update::State::Available { .. } if updater.can_install() => updater.install(),
        // A portable copy does not replace itself: show where the new one is.
        update::State::Available { .. } => {
            shell_open(&format!("{}/latest", update::RELEASES), None);
        }
        // The balloon may be the one that says there is nothing newer.
        update::State::Idle if !balloon => {
            let install = state().config.updates == config::Updates::Auto;
            updater.check_now(install);
        }
        _ => {}
    }
}

fn tray_command(hwnd: HWND) {
    let update = UPDATER
        .get()
        .and_then(|updater| update::notice(&updater.state(), updater.can_install()));
    match tray::menu(hwnd, autorun::enabled(), update) {
        Some(tray::Command::Update) => update_clicked(false),
        Some(tray::Command::Shortcuts) => show_shortcuts(),
        Some(tray::Command::EditConfig) => edit_config(),
        Some(tray::Command::ToggleAutorun) => {
            if let Err(code) = autorun::set(!autorun::enabled()) {
                message_box(
                    &format!("Could not change the startup setting (error {code})."),
                    MB_ICONWARNING,
                );
            }
        }
        Some(tray::Command::Quit) => unsafe {
            DestroyWindow(hwnd);
        },
        None => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            on_hotkey(wparam);
            0
        }
        WM_UPDATE => {
            on_update_event(hwnd);
            0
        }
        WM_TIMER => {
            reload(hwnd, false);
            0
        }
        tray::WM_TRAY => {
            if lparam as u32 == tray::NIN_BALLOONUSERCLICK {
                update_clicked(true);
            } else if matches!(lparam as u32, WM_RBUTTONUP | WM_LBUTTONUP) {
                tray_command(hwnd);
            }
            0
        }
        WM_DESTROY => {
            tray::remove(hwnd);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            tray::add(hwnd);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// A hidden top-level window (not message-only, so it gets the TaskbarCreated
/// broadcast) that owns the hotkeys, the timer and the tray icon.
fn create_window() -> HWND {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("rectwin"),
            ..zeroed()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            0,
            class.lpszClassName,
            w!("rectwin"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    }
}

fn run_tray_app() {
    // One instance per session; the handle is held until the process exits.
    unsafe { CreateMutexW(null(), 0, w!("Local\\rectwin-single-instance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        message_box("rectwin is already running.", MB_ICONINFORMATION);
        return;
    }

    win::enable_dpi_awareness();
    let hwnd = create_window();
    if hwnd.is_null() {
        message_box("Could not create the rectwin window.", MB_ICONWARNING);
        std::process::exit(1);
    }
    TASKBAR_CREATED.store(
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        Ordering::Relaxed,
    );
    if !tray::add(hwnd) {
        trace!("tray icon not added (no taskbar yet?)");
    }
    reload(hwnd, true);
    start_updater(hwnd);
    unsafe { SetTimer(hwnd, 1, RELOAD_TIMER_MS, None) };

    let mut msg: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => mcp::serve(),
        _ => run_tray_app(),
    }
}
