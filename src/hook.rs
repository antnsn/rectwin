//! Fallback for hotkeys RegisterHotKey refuses. Windows reserves some
//! combinations for itself (Win+Shift+arrows, and Win+Alt+arrows on Windows
//! 11); the only way to take those over is a low-level keyboard hook that
//! swallows the key before the shell sees it.

use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW, WH_KEYBOARD_LL,
    WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use crate::hotkeys::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};

/// A combination the hook delivers: modifier flags, key, hotkey id.
pub type Entry = (u32, u32, usize);

static TABLE: RwLock<Vec<Entry>> = RwLock::new(Vec::new());
static INSTALLED: AtomicBool = AtomicBool::new(false);
static TARGET: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
/// The key of the hotkey currently held down, so auto-repeat fires only once.
static HELD: AtomicU32 = AtomicU32::new(0);

/// An unassigned key code. Pressing it while Win/Alt are held stops Windows
/// from opening the Start menu or the menu bar when they are released.
const VK_MASK: u16 = 0xE8;

/// The id bound to this key with exactly these modifiers held.
pub fn find(table: &[Entry], vk: u32, mods: u32) -> Option<usize> {
    table
        .iter()
        .find(|(m, k, _)| *k == vk && *m == mods)
        .map(|(_, _, id)| *id)
}

fn held_modifiers() -> u32 {
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } < 0;
    let mut mods = 0;
    if down(VK_LWIN) || down(VK_RWIN) {
        mods |= MOD_WIN;
    }
    if down(VK_CONTROL) {
        mods |= MOD_CONTROL;
    }
    if down(VK_MENU) {
        mods |= MOD_ALT;
    }
    if down(VK_SHIFT) {
        mods |= MOD_SHIFT;
    }
    mods
}

fn send_mask_key() {
    let mut inputs: [INPUT; 2] = unsafe { zeroed() };
    for input in &mut inputs {
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki.wVk = VK_MASK;
    }
    inputs[1].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
    unsafe { SendInput(2, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

fn lookup(vk: u32) -> Option<usize> {
    let table = TABLE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if table.is_empty() {
        return None;
    }
    find(&table, vk, held_modifiers())
}

unsafe extern "system" fn proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let vk = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode };
        let key_down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if !key_down {
            // Swallow the release of a key whose press we swallowed.
            let released = HELD.compare_exchange(vk, 0, Ordering::Relaxed, Ordering::Relaxed);
            if vk != 0 && released.is_ok() {
                return 1;
            }
        } else if vk != VK_MASK as u32 {
            if let Some(id) = lookup(vk) {
                if HELD.swap(vk, Ordering::Relaxed) != vk {
                    send_mask_key();
                    let hwnd: HWND = TARGET.load(Ordering::Relaxed);
                    unsafe { PostMessageW(hwnd, WM_HOTKEY, id, 0) };
                }
                return 1;
            }
            HELD.store(0, Ordering::Relaxed);
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Replace the combinations the hook delivers to `hwnd` as WM_HOTKEY. The
/// hook itself is installed the first time there is something to deliver and
/// then stays. Call from the thread that runs the message loop.
pub fn set(hwnd: HWND, entries: Vec<Entry>) -> bool {
    let needed = !entries.is_empty();
    *TABLE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = entries;
    TARGET.store(hwnd, Ordering::Relaxed);
    if !needed || INSTALLED.load(Ordering::Relaxed) {
        return true;
    }
    let hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc), GetModuleHandleW(null_mut()), 0) };
    INSTALLED.store(!hook.is_null(), Ordering::Relaxed);
    !hook.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_SHIFT: u32 = MOD_WIN | MOD_SHIFT;
    const WIN_ALT: u32 = MOD_WIN | MOD_ALT;
    const LEFT: u32 = 0x25;
    const UP: u32 = 0x26;
    const TABLE: [Entry; 3] = [(WIN_SHIFT, LEFT, 0), (WIN_ALT, UP, 4), (WIN_SHIFT, UP, 7)];

    #[test]
    fn finds_the_bound_id() {
        assert_eq!(find(&TABLE, LEFT, WIN_SHIFT), Some(0));
        assert_eq!(find(&TABLE, UP, WIN_ALT), Some(4));
        assert_eq!(find(&TABLE, UP, WIN_SHIFT), Some(7));
        assert_eq!(find(&[], LEFT, WIN_SHIFT), None);
    }

    #[test]
    fn modifiers_must_match_exactly() {
        assert_eq!(find(&TABLE, LEFT, MOD_WIN), None);
        assert_eq!(find(&TABLE, LEFT, MOD_SHIFT), None);
        assert_eq!(find(&TABLE, LEFT, WIN_SHIFT | MOD_ALT), None);
        assert_eq!(find(&TABLE, LEFT, WIN_ALT), None);
        assert_eq!(find(&TABLE, 0x5A, WIN_SHIFT), None);
    }
}
