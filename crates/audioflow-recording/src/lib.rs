//! Multitrack recording of AudioFlow channels.
//!
//! * The engine exposes one lock-free [`TapSlot`](audioflow_engine::TapSlot) per
//!   channel that has to be recorded or listened to (post-fader, post-mute).
//! * [`Hub`] reads them on its own thread and does everything else: automatic
//!   rules, audio kept from before a rule starts, replay buffer, markers and the
//!   16-bit WAV files of each session, with a `sesion.json` manifest saved every
//!   few seconds (a crash loses at most that much).
//! * Sessions can be listed, deleted, pruned to a disk budget and mixed over any
//!   time range and subset of tracks.

mod history;
mod hub;
mod rules;
mod session;
mod wav;

pub use history::History;
pub use hub::{
    Cmd, Env, Event, Hub, HubCore, Plan, PlanReplay, PlanRule, RuleStatus, SessionStatus, Status,
    TrackSource,
};
pub use rules::RuleState;
pub use session::{
    delete_session, enforce_budget, file_safe, list_sessions, mix_range, Manifest, Marker,
    SessionInfo, SessionKind, TrackInfo, MANIFEST,
};
pub use wav::{write_wav, Depth, WavReader, WavWriter};
