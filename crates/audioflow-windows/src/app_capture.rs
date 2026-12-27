//! Per-application capture with WASAPI process loopback (Windows 10 2004+).
//!
//! `ActivateAudioInterfaceAsync` on the virtual device `VAD\Process_Loopback`
//! with `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` gives an `IAudioClient`
//! that captures what one process *and its child processes* play, on every
//! endpoint. It is a copy: the application keeps playing on its own output.
//!
//! The target is resolved by executable name each time the stream opens (see
//! [`find_root_process`]); the stream ends with a `Failed` status when that
//! process exits, so the engine waits and reopens it when the app starts again.

use audioflow_i18n::{tr, trf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use audioflow_engine::backend::*;
use windows::core::{implement, IUnknown, Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IAgileObject, IAgileObject_Impl, BLOB};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::Variant::VT_BLOB;

use crate::com::{ComGuard, MmcssGuard};
use crate::stream::{describe, drain_capture, Event, WasapiStream};

/// Format requested from the process-loopback client (it converts for us).
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// Process loopback does not report a device period; assume WASAPI's 10 ms.
const PERIOD_FRAMES: u32 = RATE / 100;

struct Proc {
    pid: u32,
    parent: u32,
    exe: String,
}

fn processes() -> Vec<Proc> {
    let mut out = Vec::new();
    // SAFETY: snapshot handle closed below; PROCESSENTRY32W has dwSize set.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            out.push(Proc {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                exe: String::from_utf16_lossy(&e.szExeFile[..len]),
            });
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// PID of the top process of an application, by executable name
/// (case-insensitive): among the processes with that name, the one whose parent
/// has a different name (multi-process apps like Discord, Chrome or Spotify
/// launch their helpers as children). With several roots, the one with most
/// children wins. AudioFlow itself is never returned.
pub fn find_root_process(exe: &str) -> Option<u32> {
    let me = unsafe { GetCurrentProcessId() };
    let all = processes();
    let same: Vec<&Proc> = all
        .iter()
        .filter(|p| p.pid != me && p.pid != 0 && p.exe.eq_ignore_ascii_case(exe))
        .collect();
    same.iter()
        .filter(|p| !same.iter().any(|q| q.pid == p.parent))
        .max_by_key(|p| {
            (
                same.iter().filter(|q| q.parent == p.pid).count(),
                u32::MAX - p.pid,
            )
        })
        .map(|p| p.pid)
}

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Completion {
    done: Mutex<Option<SyncSender<()>>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _op: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        if let Some(tx) = self.done.lock().ok().and_then(|mut g| g.take()) {
            let _ = tx.try_send(());
        }
        Ok(())
    }
}

impl IAgileObject_Impl for Completion_Impl {}

fn activate(pid: u32) -> windows::core::Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // `PROPVARIANT`'s Drop calls PropVariantClear, which would CoTaskMemFree the
    // borrowed blob (heap corruption): keep it in ManuallyDrop.
    let mut pv = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: a VT_BLOB PROPVARIANT pointing at `params`, which outlives the
    // activation (we wait for completion below) and is never cleared.
    unsafe {
        let inner = &mut *pv.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: &params as *const _ as *mut u8,
        };
    }
    let (tx, rx) = sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Completion {
        done: Mutex::new(Some(tx)),
    }
    .into();
    // SAFETY: valid device path, IID, params and handler for the whole call.
    let op = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*pv),
            &handler,
        )?
    };
    if rx.recv_timeout(Duration::from_secs(5)).is_err() {
        return Err(windows::core::Error::new(
            E_FAIL,
            tr!("Windows no respondió al activar la captura de la aplicación"),
        ));
    }
    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    // SAFETY: the operation has completed (handler called).
    unsafe { op.GetActivateResult(&mut hr, &mut unk)? };
    hr.ok()?;
    let _ = &params;
    unk.ok_or_else(|| windows::core::Error::from(E_FAIL))?
        .cast::<IAudioClient>()
}

struct ProcessHandle(HANDLE);

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: handle from OpenProcess, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl ProcessHandle {
    fn exited(&self) -> bool {
        // SAFETY: valid process handle opened with SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

enum End {
    Stopped,
    AppExited,
}

fn run(
    pid: u32,
    mut sink: Box<dyn CaptureSink>,
    st: &StatusCell,
    stop: &AtomicBool,
    ready: &SyncSender<Result<(), String>>,
) -> windows::core::Result<End> {
    // SAFETY: plain FFI; the handle is owned by ProcessHandle.
    let proc = ProcessHandle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid)? });
    let client = activate(pid)?;
    let block_align = CHANNELS * 4;
    let wfx = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: CHANNELS,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * block_align as u32,
        nBlockAlign: block_align,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let ch = CHANNELS as usize;
    // SAFETY: initialize/query an activated client; `wfx` outlives the call.
    let (cc, event, buffer_frames) = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            200_000, // 20 ms
            0,
            &wfx,
            None,
        )?;
        let event = Event(CreateEventW(None, false, false, PCWSTR::null())?);
        client.SetEventHandle(event.0)?;
        let buffer_frames = client.GetBufferSize().unwrap_or(PERIOD_FRAMES * 2);
        let cc: IAudioCaptureClient = client.GetService()?;
        (cc, event, buffer_frames)
    };
    let info = StreamInfo {
        sample_rate: RATE,
        channels: CHANNELS,
        period_frames: PERIOD_FRAMES,
        buffer_frames,
        device_latency_frames: PERIOD_FRAMES,
    };
    st.set_info(info);
    let mut scratch = vec![0f32; (buffer_frames.max(PERIOD_FRAMES * 4) as usize) * ch];
    sink.on_start(&info);
    // SAFETY: start the initialized client.
    unsafe { client.Start()? };
    st.set(StreamStatus::Running);
    let _ = ready.try_send(Ok(()));
    let mut end = End::Stopped;
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: valid event; the timeout keeps `stop` and app exit responsive.
        unsafe { WaitForSingleObject(event.0, 20) };
        drain_capture(&cc, SampleFormat::F32, ch, 4, &mut scratch, sink.as_mut())?;
        if proc.exited() {
            end = End::AppExited;
            break;
        }
    }
    // SAFETY: stop the running client before releasing it.
    unsafe {
        let _ = client.Stop();
    }
    drop(event);
    Ok(end)
}

/// Opens a process-loopback capture of the application `exe` (e.g. "Discord.exe").
pub fn spawn(exe: &str, sink: Box<dyn CaptureSink>) -> Result<Box<dyn StreamHandle>, BackendError> {
    let pid = find_root_process(exe)
        .ok_or_else(|| BackendError::NotActive(trf!("{exe} no está en ejecución")))?;
    let status = StatusCell::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = sync_channel::<Result<(), String>>(1);
    let (st, sp) = (status.clone(), stop.clone());
    let name = exe.to_string();
    let thread = std::thread::Builder::new()
        .name("audioflow-app-capture".into())
        .spawn(move || {
            let _com = ComGuard::new();
            let _mmcss = MmcssGuard::pro_audio();
            match run(pid, sink, &st, &sp, &tx) {
                Ok(End::Stopped) => st.set(StreamStatus::Stopped),
                Ok(End::AppExited) => st.set(StreamStatus::Failed(
                    tr!("la aplicación se ha cerrado").into(),
                )),
                Err(e) => {
                    let msg = describe(&e);
                    tracing::warn!("{}", trf!("captura de {name}: {msg}"));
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
    match rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(())) => Ok(Box::new(stream)),
        Ok(Err(msg)) => Err(BackendError::Os(msg)),
        Err(_) => Err(BackendError::Os(
            tr!("tiempo de espera agotado al abrir la captura de la aplicación").into(),
        )),
    }
}
