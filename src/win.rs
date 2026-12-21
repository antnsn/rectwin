//! Win32 window operations: which windows may be moved, and moving them.

use std::fmt;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{GetLastError, HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW, GetDesktopWindow,
    GetForegroundWindow, GetShellWindow, GetWindow, GetWindowLongW, GetWindowRect, HWND_NOTOPMOST,
    HWND_TOPMOST, IsIconic, IsWindowVisible, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow, WS_CHILD, WS_DISABLED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_THICKFRAME,
};

use crate::geometry::{Rect, outer_rect};

#[derive(Debug)]
pub enum Error {
    /// Desktop, taskbar, tool windows, owned dialogs and the like.
    NotZonable,
    Os {
        call: &'static str,
        code: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotZonable => write!(f, "not a movable top-level window"),
            Error::Os { call, code } => write!(f, "{call} failed (error {code})"),
        }
    }
}

fn os_error(call: &'static str) -> Error {
    Error::Os {
        call,
        code: unsafe { GetLastError() },
    }
}

fn from_win(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

/// Per-monitor v2: every rect we read and write is in physical pixels, so no
/// DPI scaling is needed anywhere. Fails harmlessly if already set.
pub fn enable_dpi_awareness() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn foreground() -> Option<HWND> {
    let hwnd = unsafe { GetForegroundWindow() };
    (!hwnd.is_null()).then_some(hwnd)
}

/// Style part of the FancyZones "standard window" test.
pub fn style_is_zonable(style: u32, ex_style: u32) -> bool {
    // Popup with a thick frame but no minimize/maximize box: menus, tooltips.
    if style & WS_POPUP != 0
        && style & WS_THICKFRAME != 0
        && style & (WS_MINIMIZEBOX | WS_MAXIMIZEBOX) == 0
    {
        return false;
    }
    style & (WS_CHILD | WS_DISABLED) == 0 && ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0
}

pub fn is_system_class(class: &str) -> bool {
    [
        "SysListView32",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Progman",
    ]
    .iter()
    .any(|c| c.eq_ignore_ascii_case(class))
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn window_rect(hwnd: HWND) -> Result<Rect, Error> {
    let mut r: RECT = unsafe { zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        return Err(os_error("GetWindowRect"));
    }
    Ok(from_win(r))
}

/// The visible frame, without the invisible resize borders.
fn frame_rect(hwnd: HWND) -> Option<Rect> {
    let mut r: RECT = unsafe { zeroed() };
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        )
    };
    (hr >= 0).then(|| from_win(r))
}

/// Work area (monitor minus taskbar) of the monitor the window is on.
fn work_area(hwnd: HWND) -> Result<Rect, Error> {
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(os_error("GetMonitorInfoW"));
    }
    Ok(from_win(info.rcWork))
}

fn has_no_visible_owner(hwnd: HWND) -> bool {
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
    if owner.is_null() || unsafe { IsWindowVisible(owner) } == 0 {
        return true;
    }
    match window_rect(owner) {
        Ok(r) => r.width() == 0 || r.height() == 0,
        Err(_) => false,
    }
}

pub fn is_zonable(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if GetAncestor(hwnd, GA_ROOT) != hwnd
            || IsWindowVisible(hwnd) == 0
            || hwnd == GetDesktopWindow()
            || hwnd == GetShellWindow()
        {
            return false;
        }
    }
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    style_is_zonable(style, ex_style)
        && !is_system_class(&class_name(hwnd))
        && has_no_visible_owner(hwnd)
}

/// Move `hwnd` so its visible frame is the rect `target(work_area, frame)`
/// returns. `Ok(false)` means it was already there.
pub fn place(hwnd: HWND, target: impl FnOnce(Rect, Rect) -> Rect) -> Result<bool, Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    // A maximized window ignores SetWindowPos and has different borders, so
    // restore it before measuring.
    if unsafe { IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 } {
        unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let rect = window_rect(hwnd)?;
    let frame = frame_rect(hwnd).unwrap_or(rect);
    let work = work_area(hwnd)?;
    let outer = outer_rect(target(work, frame), rect, frame);
    if outer == rect {
        return Ok(false);
    }
    let moved = unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            outer.left,
            outer.top,
            outer.width(),
            outer.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if moved == 0 {
        return Err(os_error("SetWindowPos"));
    }
    Ok(true)
}

pub fn maximize(hwnd: HWND) -> Result<(), Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
    Ok(())
}

/// Returns the new state: `true` when the window is now always on top.
pub fn toggle_topmost(hwnd: HWND) -> Result<bool, Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    let topmost = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0;
    let after = if topmost {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    if unsafe { SetWindowPos(hwnd, after, 0, 0, 0, 0, flags) } == 0 {
        return Err(os_error("SetWindowPos"));
    }
    Ok(!topmost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Corner, Edge, Fraction, center, snap_corner, snap_edge};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, WS_CAPTION, WS_EX_APPWINDOW,
        WS_OVERLAPPEDWINDOW, WS_SYSMENU, WS_VISIBLE,
    };
    use windows_sys::w;

    #[test]
    fn ordinary_windows_are_zonable() {
        assert!(style_is_zonable(
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            WS_EX_APPWINDOW
        ));
        // Borderless popup app window (Electron, games in windowed mode).
        assert!(style_is_zonable(WS_POPUP | WS_VISIBLE, 0));
        // Dialog-like popup with a caption.
        assert!(style_is_zonable(
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            0
        ));
    }

    #[test]
    fn special_windows_are_not_zonable() {
        assert!(!style_is_zonable(WS_POPUP | WS_THICKFRAME | WS_VISIBLE, 0));
        assert!(!style_is_zonable(WS_CHILD | WS_VISIBLE, 0));
        assert!(!style_is_zonable(WS_OVERLAPPEDWINDOW | WS_DISABLED, 0));
        assert!(!style_is_zonable(WS_OVERLAPPEDWINDOW, WS_EX_TOOLWINDOW));
        assert!(!style_is_zonable(WS_OVERLAPPEDWINDOW, WS_EX_NOACTIVATE));
    }

    #[test]
    fn system_classes_match_case_insensitively() {
        assert!(is_system_class("Shell_TrayWnd"));
        assert!(is_system_class("progman"));
        assert!(is_system_class("WORKERW"));
        assert!(!is_system_class("Notepad"));
        assert!(!is_system_class(""));
    }

    /// Opens a real window on the desktop and snaps it around, checking that
    /// the visible frame lands exactly on the computed rect.
    /// `cargo test -- --ignored`
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn snaps_a_real_window() {
        enable_dpi_awareness();
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!("rectwin test window"),
                WS_OVERLAPPEDWINDOW,
                120,
                120,
                640,
                480,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        assert!(!hwnd.is_null());
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        assert!(is_zonable(hwnd));
        let work = work_area(hwnd).unwrap();

        let mut checked = 0;
        for frac in Fraction::CYCLE {
            for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
                let want = snap_edge(work, edge, frac);
                place(hwnd, |w, _| snap_edge(w, edge, frac)).unwrap();
                assert_eq!(frame_rect(hwnd), Some(want), "{edge:?} {frac:?}");
                checked += 1;
            }
            for corner in [
                Corner::TopLeft,
                Corner::TopRight,
                Corner::BottomLeft,
                Corner::BottomRight,
            ] {
                let want = snap_corner(work, corner, frac);
                place(hwnd, |w, _| snap_corner(w, corner, frac)).unwrap();
                assert_eq!(frame_rect(hwnd), Some(want), "{corner:?} {frac:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, 24);

        // Already in place: no move.
        let last = frame_rect(hwnd).unwrap();
        assert!(!place(hwnd, |_, _| last).unwrap());

        // Snapping out of maximized restores first.
        maximize(hwnd).unwrap();
        assert!(unsafe { IsZoomed(hwnd) } != 0);
        let want = snap_edge(work, Edge::Left, Fraction::HALF);
        place(hwnd, |w, _| snap_edge(w, Edge::Left, Fraction::HALF)).unwrap();
        assert!(unsafe { IsZoomed(hwnd) } == 0);
        assert_eq!(frame_rect(hwnd), Some(want));

        // Centre keeps the size and is stable when repeated.
        place(hwnd, center).unwrap();
        let centered = frame_rect(hwnd).unwrap();
        assert_eq!(
            (centered.width(), centered.height()),
            (want.width(), want.height())
        );
        assert!(!place(hwnd, center).unwrap());

        assert!(toggle_topmost(hwnd).unwrap());
        assert!(!toggle_topmost(hwnd).unwrap());

        unsafe { DestroyWindow(hwnd) };
    }
}
