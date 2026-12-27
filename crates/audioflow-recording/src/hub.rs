//! The recorder: one thread that reads every tap once and feeds, from the same
//! memory, the activity detectors, the audio kept before a rule starts, the
//! replay buffer and all the sessions being written.
//!
//! [`HubCore`] is the whole logic without the thread, so tests can run hours of
//! audio in moments. [`Hub`] runs it every 100 ms.

use audioflow_i18n::{tr, trf};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use audioflow_config::{Condition, RecordingRule, TrackFormat};
use audioflow_dsp::denoise::VoiceActivity;
use audioflow_engine::{TapCursor, TapSlot};

use crate::history::History;
use crate::rules::{RuleEvent, RuleMachine, RuleState, Slice};
use crate::session::{
    delete_session, enforce_budget, file_safe, save_manifest, Manifest, Marker, SessionKind,
    TrackInfo,
};
use crate::wav::WavWriter;

const POLL: Duration = Duration::from_millis(100);
/// Audio always kept so sessions can follow the taps.
const MARGIN_S: f32 = 5.0;
/// Most audio written per session and poll: saving a long buffer must not
/// delay reading the taps.
const WRITE_CHUNK_S: u64 = 20;
const MANIFEST_EVERY_S: u64 = 5;
const ENV_EVERY_S: f64 = 2.0;
const BUDGET_EVERY_S: f64 = 600.0;

/// What the recorder needs from the system. Called from its own thread.
pub trait Env: Send {
    fn app_running(&mut self, exe: &str) -> bool;
    /// Free bytes on the drive of `path`, if known.
    fn free_bytes(&mut self, path: &Path) -> Option<u64>;
    /// Local date and time, usable as a folder name.
    fn label(&mut self) -> String;
}

/// A mixer channel the recorder listens to.
#[derive(Debug, Clone)]
pub struct TrackSource {
    /// Stable key (the channel's node id).
    pub key: u32,
    pub name: String,
    pub tap: Arc<TapSlot>,
}

impl PartialEq for TrackSource {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key && self.name == o.name && Arc::ptr_eq(&self.tap, &o.tap)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanRule {
    pub rule: RecordingRule,
    /// Channel of each condition (`None` for those without one).
    pub channels: Vec<Option<u32>>,
    /// Whether the device of each condition is connected.
    pub devices: Vec<bool>,
    pub tracks: Vec<u32>,
    /// Channels the rule mentions that do not exist in this profile.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanReplay {
    pub tracks: Vec<u32>,
    pub seconds: f32,
    pub format: TrackFormat,
}

/// Everything the recorder has to do, resolved against the current profile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// Engine run the taps belong to.
    pub epoch: u64,
    pub sample_rate: u32,
    pub sources: Vec<TrackSource>,
    pub rules: Vec<PlanRule>,
    pub suspended: bool,
    pub manual_tracks: Vec<u32>,
    pub manual_format: TrackFormat,
    pub replay: Option<PlanReplay>,
    pub root: PathBuf,
    pub max_bytes: u64,
    pub min_free: u64,
    /// Sessions in use elsewhere, never deleted to make room.
    pub in_use: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct SessionStatus {
    pub id: u64,
    pub rule: Option<u32>,
    pub kind: SessionKind,
    pub label: String,
    pub dir: PathBuf,
    pub seconds: f64,
    pub tracks: Vec<String>,
    pub paused: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RuleStatus {
    pub id: u32,
    pub state: RuleState,
    /// Level of the loudest channel the rule listens to, dBFS.
    pub level_db: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub sessions: Vec<SessionStatus>,
    pub rules: Vec<RuleStatus>,
    /// Channels kept in memory and the seconds held right now.
    pub memory: Vec<(String, f32)>,
    pub memory_bytes: usize,
    pub replay_seconds: f32,
    pub low_space: bool,
    pub dropped: u64,
}

impl Status {
    /// Sessions that are recording (a replay being saved does not count).
    pub fn recording(&self) -> bool {
        self.sessions.iter().any(|s| s.kind != SessionKind::Replay)
    }

    pub fn all_paused(&self) -> bool {
        self.recording()
            && self
                .sessions
                .iter()
                .all(|s| s.paused || s.kind == SessionKind::Replay)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Started {
        label: String,
        rule: Option<u32>,
    },
    Finished {
        label: String,
        dir: PathBuf,
        seconds: f64,
    },
    /// Deleted for being shorter than the rule wants.
    Discarded {
        label: String,
    },
    ReplaySaved {
        dir: PathBuf,
        seconds: f64,
    },
    LowSpace,
    Error(String),
    /// Old sessions deleted to stay within the disk budget.
    Pruned(usize),
}

pub enum Cmd {
    Plan(Box<Plan>),
    Start,
    /// Ends every session now. Rules wait for the activity to end.
    Stop,
    StopSession(u64),
    TogglePause,
    Marker(String),
    SaveReplay,
    ClearMemory,
    /// Lets a rule stopped by hand start again at once.
    Rearm(u32),
}

struct Analysis {
    carry: Vec<f32>,
    voice: Option<VoiceActivity>,
}

struct Source {
    key: u32,
    name: String,
    tap: Arc<TapSlot>,
    cursor: TapCursor,
    history: History,
    analysis: Option<Analysis>,
    level_db: f32,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.tap.disarm();
    }
}

struct TrackOut {
    /// `None`: the mix of all the session's channels.
    key: Option<u32>,
    index: usize,
    writer: WavWriter,
}

struct Session {
    id: u64,
    rule: Option<u32>,
    dir: PathBuf,
    manifest: Manifest,
    keys: Vec<u32>,
    format: TrackFormat,
    out: Vec<TrackOut>,
    /// Next timeline frame to write.
    next: u64,
    /// Write up to here and hold (pause) or finish.
    until: Option<u64>,
    closing: bool,
    paused_by_user: bool,
    paused_by_rule: bool,
    /// Frames written so far.
    len: u64,
    /// Of those, the ones from before the activity.
    lead: u64,
    max: u64,
    part: u32,
    saved_at: u64,
}

impl Session {
    fn paused(&self) -> bool {
        self.paused_by_user || self.paused_by_rule
    }

    /// Opens files for new channels and closes the ones no longer wanted.
    fn set_tracks(&mut self, keys: &[u32], names: &BTreeMap<u32, String>) -> std::io::Result<()> {
        self.out.retain_mut(|t| {
            let wanted = t.key.is_none_or(|k| keys.contains(&k));
            if !wanted {
                let _ = t.writer.finish();
            }
            wanted
        });
        self.keys = keys.to_vec();
        let mut wanted: Vec<(Option<u32>, String)> = Vec::new();
        if self.format.separate {
            for k in keys {
                let name = names.get(k).cloned().unwrap_or_default();
                wanted.push((Some(*k), name));
            }
        }
        if self.format.mixed {
            wanted.push((None, tr!("Mezcla").into()));
        }
        for (key, name) in wanted {
            if self.out.iter().any(|t| t.key == key) {
                continue;
            }
            let index = self.manifest.tracks.len();
            let file = format!("{:02} - {}.wav", index + 1, file_safe(&name));
            let channels = if self.format.stereo { 2 } else { 1 };
            let writer =
                WavWriter::create(&self.dir.join(&file), self.manifest.sample_rate, channels)?;
            self.manifest.tracks.push(TrackInfo {
                name,
                file,
                offset_frames: self.len,
                frames: 0,
                channels,
            });
            self.out.push(TrackOut { key, index, writer });
        }
        Ok(())
    }

    fn write(&mut self, sources: &[Source], end: u64) -> std::io::Result<()> {
        let n = (end - self.next) as usize;
        let mut buf: Vec<i16> = Vec::with_capacity(n * 2);
        let held = |k: u32| sources.iter().find(|s| s.key == k).map(|s| &s.history);
        for t in &mut self.out {
            buf.clear();
            match t.key {
                Some(k) => match held(k) {
                    Some(h) => h.read(self.next, end, &mut buf),
                    None => buf.resize(n * 2, 0),
                },
                None => {
                    let mut sum = vec![0i32; n * 2];
                    for h in self.keys.iter().filter_map(|k| held(*k)) {
                        buf.clear();
                        h.read(self.next, end, &mut buf);
                        for (s, v) in sum.iter_mut().zip(&buf) {
                            *s += i32::from(*v);
                        }
                    }
                    buf.clear();
                    buf.extend(sum.iter().map(|s| (*s).clamp(-32_767, 32_767) as i16));
                }
            }
            if t.writer.channels() == 1 {
                for i in 0..n {
                    buf[i] = ((i32::from(buf[i * 2]) + i32::from(buf[i * 2 + 1])) / 2) as i16;
                }
                buf.truncate(n);
            }
            t.writer.write_i16(&buf)?;
            self.manifest.tracks[t.index].frames = t.writer.frames();
        }
        self.next = end;
        self.len += n as u64;
        Ok(())
    }

    fn save(&mut self, finished: bool) -> std::io::Result<()> {
        for t in &mut self.out {
            t.writer.flush_header()?;
        }
        self.manifest.finished = finished;
        self.saved_at = self.len;
        save_manifest(&self.dir, &self.manifest)
    }
}

pub struct HubCore {
    env: Box<dyn Env>,
    plan: Plan,
    /// Timeline frame = engine clock + offset. `None` until audio arrives after
    /// not listening for a while or an engine restart: the timeline continues
    /// where it was, so files never contain the time nobody was recording.
    offset: Option<i64>,
    now: u64,
    sources: Vec<Source>,
    rules: Vec<RuleMachine>,
    sessions: Vec<Session>,
    next_id: u64,
    low_space: bool,
    env_at: Option<u64>,
    budget_at: Option<u64>,
    dropped: u64,
    events: Vec<Event>,
    scratch: Vec<f32>,
}

fn conditions_match(a: &RecordingRule, b: &RecordingRule) -> bool {
    a.conditions == b.conditions
}

impl HubCore {
    pub fn new(env: Box<dyn Env>) -> Self {
        Self {
            env,
            plan: Plan::default(),
            offset: None,
            now: 0,
            sources: Vec::new(),
            rules: Vec::new(),
            sessions: Vec::new(),
            next_id: 0,
            low_space: false,
            env_at: None,
            budget_at: None,
            dropped: 0,
            events: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Nothing to listen to and nothing to write.
    pub fn is_idle(&self) -> bool {
        self.sources.is_empty() && self.sessions.is_empty()
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn frames(&self, s: f32) -> u64 {
        (f64::from(s) * f64::from(self.plan.sample_rate)) as u64
    }

    pub fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Plan(p) => self.set_plan(*p),
            Cmd::Start => {
                if self.sessions.iter().any(|s| {
                    s.rule.is_none() && s.manifest.kind == SessionKind::Manual && !s.closing
                }) {
                    return;
                }
                let (keys, format) = (self.plan.manual_tracks.clone(), self.plan.manual_format);
                self.start(SessionKind::Manual, None, "", self.now, keys, format);
            }
            Cmd::Stop => {
                for r in &mut self.rules {
                    if r.is_recording() {
                        r.block();
                    }
                }
                for s in &mut self.sessions {
                    if s.manifest.kind != SessionKind::Replay {
                        close(s, self.now);
                    }
                }
                self.write_sessions();
            }
            Cmd::StopSession(id) => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
                    close(s, self.now);
                    let rule = s.rule;
                    if let Some(r) = self.rules.iter_mut().find(|r| Some(r.rule.id) == rule) {
                        r.block();
                    }
                }
                self.write_sessions();
            }
            Cmd::TogglePause => {
                let now = self.now;
                let live = |s: &&mut Session| s.manifest.kind != SessionKind::Replay && !s.closing;
                let pause = self
                    .sessions
                    .iter_mut()
                    .filter(live)
                    .any(|s| !s.paused_by_user);
                for s in self.sessions.iter_mut().filter(live) {
                    let was = s.paused();
                    s.paused_by_user = pause;
                    hold(s, was, now, now);
                }
            }
            Cmd::Marker(name) => {
                for s in &mut self.sessions {
                    if s.manifest.kind != SessionKind::Replay {
                        // The last block may still have to be written.
                        let ahead = if s.paused() {
                            0
                        } else {
                            self.now.saturating_sub(s.next)
                        };
                        s.manifest.markers.push(Marker {
                            frame: s.len + ahead,
                            name: name.clone(),
                        });
                    }
                }
            }
            Cmd::SaveReplay => {
                if let Some(r) = self.plan.replay.clone() {
                    let from = self.now.saturating_sub(self.frames(r.seconds));
                    let k = SessionKind::Replay;
                    if self.start(k, None, tr!("Repetición"), from, r.tracks, r.format) {
                        if let Some(s) = self.sessions.last_mut() {
                            close(s, self.now);
                        }
                        self.write_sessions();
                    }
                }
            }
            Cmd::ClearMemory => {
                self.write_sessions();
                for s in &mut self.sources {
                    s.history.clear();
                }
            }
            Cmd::Rearm(id) => {
                if let Some(r) = self.rules.iter_mut().find(|r| r.rule.id == id) {
                    r.rearm();
                }
            }
        }
    }

    fn set_plan(&mut self, plan: Plan) {
        if plan.sample_rate != self.plan.sample_rate && self.plan.sample_rate != 0 {
            // A file has one sample rate: finish everything and begin again.
            let manual = self
                .sessions
                .iter()
                .any(|s| s.rule.is_none() && s.manifest.kind == SessionKind::Manual);
            for s in &mut self.sessions {
                close(s, self.now);
            }
            while !self.sessions.is_empty() {
                self.write_sessions();
            }
            self.sources.clear();
            self.rules.clear();
            self.plan = plan;
            self.sync_sources(true);
            self.sync_rules();
            if manual {
                self.command(Cmd::Start);
            }
            return;
        }
        let restarted = plan.epoch != self.plan.epoch;
        self.plan = plan;
        self.sync_rules();
        self.sync_sessions();
        self.sync_sources(restarted);
    }

    /// Longest audio each channel has to hold, in seconds.
    fn wanted_seconds(&self, key: u32) -> f32 {
        let mut s = MARGIN_S;
        for r in self.plan.rules.iter().filter(|r| r.rule.enabled) {
            if r.tracks.contains(&key) {
                let confirm = r
                    .rule
                    .conditions
                    .iter()
                    .map(|c| match c {
                        Condition::Audio { detect, .. } | Condition::Voice { detect, .. } => {
                            detect.min_active_s * 3.0
                        }
                        _ => 0.0,
                    })
                    .fold(0.0, f32::max);
                s = s.max(r.rule.pre_s + confirm + MARGIN_S);
            }
        }
        if let Some(r) = &self.plan.replay {
            if r.tracks.contains(&key) {
                s = s.max(r.seconds + MARGIN_S);
            }
        }
        s
    }

    fn sync_sources(&mut self, restarted: bool) {
        let plan = &self.plan;
        let recorded: Vec<u32> = self.sessions.iter().flat_map(|s| s.keys.clone()).collect();
        let active_rules = || {
            plan.rules
                .iter()
                .filter(|r| r.rule.enabled && !plan.suspended && r.missing.is_empty())
        };
        let needed = |key: u32| {
            recorded.contains(&key)
                || plan
                    .replay
                    .as_ref()
                    .is_some_and(|r| r.tracks.contains(&key))
                || active_rules()
                    .any(|r| r.tracks.contains(&key) || r.channels.contains(&Some(key)))
        };
        let wanted: Vec<TrackSource> = plan
            .sources
            .iter()
            .filter(|s| needed(s.key))
            .cloned()
            .collect();
        let mut listens: BTreeMap<u32, bool> = BTreeMap::new();
        for r in active_rules() {
            for (c, k) in r.rule.conditions.iter().zip(&r.channels) {
                if let Some(k) = k {
                    *listens.entry(*k).or_default() |= matches!(c, Condition::Voice { .. });
                }
            }
        }
        let rate = plan.sample_rate;
        self.sources
            .retain(|s| wanted.iter().any(|w| w.key == s.key));
        if restarted || self.sources.is_empty() {
            self.offset = None;
        }
        for w in wanted {
            let cap = self.frames(self.wanted_seconds(w.key)) as usize;
            let i = match self.sources.iter().position(|s| s.key == w.key) {
                Some(i) => i,
                None => {
                    self.sources.push(Source {
                        key: w.key,
                        name: w.name.clone(),
                        cursor: w.tap.arm(),
                        tap: w.tap.clone(),
                        history: History::new(cap),
                        analysis: None,
                        level_db: -120.0,
                    });
                    self.sources.len() - 1
                }
            };
            let s = &mut self.sources[i];
            s.name = w.name;
            if !Arc::ptr_eq(&s.tap, &w.tap) {
                s.tap.disarm();
                s.cursor = w.tap.arm();
                s.tap = w.tap;
            }
            s.history.resize(cap);
            match listens.get(&w.key) {
                None => s.analysis = None,
                Some(voice) => {
                    let a = s.analysis.get_or_insert_with(|| Analysis {
                        carry: Vec::new(),
                        voice: None,
                    });
                    if !voice {
                        a.voice = None;
                    } else if a.voice.is_none() {
                        a.voice = Some(VoiceActivity::new(rate));
                    }
                }
            }
        }
    }

    fn sync_rules(&mut self) {
        let mut old = std::mem::take(&mut self.rules);
        for p in &self.plan.rules {
            let usable = p.rule.enabled && !self.plan.suspended && p.missing.is_empty();
            let kept = old
                .iter()
                .position(|m| m.rule.id == p.rule.id && conditions_match(&m.rule, &p.rule))
                .map(|i| old.swap_remove(i));
            if !usable {
                continue;
            }
            let mut m = kept.unwrap_or_else(|| RuleMachine::new(p.rule.clone()));
            m.rule = p.rule.clone();
            self.rules.push(m);
        }
        // Rules that disappeared, changed or were suspended end their session.
        for s in &mut self.sessions {
            let alive = |id: u32| {
                self.rules
                    .iter()
                    .any(|r| r.rule.id == id && r.is_recording())
            };
            if s.rule.is_some_and(|id| !alive(id)) {
                close(s, self.now);
            }
        }
        self.env_at = None;
    }

    fn names(&self) -> BTreeMap<u32, String> {
        self.plan
            .sources
            .iter()
            .map(|s| (s.key, s.name.clone()))
            .collect()
    }

    /// Channel changes are followed live.
    fn sync_sessions(&mut self) {
        let names = self.names();
        for s in &mut self.sessions {
            if s.closing || s.manifest.kind == SessionKind::Replay {
                continue;
            }
            let keys = match s.rule {
                None => self.plan.manual_tracks.clone(),
                Some(id) => self
                    .plan
                    .rules
                    .iter()
                    .find(|r| r.rule.id == id)
                    .map(|r| r.tracks.clone())
                    .unwrap_or_default(),
            };
            if keys != s.keys {
                if let Err(e) = s.set_tracks(&keys, &names) {
                    self.events.push(Event::Error(trf!(
                        "no se pudo crear una pista en {}: {e}",
                        s.dir.display()
                    )));
                }
            }
        }
    }

    fn enough_space(&mut self) -> bool {
        // A little more than the minimum to start again, so it does not flap.
        let min = self.plan.min_free + if self.low_space { 200 << 20 } else { 0 };
        let mut dir = self.plan.root.clone();
        while !dir.exists() && dir.pop() {}
        let ok = self.env.free_bytes(&dir).is_none_or(|b| b >= min);
        if !ok && !self.low_space {
            self.events.push(Event::LowSpace);
        }
        self.low_space = !ok;
        ok
    }

    fn start(
        &mut self,
        kind: SessionKind,
        rule: Option<u32>,
        name: &str,
        from: u64,
        keys: Vec<u32>,
        format: TrackFormat,
    ) -> bool {
        if keys.is_empty() {
            self.events
                .push(Event::Error(tr!("no hay ningún canal que grabar").into()));
            return false;
        }
        if !self.enough_space() {
            return false;
        }
        let when = self.env.label();
        let label = if name.is_empty() {
            when
        } else {
            format!("{when} - {name}")
        };
        // Manual sessions may use channels nobody was listening to yet.
        let mut s = match self.create(kind, rule, label, from, format) {
            Ok(s) => s,
            Err(e) => {
                self.events.push(Event::Error(trf!(
                    "no se pudo empezar a grabar en {}: {e}",
                    self.plan.root.display()
                )));
                return false;
            }
        };
        // Nothing before the oldest audio held.
        let oldest = self
            .sources
            .iter()
            .filter(|x| keys.contains(&x.key))
            .filter_map(|x| x.history.range().map(|r| r.0))
            .min();
        s.next = from.max(oldest.unwrap_or(self.now)).min(self.now);
        s.lead = self.now - s.next;
        if let Err(e) = s.set_tracks(&keys, &self.names()) {
            self.events
                .push(Event::Error(trf!("no se pudo crear la pista: {e}")));
            let _ = delete_session(&s.dir);
            return false;
        }
        if kind != SessionKind::Replay {
            self.events.push(Event::Started {
                label: s.manifest.label.clone(),
                rule,
            });
        }
        self.sessions.push(s);
        self.sync_sources(false);
        true
    }

    fn create(
        &mut self,
        kind: SessionKind,
        rule: Option<u32>,
        label: String,
        from: u64,
        format: TrackFormat,
    ) -> std::io::Result<Session> {
        let root = &self.plan.root;
        std::fs::create_dir_all(root)?;
        let mut dir = root.join(file_safe(&label));
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{} ({n})", file_safe(&label)));
            n += 1;
        }
        std::fs::create_dir(&dir)?;
        let manifest = Manifest {
            version: 2,
            label,
            started_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            sample_rate: self.plan.sample_rate,
            tracks: Vec::new(),
            finished: false,
            kind,
            markers: Vec::new(),
            keep: false,
        };
        save_manifest(&dir, &manifest)?;
        self.next_id += 1;
        let max_min = rule
            .and_then(|id| self.rules.iter().find(|r| r.rule.id == id))
            .map_or(audioflow_config::MAX_SESSION_MIN, |r| {
                r.rule.max_session_min
            });
        Ok(Session {
            id: self.next_id,
            rule,
            dir,
            manifest,
            keys: Vec::new(),
            format: format.sanitized(),
            out: Vec::new(),
            next: from,
            until: None,
            closing: false,
            paused_by_user: false,
            paused_by_rule: false,
            len: 0,
            lead: 0,
            max: self.frames(max_min * 60.0).max(1),
            part: 1,
            saved_at: 0,
        })
    }

    /// Reads the taps, updates the detectors and writes what is due.
    pub fn poll(&mut self) {
        self.read_taps();
        self.check_environment();
        self.step_rules();
        self.write_sessions();
    }

    fn read_taps(&mut self) {
        let rate = self.plan.sample_rate.max(1);
        let slice = (rate as usize / 100).max(1);
        let mut dropped = 0;
        for i in 0..self.sources.len() {
            let s = &mut self.sources[i];
            self.scratch.clear();
            let clock = s.tap.pull(&mut s.cursor, &mut self.scratch);
            dropped += s.tap.dropped.load(std::sync::atomic::Ordering::Relaxed);
            if self.scratch.is_empty() {
                continue;
            }
            let now = self.now as i64;
            let offset = *self.offset.get_or_insert(now - clock as i64);
            let at = (clock as i64 + offset).max(0) as u64;
            s.history.append(at, &self.scratch);
            let Some(a) = &mut s.analysis else { continue };
            let mut from = at.saturating_sub(a.carry.len() as u64 / 2);
            a.carry.extend_from_slice(&self.scratch);
            let whole = a.carry.len() / (slice * 2) * slice * 2;
            for c in a.carry[..whole].chunks_exact(slice * 2) {
                let peak = c.iter().fold(0f32, |m, v| m.max(v.abs()));
                let db = 20.0 * peak.max(1e-6).log10();
                s.level_db = db.max(s.level_db - 0.3);
                let part = Slice {
                    to: from + slice as u64,
                    frames: slice as u64,
                    db,
                    voice: a.voice.as_mut().map_or(0.0, |v| v.feed(c)),
                };
                for (m, p) in self.rules.iter_mut().filter_map(|m| {
                    let p = self.plan.rules.iter().find(|p| p.rule.id == m.rule.id)?;
                    Some((m, p))
                }) {
                    for (ci, k) in p.channels.iter().enumerate() {
                        if *k == Some(s.key) {
                            m.feed(ci, part, rate);
                        }
                    }
                }
                from += slice as u64;
            }
            a.carry.drain(..whole);
        }
        self.dropped = dropped;
        // Everybody has audio up to `now`, except a channel that stopped
        // coming (it was removed): that one reads as silence.
        let ends = || self.sources.iter().filter_map(|s| s.history.range());
        if let Some(last) = ends().map(|r| r.1).max() {
            let live = ends()
                .map(|r| r.1)
                .filter(|e| e + u64::from(rate) / 2 >= last);
            self.now = self.now.max(live.min().unwrap_or(last));
        }
    }

    fn check_environment(&mut self) {
        let every = self.frames(ENV_EVERY_S as f32);
        if self.env_at.is_some_and(|t| self.now < t + every) {
            return;
        }
        self.env_at = Some(self.now);
        let mut apps: BTreeMap<String, bool> = BTreeMap::new();
        for m in &mut self.rules {
            let Some(p) = self.plan.rules.iter().find(|p| p.rule.id == m.rule.id) else {
                continue;
            };
            for (i, c) in p.rule.conditions.iter().enumerate() {
                match c {
                    Condition::AppRunning { exe } => {
                        let on = *apps
                            .entry(exe.to_lowercase())
                            .or_insert_with(|| self.env.app_running(exe));
                        m.set_flag(i, on, self.now);
                    }
                    Condition::Device { .. } => {
                        m.set_flag(i, p.devices.get(i) == Some(&true), self.now);
                    }
                    _ => {}
                }
            }
        }
        if (self.low_space || !self.sessions.is_empty()) && !self.enough_space() {
            for r in &mut self.rules {
                if r.is_recording() {
                    r.reset();
                }
            }
            for s in &mut self.sessions {
                close(s, self.now);
            }
        }
        let every = self.frames(BUDGET_EVERY_S as f32);
        if self.plan.max_bytes > 0 && self.budget_at.is_none_or(|t| self.now >= t + every) {
            self.budget_at = Some(self.now);
            let mut keep = self.plan.in_use.clone();
            keep.extend(self.sessions.iter().map(|s| s.dir.clone()));
            let gone = enforce_budget(&self.plan.root, self.plan.max_bytes, &keep);
            if !gone.is_empty() {
                self.events.push(Event::Pruned(gone.len()));
            }
        }
    }

    fn step_rules(&mut self) {
        if self.low_space {
            return;
        }
        let (now, rate) = (self.now, self.plan.sample_rate);
        let mut events = Vec::new();
        for m in &mut self.rules {
            if let Some(e) = m.step(now, rate) {
                events.push((m.rule.id, e));
            }
        }
        for (id, e) in events {
            if let RuleEvent::Start { from } = e {
                let Some(p) = self.plan.rules.iter().find(|p| p.rule.id == id) else {
                    continue;
                };
                let (name, keys, format) = (p.rule.name.clone(), p.tracks.clone(), p.rule.format);
                if !self.start(SessionKind::Rule, Some(id), &name, from, keys, format) {
                    if let Some(m) = self.rules.iter_mut().find(|m| m.rule.id == id) {
                        // Do not retry (and complain) with the same activity,
                        // unless it was for lack of space.
                        if self.low_space {
                            m.reset();
                        } else {
                            m.block();
                        }
                    }
                }
                continue;
            }
            for s in self
                .sessions
                .iter_mut()
                .filter(|s| s.rule == Some(id) && !s.closing)
            {
                let was = s.paused();
                match e {
                    RuleEvent::Pause => {
                        s.paused_by_rule = true;
                        hold(s, was, now, now);
                    }
                    RuleEvent::Resume { from } => {
                        s.paused_by_rule = false;
                        hold(s, was, now, from);
                    }
                    RuleEvent::Finish => close(s, now),
                    RuleEvent::Start { .. } => {}
                }
            }
        }
    }

    fn write_sessions(&mut self) {
        let rate = u64::from(self.plan.sample_rate.max(1));
        let mut i = 0;
        while i < self.sessions.len() {
            let s = &mut self.sessions[i];
            let end = s
                .until
                .unwrap_or(self.now)
                .min(s.next + WRITE_CHUNK_S * rate)
                .min(s.next + s.max.saturating_sub(s.len));
            let mut result = Ok(());
            if end > s.next {
                result = s.write(&self.sources, end);
            }
            let split = s.len >= s.max && !s.closing;
            let done = s.closing && s.next >= s.until.unwrap_or(0);
            if result.is_ok() && !done && !split && s.len >= s.saved_at + MANIFEST_EVERY_S * rate {
                result = s.save(false);
            }
            if let Err(e) = result {
                // Disk full, drive unplugged… keep what was written.
                self.events
                    .push(Event::Error(trf!("la grabación se ha detenido: {e}")));
                let rule = s.rule;
                if let Some(r) = self.rules.iter_mut().find(|r| Some(r.rule.id) == rule) {
                    r.block();
                }
                self.finish(i);
            } else if done {
                self.finish(i);
            } else if split {
                self.split(i);
                i += 1;
            } else {
                i += 1;
            }
        }
    }

    /// Continues a long session in a new folder without losing a frame.
    fn split(&mut self, i: usize) {
        let s = &self.sessions[i];
        let (kind, rule, format, next, part) =
            (s.manifest.kind, s.rule, s.format, s.next, s.part + 1);
        let base = s.manifest.label.split(tr!(" (parte ")).next().unwrap_or("");
        let label = trf!("{base} (parte {part})");
        let (keys, max) = (s.keys.clone(), s.max);
        let (user, by_rule, until) = (s.paused_by_user, s.paused_by_rule, s.until);
        let names = self.names();
        match self.create(kind, rule, label, next, format) {
            Ok(mut n) => {
                n.part = part;
                n.max = max;
                n.paused_by_user = user;
                n.paused_by_rule = by_rule;
                n.until = until;
                if let Err(e) = n.set_tracks(&keys, &names) {
                    self.events
                        .push(Event::Error(trf!("no se pudo dividir la sesión: {e}")));
                }
                let old = std::mem::replace(&mut self.sessions[i], n);
                self.sessions.push(old);
                self.finish(self.sessions.len() - 1);
            }
            Err(e) => {
                self.events
                    .push(Event::Error(trf!("no se pudo dividir la sesión: {e}")));
                self.finish(i);
            }
        }
    }

    fn finish(&mut self, i: usize) {
        let mut s = self.sessions.swap_remove(i);
        if let Err(e) = s.save(true) {
            self.events
                .push(Event::Error(trf!("no se pudo cerrar la grabación: {e}")));
        }
        let min = s
            .rule
            .and_then(|id| self.plan.rules.iter().find(|r| r.rule.id == id))
            .map_or(0.0, |r| r.rule.min_session_s);
        let label = s.manifest.label.clone();
        let seconds = s.len as f64 / f64::from(self.plan.sample_rate.max(1));
        drop(std::mem::take(&mut s.out)); // closes the files
        let short = s.part == 1 && s.len.saturating_sub(s.lead) < self.frames(min);
        self.events.push(if short || s.len == 0 {
            let _ = delete_session(&s.dir);
            Event::Discarded { label }
        } else if s.manifest.kind == SessionKind::Replay {
            Event::ReplaySaved {
                dir: s.dir,
                seconds,
            }
        } else {
            Event::Finished {
                label,
                dir: s.dir,
                seconds,
            }
        });
        // Its channels may not be needed any more.
        self.sync_sources(false);
        self.budget_at = None;
    }

    /// Ends everything, for when the application quits.
    pub fn close_all(&mut self) {
        self.read_taps();
        for s in &mut self.sessions {
            close(s, self.now);
        }
        while !self.sessions.is_empty() {
            self.write_sessions();
        }
        self.sources.clear();
    }

    pub fn status(&self) -> Status {
        let rate = f64::from(self.plan.sample_rate.max(1));
        let names = self.names();
        let sessions = self
            .sessions
            .iter()
            .map(|s| SessionStatus {
                id: s.id,
                rule: s.rule,
                kind: s.manifest.kind,
                label: s.manifest.label.clone(),
                dir: s.dir.clone(),
                seconds: s.len as f64 / rate,
                tracks: s
                    .keys
                    .iter()
                    .filter_map(|k| names.get(k).cloned())
                    .collect(),
                paused: s.paused(),
            })
            .collect();
        let rules = self
            .plan
            .rules
            .iter()
            .map(|p| {
                let m = self.rules.iter().find(|m| m.rule.id == p.rule.id);
                let state = match m {
                    _ if !p.rule.enabled => RuleState::Off,
                    _ if !p.missing.is_empty() => RuleState::Incomplete,
                    _ if self.plan.suspended => RuleState::Suspended,
                    _ if self.low_space => RuleState::NoSpace,
                    Some(m) => m.state(),
                    None => RuleState::Off,
                };
                let level_db = self
                    .sources
                    .iter()
                    .filter(|s| p.channels.contains(&Some(s.key)))
                    .map(|s| s.level_db)
                    .fold(-120.0, f32::max);
                RuleStatus {
                    id: p.rule.id,
                    state,
                    level_db,
                }
            })
            .collect();
        // Channels held longer than what writing needs.
        let kept: Vec<&Source> = self
            .sources
            .iter()
            .filter(|s| self.wanted_seconds(s.key) > MARGIN_S)
            .collect();
        let held = |s: &Source| {
            s.history
                .range()
                .map_or(0.0, |(a, b)| (b - a) as f64 / rate) as f32
        };
        let replay_seconds = self.plan.replay.as_ref().map_or(0.0, |r| {
            kept.iter()
                .filter(|s| r.tracks.contains(&s.key))
                .map(|s| held(s))
                .fold(0.0, f32::max)
                .min(r.seconds)
        });
        Status {
            sessions,
            rules,
            memory: kept.iter().map(|s| (s.name.clone(), held(s))).collect(),
            memory_bytes: self.sources.iter().map(|s| s.history.bytes()).sum(),
            replay_seconds,
            low_space: self.low_space,
            dropped: self.dropped,
        }
    }
}

/// Finishes the session at `now` (or where it was paused).
fn close(s: &mut Session, now: u64) {
    if !s.closing {
        s.closing = true;
        s.until = Some(s.until.unwrap_or(now));
    }
}

/// Applies a pause change: while paused nothing advances, and on resuming the
/// file continues with the audio from `from`, with a marker at the joint.
fn hold(s: &mut Session, was: bool, now: u64, from: u64) {
    match (was, s.paused()) {
        (false, true) => s.until = Some(now),
        (true, false) => {
            s.next = from.max(s.until.unwrap_or(0)).min(now);
            s.until = None;
            s.manifest.markers.push(Marker {
                frame: s.len,
                name: tr!("Reanudado").into(),
            });
        }
        _ => {}
    }
}

/// Handle to the recorder thread. Dropping it finishes the files.
pub struct Hub {
    tx: Option<Sender<Cmd>>,
    status: Arc<Mutex<Status>>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Hub {
    pub fn new(env: Box<dyn Env>) -> std::io::Result<Self> {
        let (tx, rx) = channel::<Cmd>();
        let (ev_tx, events) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let st = status.clone();
        let thread = std::thread::Builder::new()
            .name("audioflow-recorder".into())
            .spawn(move || {
                let mut core = HubCore::new(env);
                loop {
                    let cmd = if core.is_idle() {
                        rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        rx.recv_timeout(POLL)
                    };
                    match cmd {
                        Ok(c) => {
                            core.read_taps();
                            core.command(c);
                            while let Ok(c) = rx.try_recv() {
                                core.command(c);
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => {
                            core.close_all();
                            break;
                        }
                    }
                    core.poll();
                    for e in core.take_events() {
                        let _ = ev_tx.send(e);
                    }
                    if let Ok(mut s) = st.lock() {
                        *s = core.status();
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            status,
            events,
            thread: Some(thread),
        })
    }

    pub fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
