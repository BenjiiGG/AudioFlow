//! Gain conversions, perceptual fader law and click-free gain smoothing.

/// Anything at or below this level is treated as silence (-inf dB).
pub const MIN_DB: f32 = -60.0;
/// Maximum boost a fader can apply.
pub const MAX_FADER_DB: f32 = 12.0;
/// Fader position that corresponds to 0 dB (unity).
pub const UNITY_POS: f32 = 0.75;

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    if db <= MIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 1e-6 {
        f32::NEG_INFINITY
    } else {
        20.0 * gain.log10()
    }
}

/// Maps a fader position `0..=1` to decibels using a perceptual (non-linear) law:
/// the upper quarter covers 0..+12 dB linearly, the rest follows a quadratic curve
/// down to [`MIN_DB`], giving fine resolution around unity where it matters.
pub fn fader_to_db(pos: f32) -> f32 {
    let p = pos.clamp(0.0, 1.0);
    if p <= 0.0 {
        return f32::NEG_INFINITY;
    }
    if p >= UNITY_POS {
        (p - UNITY_POS) / (1.0 - UNITY_POS) * MAX_FADER_DB
    } else {
        let x = (UNITY_POS - p) / UNITY_POS;
        let db = MIN_DB * x * x;
        if db <= MIN_DB + 1e-3 {
            f32::NEG_INFINITY
        } else {
            db
        }
    }
}

/// Inverse of [`fader_to_db`].
pub fn db_to_fader(db: f32) -> f32 {
    if !db.is_finite() || db <= MIN_DB {
        return 0.0;
    }
    if db >= 0.0 {
        (UNITY_POS + db.min(MAX_FADER_DB) / MAX_FADER_DB * (1.0 - UNITY_POS)).min(1.0)
    } else {
        UNITY_POS - UNITY_POS * (db / MIN_DB).sqrt()
    }
}

/// Linear gain ramp used for every user-facing gain/mute change to avoid clicks.
#[derive(Debug, Clone)]
pub struct SmoothedGain {
    current: f32,
    target: f32,
    step: f32,
    remaining: u32,
    ramp_len: u32,
}

impl SmoothedGain {
    /// `ramp_ms` is the duration of a full transition at `sample_rate`.
    pub fn new(initial: f32, sample_rate: u32, ramp_ms: f32) -> Self {
        let ramp_len = ((sample_rate as f32 * ramp_ms / 1000.0).round() as u32).max(1);
        Self {
            current: initial,
            target: initial,
            step: 0.0,
            remaining: 0,
            ramp_len,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        let target = if target.is_finite() {
            target.max(0.0)
        } else {
            0.0
        };
        if (target - self.target).abs() < f32::EPSILON && self.remaining == 0 {
            return;
        }
        self.target = target;
        self.remaining = self.ramp_len;
        self.step = (target - self.current) / self.ramp_len as f32;
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn current(&self) -> f32 {
        self.current
    }

    pub fn is_silent(&self) -> bool {
        self.remaining == 0 && self.current == 0.0
    }

    /// Advances one frame and returns the gain for it.
    #[inline]
    pub fn next_gain(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current += self.step;
            if self.remaining == 0 {
                self.current = self.target;
            }
        }
        self.current
    }

    /// Applies the (possibly ramping) gain to an interleaved stereo buffer.
    pub fn apply_stereo(&mut self, buf: &mut [f32]) {
        if self.remaining == 0 {
            let g = self.current;
            if g == 1.0 {
                return;
            }
            buf.iter_mut().for_each(|s| *s *= g);
            return;
        }
        for frame in buf.chunks_exact_mut(2) {
            let g = self.next_gain();
            frame[0] *= g;
            frame[1] *= g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_gain_roundtrip() {
        for db in [-40.0f32, -12.0, -6.0, 0.0, 6.0] {
            assert!((gain_to_db(db_to_gain(db)) - db).abs() < 1e-3);
        }
        assert_eq!(db_to_gain(MIN_DB), 0.0);
    }

    #[test]
    fn fader_law_is_monotonic_and_invertible() {
        assert_eq!(fader_to_db(UNITY_POS), 0.0);
        assert!((fader_to_db(1.0) - MAX_FADER_DB).abs() < 1e-4);
        assert_eq!(fader_to_db(0.0), f32::NEG_INFINITY);
        let mut last = f32::NEG_INFINITY;
        for i in 1..=100 {
            let p = i as f32 / 100.0;
            let db = fader_to_db(p);
            assert!(db >= last, "not monotonic at {p}");
            last = db;
            if db.is_finite() {
                assert!((db_to_fader(db) - p).abs() < 1e-3, "inverse failed at {p}");
            }
        }
    }

    #[test]
    fn smoothed_gain_ramps_without_jumps() {
        let mut g = SmoothedGain::new(1.0, 48_000, 10.0);
        g.set_target(0.0);
        let mut prev = 1.0;
        for _ in 0..480 {
            let v = g.next_gain();
            assert!(prev - v <= 1.0 / 480.0 + 1e-6);
            prev = v;
        }
        assert_eq!(g.current(), 0.0);
        assert!(g.is_silent());
    }
}
