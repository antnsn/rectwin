//! Fallback for hotkeys RegisterHotKey refuses. Windows reserves Win+Shift+arrows
//! (move to other monitor, stretch vertically) and, on Windows 11, Win+Alt+arrows
//! for its own snapping. The only way to take those over is
//! a low-level keyboard hook that swallows the key before the shell sees it.

use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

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

use crate::hotkeys::{BINDINGS, Hotkey, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};

/// Ids (indexes into `BINDINGS`) the hook is responsible for.
static HOOKED: OnceLock<Vec<usize>> = OnceLock::new();
static TARGET: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
/// The key of the hotkey currently held down, so auto-repeat fires only once.
static HELD: AtomicU32 = AtomicU32::new(0);

/// An unassigned key code. Pressing it while Win/Alt are held stops Windows
/// from opening the Start menu or the menu bar when they are released.
const VK_MASK: u16 = 0xE8;

/// Which of `ids` matches this key with exactly these modifiers held.
pub fn find(bindings: &[Hotkey], ids: &[usize], vk: u32, mods: u32) -> Option<usize> {
    ids.iter().copied().find(|&id| {
        bindings
            .get(id)
            .is_some_and(|hk| hk.vk == vk && hk.mods == mods)
    })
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

unsafe extern "system" fn proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let vk = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode };
        let key_down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if !key_down {
            // Swallow the release of a key whose press we swallowed.
            if vk != 0
                && HELD
                    .compare_exchange(vk, 0, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                return 1;
            }
        } else if vk != VK_MASK as u32 {
            let ids = HOOKED.get().map(Vec::as_slice).unwrap_or_default();
            if let Some(id) = find(&BINDINGS, ids, vk, held_modifiers()) {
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

/// Deliver the bindings `ids` to `hwnd` as WM_HOTKEY. Call once, from the
/// thread that runs the message loop.
pub fn install(hwnd: HWND, ids: &[usize]) -> bool {
    if HOOKED.set(ids.to_vec()).is_err() {
        return false;
    }
    TARGET.store(hwnd, Ordering::Relaxed);
    let hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc), GetModuleHandleW(null_mut()), 0) };
    !hook.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_SHIFT: u32 = MOD_WIN | MOD_SHIFT;
    const WIN_ALT: u32 = MOD_WIN | MOD_ALT;
    const LEFT: u32 = 0x25;
    const UP: u32 = 0x26;

    #[test]
    fn finds_only_hooked_bindings() {
        // Ids 0..4 are the edge snaps: left, right, top, bottom.
        assert_eq!(find(&BINDINGS, &[0, 1, 2, 3], LEFT, WIN_SHIFT), Some(0));
        assert_eq!(find(&BINDINGS, &[0, 1, 2, 3], UP, WIN_ALT), Some(2));
        // Bound, but not handed to the hook.
        assert_eq!(find(&BINDINGS, &[1, 2, 3], LEFT, WIN_SHIFT), None);
        assert_eq!(find(&BINDINGS, &[], LEFT, WIN_SHIFT), None);
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let all: Vec<usize> = (0..BINDINGS.len()).collect();
        assert_eq!(find(&BINDINGS, &all, LEFT, MOD_WIN), None);
        assert_eq!(find(&BINDINGS, &all, LEFT, MOD_SHIFT), None);
        assert_eq!(find(&BINDINGS, &all, LEFT, WIN_SHIFT | MOD_ALT), None);
        // Same key, other modifiers, other action.
        assert_eq!(find(&BINDINGS, &all, LEFT, WIN_ALT | MOD_CONTROL), Some(4));
        assert_eq!(find(&BINDINGS, &all, UP, WIN_SHIFT), Some(9));
        assert_eq!(find(&BINDINGS, &all, UP, WIN_ALT), Some(2));
        assert_eq!(find(&BINDINGS, &all, 0x5A, WIN_SHIFT), None);
    }

    #[test]
    fn out_of_range_ids_are_ignored() {
        assert_eq!(find(&BINDINGS, &[99], LEFT, WIN_SHIFT), None);
    }
}
