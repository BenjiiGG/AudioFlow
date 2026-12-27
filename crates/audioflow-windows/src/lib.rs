//! Windows Core Audio backend.
//!
//! * [`WasapiBackend`] implements [`audioflow_engine::DeviceBackend`]: endpoint
//!   enumeration through `IMMDeviceEnumerator`/`IPropertyStore`, and event-driven
//!   shared-mode streams (`IAudioClient`/`IAudioClient3`, capture, render and
//!   loopback) on dedicated MMCSS "Pro Audio" threads.
//! * [`app_capture`]: per-application capture with WASAPI process loopback.
//! * [`sessions`] lists and controls per-application audio sessions
//!   (`IAudioSessionManager2`, `ISimpleAudioVolume`). This changes the volume of the
//!   original Windows session; it does not capture or redirect its audio.
//!
//! On non-Windows targets the crate compiles to an empty shell so the rest of the
//! workspace (and its tests) still build.

#[cfg(windows)]
pub mod app_capture;
#[cfg(windows)]
pub mod autostart;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod enumerate;
#[cfg(windows)]
pub mod folders;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
pub mod keys;
#[cfg(windows)]
pub mod language;
#[cfg(windows)]
mod notify;
#[cfg(windows)]
pub mod sessions;
#[cfg(windows)]
mod stream;
#[cfg(windows)]
pub mod time;
#[cfg(windows)]
pub mod tts;
#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use backend::WasapiBackend;

#[cfg(windows)]
mod backend {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use audioflow_engine::backend::*;
    use audioflow_i18n::tr;

    use crate::{com, enumerate, stream};

    /// Production backend. Cheap to construct; all COM work happens per call /
    /// per stream thread.
    pub struct WasapiBackend {
        format_cache: Mutex<HashMap<String, Option<DeviceFormat>>>,
        notifier: crate::notify::DeviceNotifier,
    }

    impl Default for WasapiBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl WasapiBackend {
        pub fn new() -> Self {
            Self {
                format_cache: Mutex::default(),
                notifier: crate::notify::DeviceNotifier::start(),
            }
        }
    }

    impl DeviceBackend for WasapiBackend {
        fn name(&self) -> &'static str {
            "WASAPI"
        }

        fn is_simulated(&self) -> bool {
            false
        }

        fn list_endpoints(&self) -> Result<Vec<EndpointInfo>, BackendError> {
            let mut cache = self.format_cache.lock().unwrap_or_else(|p| p.into_inner());
            enumerate::list_endpoints(&mut cache).map_err(|e| BackendError::Os(e.to_string()))
        }

        fn open_capture(
            &self,
            endpoint_id: &str,
            req: StreamRequest,
            sink: Box<dyn CaptureSink>,
        ) -> Result<Box<dyn StreamHandle>, BackendError> {
            stream::spawn(endpoint_id, stream::Role::Capture(sink), req)
        }

        fn open_render(
            &self,
            endpoint_id: &str,
            req: StreamRequest,
            source: Box<dyn RenderSource>,
        ) -> Result<Box<dyn StreamHandle>, BackendError> {
            if req.loopback {
                return Err(BackendError::UnsupportedFormat(
                    tr!("loopback solo es válido para captura").into(),
                ));
            }
            stream::spawn(endpoint_id, stream::Role::Render(source), req)
        }

        fn app_running(&self, process_name: &str) -> bool {
            crate::app_capture::find_root_process(process_name).is_some()
        }

        fn open_app_capture(
            &self,
            process_name: &str,
            sink: Box<dyn CaptureSink>,
        ) -> Result<Box<dyn StreamHandle>, BackendError> {
            crate::app_capture::spawn(process_name, sink)
        }

        fn promote_audio_thread(&self) -> Option<Box<dyn Send>> {
            com::MmcssGuard::pro_audio().map(|g| Box::new(g) as Box<dyn Send>)
        }

        fn device_epoch(&self) -> u64 {
            self.notifier
                .epoch
                .load(std::sync::atomic::Ordering::Relaxed)
        }
    }
}
