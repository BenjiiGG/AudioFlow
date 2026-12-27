//! Hardware-free simulated backend.
//!
//! Exists for automated tests and for an explicit `--simulated` launch mode. It is
//! never selected implicitly; [`DeviceBackend::is_simulated`] returns `true` and
//! the UI shows a permanent "SIMULATED" banner while it is in use.
//!
//! Devices:
//! * `sim-mic`        — capture, 48 kHz mono, 440 Hz sine at -6 dBFS
//! * `sim-headphones` — render, 48 kHz stereo, output observable via [`Probe`]
//! * `sim-cable-in`   — render, 44.1 kHz stereo (virtual cable input)
//! * `sim-cable-out`  — capture, 44.1 kHz stereo (receives what goes into `sim-cable-in`)
//!
//! Applications (per-app capture): `simapp.exe` plays the same 440 Hz sine at
//! -6 dBFS (48 kHz stereo) while it is "running" ([`SimulatedBackend::set_app_running`]).
//!
//! Each device runs on its own thread with a configurable clock skew so drift
//! compensation is exercised.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audioflow_i18n::tr;

use crate::backend::*;
use crate::devices::classify;

#[derive(Debug, Default)]
pub struct Probe {
    pub peak: AtomicU32,
    pub frames: AtomicU64,
}

impl Probe {
    /// Reads and resets the peak.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }
}

const SIM_APP: &str = "Aplicación simulada";

struct SimDevice {
    info: EndpointInfo,
    rate: u32,
    channels: u16,
    skew_ppm: f64,
    present: Arc<AtomicBool>,
    /// Time `open_*` blocks, like a slow driver would.
    open_delay_ms: AtomicU64,
    /// Streams currently open.
    open: Arc<AtomicU32>,
}

pub struct SimulatedBackend {
    devices: Vec<SimDevice>,
    cable: Arc<Mutex<VecDeque<f32>>>,
    headphones: Arc<Probe>,
    /// Simulated running applications (lower-case exe name → running flag).
    apps: Vec<(String, Arc<AtomicBool>)>,
}

impl Default for SimulatedBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn dev(
    id: &str,
    desc: &str,
    iface: &str,
    dir: Direction,
    rate: u32,
    channels: u16,
    skew_ppm: f64,
) -> SimDevice {
    let (kind, vendor) = classify(iface, desc);
    SimDevice {
        info: EndpointInfo {
            id: id.into(),
            name: format!("{desc} ({iface})"),
            description: desc.into(),
            interface_name: iface.into(),
            direction: dir,
            state: EndpointState::Active,
            kind,
            vendor,
            is_default: false,
            is_default_communications: false,
            mix_format: Some(DeviceFormat {
                sample_rate: rate,
                channels,
                format: SampleFormat::F32,
                bits: 32,
            }),
        },
        rate,
        channels,
        skew_ppm,
        present: Arc::new(AtomicBool::new(true)),
        open_delay_ms: AtomicU64::new(0),
        open: Arc::new(AtomicU32::new(0)),
    }
}

impl SimulatedBackend {
    pub fn new() -> Self {
        Self::with_skew(150.0, -120.0)
    }

    /// `mic_ppm` / `hp_ppm`: clock error of the simulated mic and headphones.
    pub fn with_skew(mic_ppm: f64, hp_ppm: f64) -> Self {
        Self {
            devices: vec![
                dev(
                    "sim-mic",
                    tr!("Micrófono simulado"),
                    "Sim Audio",
                    Direction::Capture,
                    48_000,
                    1,
                    mic_ppm,
                ),
                dev(
                    "sim-headphones",
                    tr!("Auriculares simulados"),
                    "Sim Audio",
                    Direction::Render,
                    48_000,
                    2,
                    hp_ppm,
                ),
                dev(
                    "sim-cable-in",
                    "SIM-CABLE Input",
                    "Virtual Audio Sim Cable",
                    Direction::Render,
                    44_100,
                    2,
                    60.0,
                ),
                dev(
                    "sim-cable-out",
                    "SIM-CABLE Output",
                    "Virtual Audio Sim Cable",
                    Direction::Capture,
                    44_100,
                    2,
                    60.0,
                ),
            ],
            cable: Arc::new(Mutex::new(VecDeque::new())),
            headphones: Arc::new(Probe::default()),
            apps: vec![("simapp.exe".into(), Arc::new(AtomicBool::new(true)))],
        }
    }

    /// More running applications, with sound that comes and goes.
    pub fn with_apps(mut self, exes: &[&str]) -> Self {
        let on = || Arc::new(AtomicBool::new(true));
        self.apps
            .extend(exes.iter().map(|e| (e.to_lowercase(), on())));
        self
    }

    /// Simulates an application starting / exiting.
    pub fn set_app_running(&self, exe: &str, running: bool) {
        if let Some((_, flag)) = self.apps.iter().find(|(n, _)| n.eq_ignore_ascii_case(exe)) {
            flag.store(running, Ordering::Relaxed);
        }
    }

    fn app(&self, exe: &str) -> Option<&Arc<AtomicBool>> {
        self.apps
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(exe))
            .map(|(_, f)| f)
    }

    pub fn headphones_probe(&self) -> Arc<Probe> {
        self.headphones.clone()
    }

    /// Simulates unplugging / replugging a device.
    pub fn set_present(&self, id: &str, present: bool) {
        if let Some(d) = self.devices.iter().find(|d| d.info.id == id) {
            d.present.store(present, Ordering::Relaxed);
        }
    }

    /// Makes opening a device block, like a slow or hung driver.
    pub fn set_open_delay(&self, id: &str, delay: Duration) {
        if let Some(d) = self.devices.iter().find(|d| d.info.id == id) {
            d.open_delay_ms
                .store(delay.as_millis() as u64, Ordering::Relaxed);
        }
    }

    /// Streams currently open on a device.
    pub fn open_streams(&self, id: &str) -> u32 {
        self.devices
            .iter()
            .find(|d| d.info.id == id)
            .map_or(0, |d| d.open.load(Ordering::Relaxed))
    }

    fn find(&self, id: &str) -> Result<&SimDevice, BackendError> {
        let d = self
            .devices
            .iter()
            .find(|d| d.info.id == id)
            .ok_or_else(|| BackendError::NotFound(id.into()))?;
        let delay = d.open_delay_ms.load(Ordering::Relaxed);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if !d.present.load(Ordering::Relaxed) {
            return Err(BackendError::NotActive(id.into()));
        }
        Ok(d)
    }
}

struct SimStream {
    status: StatusCell,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    open: Arc<AtomicU32>,
}

impl StreamHandle for SimStream {
    fn status(&self) -> StreamStatus {
        self.status.status()
    }
    fn info(&self) -> Option<StreamInfo> {
        self.status.info()
    }
}

impl Drop for SimStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.open.fetch_sub(1, Ordering::Relaxed);
    }
}

enum Role {
    Capture(Box<dyn CaptureSink>, Option<Arc<Mutex<VecDeque<f32>>>>),
    Render(
        Box<dyn RenderSource>,
        Option<Arc<Mutex<VecDeque<f32>>>>,
        Option<Arc<Probe>>,
    ),
}

fn spawn(d: &SimDevice, mut role: Role) -> Box<dyn StreamHandle> {
    let status = StatusCell::default();
    let stop = Arc::new(AtomicBool::new(false));
    let present = d.present.clone();
    let (rate, ch) = (d.rate, d.channels as usize);
    let period = rate / 100; // 10 ms, like default WASAPI shared mode
    let info = StreamInfo {
        sample_rate: rate,
        channels: d.channels,
        period_frames: period,
        buffer_frames: period * 2,
        device_latency_frames: period,
    };
    let skew = 1.0 + d.skew_ppm * 1e-6;
    // Speed at which the sound of a made-up application comes and goes.
    let slow = (d.info.interface_name == SIM_APP && d.info.id != "simapp.exe")
        .then_some(1.5 + d.info.id.len() as f32 * 0.17);
    let (st, sp) = (status.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        st.set_info(info);
        match &mut role {
            Role::Capture(s, _) => s.on_start(&info),
            Role::Render(s, _, _) => s.on_start(&info),
        }
        st.set(StreamStatus::Running);
        let mut buf = vec![0.0f32; period as usize * ch];
        let mut phase = 0.0f32;
        let mut frame = 0u64;
        let start = Instant::now();
        let mut n: u64 = 0;
        while !sp.load(Ordering::Relaxed) {
            if !present.load(Ordering::Relaxed) {
                st.set(StreamStatus::Failed(tr!("dispositivo desconectado").into()));
                return;
            }
            match &mut role {
                Role::Capture(sink, cable) => {
                    match cable {
                        Some(c) => {
                            let mut q = c.lock().unwrap_or_else(|p| p.into_inner());
                            for s in buf.iter_mut() {
                                *s = q.pop_front().unwrap_or(0.0);
                            }
                        }
                        None => {
                            for f in buf.chunks_exact_mut(ch) {
                                let level = slow.map_or(0.5, |hz| {
                                    let t = (frame as f64 / f64::from(rate)) as f32 * hz;
                                    let wave = t.sin() * (t * 2.7).sin();
                                    0.4 * wave.max(0.0) + 0.02
                                });
                                frame += 1;
                                let v = level * (std::f32::consts::TAU * phase).sin();
                                phase = (phase + 440.0 / rate as f32).fract();
                                f.fill(v);
                            }
                        }
                    }
                    sink.on_frames(&buf);
                }
                Role::Render(src, cable, probe) => {
                    src.fill(&mut buf);
                    if let Some(c) = cable {
                        let mut q = c.lock().unwrap_or_else(|p| p.into_inner());
                        q.extend(buf.iter().copied());
                        let max = rate as usize * ch; // keep at most 1 s
                        while q.len() > max {
                            q.pop_front();
                        }
                    }
                    if let Some(p) = probe {
                        let peak = buf.iter().fold(0f32, |m, s| m.max(s.abs()));
                        p.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
                        p.frames.fetch_add(period as u64, Ordering::Relaxed);
                    }
                }
            }
            n += 1;
            let next =
                start + Duration::from_secs_f64(n as f64 * period as f64 / rate as f64 / skew);
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
        }
        st.set(StreamStatus::Stopped);
    });
    d.open.fetch_add(1, Ordering::Relaxed);
    Box::new(SimStream {
        status,
        stop,
        thread: Some(thread),
        open: d.open.clone(),
    })
}

impl DeviceBackend for SimulatedBackend {
    fn name(&self) -> &'static str {
        tr!("Simulado")
    }

    fn is_simulated(&self) -> bool {
        true
    }

    fn list_endpoints(&self) -> Result<Vec<EndpointInfo>, BackendError> {
        Ok(self
            .devices
            .iter()
            .map(|d| {
                let mut i = d.info.clone();
                if !d.present.load(Ordering::Relaxed) {
                    i.state = EndpointState::Unplugged;
                }
                i
            })
            .collect())
    }

    fn open_capture(
        &self,
        id: &str,
        req: StreamRequest,
        sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        let d = self.find(id)?;
        if req.loopback {
            return Err(BackendError::UnsupportedFormat(
                tr!("loopback no disponible en el backend simulado").into(),
            ));
        }
        if d.info.direction != Direction::Capture {
            return Err(BackendError::NotFound(id.into()));
        }
        let cable = (id == "sim-cable-out").then(|| self.cable.clone());
        Ok(spawn(d, Role::Capture(sink, cable)))
    }

    fn open_render(
        &self,
        id: &str,
        _req: StreamRequest,
        source: Box<dyn RenderSource>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        let d = self.find(id)?;
        if d.info.direction != Direction::Render {
            return Err(BackendError::NotFound(id.into()));
        }
        let cable = (id == "sim-cable-in").then(|| self.cable.clone());
        let probe = (id == "sim-headphones").then(|| self.headphones.clone());
        Ok(spawn(d, Role::Render(source, cable, probe)))
    }

    fn app_running(&self, process_name: &str) -> bool {
        self.app(process_name)
            .is_some_and(|f| f.load(Ordering::Relaxed))
    }

    fn open_app_capture(
        &self,
        process_name: &str,
        sink: Box<dyn CaptureSink>,
    ) -> Result<Box<dyn StreamHandle>, BackendError> {
        let flag = self
            .app(process_name)
            .filter(|f| f.load(Ordering::Relaxed))
            .ok_or_else(|| BackendError::NotActive(process_name.into()))?;
        let mut d = dev(
            process_name,
            process_name,
            SIM_APP,
            Direction::Capture,
            48_000,
            2,
            0.0,
        );
        d.present = flag.clone();
        Ok(spawn(&d, Role::Capture(sink, None)))
    }
}
