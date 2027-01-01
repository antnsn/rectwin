//! The TOML config: gap, size cycle, ignored programs and key bindings.

use std::path::{Path, PathBuf};

use crate::geometry::Fraction;
use crate::hotkeys::Hotkey;

/// Written by "Edit config" when no file exists, and the source of the
/// built-in defaults: `Config::default()` is this text parsed.
pub const DEFAULT_TOML: &str = r#"# rectwin configuration. Saved changes are picked up within a few seconds.

# Pixels of space around and between snapped windows.
gap = 0

# The sizes a snap shortcut walks through when pressed repeatedly.
cycle = ["1/2", "2/3", "1/3"]

# Programs rectwin never touches: exe names, with or without ".exe".
# For example ["wow", "photoshop"].
ignore = []

# New versions: "auto" installs them, "notify" only tells you, "off" never looks.
updates = "auto"

# Shortcuts: "modifiers+key" = "action"
#
#   Modifiers  win, ctrl, alt, shift
#   Keys       left right up down, a-z, 0-9, f1-f24, numpad0-numpad9, enter,
#              space, tab, backspace, home, end, pageup, pagedown, insert,
#              delete, comma, period, minus, plus
#   Actions    left right top bottom
#              top-left top-right bottom-left bottom-right
#                  walk through `cycle`; add a size to pin one: "left 1/3"
#              center          keep the size, centre on the screen
#              maximize
#              always-on-top   toggle
#
# This table replaces the built-in shortcuts entirely, so deleting a line
# removes that shortcut.
[keys]
"alt+shift+left" = "left"
"alt+shift+right" = "right"
"alt+shift+down" = "bottom"
"alt+shift+up" = "maximize"
"win+alt+up" = "top"
"win+ctrl+alt+left" = "top-left"
"win+ctrl+alt+up" = "top-right"
"win+ctrl+alt+down" = "bottom-left"
"win+ctrl+alt+right" = "bottom-right"
"win+alt+c" = "center"
"win+alt+a" = "always-on-top"
"#;

const MAX_GAP: i64 = 200;

/// What to do about new versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Updates {
    /// Install them.
    Auto,
    /// Only say that one exists.
    Notify,
    /// Never look.
    Off,
}

impl Updates {
    const NAMES: [(&str, Updates); 3] = [
        ("auto", Updates::Auto),
        ("notify", Updates::Notify),
        ("off", Updates::Off),
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(_, mode)| *mode == self)
            .map_or("auto", |(name, _)| name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub gap: i32,
    pub updates: Updates,
    pub cycle: Vec<Fraction>,
    /// Programs to leave alone: lower case, without ".exe".
    pub ignore: Vec<String>,
    /// The index in this list is the hotkey id.
    pub keys: Vec<Hotkey>,
}

impl Config {
    /// No bindings at all; what the app holds before the first load.
    pub const fn empty() -> Self {
        Self {
            gap: 0,
            updates: Updates::Off,
            cycle: Vec::new(),
            ignore: Vec::new(),
            keys: Vec::new(),
        }
    }

    /// Whether `process` (an exe name without ".exe") is on the ignore list.
    pub fn ignores(&self, process: &str) -> bool {
        let process = process.to_lowercase();
        self.ignore.contains(&process)
    }
}

impl Default for Config {
    fn default() -> Self {
        parse(DEFAULT_TOML).expect("the built-in config is valid")
    }
}

fn parse_cycle(value: &toml::Value) -> Result<Vec<Fraction>, String> {
    let list = value
        .as_array()
        .ok_or("`cycle` must be a list of sizes, like [\"1/2\", \"2/3\", \"1/3\"]")?;
    if list.is_empty() {
        return Err("`cycle` must have at least one size".into());
    }
    list.iter()
        .map(|item| {
            item.as_str().and_then(Fraction::parse).ok_or_else(|| {
                format!("bad size {item} in `cycle` (expected something like \"1/2\")")
            })
        })
        .collect()
}

fn parse_ignore(value: &toml::Value) -> Result<Vec<String>, String> {
    let list = value
        .as_array()
        .ok_or("`ignore` must be a list of program names, like [\"wow\"]")?;
    list.iter()
        .map(|item| {
            let name = item.as_str().unwrap_or_default().trim().to_lowercase();
            let name = name.strip_suffix(".exe").unwrap_or(&name);
            if name.is_empty() || name.contains(['/', '\\']) {
                return Err(format!(
                    "bad program {item} in `ignore` (expected an exe name like \"wow\", without a path)"
                ));
            }
            Ok(name.to_string())
        })
        .collect()
}

fn parse_keys(value: &toml::Value) -> Result<Vec<Hotkey>, String> {
    let table = value.as_table().ok_or("`keys` must be a table: [keys]")?;
    let mut keys: Vec<Hotkey> = Vec::new();
    for (combo, action) in table {
        let action = action
            .as_str()
            .ok_or_else(|| format!("the action for \"{combo}\" must be a string"))?;
        let hotkey = Hotkey::parse(combo, action)?;
        if let Some(dup) = keys
            .iter()
            .find(|k| (k.mods, k.vk) == (hotkey.mods, hotkey.vk))
        {
            return Err(format!(
                "\"{combo}\" is bound twice (to \"{}\" and \"{}\")",
                dup.action, hotkey.action
            ));
        }
        keys.push(hotkey);
    }
    Ok(keys)
}

/// Missing settings fall back to the built-in defaults.
pub fn parse(text: &str) -> Result<Config, String> {
    let doc: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let (mut gap, mut cycle, mut keys) = (0, None, None);
    let mut updates = Updates::Auto;
    let mut ignore = Vec::new();
    for (name, value) in &doc {
        match name.as_str() {
            "gap" => {
                gap = value
                    .as_integer()
                    .filter(|g| (0..=MAX_GAP).contains(g))
                    .ok_or_else(|| format!("`gap` must be a whole number from 0 to {MAX_GAP}"))?
                    as i32;
            }
            "cycle" => cycle = Some(parse_cycle(value)?),
            "ignore" => ignore = parse_ignore(value)?,
            "updates" => {
                updates = value
                    .as_str()
                    .and_then(|text| Updates::NAMES.iter().find(|(name, _)| *name == text))
                    .map(|(_, mode)| *mode)
                    .ok_or("`updates` must be \"auto\", \"notify\" or \"off\"")?;
            }
            "keys" => keys = Some(parse_keys(value)?),
            other => {
                return Err(format!(
                    "unknown setting `{other}` (expected gap, cycle, ignore, updates or [keys])"
                ));
            }
        }
    }
    Ok(Config {
        gap,
        updates,
        cycle: cycle.unwrap_or_else(|| Fraction::CYCLE.to_vec()),
        ignore,
        // Only reached for user files: the built-in text has a [keys] table.
        keys: keys.unwrap_or_else(|| Config::default().keys),
    })
}

/// Where a config may live, in order of preference.
fn candidates(
    explicit: Option<PathBuf>,
    home: Option<PathBuf>,
    appdata: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    paths.extend(explicit);
    paths.extend(home.map(|h| h.join(".config").join("rectwin").join("config.toml")));
    paths.extend(appdata.map(|a| a.join("rectwin").join("config.toml")));
    paths
}

fn env_candidates() -> Vec<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    candidates(var("RECTWIN_CONFIG"), var("USERPROFILE"), var("APPDATA"))
}

/// The config file in use: `$RECTWIN_CONFIG`, else
/// `~\.config\rectwin\config.toml`, else `%APPDATA%\rectwin\config.toml`.
pub fn find() -> Option<PathBuf> {
    env_candidates().into_iter().find(|p| p.is_file())
}

/// Where "Edit config" creates the file when there is none.
pub fn default_path() -> Option<PathBuf> {
    env_candidates().into_iter().next()
}

pub fn read(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}:\n{e}", path.display()))
}

/// The config in use, or the defaults when there is no file. For one-shot
/// callers (the MCP server) that have no previous config to keep on error.
pub fn load() -> Result<(Config, Option<PathBuf>), String> {
    match find() {
        Some(path) => read(&path).map(|config| (config, Some(path))),
        None => Ok((Config::default(), None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Edge, Target};
    use crate::hotkeys::Action;

    #[test]
    fn built_in_config_is_valid() {
        let cfg = Config::default();
        assert_eq!(cfg.gap, 0);
        assert_eq!(cfg.cycle, Fraction::CYCLE);
        assert_eq!(cfg.keys.len(), 11);
        assert_eq!(cfg.keys[0].combo(), "alt+shift+left");
        assert_eq!(
            cfg.keys[0].action,
            Action::Snap {
                target: Target::Edge(Edge::Left),
                size: None
            }
        );
        let up = cfg
            .keys
            .iter()
            .find(|k| k.combo() == "alt+shift+up")
            .unwrap();
        assert_eq!(up.action, Action::Maximize);
    }

    #[test]
    fn updates_setting() {
        assert_eq!(Config::default().updates, Updates::Auto);
        assert_eq!(parse("").unwrap().updates, Updates::Auto);
        for (text, mode) in [
            ("auto", Updates::Auto),
            ("notify", Updates::Notify),
            ("off", Updates::Off),
        ] {
            assert_eq!(
                parse(&format!("updates = \"{text}\"")).unwrap().updates,
                mode
            );
            assert_eq!(mode.name(), text);
        }
    }

    #[test]
    fn ignored_programs() {
        assert!(Config::default().ignore.is_empty());
        let cfg = parse("ignore = [\"WoW\", \" Photoshop.EXE \", \"foo.bar\"]").unwrap();
        assert_eq!(cfg.ignore, ["wow", "photoshop", "foo.bar"]);
        assert!(cfg.ignores("Wow") && cfg.ignores("photoshop") && cfg.ignores("Foo.Bar"));
        assert!(!cfg.ignores("WowUp-CF"));
        // The name of a program that could not be read.
        assert!(!cfg.ignores(""));
    }

    #[test]
    fn empty_file_gives_the_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
        assert_eq!(parse("# only a comment\n").unwrap(), Config::default());
    }

    #[test]
    fn settings_override_one_by_one() {
        let cfg = parse("gap = 8\ncycle = [\"1/3\", \"1/2\"]\n").unwrap();
        assert_eq!(cfg.gap, 8);
        assert_eq!(cfg.cycle, [Fraction::ONE_THIRD, Fraction::HALF]);
        assert_eq!(cfg.keys, Config::default().keys);
    }

    #[test]
    fn keys_table_replaces_the_defaults_in_file_order() {
        let cfg = parse(
            "[keys]\n\"win+right\" = \"right 1/3\"\n\"Ctrl+Alt+M\" = \"maximize\"\n\"win+a\" = \"left\"\n",
        )
        .unwrap();
        let combos: Vec<_> = cfg.keys.iter().map(Hotkey::combo).collect();
        assert_eq!(combos, ["win+right", "ctrl+alt+m", "win+a"]);
        assert_eq!(cfg.keys[0].action.to_string(), "right 1/3");
        assert!(parse("[keys]\n").unwrap().keys.is_empty());
    }

    #[test]
    fn mistakes_are_explained() {
        for (text, needle) in [
            ("gap = -1", "`gap` must be"),
            ("gap = 500", "`gap` must be"),
            ("gap = \"wide\"", "`gap` must be"),
            ("updates = \"sometimes\"", "`updates` must be"),
            ("updates = true", "`updates` must be"),
            ("cycle = []", "at least one size"),
            ("cycle = [\"half\"]", "bad size \"half\""),
            ("cycle = \"1/2\"", "must be a list"),
            ("ignore = \"wow\"", "must be a list"),
            ("ignore = [5]", "bad program 5"),
            ("ignore = [\".exe\"]", "bad program"),
            ("ignore = ['C:\\Games\\wow.exe']", "without a path"),
            ("keys = 3", "must be a table"),
            ("colour = \"red\"", "unknown setting `colour`"),
            ("[keys]\n\"win+left\" = 5", "must be a string"),
            ("[keys]\n\"win+left\" = \"fly\"", "unknown action \"fly\""),
            ("[keys]\n\"hyper+left\" = \"left\"", "unknown key \"hyper\""),
            (
                "[keys]\n\"win+alt+left\" = \"left\"\n\"alt+win+left\" = \"right\"",
                "bound twice",
            ),
            ("gap = ", "expected"),
        ] {
            let err = parse(text).unwrap_err();
            assert!(err.contains(needle), "{text:?} gave: {err}");
        }
    }

    #[test]
    fn candidate_order() {
        let paths = candidates(
            Some("X:\\my.toml".into()),
            Some("C:\\Users\\me".into()),
            Some("C:\\Users\\me\\AppData\\Roaming".into()),
        );
        assert_eq!(
            paths,
            [
                PathBuf::from("X:\\my.toml"),
                PathBuf::from("C:\\Users\\me\\.config\\rectwin\\config.toml"),
                PathBuf::from("C:\\Users\\me\\AppData\\Roaming\\rectwin\\config.toml"),
            ]
        );
        assert_eq!(
            candidates(None, Some("C:\\Users\\me".into()), None),
            [PathBuf::from(
                "C:\\Users\\me\\.config\\rectwin\\config.toml"
            )]
        );
        assert!(candidates(None, None, None).is_empty());
    }

    #[test]
    fn read_reports_the_path() {
        let dir = std::env::temp_dir().join(format!("rectwin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.toml");
        std::fs::write(&good, "gap = 4\n").unwrap();
        assert_eq!(read(&good).unwrap().gap, 4);

        let bad = dir.join("bad.toml");
        std::fs::write(&bad, "gap = 999\n").unwrap();
        let err = read(&bad).unwrap_err();
        assert!(
            err.contains("bad.toml") && err.contains("`gap` must be"),
            "{err}"
        );
        assert!(
            read(&dir.join("missing.toml"))
                .unwrap_err()
                .contains("missing.toml")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
