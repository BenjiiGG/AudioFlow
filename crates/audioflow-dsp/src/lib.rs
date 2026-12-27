//! Real-time safe DSP primitives used by the AudioFlow engine.
//!
//! Every type in this crate follows the same contract:
//! * construction / reconfiguration may allocate and must happen outside the audio thread;
//! * `process*` methods never allocate, lock, block or panic on finite input.
//!
//! Audio is always interleaved stereo `f32` (`[L, R, L, R, ...]`) unless documented otherwise.

pub mod biquad;
pub mod chain;
pub mod delay;
pub mod denoise;
pub mod dynamics;
pub mod gain;
pub mod meter;
pub mod resampler;
pub mod voice;

pub use chain::{EqBand, EqBandKind, FilterChain, FilterKind, FilterSpec, MAX_EQ_BANDS};
pub use gain::{db_to_fader, db_to_gain, fader_to_db, gain_to_db, SmoothedGain, MIN_DB};
pub use meter::{MeterReading, MeterSlot};

/// Number of interleaved channels used inside the engine.
pub const ENGINE_CHANNELS: usize = 2;

/// Replaces NaN / infinite samples with silence and returns how many were fixed.
#[inline]
pub fn sanitize(buf: &mut [f32]) -> usize {
    let mut fixed = 0;
    for s in buf.iter_mut() {
        if !s.is_finite() {
            *s = 0.0;
            fixed += 1;
        }
    }
    fixed
}

/// Equal-power pan law. `pan` in `[-1, 1]`; returns `(left_gain, right_gain)`,
/// normalised so that centre is unity on both sides (no -3 dB dip at centre),
/// which matches what users expect from a "balance" control on a stereo signal.
#[inline]
pub fn balance_gains(pan: f32) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    if p <= 0.0 {
        (1.0, 1.0 + p)
    } else {
        (1.0 - p, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_replaces_non_finite() {
        let mut b = [0.5, f32::NAN, f32::INFINITY, -0.25, f32::NEG_INFINITY];
        assert_eq!(sanitize(&mut b), 3);
        assert_eq!(b, [0.5, 0.0, 0.0, -0.25, 0.0]);
    }

    #[test]
    fn balance_centre_is_unity() {
        assert_eq!(balance_gains(0.0), (1.0, 1.0));
        assert_eq!(balance_gains(-1.0), (1.0, 0.0));
        assert_eq!(balance_gains(1.0), (0.0, 1.0));
    }
}
