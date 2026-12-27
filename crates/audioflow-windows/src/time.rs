//! Local wall-clock time for human-readable file and folder names.

use windows::Win32::System::SystemInformation::GetLocalTime;

/// e.g. "2026-12-08 21-30-05" (safe as a folder name).
pub fn local_label() -> String {
    // SAFETY: plain FFI call returning a value.
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}
