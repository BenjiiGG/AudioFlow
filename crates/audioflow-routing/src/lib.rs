//! Dynamic audio graph model.
//!
//! The graph has two node kinds sharing one id space:
//! * [`Input`] — a source (capture endpoint, loopback of a render endpoint, test tone…)
//!   with its own fader, mute, pan and filter chain;
//! * [`Bus`] — a mix point. A bus may feed a Windows render endpoint ([`Output`]),
//!   and may send to other buses (sub-mixes).
//!
//! [`Send`]s connect any node to a bus with independent gain / mute / pan / delay /
//! pre-post fader / mono settings. There is no fixed number of anything: limits come
//! only from [`Limits`].
//!
//! This crate is pure data + validation; it never touches audio buffers.

mod graph;
mod validate;

pub use graph::*;
pub use validate::*;
