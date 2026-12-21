//! rectwin: hotkey window snapping for Windows.
//! A Rust port of RectangleWin (https://github.com/ahmetb/RectangleWin).

#![deny(warnings)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autorun;
mod geometry;
mod hook;
mod hotkeys;
mod tray;
mod win;

use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MSG, MessageBoxW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, TranslateMessage, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WNDCLASSW,
};
use windows_sys::w;

use geometry::{center, snap_corner, snap_edge};
use hotkeys::{Action, BINDINGS, Cycle, MOD_NOREPEAT, Target};

static CYCLE: Mutex<Cycle> = Mutex::new(Cycle::new());

/// Broadcast by Explorer when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Trace to stderr in debug builds; release builds have no console.
macro_rules! trace {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

fn cycle() -> std::sync::MutexGuard<'static, Cycle> {
    CYCLE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn message_box(text: &str, flags: u32) {
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), w!("rectwin"), flags | MB_OK) };
}

fn run(action: Action) {
    let Some(hwnd) = win::foreground() else {
        return;
    };
    let result = match action {
        Action::Snap(target) => {
            let frac = cycle().next(hwnd as isize, target);
            win::place(hwnd, |work, _| match target {
                Target::Edge(edge) => snap_edge(work, edge, frac),
                Target::Corner(corner) => snap_corner(work, corner, frac),
            })
        }
        Action::Center => {
            cycle().reset();
            win::place(hwnd, center)
        }
        Action::Maximize => {
            cycle().reset();
            win::maximize(hwnd).map(|()| true)
        }
        Action::ToggleTopmost => win::toggle_topmost(hwnd),
    };
    match result {
        Ok(changed) => trace!("{action:?} on {hwnd:?}: changed={changed}"),
        Err(err) => trace!("{action:?} on {hwnd:?}: {err}"),
    }
}

fn tray_command(hwnd: HWND) {
    match tray::menu(hwnd, autorun::enabled()) {
        Some(tray::Command::Shortcuts) => {
            message_box(&hotkeys::cheat_sheet(), MB_ICONINFORMATION);
        }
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
            if let Some(hk) = BINDINGS.get(wparam) {
                run(hk.action);
            }
            0
        }
        tray::WM_TRAY => {
            if matches!(lparam as u32, WM_RBUTTONUP | WM_LBUTTONUP) {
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
/// broadcast) that owns the hotkeys and the tray icon.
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

/// Register every binding; returns the ids of those that are taken.
fn register_hotkeys(hwnd: HWND) -> Vec<usize> {
    BINDINGS
        .iter()
        .enumerate()
        .filter(|(id, hk)| unsafe {
            RegisterHotKey(hwnd, *id as i32, hk.mods | MOD_NOREPEAT, hk.vk) == 0
        })
        .map(|(id, _)| id)
        .collect()
}

fn main() {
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

    // Windows itself owns some combinations (Win+Shift+arrows, Win+Alt+arrows);
    // those are taken over with a keyboard hook instead.
    let taken = register_hotkeys(hwnd);
    let hooked = !taken.is_empty() && hook::install(hwnd, &taken);
    trace!(
        "hotkeys: {} registered, {} taken ({})",
        BINDINGS.len() - taken.len(),
        taken.len(),
        if hooked { "hooked" } else { "not hooked" }
    );
    if !taken.is_empty() && !hooked {
        let names: Vec<String> = taken.iter().map(|&id| BINDINGS[id].describe()).collect();
        message_box(
            &format!(
                "These hotkeys are in use by another program:\n\n  {}\n\n\
                 Close or reconfigure that program, then restart rectwin.",
                names.join("\n  ")
            ),
            MB_ICONWARNING,
        );
    }

    let mut msg: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
