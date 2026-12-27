//! Language and version of Windows.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

/// e.g. "es-ES"; empty if Windows does not say.
pub fn ui() -> String {
    let mut name = [0u16; 85];
    // SAFETY: plain FFI calls; the buffer has the length Windows documents
    // (LOCALE_NAME_MAX_LENGTH) and outlives the call.
    let n = unsafe {
        let id = GetUserDefaultUILanguage();
        LCIDToLocaleName(u32::from(id), Some(&mut name), 0)
    };
    let len = usize::try_from(n).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(&name[..len.min(name.len())])
}

/// e.g. "10.0.26100".
pub fn version() -> String {
    let mut v = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is ours and carries its own size.
    let _ = unsafe { RtlGetVersion(&mut v) };
    format!(
        "{}.{}.{}",
        v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_names_its_language() {
        let l = super::ui();
        assert!(l.len() >= 2 && l.is_ascii(), "{l:?}");
        assert!(super::version().starts_with("10.0."));
    }
}
