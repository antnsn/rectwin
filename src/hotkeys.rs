//! Key combinations, the actions they trigger, and the size cycle. Pure.

use std::fmt;

use crate::geometry::{Corner, Edge, Fraction, Target};

// RegisterHotKey modifier flags.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;
pub const MOD_NOREPEAT: u32 = 0x4000;

/// Config name, flag, display name. Also the order they are printed in.
const MODIFIERS: [(&str, u32, &str); 4] = [
    ("win", MOD_WIN, "Win"),
    ("ctrl", MOD_CONTROL, "Ctrl"),
    ("alt", MOD_ALT, "Alt"),
    ("shift", MOD_SHIFT, "Shift"),
];

/// Config name and virtual-key code. Letters, digits, f1-f24 and
/// numpad0-numpad9 are handled separately.
const NAMED_KEYS: [(&str, u32); 18] = [
    ("left", 0x25),
    ("up", 0x26),
    ("right", 0x27),
    ("down", 0x28),
    ("enter", 0x0D),
    ("space", 0x20),
    ("tab", 0x09),
    ("backspace", 0x08),
    ("home", 0x24),
    ("end", 0x23),
    ("pageup", 0x21),
    ("pagedown", 0x22),
    ("insert", 0x2D),
    ("delete", 0x2E),
    ("comma", 0xBC),
    ("period", 0xBE),
    ("minus", 0xBD),
    ("plus", 0xBB),
];

const TARGETS: [(&str, Target); 8] = [
    ("left", Target::Edge(Edge::Left)),
    ("right", Target::Edge(Edge::Right)),
    ("top", Target::Edge(Edge::Top)),
    ("bottom", Target::Edge(Edge::Bottom)),
    ("top-left", Target::Corner(Corner::TopLeft)),
    ("top-right", Target::Corner(Corner::TopRight)),
    ("bottom-left", Target::Corner(Corner::BottomLeft)),
    ("bottom-right", Target::Corner(Corner::BottomRight)),
];

const OTHER_ACTIONS: [(&str, Action); 3] = [
    ("center", Action::Center),
    ("maximize", Action::Maximize),
    ("always-on-top", Action::ToggleTopmost),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `size: None` walks through the configured sizes on repeated presses.
    Snap {
        target: Target,
        size: Option<Fraction>,
    },
    Center,
    Maximize,
    ToggleTopmost,
}

impl Action {
    /// Every action name, for error messages and tool descriptions.
    pub fn names() -> Vec<&'static str> {
        let targets = TARGETS.iter().map(|(name, _)| *name);
        targets
            .chain(OTHER_ACTIONS.iter().map(|(name, _)| *name))
            .collect()
    }

    /// "left", "left 2/3", "top-right", "center", "maximize", "always-on-top".
    pub fn parse(text: &str) -> Result<Self, String> {
        let lower = text.trim().to_ascii_lowercase();
        let mut words = lower.split_whitespace();
        let (name, size, extra) = (words.next(), words.next(), words.next());
        let unknown = || {
            format!(
                "unknown action \"{text}\" (expected one of: {})",
                Self::names().join(", ")
            )
        };
        let name = name.ok_or_else(unknown)?;
        if extra.is_some() {
            return Err(unknown());
        }
        if let Some((_, action)) = OTHER_ACTIONS.iter().find(|(n, _)| *n == name) {
            return match size {
                None => Ok(*action),
                Some(_) => Err(format!("action \"{name}\" takes no size")),
            };
        }
        let (_, target) = TARGETS
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(unknown)?;
        let size = match size {
            None => None,
            Some(s) => Some(Fraction::parse(s).ok_or_else(|| {
                format!("bad size \"{s}\" in action \"{text}\" (expected something like 1/2)")
            })?),
        };
        Ok(Action::Snap {
            target: *target,
            size,
        })
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Snap { target, size } => {
                let name = TARGETS
                    .iter()
                    .find(|(_, t)| t == target)
                    .map_or("?", |(name, _)| name);
                match size {
                    Some(size) => write!(f, "{name} {size}"),
                    None => write!(f, "{name}"),
                }
            }
            other => {
                let name = OTHER_ACTIONS
                    .iter()
                    .find(|(_, a)| a == other)
                    .map_or("?", |(name, _)| name);
                write!(f, "{name}")
            }
        }
    }
}

fn key_code(name: &str) -> Option<u32> {
    match name.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => return Some(c.to_ascii_uppercase() as u32),
        _ => {}
    }
    if let Some(n) = name
        .strip_prefix("numpad")
        .and_then(|n| n.parse::<u32>().ok())
    {
        return (n <= 9).then_some(0x60 + n);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then(|| 0x70 + n - 1);
    }
    NAMED_KEYS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, vk)| *vk)
}

fn key_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
        0x60..=0x69 => format!("numpad{}", vk - 0x60),
        0x70..=0x87 => format!("f{}", vk - 0x70 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, code)| *code == vk)
            .map_or_else(|| format!("0x{vk:02x}"), |(name, _)| name.to_string()),
    }
}

/// "win+shift+left" → (modifier flags, virtual-key code).
pub fn parse_combo(text: &str) -> Result<(u32, u32), String> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        let part = if part == "control" {
            "ctrl".into()
        } else {
            part
        };
        if let Some((_, flag, _)) = MODIFIERS.iter().find(|(name, _, _)| *name == part) {
            mods |= flag;
        } else if let Some(vk) = key_code(&part) {
            if key.replace(vk).is_some() {
                return Err(format!("\"{text}\" has more than one key"));
            }
        } else {
            return Err(format!("unknown key \"{part}\" in \"{text}\""));
        }
    }
    let key = key.ok_or_else(|| format!("\"{text}\" has no key, only modifiers"))?;
    if mods == 0 {
        return Err(format!(
            "\"{text}\" needs at least one modifier (win, ctrl, alt, shift)"
        ));
    }
    Ok((mods, key))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
    pub action: Action,
}

impl Hotkey {
    pub fn parse(combo: &str, action: &str) -> Result<Self, String> {
        let (mods, vk) = parse_combo(combo)?;
        let action = Action::parse(action)?;
        Ok(Self { mods, vk, action })
    }

    fn parts(&self, display: bool) -> Vec<String> {
        let mut parts: Vec<String> = MODIFIERS
            .iter()
            .filter(|(_, flag, _)| self.mods & flag != 0)
            .map(|(name, _, shown)| if display { *shown } else { *name }.to_string())
            .collect();
        let mut key = key_name(self.vk);
        if display && !key.is_empty() {
            // Key names are ASCII, so the first byte is the first letter.
            key[..1].make_ascii_uppercase();
        }
        parts.push(key);
        parts
    }

    /// The form used in the config file: "win+shift+left".
    pub fn combo(&self) -> String {
        self.parts(false).join("+")
    }

    /// For people: "Win + Shift + Left".
    pub fn describe(&self) -> String {
        self.parts(true).join(" + ")
    }
}

/// One line per binding, for the tray "Shortcuts" box.
pub fn cheat_sheet(keys: &[Hotkey]) -> String {
    keys.iter()
        .map(|hk| format!("{}\t{}", hk.describe(), hk.action))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which size the next press gets: repeating the same snap on the same window
/// walks through the cycle, anything else starts over.
pub struct Cycle {
    last: Option<(isize, Target, usize)>,
}

impl Cycle {
    pub const fn new() -> Self {
        Self { last: None }
    }

    pub fn next(&mut self, window: isize, target: Target, sizes: &[Fraction]) -> Fraction {
        if sizes.is_empty() {
            return Fraction::HALF;
        }
        let step = match self.last {
            Some((w, t, step)) if w == window && t == target => (step + 1) % sizes.len(),
            _ => 0,
        };
        self.last = Some((window, target, step));
        sizes[step]
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Target = Target::Edge(Edge::Left);
    const RIGHT: Target = Target::Edge(Edge::Right);
    const SIZES: [Fraction; 3] = Fraction::CYCLE;

    #[test]
    fn repeated_presses_cycle() {
        let mut c = Cycle::new();
        let got: Vec<_> = (0..4).map(|_| c.next(1, LEFT, &SIZES)).collect();
        assert_eq!(
            got,
            [
                Fraction::HALF,
                Fraction::TWO_THIRDS,
                Fraction::ONE_THIRD,
                Fraction::HALF
            ]
        );
    }

    #[test]
    fn other_target_or_window_restarts() {
        let mut c = Cycle::new();
        c.next(1, LEFT, &SIZES);
        assert_eq!(c.next(1, LEFT, &SIZES), Fraction::TWO_THIRDS);
        assert_eq!(c.next(1, RIGHT, &SIZES), Fraction::HALF);
        assert_eq!(c.next(1, RIGHT, &SIZES), Fraction::TWO_THIRDS);
        assert_eq!(c.next(2, RIGHT, &SIZES), Fraction::HALF);
    }

    #[test]
    fn reset_and_custom_sizes() {
        let mut c = Cycle::new();
        c.next(1, LEFT, &SIZES);
        c.reset();
        assert_eq!(c.next(1, LEFT, &SIZES), Fraction::HALF);

        let two = [Fraction::ONE_THIRD, Fraction::TWO_THIRDS];
        let mut c = Cycle::new();
        let got: Vec<_> = (0..3).map(|_| c.next(1, LEFT, &two)).collect();
        assert_eq!(
            got,
            [
                Fraction::ONE_THIRD,
                Fraction::TWO_THIRDS,
                Fraction::ONE_THIRD
            ]
        );
        assert_eq!(Cycle::new().next(1, LEFT, &[]), Fraction::HALF);
    }

    #[test]
    fn combos_parse() {
        assert_eq!(
            parse_combo("win+shift+left"),
            Ok((MOD_WIN | MOD_SHIFT, 0x25))
        );
        assert_eq!(
            parse_combo("Alt + Shift + Up"),
            Ok((MOD_ALT | MOD_SHIFT, 0x26))
        );
        assert_eq!(
            parse_combo("control+alt+c"),
            Ok((MOD_CONTROL | MOD_ALT, 0x43))
        );
        assert_eq!(parse_combo("win+f12"), Ok((MOD_WIN, 0x7B)));
        assert_eq!(parse_combo("win+numpad4"), Ok((MOD_WIN, 0x64)));
        assert_eq!(parse_combo("ctrl+7"), Ok((MOD_CONTROL, 0x37)));
    }

    #[test]
    fn bad_combos_are_explained() {
        for (combo, needle) in [
            ("left", "at least one modifier"),
            ("win+shift", "no key"),
            ("win+left+right", "more than one key"),
            ("win+bogus", "unknown key \"bogus\""),
            ("win+f25", "unknown key"),
            ("", "unknown key"),
        ] {
            let err = parse_combo(combo).unwrap_err();
            assert!(err.contains(needle), "{combo}: {err}");
        }
    }

    #[test]
    fn actions_parse_and_print() {
        for name in Action::names() {
            assert_eq!(Action::parse(name).unwrap().to_string(), name);
        }
        let pinned = Action::parse("  Left 2/3 ").unwrap();
        assert_eq!(
            pinned,
            Action::Snap {
                target: LEFT,
                size: Some(Fraction::TWO_THIRDS)
            }
        );
        assert_eq!(pinned.to_string(), "left 2/3");
        assert_eq!(Action::parse("maximize"), Ok(Action::Maximize));
    }

    #[test]
    fn bad_actions_are_explained() {
        let err = |text| Action::parse(text).unwrap_err();
        assert!(err("sideways").contains("expected one of: left"));
        assert!(err("").contains("unknown action"));
        assert!(err("left 5/2").contains("bad size"));
        assert!(err("center 1/2").contains("takes no size"));
        assert!(err("left 1/2 now").contains("unknown action"));
    }

    #[test]
    fn hotkeys_round_trip_through_the_config_form() {
        for combo in [
            "win+shift+left",
            "win+ctrl+alt+up",
            "alt+shift+f5",
            "ctrl+numpad0",
        ] {
            let hk = Hotkey::parse(combo, "center").unwrap();
            assert_eq!(hk.combo(), combo);
        }
        let hk = Hotkey::parse("shift+alt+left", "left").unwrap();
        assert_eq!(hk.combo(), "alt+shift+left");
        assert_eq!(hk.describe(), "Alt + Shift + Left");
        let center = Hotkey::parse("win+alt+c", "center").unwrap();
        assert_eq!(center.describe(), "Win + Alt + C");
    }

    #[test]
    fn cheat_sheet_has_one_line_per_binding() {
        let keys = [
            Hotkey::parse("alt+shift+left", "left").unwrap(),
            Hotkey::parse("alt+shift+up", "maximize").unwrap(),
        ];
        assert_eq!(
            cheat_sheet(&keys),
            "Alt + Shift + Left\tleft\nAlt + Shift + Up\tmaximize"
        );
    }
}
