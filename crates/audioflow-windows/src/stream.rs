//! Event-driven shared-mode WASAPI streams, one dedicated thread each.
//!
//! The stream always uses the endpoint's shared-mode mix format (so no Windows
//! resampling is involved) and converts samples to/from f32 itself; rate and
//! channel conversion towards the engine happen in the engine's adapters.
//! When requested and supported, IAudioClient3 is used to obtain the smallest
//! shared-mode period the driver offers.

use audioflow_i18n::tr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use audioflow_engine::backend::*;
use windows::core::{Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioClient3, IAudioRenderClient, IMMDevice,
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_RESOURCES_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING,
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::com::{enumerator, ComGuard, MmcssGuard};
use crate::enumerate::parse_format;

pub enum Role {
    Capture(Box<dyn CaptureSink>),
    Render(Box<dyn RenderSource>),
}

pub(crate) struct WasapiStream {
    pub(crate) status: StatusCell,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) thread: Option<JoinHandle<()>>,
}

impl StreamHandle for WasapiStream {
    fn status(&self) -> StreamStatus {
        self.status.status()
    }
    fn info(&self) -> Option<StreamInfo> {
        self.status.info()
    }
}

impl Drop for WasapiStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn describe(e: &windows::core::Error) -> String {
    let code = e.code();
    let what = if code == AUDCLNT_E_DEVICE_INVALIDATED {
        tr!("dispositivo desconectado o invalidado")
    } else if code == AUDCLNT_E_RESOURCES_INVALIDATED {
        tr!("recursos de audio invalidados (cambio de formato o suspensión)")
    } else if code == AUDCLNT_E_SERVICE_NOT_RUNNING {
        tr!("el servicio de audio de Windows no está en ejecución")
    } else if code == AUDCLNT_E_UNSUPPORTED_FORMAT {
        tr!("formato no soportado")
    } else {
        ""
    };
    if what.is_empty() {
        format!("{} (0x{:08X})", e.message(), code.0 as u32)
    } else {
        format!("{what} (0x{:08X})", code.0 as u32)
    }
}

pub fn spawn(
    endpoint_id: &str,
    role: Role,
    req: StreamRequest,
) -> Result<Box<dyn StreamHandle>, BackendError> {
    let status = StatusCell::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = sync_channel::<Result<(), String>>(1);
    let id = endpoint_id.to_string();
    let (st, sp) = (status.clone(), stop.clone());
    let thread = std::thread::Builder::new()
        .name("audioflow-device".into())
        .spawn(move || {
            let _com = ComGuard::new();
            let _mmcss = MmcssGuard::pro_audio();
            match run(&id, role, req, &st, &sp, &tx) {
                Ok(()) => st.set(StreamStatus::Stopped),
                Err(e) => {
                    let msg = describe(&e);
                    tracing::warn!("stream {id}: {msg}");
                    st.set(StreamStatus::Failed(msg.clone()));
                    let _ = tx.try_send(Err(msg));
                }
            }
        })
        .map_err(|e| BackendError::Os(e.to_string()))?;
    let stream = WasapiStream {
        status,
        stop,
        thread: Some(thread),
    };
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(Box::new(stream)),
        Ok(Err(msg)) => Err(BackendError::Os(msg)),
        Err(_) => Err(BackendError::Os(
            tr!("tiempo de espera agotado al abrir el dispositivo").into(),
        )),
    }
}

/// Owns the CoTaskMem mix format pointer.
struct MixFormat(*mut WAVEFORMATEX);

impl Drop for MixFormat {
    fn drop(&mut self) {
        // SAFETY: pointer returned by GetMixFormat, freed exactly once.
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

struct Opened {
    client: IAudioClient,
    format: DeviceFormat,
    period_frames: u32,
    _mix: MixFormat,
}

fn hns_to_frames(hns: i64, rate: u32) -> u32 {
    ((hns.max(0) as u128 * rate as u128) / 10_000_000) as u32
}

fn open(dev: &IMMDevice, req: StreamRequest) -> windows::core::Result<Opened> {
    // SAFETY: COM initialized on this thread; all pointers passed are valid for
    // the duration of each call; the mix format is kept alive by `MixFormat`.
    unsafe {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let mix = MixFormat(client.GetMixFormat()?);
        let format = parse_format(mix.0);
        if format.format == SampleFormat::Other || format.channels == 0 {
            return Err(windows::core::Error::new(
                AUDCLNT_E_UNSUPPORTED_FORMAT,
                tr!("formato de mezcla no soportado"),
            ));
        }

        if req.low_latency && !req.loopback {
            if let Ok(c3) = client.cast::<IAudioClient3>() {
                let (mut def, mut fund, mut min, mut max) = (0u32, 0u32, 0u32, 0u32);
                if c3
                    .GetSharedModeEnginePeriod(mix.0, &mut def, &mut fund, &mut min, &mut max)
                    .is_ok()
                    && min > 0
                    && min < def
                    && c3
                        .InitializeSharedAudioStream(
                            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            min,
                            mix.0,
                            None,
                        )
                        .is_ok()
                {
                    return Ok(Opened {
                        client,
                        format,
                        period_frames: min,
                        _mix: mix,
                    });
                }
            }
        }

        // Standard path. A client whose Initialize failed cannot be reused, so
        // activate a fresh one.
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        if req.loopback {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, mix.0, None)?;
        let mut def = 0i64;
        client.GetDevicePeriod(Some(&mut def), None)?;
        let period_frames = hns_to_frames(def, format.sample_rate).max(1);
        Ok(Opened {
            client,
            format,
            period_frames,
            _mix: mix,
        })
    }
}

pub(crate) struct Event(pub(crate) HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: handle created by CreateEventW and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn run(
    id: &str,
    role: Role,
    req: StreamRequest,
    st: &StatusCell,
    stop: &AtomicBool,
    ready: &SyncSender<Result<(), String>>,
) -> windows::core::Result<()> {
    let en = enumerator()?;
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let dev = unsafe { en.GetDevice(PCWSTR(wide.as_ptr())) }?;
    let o = open(&dev, req)?;
    let rate = o.format.sample_rate;
    let ch = o.format.channels as usize;
    let bytes_per_sample = (o.format.bits / 8).max(1) as usize;

    // SAFETY: plain object creation / queries on an initialized client.
    let (event, buffer_frames, latency) = unsafe {
        let event = Event(CreateEventW(None, false, false, PCWSTR::null())?);
        o.client.SetEventHandle(event.0)?;
        let buffer_frames = o.client.GetBufferSize()?;
        let latency = o.client.GetStreamLatency().unwrap_or(0);
        (event, buffer_frames, latency)
    };
    let info = StreamInfo {
        sample_rate: rate,
        channels: o.format.channels,
        period_frames: o.period_frames,
        buffer_frames,
        device_latency_frames: hns_to_frames(latency, rate).max(o.period_frames),
    };
    st.set_info(info);
    let mut scratch = vec![0f32; (buffer_frames as usize).max(o.period_frames as usize * 4) * ch];

    match role {
        Role::Render(mut source) => {
            // SAFETY: GetService on an initialized render client.
            let rc: IAudioRenderClient = unsafe { o.client.GetService()? };
            // Pre-roll silence so the first period does not glitch.
            // SAFETY: requesting exactly the buffer size on an empty buffer.
            unsafe {
                rc.GetBuffer(buffer_frames)?;
                rc.ReleaseBuffer(buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            }
            source.on_start(&info);
            // SAFETY: start the initialized client.
            unsafe { o.client.Start()? };
            st.set(StreamStatus::Running);
            let _ = ready.try_send(Ok(()));
            while !stop.load(Ordering::Relaxed) {
                // SAFETY: valid event handle; bounded wait so `stop` is honoured.
                unsafe { WaitForSingleObject(event.0, 100) };
                // SAFETY: padding query on a running client.
                let padding = unsafe { o.client.GetCurrentPadding()? };
                let avail = buffer_frames.saturating_sub(padding) as usize;
                if avail == 0 {
                    continue;
                }
                let avail = avail.min(scratch.len() / ch);
                let samples = &mut scratch[..avail * ch];
                source.fill(samples);
                // SAFETY: GetBuffer returns a writable region of avail frames of
                // `ch * bytes_per_sample` bytes each, valid until ReleaseBuffer.
                unsafe {
                    let p = rc.GetBuffer(avail as u32)?;
                    let bytes = std::slice::from_raw_parts_mut(p, avail * ch * bytes_per_sample);
                    write_samples(o.format.format, samples, bytes);
                    rc.ReleaseBuffer(avail as u32, 0)?;
                }
            }
        }
        Role::Capture(mut sink) => {
            // SAFETY: GetService on an initialized capture client.
            let cc: IAudioCaptureClient = unsafe { o.client.GetService()? };
            sink.on_start(&info);
            // SAFETY: start the initialized client.
            unsafe { o.client.Start()? };
            st.set(StreamStatus::Running);
            let _ = ready.try_send(Ok(()));
            while !stop.load(Ordering::Relaxed) {
                // SAFETY: valid event; timeout also covers loopback with no signal.
                unsafe { WaitForSingleObject(event.0, 20) };
                drain_capture(
                    &cc,
                    o.format.format,
                    ch,
                    bytes_per_sample,
                    &mut scratch,
                    sink.as_mut(),
                )?;
            }
        }
    }
    // SAFETY: stop the running client before releasing it.
    unsafe {
        let _ = o.client.Stop();
    }
    drop(event);
    let _ = HRESULT(0);
    Ok(())
}

/// Reads every pending packet from a running capture client into `sink`.
pub(crate) fn drain_capture(
    cc: &IAudioCaptureClient,
    format: SampleFormat,
    ch: usize,
    bytes_per_sample: usize,
    scratch: &mut [f32],
    sink: &mut dyn CaptureSink,
) -> windows::core::Result<()> {
    loop {
        // SAFETY: packet queries/reads on a running capture client; the buffer is
        // copied out before ReleaseBuffer.
        let (frames, flags) = unsafe {
            if cc.GetNextPacketSize()? == 0 {
                return Ok(());
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            cc.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let n = (frames as usize).min(scratch.len() / ch);
            if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                scratch[..n * ch].fill(0.0);
            } else {
                let bytes = std::slice::from_raw_parts(data, n * ch * bytes_per_sample);
                read_samples(format, bytes, &mut scratch[..n * ch]);
            }
            cc.ReleaseBuffer(frames)?;
            (n, flags)
        };
        if flags & (AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32) != 0 {
            sink.on_discontinuity();
        }
        sink.on_frames(&scratch[..frames * ch]);
    }
}

pub(crate) fn read_samples(fmt: SampleFormat, bytes: &[u8], out: &mut [f32]) {
    match fmt {
        SampleFormat::F32 => {
            for (o, c) in out.iter_mut().zip(bytes.chunks_exact(4)) {
                *o = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
        }
        SampleFormat::I16 => {
            for (o, c) in out.iter_mut().zip(bytes.chunks_exact(2)) {
                *o = i16::from_le_bytes([c[0], c[1]]) as f32 / 32_768.0;
            }
        }
        SampleFormat::I24 => {
            for (o, c) in out.iter_mut().zip(bytes.chunks_exact(3)) {
                let v = i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8;
                *o = v as f32 / 8_388_608.0;
            }
        }
        SampleFormat::I32 => {
            for (o, c) in out.iter_mut().zip(bytes.chunks_exact(4)) {
                *o = i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0;
            }
        }
        SampleFormat::Other => out.fill(0.0),
    }
}

fn write_samples(fmt: SampleFormat, src: &[f32], bytes: &mut [u8]) {
    match fmt {
        SampleFormat::F32 => {
            for (s, c) in src.iter().zip(bytes.chunks_exact_mut(4)) {
                c.copy_from_slice(&s.clamp(-1.0, 1.0).to_le_bytes());
            }
        }
        SampleFormat::I16 => {
            for (s, c) in src.iter().zip(bytes.chunks_exact_mut(2)) {
                c.copy_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
            }
        }
        SampleFormat::I24 => {
            for (s, c) in src.iter().zip(bytes.chunks_exact_mut(3)) {
                let v = (s.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                c.copy_from_slice(&v.to_le_bytes()[..3]);
            }
        }
        SampleFormat::I32 => {
            for (s, c) in src.iter().zip(bytes.chunks_exact_mut(4)) {
                c.copy_from_slice(
                    &((s.clamp(-1.0, 1.0) as f64 * 2_147_483_647.0) as i32).to_le_bytes(),
                );
            }
        }
        SampleFormat::Other => bytes.fill(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_conversion_roundtrips() {
        let src = [0.0f32, 0.5, -0.5, 0.999, -1.0];
        for fmt in [
            SampleFormat::F32,
            SampleFormat::I16,
            SampleFormat::I24,
            SampleFormat::I32,
        ] {
            let size = match fmt {
                SampleFormat::I16 => 2,
                SampleFormat::I24 => 3,
                _ => 4,
            };
            let mut bytes = vec![0u8; src.len() * size];
            write_samples(fmt, &src, &mut bytes);
            let mut back = [0f32; 5];
            read_samples(fmt, &bytes, &mut back);
            for (a, b) in src.iter().zip(back.iter()) {
                assert!((a - b).abs() < 1e-4, "{fmt:?}: {a} vs {b}");
            }
        }
    }
}
