//! Single instance: a named mutex owned by the running AudioFlow and two named
//! events: a second launch sets one to ask it to show its window, and the
//! installer the other to ask it to save and close.
//!
//! Two instances would open the same devices twice (double audio) and each
//! would save its own copy of the configuration over the other's.

use std::time::{Duration, Instant};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, SetEvent, WaitForMultipleObjects,
    EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
};

struct Names {
    mutex: HSTRING,
    show: HSTRING,
    quit: HSTRING,
}

fn names(simulated: bool) -> Names {
    let suffix = if simulated { ".Simulado" } else { "" };
    let name = |what| HSTRING::from(format!("Local\\AudioFlow.{what}{suffix}"));
    Names {
        mutex: name("Instancia"),
        show: name("Mostrar"),
        quit: name("Quit"),
    }
}

/// What another process asks of the running instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Show,
    Quit,
}

/// Held for the lifetime of the process by the first instance.
pub struct InstanceGuard {
    mutex: HANDLE,
    show: HANDLE,
    quit: HANDLE,
}

// SAFETY: plain kernel handles, usable from any thread.
unsafe impl Send for InstanceGuard {}
unsafe impl Sync for InstanceGuard {}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: handles created in `acquire`, closed once.
        unsafe {
            let _ = CloseHandle(self.show);
            let _ = CloseHandle(self.quit);
            let _ = CloseHandle(self.mutex);
        }
    }
}

impl InstanceGuard {
    /// Waits up to `ms` for another process to ask something of this instance.
    pub fn wait_request(&self, ms: u32) -> Option<Request> {
        // SAFETY: valid auto-reset event handles.
        let r = unsafe { WaitForMultipleObjects(&[self.show, self.quit], false, ms) };
        match r.0.checked_sub(WAIT_OBJECT_0.0) {
            Some(0) => Some(Request::Show),
            Some(1) => Some(Request::Quit),
            _ => None,
        }
    }
}

pub enum Acquire {
    /// This is the only instance.
    First(InstanceGuard),
    /// Another instance is running; it has been asked to show its window.
    AlreadyRunning,
}

/// Claims the instance. `simulated` uses separate names so a hardware-free test
/// launch does not interfere with the real one.
pub fn acquire(simulated: bool) -> windows::core::Result<Acquire> {
    let n = names(simulated);
    // SAFETY: plain FFI with valid NUL-terminated names.
    unsafe {
        let mutex = CreateMutexW(None, false, PCWSTR(n.mutex.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(mutex);
            signal(&n.show);
            return Ok(Acquire::AlreadyRunning);
        }
        let show = CreateEventW(None, false, false, PCWSTR(n.show.as_ptr()))?;
        let quit = CreateEventW(None, false, false, PCWSTR(n.quit.as_ptr()))?;
        Ok(Acquire::First(InstanceGuard { mutex, show, quit }))
    }
}

/// Sets a named event. `false` if nobody has created it.
fn signal(name: &HSTRING) -> bool {
    // SAFETY: plain FFI with a valid NUL-terminated name; the handle is closed.
    unsafe {
        let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) else {
            return false;
        };
        let ok = SetEvent(ev).is_ok();
        let _ = CloseHandle(ev);
        ok
    }
}

fn is_running(n: &Names) -> bool {
    // SAFETY: as above.
    unsafe {
        let m = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(n.mutex.as_ptr()));
        m.map(|m| CloseHandle(m)).is_ok()
    }
}

/// Asks the running AudioFlow to save and close, and waits for it. `true` if
/// none is left running; `false` also for versions that do not know this.
pub fn quit_running(simulated: bool, wait: Duration) -> bool {
    let n = names(simulated);
    if !is_running(&n) {
        return true;
    }
    if !signal(&n.quit) {
        return false;
    }
    let start = Instant::now();
    while start.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(100));
        if !is_running(&n) {
            return true;
        }
    }
    false
}
