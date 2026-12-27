//! Window helpers used by the tray integration.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
};

/// Shows, restores and focuses a top-level window by handle. Used to bring the
/// main window back from the tray: the GUI framework does not process its own
/// "show" command while the window is hidden.
pub fn show_and_focus(hwnd: isize) {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: IsWindow validates the handle first; the remaining calls accept
    // any valid top-level window handle and have no memory-safety requirements.
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return;
        }
        let _ = ShowWindow(h, SW_SHOW);
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}
