//! Engine thread (real-time) and [`Engine`], its control-side supervisor.
//!
//! Threading model:
//! * one engine thread, clocked by the system monotonic clock, runs the graph in
//!   fixed blocks and talks to devices only through SPSC rings;
//! * one thread per open device stream (owned by the backend);
//! * the control side ([`Engine`]) owns everything else: it builds graph snapshots,
//!   opens/closes/restarts streams and receives retired objects back from the
//!   engine thread so nothing is ever deallocated in real time;
//! * everything that may block on the audio system (enumerating, opening and
//!   closing devices, listing processes) runs on short-lived helper threads.
//!   Their results come back through a channel and are applied by
//!   [`Engine::tick`], so whoever holds the `Engine` lock never waits for a
//!   device. Each open attempt carries a ticket: a result whose ticket is no
//!   longer the current one (the selection changed meanwhile) is discarded.

use audioflow_i18n::{tr, trf};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audioflow_config::{DeviceSettings, EngineSettings};
use audioflow_dsp::MeterSlot;
use audioflow_routing::{validate, CablePair, EndpointRef, Graph, InputSource, Issue, NodeId};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::adapter::{CaptureAdapter, CaptureIo, IoStats, RenderAdapter, RenderIo, RING_FRAMES};
use crate::backend::{
    BackendError, DeviceBackend, DeviceKind, Direction, EndpointInfo, StreamHandle, StreamInfo,
    StreamRequest, StreamStatus,
};
use crate::devices::{cable_pairs, rematch_by_name};
use crate::rt::{BuildContext, GraphRt, IoTable, ParamChange, MAX_SLOTS};

const COMMAND_QUEUE: usize = 1024;
const GARBAGE_QUEUE: usize = 256;
const REFRESH_EVERY: Duration = Duration::from_secs(2);
const RETRY_EVERY: Duration = Duration::from_secs(2);
const MAX_CATCHUP_BLOCKS: u64 = 8;

static EPOCH: AtomicU64 = AtomicU64::new(0);

enum Command {
    Swap(Box<GraphRt>),
    AttachCapture(usize, Box<CaptureIo>),
    DetachCapture(usize),
    AttachRender(usize, Box<RenderIo>),
    DetachRender(usize),
    Param(ParamChange),
    Emergency(bool),
    Stop,
}

enum Garbage {
    Graph(#[allow(dead_code)] Box<GraphRt>),
    Capture(#[allow(dead_code)] Box<CaptureIo>),
    Render(#[allow(dead_code)] Box<RenderIo>),
}

/// Engine-wide counters, readable from any thread.
#[derive(Debug, Default)]
pub struct EngineStats {
    pub blocks: AtomicU64,
    /// Times the engine fell more than MAX_CATCHUP_BLOCKS behind and skipped ahead.
    pub late_resyncs: AtomicU64,
    /// Processing time / block duration of the last block, in permille.
    pub load_permille: AtomicU32,
    pub max_load_permille: AtomicU32,
    pub leaked_garbage: AtomicU64,
    pub rejected_params: AtomicU64,
    pub running: AtomicBool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StreamKind {
    Capture,
    Loopback,
    /// Process loopback of an application; `endpoint_id` holds the lower-cased
    /// executable name.
    Application,
    Render,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamKey {
    pub endpoint_id: String,
    pub kind: StreamKind,
}

struct StreamEntry {
    slot: usize,
    name: String,
    handle: Option<Box<dyn StreamHandle>>,
    stats: Arc<IoStats>,
    error: Option<String>,
    last_attempt: Option<Instant>,
    /// Ticket of the open attempt in flight, if any.
    pending: Option<u64>,
}

/// A device opened by a helper thread, ready to be attached to the engine.
struct Opened {
    handle: Box<dyn StreamHandle>,
    attach: Command,
    stats: Arc<IoStats>,
}

/// Result of blocking work done on a helper thread.
enum Done {
    Opened {
        key: StreamKey,
        ticket: u64,
        /// `Ok(None)`: the application is not running, keep waiting.
        result: Result<Option<Opened>, BackendError>,
    },
    Endpoints(Result<Vec<EndpointInfo>, BackendError>),
}

/// Runs `f` on its own thread. If the thread cannot be created the work is lost
/// and `false` is returned; the caller retries later.
fn offload(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .is_ok()
}

/// Closes a device without waiting: a hung driver must not block the caller.
fn close_later(handle: Option<Box<dyn StreamHandle>>) {
    if let Some(h) = handle {
        offload("audioflow-close", move || drop(h));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamState {
    Running,
    Starting,
    /// Device not present / not active; will be reopened automatically.
    Waiting,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct StreamReport {
    pub key: StreamKey,
    pub name: String,
    pub state: StreamState,
    pub info: Option<StreamInfo>,
    pub stats: Arc<IoStats>,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub at: Instant,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{}", trf!("no se pudo iniciar el hilo del motor: {0}", .0))]
    Thread(String),
    #[error("{0}")]
    Graph(#[from] audioflow_routing::GraphError),
    #[error("{}", tr!("la cola de control del motor está llena"))]
    QueueFull,
}

/// How a bus output was resolved against the current device list.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputResolution {
    pub key: StreamKey,
    pub using_fallback: bool,
}

pub struct Engine {
    backend: Arc<dyn DeviceBackend>,
    settings: EngineSettings,
    cmd: Producer<Command>,
    garbage: Consumer<Garbage>,
    thread: Option<JoinHandle<()>>,
    stats: Arc<EngineStats>,
    meters: HashMap<NodeId, Arc<MeterSlot>>,
    taps: HashMap<NodeId, Arc<crate::tap::TapSlot>>,
    extra_taps: BTreeSet<NodeId>,
    /// Identifies this engine run: tap clocks restart with every engine.
    epoch: u64,
    streams: HashMap<StreamKey, StreamEntry>,
    free_capture: Vec<usize>,
    free_render: Vec<usize>,
    endpoints: Vec<EndpointInfo>,
    pairs: Vec<CablePair>,
    devices: DeviceSettings,
    graph: Graph,
    issues: Vec<Issue>,
    input_keys: HashMap<NodeId, StreamKey>,
    bus_outputs: HashMap<NodeId, OutputResolution>,
    emergency: bool,
    log: VecDeque<LogEntry>,
    last_refresh: Instant,
    device_epoch: u64,
    done_tx: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    next_ticket: u64,
    /// When the enumeration in flight started, and whether another one was asked
    /// for since (its answer may predate the change that triggered the request).
    enumerating: Option<Instant>,
    enumerate_again: bool,
    enumeration_stuck: bool,
}

impl Engine {
    /// Starts the engine. Never waits for the audio system: devices are listed and
    /// opened in the background and show up through [`Engine::tick`]. Use
    /// [`Engine::wait_ready`] where a settled state is needed.
    pub fn start(
        backend: Arc<dyn DeviceBackend>,
        settings: EngineSettings,
        devices: DeviceSettings,
        graph: Graph,
    ) -> Result<Self, EngineError> {
        let settings = settings.sanitized();
        let (cmd, cmd_rx) = RingBuffer::new(COMMAND_QUEUE);
        let (garbage_tx, garbage) = RingBuffer::new(GARBAGE_QUEUE);
        let stats = Arc::new(EngineStats::default());
        let thread = {
            let stats = stats.clone();
            let backend = backend.clone();
            let (sr, block) = (settings.sample_rate, settings.block_frames);
            std::thread::Builder::new()
                .name("audioflow-engine".into())
                .spawn(move || {
                    let _mmcss = backend.promote_audio_thread();
                    engine_thread(cmd_rx, garbage_tx, stats, sr, block);
                })
                .map_err(|e| EngineError::Thread(e.to_string()))?
        };
        let (done_tx, done) = mpsc::channel();
        let mut e = Self {
            backend,
            settings,
            cmd,
            garbage,
            thread: Some(thread),
            stats,
            meters: HashMap::new(),
            taps: HashMap::new(),
            extra_taps: BTreeSet::new(),
            epoch: EPOCH.fetch_add(1, Ordering::Relaxed) + 1,
            streams: HashMap::new(),
            free_capture: (0..MAX_SLOTS).rev().collect(),
            free_render: (0..MAX_SLOTS).rev().collect(),
            endpoints: Vec::new(),
            pairs: Vec::new(),
            devices,
            graph: Graph::default(),
            issues: Vec::new(),
            input_keys: HashMap::new(),
            bus_outputs: HashMap::new(),
            emergency: false,
            log: VecDeque::new(),
            last_refresh: Instant::now(),
            device_epoch: 0,
            done_tx,
            done,
            next_ticket: 0,
            enumerating: None,
            enumerate_again: false,
            enumeration_stuck: false,
        };
        e.refresh_endpoints();
        e.apply_graph(graph)?;
        Ok(e)
    }

    pub fn backend(&self) -> &Arc<dyn DeviceBackend> {
        &self.backend
    }

    pub fn settings(&self) -> &EngineSettings {
        &self.settings
    }

    pub fn stats(&self) -> &Arc<EngineStats> {
        &self.stats
    }

    pub fn endpoints(&self) -> &[EndpointInfo] {
        &self.endpoints
    }

    pub fn cable_pairs(&self) -> &[CablePair] {
        &self.pairs
    }

    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Asks for recording taps on these inputs besides the ones that reach a
    /// recording bus. Existing taps, streams and levels are not disturbed.
    pub fn set_extra_taps(&mut self, inputs: BTreeSet<NodeId>) -> Result<(), EngineError> {
        if inputs == self.extra_taps {
            return Ok(());
        }
        self.extra_taps = inputs;
        let g = self.graph.clone();
        self.apply_graph(g)
    }

    /// Recording taps of the inputs that reach a recording bus or were requested
    /// with [`Engine::set_extra_taps`].
    pub fn record_taps(&self) -> Vec<(NodeId, Arc<crate::tap::TapSlot>)> {
        let mut v: Vec<_> = self.taps.iter().map(|(k, t)| (*k, t.clone())).collect();
        v.sort_by_key(|(k, _)| *k);
        v
    }

    pub fn meter(&self, id: NodeId) -> Option<&Arc<MeterSlot>> {
        self.meters.get(&id)
    }

    pub fn log(&self) -> impl Iterator<Item = &LogEntry> {
        self.log.iter()
    }

    pub fn emergency(&self) -> bool {
        self.emergency
    }

    pub fn bus_output(&self, bus: NodeId) -> Option<&OutputResolution> {
        self.bus_outputs.get(&bus)
    }

    pub fn input_stream(&self, input: NodeId) -> Option<StreamReport> {
        let key = self.input_keys.get(&input)?;
        self.report(key)
    }

    pub fn output_stream(&self, bus: NodeId) -> Option<StreamReport> {
        let key = &self.bus_outputs.get(&bus)?.key;
        self.report(key)
    }

    fn push_log(&mut self, message: String) {
        tracing::info!("{message}");
        if self.log.len() >= 200 {
            self.log.pop_front();
        }
        self.log.push_back(LogEntry {
            at: Instant::now(),
            message,
        });
    }

    fn send(&mut self, mut c: Command) -> Result<(), EngineError> {
        for _ in 0..200 {
            match self.cmd.push(c) {
                Ok(()) => return Ok(()),
                Err(rtrb::PushError::Full(back)) => {
                    c = back;
                    self.drain_garbage();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        self.push_log(tr!("cola de control llena: comando descartado").into());
        Err(EngineError::QueueFull)
    }

    fn drain_garbage(&mut self) {
        while let Ok(g) = self.garbage.pop() {
            drop(g);
        }
    }

    /// Real-time parameter change (fader, mute, pan, send gain, filter params…).
    /// Also updates the stored graph so the state stays consistent.
    pub fn set_param(&mut self, change: ParamChange) -> Result<(), EngineError> {
        apply_to_model(&mut self.graph, change);
        self.send(Command::Param(change))
    }

    /// Emergency switch: silences every bus feeding a virtual device / virtual mic.
    pub fn set_emergency(&mut self, on: bool) {
        self.emergency = on;
        if self.send(Command::Emergency(on)).is_ok() {
            self.push_log(if on {
                tr!("EMERGENCIA: envíos virtuales silenciados").into()
            } else {
                tr!("Envíos virtuales reactivados").into()
            });
        }
    }

    pub fn set_device_settings(&mut self, devices: DeviceSettings) -> Result<(), EngineError> {
        self.devices = devices;
        self.pairs = cable_pairs(&self.endpoints, &self.devices);
        let g = self.graph.clone();
        self.apply_graph(g)
    }

    /// Structural change: reconcile device streams and swap in a new graph snapshot.
    pub fn apply_graph(&mut self, graph: Graph) -> Result<(), EngineError> {
        self.graph = graph;
        self.reconcile_streams();
        let mut meters = std::mem::take(&mut self.meters);
        let mut taps = std::mem::take(&mut self.taps);
        let capture_slot = |id: NodeId| {
            self.input_keys
                .get(&id)
                .and_then(|k| self.streams.get(k))
                .map(|e| e.slot)
        };
        let render_slot = |id: NodeId| {
            self.bus_outputs
                .get(&id)
                .and_then(|r| self.streams.get(&r.key))
                .map(|e| e.slot)
        };
        let endpoints = &self.endpoints;
        let bus_outputs = &self.bus_outputs;
        let is_virtual = |id: NodeId| {
            bus_outputs
                .get(&id)
                .and_then(|r| endpoints.iter().find(|e| e.id == r.key.endpoint_id))
                .is_some_and(|e| e.kind == DeviceKind::Virtual)
        };
        let rt = GraphRt::build(
            &self.graph,
            BuildContext {
                sample_rate: self.settings.sample_rate,
                block: self.settings.block_frames,
                capture_slot: &capture_slot,
                render_slot: &render_slot,
                is_virtual_output: &is_virtual,
                meters: &mut meters,
                taps: &mut taps,
                extra_taps: &self.extra_taps,
            },
        );
        self.taps = taps;
        // Forget meters of nodes that no longer exist.
        meters.retain(|id, _| self.graph.contains(*id));
        self.meters = meters;
        let rt = rt?;
        self.issues = validate(&self.graph, &self.pairs);
        self.send(Command::Swap(Box::new(rt)))
    }

    fn resolve(&self, r: &EndpointRef, dir: Direction) -> Option<&EndpointInfo> {
        self.endpoints
            .iter()
            .find(|e| e.id == r.id && e.direction == dir)
            .or_else(|| rematch_by_name(&self.endpoints, &r.name, dir))
            .filter(|e| !self.devices.is_disabled(&e.id))
    }

    fn reconcile_streams(&mut self) {
        let mut wanted: HashMap<StreamKey, String> = HashMap::new();
        let mut input_keys = HashMap::new();
        let mut bus_outputs = HashMap::new();

        for i in &self.graph.inputs {
            if let InputSource::Application {
                process_name,
                label,
            } = &i.source
            {
                if process_name.is_empty() {
                    continue;
                }
                let key = StreamKey {
                    endpoint_id: process_name.to_lowercase(),
                    kind: StreamKind::Application,
                };
                let name = if label.is_empty() {
                    process_name.clone()
                } else {
                    trf!("{label} (aplicación)")
                };
                wanted.insert(key.clone(), name);
                input_keys.insert(i.id, key);
                continue;
            }
            let (r, dir, kind) = match &i.source {
                InputSource::Capture { endpoint } => {
                    (endpoint, Direction::Capture, StreamKind::Capture)
                }
                InputSource::Loopback { endpoint } => {
                    (endpoint, Direction::Render, StreamKind::Loopback)
                }
                _ => continue,
            };
            if self.devices.is_disabled(&r.id) {
                continue;
            }
            let (id, name) = match self.resolve(r, dir) {
                Some(e) => (e.id.clone(), e.name.clone()),
                None => (r.id.clone(), r.name.clone()),
            };
            let key = StreamKey {
                endpoint_id: id,
                kind,
            };
            wanted.insert(key.clone(), name);
            input_keys.insert(i.id, key);
        }

        for b in &self.graph.buses {
            if !b.output.enabled {
                continue;
            }
            let Some(primary) = b.output.endpoint.as_ref() else {
                continue;
            };
            let primary_live = self
                .resolve(primary, Direction::Render)
                .filter(|e| e.is_active());
            let fallback_live = b
                .output
                .fallback
                .as_ref()
                .and_then(|f| self.resolve(f, Direction::Render))
                .filter(|e| e.is_active());
            let (id, name, using_fallback) = match (primary_live, fallback_live) {
                (Some(e), _) => (e.id.clone(), e.name.clone(), false),
                (None, Some(f)) => (f.id.clone(), f.name.clone(), true),
                (None, None) => {
                    if self.devices.is_disabled(&primary.id) {
                        continue;
                    }
                    (primary.id.clone(), primary.name.clone(), false)
                }
            };
            let key = StreamKey {
                endpoint_id: id,
                kind: StreamKind::Render,
            };
            wanted.insert(key.clone(), name);
            bus_outputs.insert(
                b.id,
                OutputResolution {
                    key,
                    using_fallback,
                },
            );
        }

        // Close streams nobody needs anymore.
        let stale: Vec<StreamKey> = self
            .streams
            .keys()
            .filter(|k| !wanted.contains_key(*k))
            .cloned()
            .collect();
        for k in stale {
            if let Some(entry) = self.streams.remove(&k) {
                self.close_entry(&k, entry);
            }
        }
        // Open new ones.
        for (k, name) in wanted {
            if self.streams.contains_key(&k) {
                continue;
            }
            let slot = match k.kind {
                StreamKind::Render => self.free_render.pop(),
                _ => self.free_capture.pop(),
            };
            let Some(slot) = slot else {
                self.push_log(trf!(
                    "sin ranuras libres para «{name}» (límite {MAX_SLOTS})"
                ));
                continue;
            };
            self.streams.insert(
                k.clone(),
                StreamEntry {
                    slot,
                    name,
                    handle: None,
                    stats: Arc::new(IoStats::default()),
                    error: None,
                    last_attempt: None,
                    pending: None,
                },
            );
            self.try_open(&k);
        }
        self.input_keys = input_keys;
        self.bus_outputs = bus_outputs;
    }

    fn close_entry(&mut self, key: &StreamKey, entry: StreamEntry) {
        let detach = match key.kind {
            StreamKind::Render => {
                self.free_render.push(entry.slot);
                Command::DetachRender(entry.slot)
            }
            _ => {
                self.free_capture.push(entry.slot);
                Command::DetachCapture(entry.slot)
            }
        };
        let _ = self.send(detach);
        close_later(entry.handle);
    }

    fn endpoint_active(&self, id: &str) -> bool {
        self.endpoints.iter().any(|e| e.id == id && e.is_active())
    }

    /// Starts opening a stream on a helper thread (see [`Engine::apply_opened`]).
    fn try_open(&mut self, key: &StreamKey) {
        let app = key.kind == StreamKind::Application;
        let active = app || self.endpoint_active(&key.endpoint_id);
        let (sr, block, margin, low) = (
            self.settings.sample_rate,
            self.settings.block_frames,
            self.settings.buffer_margin_blocks,
            self.settings.low_latency_devices,
        );
        let Some(entry) = self.streams.get_mut(key) else {
            return;
        };
        if entry.pending.is_some() {
            return;
        }
        entry.last_attempt = Some(Instant::now());
        if !active {
            entry.error = None;
            return;
        }
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        let slot = entry.slot;
        let (backend, tx, key2) = (self.backend.clone(), self.done_tx.clone(), key.clone());
        let started = offload("audioflow-open", move || {
            let result = if app && !backend.app_running(&key2.endpoint_id) {
                Ok(None)
            } else {
                open_stream(&*backend, &key2, slot, sr, block, margin, low).map(Some)
            };
            // If the engine is gone the result comes back here and is dropped,
            // which closes the device.
            let _ = tx.send(Done::Opened {
                key: key2,
                ticket,
                result,
            });
        });
        if started {
            entry.pending = Some(ticket);
        }
    }

    /// Applies the result of [`Engine::try_open`] if it is still wanted.
    fn apply_opened(
        &mut self,
        key: StreamKey,
        ticket: u64,
        result: Result<Option<Opened>, BackendError>,
    ) {
        let entry = self
            .streams
            .get_mut(&key)
            .filter(|e| e.pending == Some(ticket));
        let Some(entry) = entry else {
            // The selection changed while the device was opening.
            if let Ok(Some(o)) = result {
                close_later(Some(o.handle));
            }
            return;
        };
        entry.pending = None;
        let name = entry.name.clone();
        match result {
            Ok(Some(o)) => {
                entry.handle = Some(o.handle);
                entry.stats = o.stats;
                entry.error = None;
                let _ = self.send(o.attach);
                self.push_log(trf!("abierto «{name}»"));
            }
            Ok(None) => entry.error = None,
            Err(e) => {
                entry.error = Some(e.to_string());
                self.push_log(trf!("no se pudo abrir «{name}»: {e}"));
            }
        }
    }

    /// Asks for a new endpoint list. The answer is applied by [`Engine::tick`].
    pub fn refresh_endpoints(&mut self) {
        self.last_refresh = Instant::now();
        if self.enumerating.is_some() {
            self.enumerate_again = true;
            return;
        }
        let (backend, tx) = (self.backend.clone(), self.done_tx.clone());
        if offload("audioflow-enumerate", move || {
            let _ = tx.send(Done::Endpoints(backend.list_endpoints()));
        }) {
            self.enumerating = Some(Instant::now());
        }
    }

    /// Returns true if the set of endpoints changed.
    fn apply_endpoints(&mut self, list: Result<Vec<EndpointInfo>, BackendError>) -> bool {
        self.enumerating = None;
        self.enumeration_stuck = false;
        if std::mem::take(&mut self.enumerate_again) {
            self.refresh_endpoints();
        }
        match list {
            Ok(list) if list != self.endpoints => {
                self.endpoints = list;
                self.pairs = cable_pairs(&self.endpoints, &self.devices);
                true
            }
            Ok(_) => false,
            Err(e) => {
                self.push_log(trf!("error al enumerar dispositivos: {e}"));
                false
            }
        }
    }

    /// Whether some device work is still in flight.
    pub fn is_busy(&self) -> bool {
        self.enumerating.is_some() || self.streams.values().any(|e| e.pending.is_some())
    }

    /// Supervises the engine until no device work is in flight. For tests and
    /// command-line tools; the UI never waits. Returns false on timeout.
    pub fn wait_ready(&mut self, timeout: Duration) -> bool {
        let t = Instant::now();
        loop {
            self.tick();
            if !self.is_busy() {
                return true;
            }
            if t.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Stops the engine without making the caller wait for the devices. The
    /// returned receiver yields once everything is closed.
    pub fn shutdown(mut self) -> mpsc::Receiver<()> {
        // Silence first: the rest can take as long as the drivers want.
        let _ = self.cmd.push(Command::Stop);
        let (tx, rx) = mpsc::channel();
        offload("audioflow-shutdown", move || {
            drop(self);
            let _ = tx.send(());
        });
        rx
    }

    /// Periodic supervision. Call every ~50–200 ms from a non-real-time thread.
    pub fn tick(&mut self) {
        self.drain_garbage();

        let mut need_rebuild = false;
        // Immediate refresh on OS device notifications, periodic as a fallback.
        let epoch = self.backend.device_epoch();
        let notified = epoch != self.device_epoch;
        self.device_epoch = epoch;
        if notified || (self.enumerating.is_none() && self.last_refresh.elapsed() >= REFRESH_EVERY)
        {
            self.refresh_endpoints();
        }
        if !self.enumeration_stuck
            && self
                .enumerating
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.enumeration_stuck = true;
            self.push_log(tr!("Windows no responde al enumerar los dispositivos de audio").into());
        }
        while let Ok(d) = self.done.try_recv() {
            match d {
                Done::Endpoints(list) => need_rebuild |= self.apply_endpoints(list),
                Done::Opened {
                    key,
                    ticket,
                    result,
                } => self.apply_opened(key, ticket, result),
            }
        }
        if need_rebuild {
            // A device may be back: do not wait for the periodic retry.
            for e in self.streams.values_mut().filter(|e| e.handle.is_none()) {
                e.last_attempt = None;
            }
        }

        // Detect failed streams (device unplugged, format change, service restart…).
        let failed: Vec<(StreamKey, String)> = self
            .streams
            .iter()
            .filter_map(|(k, e)| match e.handle.as_ref().map(|h| h.status()) {
                Some(StreamStatus::Failed(err)) => Some((k.clone(), err)),
                Some(StreamStatus::Stopped) => Some((k.clone(), tr!("detenido").into())),
                _ => None,
            })
            .collect();
        for (k, err) in failed {
            let Some(entry) = self.streams.get_mut(&k) else {
                continue;
            };
            let slot = entry.slot;
            let name = entry.name.clone();
            let handle = entry.handle.take();
            entry.error = Some(err.clone());
            entry.last_attempt = Some(Instant::now());
            let detach = if k.kind == StreamKind::Render {
                Command::DetachRender(slot)
            } else {
                Command::DetachCapture(slot)
            };
            let _ = self.send(detach);
            close_later(handle);
            self.push_log(trf!("«{name}» se ha detenido: {err}"));
            // Fallback outputs switch when the new device list arrives.
            self.refresh_endpoints();
        }

        if need_rebuild {
            let g = self.graph.clone();
            if let Err(e) = self.apply_graph(g) {
                self.push_log(trf!("error al reconstruir el grafo: {e}"));
            }
        }

        // Retry closed streams whose device is back.
        let retry: Vec<StreamKey> = self
            .streams
            .iter()
            .filter(|(_, e)| {
                e.handle.is_none()
                    && e.pending.is_none()
                    && e.last_attempt.is_none_or(|t| t.elapsed() >= RETRY_EVERY)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in retry {
            self.try_open(&k);
        }
    }

    fn report(&self, key: &StreamKey) -> Option<StreamReport> {
        let e = self.streams.get(key)?;
        let state = match (&e.handle, &e.error) {
            (Some(h), _) => match h.status() {
                StreamStatus::Running => StreamState::Running,
                StreamStatus::Starting => StreamState::Starting,
                StreamStatus::Failed(err) => StreamState::Failed(err),
                StreamStatus::Stopped => StreamState::Failed(tr!("detenido").into()),
            },
            (None, Some(err)) => StreamState::Failed(err.clone()),
            (None, None) if e.pending.is_some() && key.kind != StreamKind::Application => {
                StreamState::Starting
            }
            (None, None) => StreamState::Waiting,
        };
        Some(StreamReport {
            key: key.clone(),
            name: e.name.clone(),
            state,
            info: e.handle.as_ref().and_then(|h| h.info()),
            stats: e.stats.clone(),
        })
    }

    pub fn stream_reports(&self) -> Vec<StreamReport> {
        let mut v: Vec<StreamReport> = self.streams.keys().filter_map(|k| self.report(k)).collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Estimated one-way latency in ms for a device stream: ring target +
    /// device latency/period. Derived from negotiated values, not measured.
    pub fn estimated_latency_ms(&self, r: &StreamReport) -> Option<f32> {
        let rate = r.stats.device_rate.load(Ordering::Relaxed);
        if rate == 0 {
            return None;
        }
        let ring =
            r.stats.target_frames.load(Ordering::Relaxed) as f32 / self.settings.sample_rate as f32;
        let dev = r
            .stats
            .device_latency_frames
            .load(Ordering::Relaxed)
            .max(r.stats.period_frames.load(Ordering::Relaxed)) as f32
            / rate as f32;
        Some((ring + dev) * 1000.0)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.cmd.push(Command::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.drain_garbage();
        // Streams are dropped after the engine thread so no ring end dangles.
        self.streams.clear();
    }
}

/// Opens a device. Blocks: only called from a helper thread.
fn open_stream(
    backend: &dyn DeviceBackend,
    key: &StreamKey,
    slot: usize,
    sr: u32,
    block: usize,
    margin: usize,
    low_latency: bool,
) -> Result<Opened, BackendError> {
    let stats = Arc::new(IoStats::default());
    let req = StreamRequest {
        loopback: key.kind == StreamKind::Loopback,
        low_latency,
    };
    let (prod, cons) = RingBuffer::<f32>::new(RING_FRAMES * 2);
    let (handle, attach) = if key.kind == StreamKind::Render {
        let adapter = RenderAdapter::new(cons, stats.clone(), sr, block, margin);
        let h = backend.open_render(&key.endpoint_id, req, Box::new(adapter))?;
        let io = Box::new(RenderIo::new(prod, stats.clone()));
        (h, Command::AttachRender(slot, io))
    } else {
        let adapter = Box::new(CaptureAdapter::new(prod, stats.clone(), sr, block, margin));
        let h = if key.kind == StreamKind::Application {
            backend.open_app_capture(&key.endpoint_id, adapter)?
        } else {
            backend.open_capture(&key.endpoint_id, req, adapter)?
        };
        let io = Box::new(CaptureIo::new(cons, stats.clone()));
        (h, Command::AttachCapture(slot, io))
    };
    Ok(Opened {
        handle,
        attach,
        stats,
    })
}

/// Keeps the control-side graph model in sync with real-time parameter changes.
fn apply_to_model(g: &mut Graph, c: ParamChange) {
    match c {
        ParamChange::InputFader(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.fader_db = v;
            }
        }
        ParamChange::InputMute(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.mute = v;
            }
        }
        ParamChange::InputSolo(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.solo = v;
            }
        }
        ParamChange::InputPan(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.pan = v;
            }
        }
        ParamChange::InputMono(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.mono = v;
            }
        }
        ParamChange::InputInvert(id, v) => {
            if let Some(i) = g.input_mut(id) {
                i.invert_polarity = v;
            }
        }
        ParamChange::BusFader(id, v) => {
            if let Some(b) = g.bus_mut(id) {
                b.fader_db = v;
            }
        }
        ParamChange::BusMute(id, v) => {
            if let Some(b) = g.bus_mut(id) {
                b.mute = v;
            }
        }
        ParamChange::SendGain { from, to, db } => {
            if let Some(s) = g.send_mut(from, to) {
                s.gain_db = db;
            }
        }
        ParamChange::SendEnabled { from, to, enabled } => {
            if let Some(s) = g.send_mut(from, to) {
                s.enabled = enabled;
            }
        }
        ParamChange::SendPan { from, to, pan } => {
            if let Some(s) = g.send_mut(from, to) {
                s.pan = pan;
            }
        }
        ParamChange::Filter { node, index, spec } => {
            let filters = if let Some(i) = g.input_mut(node) {
                Some(&mut i.filters)
            } else {
                g.bus_mut(node).map(|b| &mut b.filters)
            };
            if let Some(f) = filters.and_then(|f| f.get_mut(index)) {
                *f = spec;
            }
        }
    }
}

fn retire(gtx: &mut Producer<Garbage>, stats: &EngineStats, g: Garbage) {
    if let Err(rtrb::PushError::Full(g)) = gtx.push(g) {
        // Never free on the audio thread: leak instead (bounded, counted).
        std::mem::forget(g);
        stats.leaked_garbage.fetch_add(1, Ordering::Relaxed);
    }
}

fn engine_thread(
    mut rx: Consumer<Command>,
    mut gtx: Producer<Garbage>,
    stats: Arc<EngineStats>,
    sr: u32,
    block: usize,
) {
    let mut graph = Box::new(GraphRt::empty(block));
    let mut io = IoTable::new(block);
    let mut emergency = false;
    let block_secs = block as f64 / sr as f64;
    let start = Instant::now();
    let mut produced: u64 = 0;
    stats.running.store(true, Ordering::Relaxed);

    'outer: loop {
        while let Ok(cmd) = rx.pop() {
            match cmd {
                Command::Swap(new) => {
                    let old = std::mem::replace(&mut graph, new);
                    graph.inherit(&old);
                    graph.set_emergency(emergency);
                    retire(&mut gtx, &stats, Garbage::Graph(old));
                }
                Command::AttachCapture(slot, c) => {
                    if let Some(s) = io.captures.get_mut(slot) {
                        if let Some(old) = s.replace(c) {
                            retire(&mut gtx, &stats, Garbage::Capture(old));
                        }
                    } else {
                        retire(&mut gtx, &stats, Garbage::Capture(c));
                    }
                }
                Command::DetachCapture(slot) => {
                    if let Some(old) = io.captures.get_mut(slot).and_then(Option::take) {
                        retire(&mut gtx, &stats, Garbage::Capture(old));
                    }
                }
                Command::AttachRender(slot, r) => {
                    if let Some(s) = io.renders.get_mut(slot) {
                        if let Some(old) = s.replace(r) {
                            retire(&mut gtx, &stats, Garbage::Render(old));
                        }
                    } else {
                        retire(&mut gtx, &stats, Garbage::Render(r));
                    }
                }
                Command::DetachRender(slot) => {
                    if let Some(old) = io.renders.get_mut(slot).and_then(Option::take) {
                        retire(&mut gtx, &stats, Garbage::Render(old));
                    }
                }
                Command::Param(p) => {
                    if !graph.apply(p, emergency) {
                        stats.rejected_params.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Command::Emergency(on) => {
                    emergency = on;
                    graph.set_emergency(on);
                }
                Command::Stop => break 'outer,
            }
        }

        let elapsed_frames = (start.elapsed().as_secs_f64() * sr as f64) as u64;
        let mut due = elapsed_frames.saturating_sub(produced) / block as u64;
        if due > MAX_CATCHUP_BLOCKS {
            // The thread was stalled (suspend/resume, heavy load): skip ahead
            // instead of bursting; device adapters re-prime on their own.
            stats.late_resyncs.fetch_add(1, Ordering::Relaxed);
            produced = elapsed_frames.saturating_sub(block as u64);
            due = 1;
        }
        for _ in 0..due {
            let t0 = Instant::now();
            io.read_captures();
            io.clear_renders();
            graph.process(&io.capture_bufs, &mut io.render_bufs);
            io.write_renders();
            produced += block as u64;
            stats.blocks.fetch_add(1, Ordering::Relaxed);
            let load = (t0.elapsed().as_secs_f64() / block_secs * 1000.0) as u32;
            stats.load_permille.store(load, Ordering::Relaxed);
            stats.max_load_permille.fetch_max(load, Ordering::Relaxed);
        }

        let next = start + Duration::from_secs_f64((produced + block as u64) as f64 / sr as f64);
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
    }
    stats.running.store(false, Ordering::Relaxed);
    // Hand everything back so it is freed on the control thread.
    retire(&mut gtx, &stats, Garbage::Graph(graph));
}
