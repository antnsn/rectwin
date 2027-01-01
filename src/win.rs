//! Win32 window operations: which windows may be moved, and moving them.

use std::fmt;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW,
    GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, MONITORINFOF_PRIMARY, SW_MAXIMIZE, SW_RESTORE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    ShowWindow, WS_CAPTION, WS_CHILD, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};

use crate::geometry::{Rect, outer_rect};

#[derive(Debug)]
pub enum Error {
    /// Desktop, taskbar, tool windows, owned dialogs and the like.
    NotZonable,
    /// A borderless fullscreen window, which snaps leave alone.
    Fullscreen,
    Os {
        call: &'static str,
        code: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotZonable => write!(f, "not a movable top-level window"),
            Error::Fullscreen => write!(f, "the window is in borderless fullscreen"),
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

/// No title bar and no resize border: maximized, it covers the whole monitor.
fn is_borderless(style: u32) -> bool {
    style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0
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

/// Bounds and work area (bounds minus taskbar) of the monitor the window is on.
fn monitor_areas(hwnd: HWND) -> Result<(Rect, Rect), Error> {
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err(os_error("GetMonitorInfoW"));
    }
    Ok((from_win(info.rcMonitor), from_win(info.rcWork)))
}

fn work_area(hwnd: HWND) -> Result<Rect, Error> {
    monitor_areas(hwnd).map(|(_, work)| work)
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

/// Maximized over the whole monitor, taskbar included, without a frame.
fn is_borderless_fullscreen(hwnd: HWND) -> Result<bool, Error> {
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    Ok(unsafe { IsZoomed(hwnd) } != 0
        && is_borderless(style)
        && window_rect(hwnd)?.contains(monitor_areas(hwnd)?.0))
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
/// returns. `work` overrides the work area, to place the window on another
/// monitor. `Ok(false)` means it was already there.
pub fn place(
    hwnd: HWND,
    work: Option<Rect>,
    target: impl Fn(Rect, Rect) -> Rect,
) -> Result<bool, Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    // Games like World of Warcraft keep rendering at the snapped size when they
    // are put back, so once moved there is no way to undo it from here.
    if is_borderless_fullscreen(hwnd)? {
        return Err(Error::Fullscreen);
    }
    // A maximized window ignores SetWindowPos and has different borders, so
    // restore it before measuring.
    if unsafe { IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 } {
        unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let mut moved = false;
    // Twice: crossing to a monitor with another scale factor changes the
    // invisible borders, so the first move can land a few pixels off.
    for _ in 0..2 {
        let rect = window_rect(hwnd)?;
        let frame = frame_rect(hwnd).unwrap_or(rect);
        let work = match work {
            Some(work) => work,
            None => work_area(hwnd)?,
        };
        let outer = outer_rect(target(work, frame), rect, frame);
        if outer == rect {
            break;
        }
        let ok = unsafe {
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
        if ok == 0 {
            return Err(os_error("SetWindowPos"));
        }
        moved = true;
    }
    Ok(moved)
}

/// The visible frame of a window, in physical pixels.
pub fn frame(hwnd: HWND) -> Result<Rect, Error> {
    match frame_rect(hwnd) {
        Some(frame) => Ok(frame),
        None => window_rect(hwnd),
    }
}

/// A window handle from its numeric id, if that window still exists.
pub fn from_id(id: isize) -> Option<HWND> {
    let hwnd = id as HWND;
    (unsafe { IsWindow(hwnd) } != 0).then_some(hwnd)
}

/// Bring a window to the front. Windows may refuse a background process;
/// the result says whether it actually became the foreground window.
pub fn focus(hwnd: HWND) -> Result<bool, Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
        Ok(GetForegroundWindow() == hwnd)
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    handle: isize,
    /// The whole screen.
    pub bounds: Rect,
    /// The screen minus the taskbar: what windows are snapped into.
    pub work: Rect,
    pub primary: bool,
    /// Display scaling: 1.0 = 100 %, 1.5 = 150 %.
    pub scale: f64,
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    out: LPARAM,
) -> i32 {
    unsafe { (*(out as *mut Vec<HMONITOR>)).push(monitor) };
    1
}

/// All monitors, primary first, then left to right, top to bottom.
pub fn monitors() -> Vec<Monitor> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect_monitor),
            (&raw mut handles) as LPARAM,
        )
    };
    let mut list: Vec<Monitor> = handles
        .into_iter()
        .filter_map(|handle| {
            let mut info: MONITORINFO = unsafe { zeroed() };
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if unsafe { GetMonitorInfoW(handle, &mut info) } == 0 {
                return None;
            }
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
            Some(Monitor {
                handle: handle as isize,
                bounds: from_win(info.rcMonitor),
                work: from_win(info.rcWork),
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
                scale: f64::from(dpi_x) / 96.0,
            })
        })
        .collect();
    list.sort_by_key(|m| (!m.primary, m.bounds.left, m.bounds.top));
    list
}

#[derive(Clone, Debug)]
pub struct Window {
    pub id: isize,
    pub title: String,
    /// Executable name without ".exe"; empty if it could not be read.
    pub process: String,
    /// Visible frame.
    pub rect: Rect,
    /// Index into `monitors()`.
    pub monitor: Option<usize>,
    pub maximized: bool,
    pub minimized: bool,
    pub foreground: bool,
    pub topmost: bool,
}

fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

/// Executable name without ".exe"; empty if it could not be read.
pub fn process_name(hwnd: HWND) -> String {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(process) };
    if ok == 0 {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    std::path::Path::new(&path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Hidden by the shell: on another virtual desktop, or a suspended store app.
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    hr >= 0 && cloaked != 0
}

unsafe extern "system" fn collect_window(hwnd: HWND, out: LPARAM) -> i32 {
    unsafe { (*(out as *mut Vec<HWND>)).push(hwnd) };
    1
}

/// The windows a person would call "open windows", front to back.
pub fn windows() -> Vec<Window> {
    let mut handles: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(collect_window), (&raw mut handles) as LPARAM) };
    let monitors = monitors();
    let foreground = unsafe { GetForegroundWindow() };
    handles
        .into_iter()
        .filter(|&hwnd| is_zonable(hwnd) && !is_cloaked(hwnd))
        .filter_map(|hwnd| {
            let title = title(hwnd);
            if title.is_empty() {
                return None;
            }
            let on = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } as isize;
            let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            Some(Window {
                id: hwnd as isize,
                title,
                process: process_name(hwnd),
                rect: frame(hwnd).ok()?,
                monitor: monitors.iter().position(|m| m.handle == on),
                maximized: unsafe { IsZoomed(hwnd) } != 0,
                minimized: unsafe { IsIconic(hwnd) } != 0,
                foreground: hwnd == foreground,
                topmost: ex_style & WS_EX_TOPMOST != 0,
            })
        })
        .collect()
}

pub fn maximize(hwnd: HWND) -> Result<(), Error> {
    if !is_zonable(hwnd) {
        return Err(Error::NotZonable);
    }
    let (bounds, work) = monitor_areas(hwnd)?;
    // Some games (World of Warcraft) stay flagged as maximized when they are
    // snapped out of borderless fullscreen. Windows then ignores SW_MAXIMIZE,
    // so such a window has to be put back by hand.
    if unsafe { IsZoomed(hwnd) } != 0 && !frame(hwnd)?.contains(work) {
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        if is_borderless(style) {
            let ok = unsafe {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    bounds.left,
                    bounds.top,
                    bounds.width(),
                    bounds.height(),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            return if ok == 0 {
                Err(os_error("SetWindowPos"))
            } else {
                Ok(())
            };
        }
        unsafe { ShowWindow(hwnd, SW_RESTORE) };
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
        CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
        WS_SYSMENU, WS_VISIBLE,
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
                place(hwnd, None, |w, _| snap_edge(w, edge, frac)).unwrap();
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
                place(hwnd, None, |w, _| snap_corner(w, corner, frac)).unwrap();
                assert_eq!(frame_rect(hwnd), Some(want), "{corner:?} {frac:?}");
                checked += 1;
            }
        }
        assert_eq!(checked, 24);

        // Already in place: no move.
        let last = frame_rect(hwnd).unwrap();
        assert!(!place(hwnd, None, |_, _| last).unwrap());

        // Snapping out of maximized restores first.
        maximize(hwnd).unwrap();
        assert!(unsafe { IsZoomed(hwnd) } != 0);
        let want = snap_edge(work, Edge::Left, Fraction::HALF);
        place(hwnd, None, |w, _| snap_edge(w, Edge::Left, Fraction::HALF)).unwrap();
        assert!(unsafe { IsZoomed(hwnd) } == 0);
        assert_eq!(frame_rect(hwnd), Some(want));

        // Centre keeps the size and is stable when repeated.
        place(hwnd, None, center).unwrap();
        let centered = frame_rect(hwnd).unwrap();
        assert_eq!(
            (centered.width(), centered.height()),
            (want.width(), want.height())
        );
        assert!(!place(hwnd, None, center).unwrap());

        assert!(toggle_topmost(hwnd).unwrap());
        assert!(!toggle_topmost(hwnd).unwrap());

        unsafe { DestroyWindow(hwnd) };
    }

    /// A window that is moved while it stays flagged as maximized, as World of
    /// Warcraft does, must still come back when maximized.
    #[test]
    #[ignore = "opens a window on the desktop"]
    fn maximizes_a_displaced_maximized_window() {
        enable_dpi_awareness();
        for (style, borderless) in [(WS_POPUP, true), (WS_OVERLAPPEDWINDOW, false)] {
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!("rectwin maximize test"),
                    style,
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
            maximize(hwnd_shown(hwnd)).unwrap();
            let full = window_rect(hwnd).unwrap();
            let (bounds, work) = monitor_areas(hwnd).unwrap();
            if borderless {
                assert_eq!(full, bounds);
                // Snaps leave it alone.
                let snapped = place(hwnd, None, |w, _| snap_edge(w, Edge::Left, Fraction::HALF));
                assert!(matches!(snapped, Err(Error::Fullscreen)));
                assert_eq!(window_rect(hwnd).unwrap(), full);
            }

            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            assert!(unsafe { SetWindowPos(hwnd, null_mut(), 300, 200, 700, 500, flags) } != 0);
            assert!(unsafe { IsZoomed(hwnd) } != 0);
            assert!(!frame(hwnd).unwrap().contains(work));

            maximize(hwnd).unwrap();
            assert_eq!(window_rect(hwnd).unwrap(), full, "borderless: {borderless}");
            unsafe { DestroyWindow(hwnd) };
        }
    }

    fn hwnd_shown(hwnd: HWND) -> HWND {
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        hwnd
    }

    #[test]
    fn borderless_styles() {
        assert!(is_borderless(0x9500_0000)); // World of Warcraft, fullscreen
        assert!(!is_borderless(WS_OVERLAPPEDWINDOW));
        assert!(!is_borderless(WS_POPUP | WS_THICKFRAME));
        assert!(!is_borderless(WS_POPUP | WS_CAPTION));
    }

    #[test]
    fn lists_monitors_primary_first() {
        let all = monitors();
        assert!(!all.is_empty());
        assert!(all[0].primary);
        assert_eq!(all.iter().filter(|m| m.primary).count(), 1);
        for m in &all {
            assert!(m.work.width() > 0 && m.work.width() <= m.bounds.width());
            assert!(m.work.height() > 0 && m.work.height() <= m.bounds.height());
            assert!((0.5..=5.0).contains(&m.scale), "scale {}", m.scale);
        }
    }

    #[test]
    fn listed_windows_are_real_and_titled() {
        let count = monitors().len();
        for w in windows() {
            assert!(!w.title.is_empty());
            assert_eq!(from_id(w.id).map(|h| h as isize), Some(w.id));
            assert!(w.monitor.is_none_or(|i| i < count));
        }
        assert_eq!(from_id(0), None);
    }
}
