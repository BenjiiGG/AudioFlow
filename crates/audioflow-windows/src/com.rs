//! Small RAII helpers around COM and MMCSS.

use audioflow_i18n::trf;
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

/// Initializes COM (MTA) for the current thread for the guard's lifetime.
/// If the thread is already initialized in another apartment (e.g. the UI thread
/// is STA because of OLE drag & drop), COM is usable as is and nothing is undone.
pub struct ComGuard {
    owns: bool,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl ComGuard {
    pub fn new() -> Self {
        // SAFETY: plain FFI call; balanced by CoUninitialize in Drop only when it
        // succeeded (S_OK / S_FALSE).
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            owns: hr.is_ok(),
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owns {
            // SAFETY: matches the successful CoInitializeEx on this same thread
            // (ComGuard is !Send thanks to the raw-pointer marker).
            unsafe { CoUninitialize() };
        }
    }
}

pub fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialized by the caller (ComGuard); CLSID is the documented one.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Copies a CoTaskMem-allocated wide string and frees it.
///
/// # Safety
/// `p` must be null or a valid NUL-terminated string allocated with CoTaskMemAlloc
/// that the caller owns.
pub unsafe fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    let s = unsafe { p.to_string() }.unwrap_or_default();
    // SAFETY: we own the allocation and never touch it again.
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

/// Reads a property as a string ("" when missing or not convertible).
pub fn prop_string(store: &IPropertyStore, key: &PROPERTYKEY) -> String {
    // SAFETY: `store` is a valid interface; PROPVARIANT is cleared after use and
    // PropVariantToStringAlloc returns an owned CoTaskMem string.
    unsafe {
        let Ok(mut pv) = store.GetValue(key) else {
            return String::new();
        };
        let s = PropVariantToStringAlloc(&pv)
            .map(|p| take_pwstr(p))
            .unwrap_or_default();
        let _ = PropVariantClear(&mut pv);
        s
    }
}

/// Registers the current thread with MMCSS ("Pro Audio") while alive.
pub struct MmcssGuard(HANDLE);

// SAFETY: the handle is only an opaque MMCSS registration token; it is reverted
// from Drop, which runs on the same thread that owns the guard (the engine thread
// keeps it on its stack for its whole life).
unsafe impl Send for MmcssGuard {}

impl MmcssGuard {
    pub fn pro_audio() -> Option<Self> {
        let mut index = 0u32;
        // SAFETY: valid static task name and out pointer.
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut index) } {
            Ok(h) if !h.is_invalid() => Some(Self(h)),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("{}", trf!("MMCSS no disponible: {e}"));
                None
            }
        }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        // SAFETY: handle returned by AvSetMmThreadCharacteristicsW on this thread.
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}
