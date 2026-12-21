//! "Run on startup": a value under HKCU\...\Run pointing at this exe.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::core::PCWSTR;
use windows_sys::w;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("rectwin");

/// The command line stored in the registry: the exe path, quoted.
fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

/// True when the stored command starts this exe (paths are case-insensitive).
fn same_command(stored: &str, ours: &str) -> bool {
    stored.trim().eq_ignore_ascii_case(ours)
}

fn stored() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub fn enabled() -> bool {
    match (stored(), command()) {
        (Some(stored), Some(ours)) => same_command(&stored, &ours),
        _ => false,
    }
}

/// Returns the Win32 error code on failure.
pub fn set(on: bool) -> Result<(), u32> {
    let status = if on {
        let cmd = command().ok_or(ERROR_FILE_NOT_FOUND)?;
        let wide: Vec<u16> = cmd.encode_utf16().chain(Some(0)).collect();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                REG_SZ,
                wide.as_ptr().cast(),
                size_of_val(wide.as_slice()) as u32,
            )
        }
    } else {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            other => other,
        }
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_is_the_quoted_exe() {
        let cmd = command().unwrap();
        assert!(cmd.starts_with('"') && cmd.ends_with(".exe\""), "{cmd}");
    }

    #[test]
    fn same_command_ignores_case_and_padding() {
        let ours = r#""C:\Tools\rectwin.exe""#;
        assert!(same_command(r#""c:\tools\RECTWIN.exe" "#, ours));
        assert!(!same_command(r#""C:\Other\rectwin.exe""#, ours));
        assert!(!same_command(r"C:\Tools\rectwin.exe", ours));
    }
}
