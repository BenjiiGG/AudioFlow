//! AudioFlow configuration: data model, versioned migrations and crash-safe persistence.
//!
//! Persistence guarantees:
//! * writes go to `config.json.tmp`, are flushed + fsynced, then atomically renamed
//!   over `config.json` (a crash leaves either the old or the new file, never half);
//! * before replacing, the previous valid file is copied to `config.json.bak`;
//! * loading falls back to the backup if the main file is corrupt, and the corrupt
//!   file is preserved as `config.json.corrupt-<unix-ts>` for inspection.

mod model;
mod recording;
pub mod share;
mod store;
mod templates;

pub use model::*;
pub use recording::*;
pub use store::*;
pub use templates::Template;
