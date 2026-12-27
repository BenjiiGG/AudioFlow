//! Hardware abstraction: what the engine needs from an audio API.
//!
//! Implementations: `audioflow_windows::WasapiBackend` (production) and
//! [`crate::sim::SimulatedBackend`] (tests / explicit `--simulated` mode only,
//! always flagged in the UI).

use audioflow_i18n::trf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Render,
    Capture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointState {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Physical,
    /// Virtual cable / virtual device (VB-Audio, Voicemeeter, Voicemod…, future AudioFlow driver).
    Virtual,
    /// Source generated inside AudioFlow (soundboard, media player). Not a
    /// Windows device: other applications cannot see it.
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    F32,
    I16,
    I24,
    I32,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub format: SampleFormat,
    pub bits: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EndpointInfo {
    /// Persistent Windows endpoint ID.
    pub id: String,
    /// Full friendly name, e.g. "CABLE-C Input (VB-Audio Cable C)".
    pub name: String,
    /// Endpoint description, e.g. "CABLE-C Input".
    pub description: String,
    /// Name of the device/adapter that exposes the endpoint, e.g. "VB-Audio Cable C".
    pub interface_name: String,
    pub direction: Direction,
    pub state: EndpointState,
    pub kind: DeviceKind,
    /// Best-effort manufacturer guess from names ("VB-Audio", "Voicemod"…).
    pub vendor: Option<String>,
    pub is_default: bool,
    pub is_default_communications: bool,
    /// Shared-mode mix format (only known for active endpoints).
    pub mix_format: Option<DeviceFormat>,
}

impl EndpointInfo {
    pub fn is_active(&self) -> bool {
        self.state == EndpointState::Active
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamRequest {
    /// Capture what a render endpoint plays (WASAPI loopback).
    pub loopback: bool,
    /// Try the smallest shared-mode period (IAudioClient3) if available.
    pub low_latency: bool,
}

/// What the device actually granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamInfo {
    pub sample_rate: u32,
    pub channels: u16,
    /// Device period in frames (one callback's worth).
    pub period_frames: u32,
    /// Total device buffer size in frames.
    pub buffer_frames: u32,
    /// Device-reported stream latency in frames (0 if unknown).
    pub device_latency_frames: u32,
}

/// Called on the device thread for every captured packet.
pub trait CaptureSink: Send {
    /// Called once, on the device thread, before the first packet. May allocate.
    fn on_start(&mut self, info: &StreamInfo);
    /// Interleaved f32 frames with `info.channels` channels. Must not block/allocate.
    fn on_frames(&mut self, data: &[f32]);
    /// The device reported a discontinuity (dropped packets).
    fn on_discontinuity(&mut self) {}
}

/// Called on the device thread whenever the device wants audio.
pub trait RenderSource: Send {
    fn on_start(&mut self, info: &StreamInfo);
    /// Fill `out` (interleaved, `info.channels` channels). Must not block/allocate.
    fn fill(&mut self, out: &mut [f32]);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamStatus {
    Starting,
    Running,
    Failed(String),
    Stopped,
}

/// Shared status cell written by the device thread on state changes only.
#[derive(Debug, Clone)]
pub struct StatusCell(Arc<Mutex<(StreamStatus, Option<StreamInfo>)>>);

impl Default for StatusCell {
    fn default() -> Self {
        Self(Arc::new(Mutex::new((StreamStatus::Starting, None))))
    }
}

impl StatusCell {
    pub fn set(&self, s: StreamStatus) {
        if let Ok(mut g) = self.0.lock() {
            g.0 = s;
        }
    }

    pub fn set_info(&self, info: StreamInfo) {
        if let Ok(mut g) = self.0.lock() {
            g.1 = Some(info);
        }
    }

    pub fn status(&self) -> StreamStatus {
        self.0
            .lock()
            .map(|g| g.0.clone())
            .unwrap_or(StreamStatus::Failed("estado envenenado".into()))
    }

    pub fn info(&self) -> Option<StreamInfo> {
        self.0.lock().ok().and_then(|g| g.1)
    }
}

/// A running device stream. Dropping it stops the stream and joins its thread.
pub trait StreamHandle: Send {
    fn status(&self) -> StreamStatus;
    fn info(&self) -> Option<StreamInfo>;
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum BackendError {
    #[error("{}", trf!("dispositivo no encontrado: {0}", .0))]
    NotFound(String),
    #[error("{}", trf!("el dispositivo no está activo: {0}", .0))]
    NotActive(String),
    #[error("{}", trf!("formato no soportado: {0}", .0))]
    UnsupportedFormat(String),
    #[error("{}", trf!("error del sistema de audio: {0}", .0))]
    Os(String),
}

pub trait DeviceBackend: Send + Sync {
    fn name(&self) -> &'static str;
    /// `true` only for the hardware-free test backend.
    fn is_simulated(&self) -> bool;
    fn list_endpoints(&self) -> Result<Vec<EndpointInfo>, BackendError>;
    fn open_capture(
        &self,
        endpoint_id: &str,
        req: StreamRequest,
        sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError>;
    fn open_render(
        &self,
        endpoint_id: &str,
        req: StreamRequest,
        source: Box<dyn RenderSource>,
    ) -> Result<Box<dyn StreamHandle>, BackendError>;
    /// Is an application with this executable name (case-insensitive) running?
    /// Backends without per-application capture return `false`.
    fn app_running(&self, _process_name: &str) -> bool {
        false
    }
    /// Capture the audio one application (and its child processes) plays.
    /// The stream ends with [`StreamStatus::Failed`] when the application exits.
    fn open_app_capture(
        &self,
        process_name: &str,
        _sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        Err(BackendError::UnsupportedFormat(trf!(
            "captura por aplicación no disponible ({process_name})"
        )))
    }
    /// Raise the calling thread's scheduling priority for audio (MMCSS on Windows).
    /// Returns an opaque guard that reverts on drop.
    fn promote_audio_thread(&self) -> Option<Box<dyn Send>> {
        None
    }
    /// Counter that changes whenever the OS reports an endpoint change
    /// (plug/unplug, enable/disable, default change). 0 = not supported.
    fn device_epoch(&self) -> u64 {
        0
    }
}
