//! Notification-area icon and its right-click menu.

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyMenu, GetCursorPos,
    GetSystemMetrics, HICON, IDI_APPLICATION, LR_DEFAULTCOLOR, LoadIconW, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow, TPM_BOTTOMALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_NULL,
};
use windows_sys::w;

/// Posted to the owner window for mouse events on the icon.
pub const WM_TRAY: u32 = WM_APP + 1;

const ICON_ID: u32 = 1;
/// Shown as the tooltip and on top of the menu.
const NAME: &str = concat!("rectwin ", env!("CARGO_PKG_VERSION"));
static ICON: &[u8] = include_bytes!("../assets/rectwin.ico");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Update,
    Shortcuts,
    EditConfig,
    ToggleAutorun,
    Quit,
}

/// Pick the image in an .ico file that best fits `want` pixels: the smallest
/// one that is large enough, else the largest; deeper colour wins ties.
pub fn pick_icon_image(ico: &[u8], want: u32) -> Option<&[u8]> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(ico.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(ico.get(i..i + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let mut best = None;
    for n in 0..u16_at(4)? as usize {
        let entry = 6 + n * 16;
        let width = match *ico.get(entry)? {
            0 => 256,
            w => w as u32,
        };
        let bpp = u16_at(entry + 6)?;
        let size = u32_at(entry + 8)? as usize;
        let offset = u32_at(entry + 12)? as usize;
        let image = ico.get(offset..offset.checked_add(size)?)?;
        // Lower is better: too small last, then closest size, then most colours.
        let rank = if width >= want {
            (false, width - want, u16::MAX - bpp)
        } else {
            (true, want - width, u16::MAX - bpp)
        };
        if best.is_none_or(|(r, _)| rank < r) {
            best = Some((rank, image));
        }
    }
    best.map(|(_, image)| image)
}

fn load_icon() -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let icon = pick_icon_image(ICON, size as u32).map(|image| unsafe {
        CreateIconFromResourceEx(
            image.as_ptr(),
            image.len() as u32,
            1,
            0x0003_0000,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    });
    match icon {
        Some(icon) if !icon.is_null() => icon,
        _ => unsafe { LoadIconW(null_mut(), IDI_APPLICATION) },
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = ICON_ID;
    nid
}

/// Add the icon. Also called again when Explorer restarts.
pub fn add(hwnd: HWND) -> bool {
    let mut nid = data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = load_icon();
    for (dst, src) in nid.szTip.iter_mut().zip(NAME.encode_utf16()) {
        *dst = src;
    }
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

/// Sent as the tray message's lParam when the user clicks a balloon.
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;

/// Show a notification from the tray icon.
pub fn balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid = data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    // Both buffers keep their terminating zero.
    for (dst, src) in nid
        .szInfoTitle
        .iter_mut()
        .take(63)
        .zip(title.encode_utf16())
    {
        *dst = src;
    }
    for (dst, src) in nid.szInfo.iter_mut().take(255).zip(text.encode_utf16()) {
        *dst = src;
    }
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

pub fn remove(hwnd: HWND) {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data(hwnd)) };
}

/// Show the menu at the cursor and block until it closes.
/// `update` is the update line, if there is one: its text and whether it can
/// be clicked.
pub fn menu(hwnd: HWND, autorun: bool, update: Option<(String, bool)>) -> Option<Command> {
    const UPDATE: usize = 5;
    const SHORTCUTS: usize = 1;
    const AUTORUN: usize = 2;
    const QUIT: usize = 3;
    const CONFIG: usize = 4;
    let checked = if autorun { MF_CHECKED } else { 0 };
    let picked = unsafe {
        let menu = CreatePopupMenu();
        let name: Vec<u16> = NAME.encode_utf16().chain(Some(0)).collect();
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, name.as_ptr());
        if let Some((text, enabled)) = &update {
            let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let state = if *enabled { 0 } else { MF_GRAYED };
            AppendMenuW(menu, MF_STRING | state, UPDATE, text.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, SHORTCUTS, w!("Shortcuts"));
        AppendMenuW(menu, MF_STRING, CONFIG, w!("Edit config"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING | checked, AUTORUN, w!("Run on startup"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Without these two calls the menu does not close on an outside click.
        SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        let picked = TrackPopupMenu(menu, flags, pt.x, pt.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        picked as usize
    };
    match picked {
        UPDATE => Some(Command::Update),
        SHORTCUTS => Some(Command::Shortcuts),
        CONFIG => Some(Command::EditConfig),
        AUTORUN => Some(Command::ToggleAutorun),
        QUIT => Some(Command::Quit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake .ico with the given (width, bpp) images; each image is one byte
    /// holding its index.
    fn ico(images: &[(u8, u16)]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0];
        out.extend((images.len() as u16).to_le_bytes());
        let data_start = 6 + images.len() * 16;
        for (i, &(width, bpp)) in images.iter().enumerate() {
            out.extend([width, width, 0, 0, 1, 0]);
            out.extend(bpp.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend(((data_start + i) as u32).to_le_bytes());
        }
        out.extend(0..images.len() as u8);
        out
    }

    #[test]
    fn picks_smallest_that_fits() {
        let file = ico(&[(16, 32), (32, 32), (48, 32), (0, 32)]);
        assert_eq!(pick_icon_image(&file, 16), Some(&[0u8][..]));
        assert_eq!(pick_icon_image(&file, 20), Some(&[1u8][..]));
        assert_eq!(pick_icon_image(&file, 64), Some(&[3u8][..]));
    }

    #[test]
    fn falls_back_to_largest_and_prefers_colour_depth() {
        let file = ico(&[(16, 8), (32, 8), (32, 32)]);
        assert_eq!(pick_icon_image(&file, 256), Some(&[2u8][..]));
        assert_eq!(pick_icon_image(&file, 32), Some(&[2u8][..]));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(pick_icon_image(&[], 16), None);
        assert_eq!(pick_icon_image(b"not an icon file", 16), None);
        let mut truncated = ico(&[(16, 32)]);
        truncated.pop();
        assert_eq!(pick_icon_image(&truncated, 16), None);
        assert_eq!(pick_icon_image(&ico(&[]), 16), None);
    }

    #[test]
    fn bundled_icon_has_a_usable_image() {
        for want in [16, 20, 24, 32, 256] {
            let image = pick_icon_image(ICON, want).expect("image");
            assert!(image.len() > 40, "{want}px image is {} bytes", image.len());
        }
    }
}
