//! The key bindings, what they do, and the ½ → ⅔ → ⅓ cycle. Pure.

use crate::geometry::{Corner, Edge, Fraction};

// RegisterHotKey modifier flags.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;
pub const MOD_NOREPEAT: u32 = 0x4000;

// Virtual-key codes.
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Edge(Edge),
    Corner(Corner),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Snap(Target),
    Center,
    Maximize,
    ToggleTopmost,
}

#[derive(Clone, Copy, Debug)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
    pub action: Action,
}

const EDGE: u32 = MOD_WIN | MOD_SHIFT;
const CORNER: u32 = MOD_WIN | MOD_CONTROL | MOD_ALT;

/// RectangleWin's actions. Edges are on Win+Shift+arrows here, except Up, which
/// maximizes; the top edge keeps RectangleWin's Win+Alt+Up. The index in this
/// table is the hotkey id.
pub const BINDINGS: [Hotkey; 11] = [
    key(EDGE, VK_LEFT, Action::Snap(Target::Edge(Edge::Left))),
    key(EDGE, VK_RIGHT, Action::Snap(Target::Edge(Edge::Right))),
    key(
        MOD_WIN | MOD_ALT,
        VK_UP,
        Action::Snap(Target::Edge(Edge::Top)),
    ),
    key(EDGE, VK_DOWN, Action::Snap(Target::Edge(Edge::Bottom))),
    key(
        CORNER,
        VK_LEFT,
        Action::Snap(Target::Corner(Corner::TopLeft)),
    ),
    key(
        CORNER,
        VK_UP,
        Action::Snap(Target::Corner(Corner::TopRight)),
    ),
    key(
        CORNER,
        VK_DOWN,
        Action::Snap(Target::Corner(Corner::BottomLeft)),
    ),
    key(
        CORNER,
        VK_RIGHT,
        Action::Snap(Target::Corner(Corner::BottomRight)),
    ),
    key(MOD_WIN | MOD_ALT, b'C' as u32, Action::Center),
    key(EDGE, VK_UP, Action::Maximize),
    key(MOD_WIN | MOD_ALT, b'A' as u32, Action::ToggleTopmost),
];

const fn key(mods: u32, vk: u32, action: Action) -> Hotkey {
    Hotkey { mods, vk, action }
}

impl Hotkey {
    /// "Win + Ctrl + Alt + Left"
    pub fn describe(&self) -> String {
        let mut out = String::new();
        for (flag, name) in [
            (MOD_WIN, "Win"),
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
        ] {
            if self.mods & flag != 0 {
                out.push_str(name);
                out.push_str(" + ");
            }
        }
        match self.vk {
            VK_LEFT => out.push_str("Left"),
            VK_UP => out.push_str("Up"),
            VK_RIGHT => out.push_str("Right"),
            VK_DOWN => out.push_str("Down"),
            vk @ (0x30..=0x39 | 0x41..=0x5A) => out.push(vk as u8 as char),
            vk => out.push_str(&format!("key 0x{vk:02X}")),
        }
        out
    }
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Action::Snap(Target::Edge(Edge::Left)) => "Left ½ → ⅔ → ⅓",
            Action::Snap(Target::Edge(Edge::Right)) => "Right ½ → ⅔ → ⅓",
            Action::Snap(Target::Edge(Edge::Top)) => "Top ½ → ⅔ → ⅓",
            Action::Snap(Target::Edge(Edge::Bottom)) => "Bottom ½ → ⅔ → ⅓",
            Action::Snap(Target::Corner(Corner::TopLeft)) => "Top-left ½ → ⅔ → ⅓",
            Action::Snap(Target::Corner(Corner::TopRight)) => "Top-right ½ → ⅔ → ⅓",
            Action::Snap(Target::Corner(Corner::BottomLeft)) => "Bottom-left ½ → ⅔ → ⅓",
            Action::Snap(Target::Corner(Corner::BottomRight)) => "Bottom-right ½ → ⅔ → ⅓",
            Action::Center => "Center",
            Action::Maximize => "Maximize",
            Action::ToggleTopmost => "Always on top (toggle)",
        }
    }
}

/// One line per binding, for the tray "Shortcuts" box.
pub fn cheat_sheet() -> String {
    BINDINGS
        .iter()
        .map(|hk| format!("{}\t{}", hk.describe(), hk.action.label()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which fraction the next press gets: repeating the same snap on the same
/// window walks ½ → ⅔ → ⅓, anything else starts over at ½.
pub struct Cycle {
    last: Option<(isize, Target, usize)>,
}

impl Cycle {
    pub const fn new() -> Self {
        Self { last: None }
    }

    pub fn next(&mut self, window: isize, target: Target) -> Fraction {
        let step = match self.last {
            Some((w, t, step)) if w == window && t == target => (step + 1) % Fraction::CYCLE.len(),
            _ => 0,
        };
        self.last = Some((window, target, step));
        Fraction::CYCLE[step]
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

    #[test]
    fn repeated_presses_cycle() {
        let mut c = Cycle::new();
        let got: Vec<_> = (0..4).map(|_| c.next(1, LEFT)).collect();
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
        c.next(1, LEFT);
        assert_eq!(c.next(1, LEFT), Fraction::TWO_THIRDS);
        assert_eq!(c.next(1, RIGHT), Fraction::HALF);
        assert_eq!(c.next(1, RIGHT), Fraction::TWO_THIRDS);
        assert_eq!(c.next(2, RIGHT), Fraction::HALF);
        assert_eq!(c.next(2, Target::Corner(Corner::TopLeft)), Fraction::HALF);
    }

    #[test]
    fn reset_restarts() {
        let mut c = Cycle::new();
        c.next(1, LEFT);
        c.reset();
        assert_eq!(c.next(1, LEFT), Fraction::HALF);
    }

    #[test]
    fn describe_orders_modifiers() {
        assert_eq!(BINDINGS[0].describe(), "Win + Shift + Left");
        assert_eq!(BINDINGS[2].describe(), "Win + Alt + Up");
        assert_eq!(BINDINGS[5].describe(), "Win + Ctrl + Alt + Up");
        assert_eq!(BINDINGS[9].describe(), "Win + Shift + Up");
        let odd = key(MOD_ALT, 0x70, Action::Center);
        assert_eq!(odd.describe(), "Alt + key 0x70");
    }

    #[test]
    fn bindings_are_unique() {
        for (i, a) in BINDINGS.iter().enumerate() {
            for b in &BINDINGS[i + 1..] {
                assert!(
                    (a.mods, a.vk) != (b.mods, b.vk),
                    "duplicate {}",
                    a.describe()
                );
                assert!(a.action != b.action, "duplicate action {:?}", a.action);
            }
        }
    }

    #[test]
    fn cheat_sheet_has_one_line_per_binding() {
        let sheet = cheat_sheet();
        assert_eq!(sheet.lines().count(), BINDINGS.len());
        assert!(sheet.starts_with("Win + Shift + Left\tLeft"));
    }
}
