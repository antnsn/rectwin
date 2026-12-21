//! Carrying out an action on a window: shared by the hotkeys and the MCP server.

use windows_sys::Win32::Foundation::HWND;

use crate::geometry::{Fraction, Rect, center, snap, with_gap};
use crate::hotkeys::Action;
use crate::win::{self, Error};

/// `size` is used by snaps that do not pin their own. `work` places the
/// window on another monitor's work area instead of its current one.
/// Returns whether anything changed (for always-on-top: the new state).
pub fn apply(
    hwnd: HWND,
    action: Action,
    size: Fraction,
    gap: i32,
    work: Option<Rect>,
) -> Result<bool, Error> {
    match action {
        Action::Snap {
            target,
            size: pinned,
        } => {
            let size = pinned.unwrap_or(size);
            win::place(hwnd, work, |work, _| {
                with_gap(work, gap, |area| snap(area, target, size))
            })
        }
        Action::Center => win::place(hwnd, work, center),
        Action::Maximize => {
            if work.is_some() {
                // Maximize happens on the monitor the window is on: go there first.
                win::place(hwnd, work, center)?;
            }
            win::maximize(hwnd).map(|()| true)
        }
        Action::ToggleTopmost => win::toggle_topmost(hwnd),
    }
}
