//! Soundboard and media player.
//!
//! Both are exposed to the engine as **internal capture endpoints**
//! ([`SOUNDBOARD_ENDPOINT`], [`PLAYER_ENDPOINT`]) by wrapping the real backend in
//! [`WithInternalSources`]. An internal source behaves exactly like a microphone:
//! a thread produces 10 ms periods at 48 kHz, the engine's capture adapter
//! handles priming/drift, and the user routes it with normal channel sends
//! (e.g. soundboard → headphones and/or virtual mic). These endpoints exist
//! only inside AudioFlow; other applications cannot see them.

pub mod decode;
pub mod online;
pub mod player;
pub mod voice;

use audioflow_i18n::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audioflow_config::SoundDef;
use audioflow_engine::backend::*;

pub use decode::{is_supported, SoundError, EXTENSIONS, OUT_RATE};
pub use player::PlayerState;
pub use voice::{Voice, VoiceMixer, VoiceParams};

pub const SOUNDBOARD_ENDPOINT: &str = "audioflow:soundboard";
pub const PLAYER_ENDPOINT: &str = "audioflow:player";

/// Sounds up to this length are decoded fully in memory (instant replays);
/// longer files are streamed from disk.
pub const PRELOAD_MAX_SECS: f64 = 20.0;
/// Upper bound of the preload cache: 2 minutes of stereo audio (~46 MB).
const CACHE_MAX_SAMPLES: usize = OUT_RATE as usize * 2 * 120;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Default)]
pub struct AudioSources {
    pub soundboard: Mutex<VoiceMixer>,
    pub player: Mutex<PlayerState>,
    cache: Mutex<HashMap<PathBuf, Arc<Vec<f32>>>>,
}

impl AudioSources {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn cached(&self, path: &Path) -> Result<Option<Arc<Vec<f32>>>, SoundError> {
        if let Some(b) = lock(&self.cache).get(path) {
            return Ok(Some(b.clone()));
        }
        let Some(data) = decode::decode_all(path, PRELOAD_MAX_SECS)? else {
            return Ok(None);
        };
        let data = Arc::new(data);
        let mut c = lock(&self.cache);
        let total: usize = c.values().map(|v| v.len()).sum();
        if total + data.len() > CACHE_MAX_SAMPLES {
            c.clear();
        }
        c.insert(path.to_path_buf(), data.clone());
        Ok(Some(data))
    }

    /// Validates and warms the cache for a newly imported file.
    pub fn preload(&self, path: &Path) -> Result<(), SoundError> {
        match self.cached(path)? {
            Some(_) => Ok(()),
            None => decode::Decoder::open(path).map(|_| ()),
        }
    }

    pub fn play_sound(&self, s: &SoundDef) -> Result<(), SoundError> {
        let p = VoiceParams {
            sound_id: s.id,
            volume_db: s.volume_db,
            looped: s.looped,
            fade_in_ms: s.fade_in_ms,
            fade_out_ms: s.fade_out_ms,
            start_s: s.start_s,
            end_s: s.end_s,
        };
        let voice_src = self.cached(&s.path)?;
        let mut m = lock(&self.soundboard);
        let id = m.alloc_id();
        let v = match voice_src {
            Some(data) => Voice::from_buffer(id, data, &p),
            None => Voice::streamed(id, s.path.clone(), &p),
        };
        m.add(v);
        Ok(())
    }

    pub fn stop_all_sounds(&self) {
        lock(&self.soundboard).stop_all();
    }

    pub fn stop_sound(&self, id: u32) {
        lock(&self.soundboard).stop_sound(id);
    }

    pub fn is_playing(&self, id: u32) -> bool {
        lock(&self.soundboard).is_playing(id)
    }

    pub fn soundboard_voices(&self) -> usize {
        lock(&self.soundboard).active_count()
    }

    pub fn with_player<R>(&self, f: impl FnOnce(&mut PlayerState) -> R) -> R {
        f(&mut lock(&self.player))
    }

    pub fn set_soundboard_master(&self, db: f32, max_voices: usize) {
        let mut m = lock(&self.soundboard);
        m.master_db = db;
        m.max_voices = max_voices.clamp(1, 64);
    }
}

/// Backend decorator adding the internal sources to a real (or simulated) backend.
pub struct WithInternalSources {
    inner: Arc<dyn DeviceBackend>,
    sources: Arc<AudioSources>,
}

impl WithInternalSources {
    pub fn new(inner: Arc<dyn DeviceBackend>, sources: Arc<AudioSources>) -> Self {
        Self { inner, sources }
    }
}

fn internal_endpoint(id: &str, name: &str) -> EndpointInfo {
    EndpointInfo {
        id: id.into(),
        name: name.into(),
        description: name.into(),
        interface_name: "AudioFlow".into(),
        direction: Direction::Capture,
        state: EndpointState::Active,
        kind: DeviceKind::Internal,
        vendor: Some("AudioFlow".into()),
        is_default: false,
        is_default_communications: false,
        mix_format: Some(DeviceFormat {
            sample_rate: OUT_RATE,
            channels: 2,
            format: SampleFormat::F32,
            bits: 32,
        }),
    }
}

struct InternalStream {
    status: StatusCell,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamHandle for InternalStream {
    fn status(&self) -> StreamStatus {
        self.status.status()
    }
    fn info(&self) -> Option<StreamInfo> {
        self.status.info()
    }
}

impl Drop for InternalStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn spawn_source(
    sources: Arc<AudioSources>,
    player: bool,
    mut sink: Box<dyn CaptureSink>,
) -> Result<Box<dyn StreamHandle>, BackendError> {
    let status = StatusCell::default();
    let stop = Arc::new(AtomicBool::new(false));
    let period = OUT_RATE / 100;
    let info = StreamInfo {
        sample_rate: OUT_RATE,
        channels: 2,
        period_frames: period,
        buffer_frames: period * 2,
        device_latency_frames: 0,
    };
    let (st, sp) = (status.clone(), stop.clone());
    let thread = std::thread::Builder::new()
        .name(
            if player {
                "audioflow-player"
            } else {
                "audioflow-soundboard"
            }
            .into(),
        )
        .spawn(move || {
            st.set_info(info);
            sink.on_start(&info);
            st.set(StreamStatus::Running);
            let mut buf = vec![0.0f32; period as usize * 2];
            let start = Instant::now();
            let mut n: u64 = 0;
            while !sp.load(Ordering::Relaxed) {
                if player {
                    let mut p = lock(&sources.player);
                    p.mixer.mix(&mut buf);
                    p.after_mix();
                } else {
                    lock(&sources.soundboard).mix(&mut buf);
                }
                sink.on_frames(&buf);
                n += 1;
                let next =
                    start + Duration::from_secs_f64(n as f64 * period as f64 / OUT_RATE as f64);
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                } else if now - next > Duration::from_millis(200) {
                    // Stalled (suspend): resynchronise instead of bursting.
                    n = (start.elapsed().as_secs_f64() * OUT_RATE as f64 / period as f64) as u64;
                }
            }
            st.set(StreamStatus::Stopped);
        })
        .map_err(|e| BackendError::Os(e.to_string()))?;
    Ok(Box::new(InternalStream {
        status,
        stop,
        thread: Some(thread),
    }))
}

impl DeviceBackend for WithInternalSources {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn is_simulated(&self) -> bool {
        self.inner.is_simulated()
    }

    fn list_endpoints(&self) -> Result<Vec<EndpointInfo>, BackendError> {
        let mut v = self.inner.list_endpoints()?;
        v.push(internal_endpoint(
            SOUNDBOARD_ENDPOINT,
            "AudioFlow Soundboard",
        ));
        v.push(internal_endpoint(
            PLAYER_ENDPOINT,
            tr!("AudioFlow Reproductor"),
        ));
        Ok(v)
    }

    fn open_capture(
        &self,
        endpoint_id: &str,
        req: StreamRequest,
        sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        match endpoint_id {
            SOUNDBOARD_ENDPOINT => spawn_source(self.sources.clone(), false, sink),
            PLAYER_ENDPOINT => spawn_source(self.sources.clone(), true, sink),
            _ => self.inner.open_capture(endpoint_id, req, sink),
        }
    }

    fn open_render(
        &self,
        endpoint_id: &str,
        req: StreamRequest,
        source: Box<dyn RenderSource>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        self.inner.open_render(endpoint_id, req, source)
    }

    fn app_running(&self, process_name: &str) -> bool {
        self.inner.app_running(process_name)
    }

    fn open_app_capture(
        &self,
        process_name: &str,
        sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        self.inner.open_app_capture(process_name, sink)
    }

    fn promote_audio_thread(&self) -> Option<Box<dyn Send>> {
        self.inner.promote_audio_thread()
    }

    fn device_epoch(&self) -> u64 {
        self.inner.device_epoch()
    }
}
