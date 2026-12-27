//! Per-application audio sessions (the Windows volume mixer).
//!
//! This controls the *original* session volume/mute that Windows applies before
//! the app's audio reaches its endpoint. It does not capture, process or reroute
//! the audio. Rerouting an app into AudioFlow is done by pointing the app at a
//! virtual cable (Windows "App volume and device preferences") and adding that
//! cable's capture end as an AudioFlow input.

use audioflow_i18n::tr;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
    ISimpleAudioVolume, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::com::{enumerator, take_pwstr, ComGuard};

#[derive(Debug, Clone, PartialEq)]
pub struct AppSession {
    /// Session instance identifier (unique per session, per endpoint).
    pub key: String,
    pub pid: u32,
    /// Executable file name, e.g. "Discord.exe" ("" if unknown).
    pub exe: String,
    pub exe_path: String,
    pub display_name: String,
    pub is_system_sounds: bool,
    pub active: bool,
    pub volume: f32,
    pub muted: bool,
    pub endpoint_id: String,
    pub endpoint_name: String,
}

impl AppSession {
    /// Name to show: display name, else executable without extension.
    pub fn label(&self) -> String {
        if self.is_system_sounds {
            return tr!("Sonidos del sistema").into();
        }
        if !self.display_name.is_empty() && !self.display_name.starts_with('@') {
            return self.display_name.clone();
        }
        let exe = self.exe.trim_end_matches(".exe").trim_end_matches(".EXE");
        if exe.is_empty() {
            format!("PID {}", self.pid)
        } else {
            exe.to_string()
        }
    }
}

fn process_path(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    // SAFETY: handle is closed before returning; buffer and size are valid.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok();
        let _ = CloseHandle(h);
        if ok {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

/// Visits every session on every active render endpoint.
fn for_each_session(
    mut f: impl FnMut(&IAudioSessionControl2, &ISimpleAudioVolume, &str, &str) -> bool,
) -> windows::core::Result<()> {
    let _com = ComGuard::new();
    let en = enumerator()?;
    // SAFETY: standard COM enumeration; every returned string is freed by take_pwstr.
    unsafe {
        let coll = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..coll.GetCount()? {
            let Ok(dev) = coll.Item(i) else { continue };
            let dev_id = dev.GetId().map(|p| take_pwstr(p)).unwrap_or_default();
            let dev_name = dev
                .OpenPropertyStore(windows::Win32::System::Com::STGM_READ)
                .map(|s| {
                    crate::com::prop_string(
                        &s,
                        &windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
                    )
                })
                .unwrap_or_default();
            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = mgr.GetSessionEnumerator() else {
                continue;
            };
            for j in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(ctl) = sessions.GetSession(j) else {
                    continue;
                };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                if !f(&ctl2, &vol, &dev_id, &dev_name) {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

pub fn list_sessions() -> windows::core::Result<Vec<AppSession>> {
    let mut out = Vec::new();
    for_each_session(|ctl, vol, dev_id, dev_name| {
        // SAFETY: valid interfaces for the duration of the callback.
        unsafe {
            let pid = ctl.GetProcessId().unwrap_or(0);
            let exe_path = process_path(pid);
            let exe = std::path::Path::new(&exe_path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(AppSession {
                key: ctl
                    .GetSessionInstanceIdentifier()
                    .map(|p| take_pwstr(p))
                    .unwrap_or_default(),
                pid,
                exe,
                exe_path,
                display_name: ctl
                    .GetDisplayName()
                    .map(|p| take_pwstr(p))
                    .unwrap_or_default(),
                is_system_sounds: ctl.IsSystemSoundsSession().0 == 0,
                active: ctl
                    .GetState()
                    .map(|s| s == AudioSessionStateActive)
                    .unwrap_or(false),
                volume: vol.GetMasterVolume().unwrap_or(0.0),
                muted: vol.GetMute().map(|b| b.as_bool()).unwrap_or(false),
                endpoint_id: dev_id.to_string(),
                endpoint_name: dev_name.to_string(),
            });
        }
        true
    })?;
    Ok(out)
}

/// Sets the Windows session volume (0..1) and/or mute for the session `key`.
pub fn set_session(
    key: &str,
    volume: Option<f32>,
    mute: Option<bool>,
) -> windows::core::Result<bool> {
    let mut found = false;
    let mut result = Ok(());
    for_each_session(|ctl, vol, _, _| {
        // SAFETY: valid interfaces for the duration of the callback.
        unsafe {
            if ctl
                .GetSessionInstanceIdentifier()
                .map(|p| take_pwstr(p))
                .unwrap_or_default()
                != key
            {
                return true;
            }
            found = true;
            if let Some(v) = volume {
                result = vol.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null());
            }
            if let (Some(m), Ok(())) = (mute, &result) {
                result = vol.SetMute(m, std::ptr::null());
            }
        }
        false
    })?;
    result.map(|_| found)
}
