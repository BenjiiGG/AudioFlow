//! Non-destructive multitrack editing.
//!
//! * [`Source`]: an audio file that is only read, with multi-level peaks built
//!   in the background, so hours of audio open at once and never fill the memory.
//! * [`Doc`]: the edited timeline: tracks made of pieces of sources with their
//!   gains and fades. Editing changes this list, never the files.
//! * [`Editor`]: a document with undo, redo and clipboard.
//! * [`Mixer`]: renders any part of a document for listening and exporting.
//! * [`Job`]: long operations (import, normalise, speed, export) on their own
//!   thread, with progress and cancellation.

mod doc;
mod editor;
mod job;
mod peaks;
mod render;
mod source;
mod stretch;

pub use doc::{Clip, Doc, Mark, Ramp, Segment, Track};
pub use editor::Editor;
pub use job::{
    change_speed, convert, export, export_files, import, measure_peak, silences, Export, Job,
    SilenceSpec, SpeedSpec,
};
pub use peaks::{Peak, Peaks};
pub use render::{nearest_zero, Mixer};
pub use source::{clean_temp_files, temp_path, Source};

pub type Error = String;
