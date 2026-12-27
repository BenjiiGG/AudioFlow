//! AudioFlow real-time engine.
//!
//! * [`backend`] — the device API abstraction (WASAPI lives in `audioflow-windows`).
//! * [`adapter`] — device-thread ↔ engine-thread bridges with drift compensation.
//! * [`rt`] — the real-time graph runtime.
//! * [`engine`] — engine thread + control-side supervisor ([`Engine`]).
//! * [`devices`] — endpoint classification and virtual-cable pairing.
//! * [`sim`] — hardware-free backend for tests (never used implicitly).

pub mod adapter;
pub mod backend;
pub mod devices;
pub mod engine;
pub mod rt;
pub mod sim;
pub mod tap;

pub use backend::{DeviceBackend, DeviceKind, Direction, EndpointInfo, EndpointState};
pub use engine::{
    Engine, EngineError, EngineStats, StreamKey, StreamKind, StreamReport, StreamState,
};
pub use rt::ParamChange;
pub use tap::{TapCursor, TapSlot};
