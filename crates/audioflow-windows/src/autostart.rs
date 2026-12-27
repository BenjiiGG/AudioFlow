//! Per-user "start with Windows" via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! No administrator rights needed; only touched when the user toggles the option.

use audioflow_i18n::trf;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: windows::core::PCWSTR = w!("AudioFlow");

/// Command line registered for autostart: current executable, started hidden.
pub fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(format!("\"{}\" --minimized", exe.display()))
}

/// Current registered command, if any.
pub fn current() -> Option<String> {
    let mut buf = [0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: buffer and size describe valid writable memory; strings are static.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Whether autostart is registered for *this* executable.
pub fn is_enabled() -> bool {
    match (current(), command_line()) {
        (Some(c), Ok(me)) => c.eq_ignore_ascii_case(&me),
        _ => false,
    }
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let cmd = HSTRING::from(command_line()?);
        let bytes = ((cmd.len() + 1) * 2) as u32;
        // SAFETY: `cmd` is a NUL-terminated wide string living across the call;
        // `bytes` includes the terminator.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                REG_SZ.0,
                Some(cmd.as_ptr().cast()),
                bytes,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(trf!("no se pudo escribir en el registro (código {})", r.0));
        }
    } else {
        // SAFETY: static strings; deleting a missing value is reported, not UB.
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) };
        if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
            return Err(trf!("no se pudo borrar del registro (código {})", r.0));
        }
    }
    Ok(())
}
