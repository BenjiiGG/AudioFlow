//! Settings of the recorder: tracks, automatic rules and replay buffer.
//!
//! Nothing here records by default: there are no rules, automation is off and
//! the replay buffer is off.

use audioflow_i18n::trf;
use audioflow_routing::{EndpointRef, Graph, Input, InputRole, NodeId};
use serde::{Deserialize, Serialize};

/// A mixer channel. Looked up by id and, in other profiles, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ChannelRef {
    pub id: u32,
    pub name: String,
}

impl ChannelRef {
    pub fn of(i: &Input) -> Self {
        Self {
            id: i.id.0,
            name: i.name.clone(),
        }
    }

    pub fn resolve<'a>(&self, g: &'a Graph) -> Option<&'a Input> {
        let by_id = g.input(NodeId(self.id));
        by_id
            .filter(|i| i.name == self.name)
            .or_else(|| g.inputs.iter().find(|i| i.name == self.name))
            .or(by_id)
    }
}

/// Which channels a recording saves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TrackSelection {
    /// Every channel sent to the recording bus (button R in the mixer).
    #[default]
    RecordBus,
    Channels(Vec<ChannelRef>),
}

/// How the tracks are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackFormat {
    /// One file per channel.
    pub separate: bool,
    /// One file with everything mixed.
    pub mixed: bool,
    pub stereo: bool,
}

impl Default for TrackFormat {
    fn default() -> Self {
        Self {
            separate: true,
            mixed: false,
            stereo: false,
        }
    }
}

impl TrackFormat {
    pub fn sanitized(mut self) -> Self {
        self.separate |= !self.mixed;
        self
    }
}

/// When a channel counts as active.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detection {
    /// Level that counts as activity, dBFS (peak).
    pub threshold_db: f32,
    /// Once active, silence starts below this level (hysteresis).
    pub exit_db: f32,
    /// Activity needed before starting, seconds.
    pub min_active_s: f32,
    /// 0..1. Audio: how well short pauses are tolerated while counting
    /// `min_active_s`. Voice: how sure the detector must be.
    pub sensitivity: f32,
}

impl Default for Detection {
    fn default() -> Self {
        Self {
            threshold_db: -45.0,
            exit_db: -50.0,
            min_active_s: 2.0,
            sensitivity: 0.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Condition {
    /// A program is running (not that anybody is talking in it).
    AppRunning { exe: String },
    /// A channel has sound of any kind.
    Audio {
        channel: ChannelRef,
        detect: Detection,
    },
    /// A channel has something that sounds like speech.
    Voice {
        channel: ChannelRef,
        detect: Detection,
    },
    /// An audio device is connected and enabled.
    Device { endpoint: EndpointRef },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Logic {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingRule {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    pub logic: Logic,
    pub conditions: Vec<Condition>,
    pub tracks: TrackSelection,
    pub format: TrackFormat,
    /// Seconds kept in memory and added before the activity started.
    pub pre_s: f32,
    /// Seconds recorded after the rule stops applying.
    pub post_s: f32,
    /// Silence that ends the session.
    pub silence_s: f32,
    /// Silence that pauses it meanwhile, leaving it out of the file (0 = never).
    pub pause_after_s: f32,
    /// Shorter sessions are deleted when they end (0 = keep all).
    pub min_session_s: f32,
    /// Longer sessions continue in a new one.
    pub max_session_min: f32,
}

impl Default for RecordingRule {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            enabled: false,
            logic: Logic::All,
            conditions: Vec::new(),
            tracks: TrackSelection::RecordBus,
            format: TrackFormat::default(),
            pre_s: 0.0,
            post_s: 0.0,
            silence_s: 300.0,
            pause_after_s: 0.0,
            min_session_s: 0.0,
            max_session_min: 360.0,
        }
    }
}

/// Longest audio kept in memory before a rule starts.
pub const MAX_PRE_S: f32 = 60.0;
pub const MAX_REPLAY_S: f32 = 900.0;
/// Long enough for any session and below the 4 GB limit of a WAV file.
pub const MAX_SESSION_MIN: f32 = 360.0;

fn fin(v: f32, min: f32, max: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        default
    }
}

impl RecordingRule {
    /// Clamps values from a hand-edited or imported file.
    pub fn sanitize(&mut self) {
        self.pre_s = fin(self.pre_s, 0.0, MAX_PRE_S, 0.0);
        self.post_s = fin(self.post_s, 0.0, 600.0, 0.0);
        self.silence_s = fin(self.silence_s, 1.0, 7200.0, 300.0);
        self.pause_after_s = fin(self.pause_after_s, 0.0, 7200.0, 0.0);
        self.min_session_s = fin(self.min_session_s, 0.0, 3600.0, 0.0);
        self.max_session_min = fin(self.max_session_min, 1.0, MAX_SESSION_MIN, MAX_SESSION_MIN);
        self.format = self.format.sanitized();
        for c in &mut self.conditions {
            if let Condition::Audio { detect, .. } | Condition::Voice { detect, .. } = c {
                detect.threshold_db = fin(detect.threshold_db, -90.0, 0.0, -45.0);
                detect.exit_db = fin(detect.exit_db, -90.0, detect.threshold_db, -50.0);
                detect.min_active_s = fin(detect.min_active_s, 0.0, 60.0, 2.0);
                detect.sensitivity = fin(detect.sensitivity, 0.0, 1.0, 0.5);
            }
        }
    }

    /// "Discord talks → record Discord and my mic", with the ten seconds before
    /// and ending after five minutes of silence. The microphone is only recorded:
    /// it never starts nor extends the session.
    pub fn conversation(app: ChannelRef, mic: ChannelRef) -> Self {
        Self {
            name: trf!("Conversaciones de {}", app.name),
            conditions: vec![Condition::Audio {
                channel: app.clone(),
                detect: Detection::default(),
            }],
            tracks: TrackSelection::Channels(vec![app, mic]),
            pre_s: 10.0,
            silence_s: 300.0,
            ..Self::default()
        }
    }
}

/// Channel that captures the application `exe`.
pub fn channel_for_app(g: &Graph, exe: &str) -> Option<ChannelRef> {
    g.inputs
        .iter()
        .find(|i| {
            i.source
                .application()
                .is_some_and(|p| p.eq_ignore_ascii_case(exe))
        })
        .map(ChannelRef::of)
}

pub fn channel_for_role(g: &Graph, role: InputRole) -> Option<ChannelRef> {
    g.inputs.iter().find(|i| i.role == role).map(ChannelRef::of)
}

/// Last seconds of some channels, kept in memory until the user saves them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplaySettings {
    pub enabled: bool,
    pub seconds: f32,
    pub tracks: TrackSelection,
    pub format: TrackFormat,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            seconds: 60.0,
            tracks: TrackSelection::RecordBus,
            format: TrackFormat::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingSettings {
    /// Disk budget for all recordings; the oldest sessions are deleted first.
    pub max_gb: f32,
    /// Recording stops, and does not start, with less free space than this.
    pub min_free_gb: f32,
    /// Folder for the sessions (empty = Música\\AudioFlow Grabaciones).
    pub folder: std::path::PathBuf,
    /// Format of the recordings started by hand.
    pub format: TrackFormat,
    pub rules: Vec<RecordingRule>,
    /// Pauses every rule without losing which ones are enabled.
    pub rules_suspended: bool,
    /// The user has read what automatic recording and the memory buffer do.
    pub notice_accepted: bool,
    pub replay: ReplaySettings,
}

impl Default for RecordingSettings {
    fn default() -> Self {
        Self {
            max_gb: 20.0,
            min_free_gb: 2.0,
            folder: std::path::PathBuf::new(),
            format: TrackFormat::default(),
            rules: Vec::new(),
            rules_suspended: false,
            notice_accepted: false,
            replay: ReplaySettings::default(),
        }
    }
}

impl RecordingSettings {
    pub fn sanitize(&mut self) {
        self.max_gb = fin(self.max_gb, 1.0, 10_000.0, 20.0);
        self.min_free_gb = fin(self.min_free_gb, 0.1, 1_000.0, 2.0);
        self.format = self.format.sanitized();
        self.replay.seconds = fin(self.replay.seconds, 5.0, MAX_REPLAY_S, 60.0);
        self.replay.format = self.replay.format.sanitized();
        let mut used = std::collections::BTreeSet::new();
        for i in 0..self.rules.len() {
            self.rules[i].sanitize();
            if self.rules[i].id == 0 || !used.insert(self.rules[i].id) {
                let id = self.free_id();
                self.rules[i].id = id;
                used.insert(id);
            }
        }
    }

    fn free_id(&self) -> u32 {
        self.rules.iter().map(|r| r.id).max().unwrap_or(0) + 1
    }

    pub fn add_rule(&mut self, mut r: RecordingRule) -> u32 {
        r.id = self.free_id();
        r.sanitize();
        self.rules.push(r);
        self.rules.last().map_or(0, |r| r.id)
    }
}
