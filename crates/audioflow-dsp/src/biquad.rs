//! Biquad filters (RBJ Audio EQ Cookbook), transposed direct form II, stereo.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BiquadType {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Peaking,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coefficients {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coefficients {
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// Computes coefficients; invalid parameters (frequency outside `(0, nyquist)`,
    /// non-positive Q) are clamped to safe values instead of producing NaNs.
    pub fn new(kind: BiquadType, sample_rate: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let nyquist = sample_rate * 0.5;
        let f = freq.clamp(10.0, nyquist * 0.98);
        let q = if q.is_finite() {
            q.clamp(0.05, 50.0)
        } else {
            0.707
        };
        let a = 10f32.powf(gain_db.clamp(-48.0, 48.0) / 40.0);
        let w0 = 2.0 * PI * f / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadType::LowPass => {
                let b1 = 1.0 - cos;
                (b1 / 2.0, b1, b1 / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            BiquadType::HighPass => {
                let b1 = -(1.0 + cos);
                (
                    -b1 / 2.0,
                    b1,
                    -b1 / 2.0,
                    1.0 + alpha,
                    -2.0 * cos,
                    1.0 - alpha,
                )
            }
            BiquadType::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            BiquadType::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            BiquadType::Peaking => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            BiquadType::LowShelf => {
                let sq = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + sq),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - sq),
                    (a + 1.0) + (a - 1.0) * cos + sq,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - sq,
                )
            }
            BiquadType::HighShelf => {
                let sq = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + sq),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - sq),
                    (a + 1.0) - (a - 1.0) * cos + sq,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - sq,
                )
            }
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Magnitude response in dB at `freq` (used by the UI to draw EQ curves).
    pub fn magnitude_db(&self, sample_rate: f32, freq: f32) -> f32 {
        let w = 2.0 * PI * freq / sample_rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        let mag2 = (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-20);
        10.0 * mag2.max(1e-20).log10()
    }
}

/// Stereo biquad with independent state per channel.
#[derive(Debug, Clone)]
pub struct Biquad {
    c: Coefficients,
    z: [[f32; 2]; 2],
}

impl Default for Biquad {
    fn default() -> Self {
        Self {
            c: Coefficients::IDENTITY,
            z: [[0.0; 2]; 2],
        }
    }
}

impl Biquad {
    pub fn new(c: Coefficients) -> Self {
        Self {
            c,
            z: [[0.0; 2]; 2],
        }
    }

    /// Updates coefficients in place, keeping state (no click on parameter tweaks).
    pub fn set_coefficients(&mut self, c: Coefficients) {
        self.c = c;
    }

    pub fn coefficients(&self) -> Coefficients {
        self.c
    }

    pub fn reset(&mut self) {
        self.z = [[0.0; 2]; 2];
    }

    #[inline]
    pub fn process_stereo(&mut self, buf: &mut [f32]) {
        let c = self.c;
        for frame in buf.chunks_exact_mut(2) {
            for (ch, s) in frame.iter_mut().enumerate() {
                let z = &mut self.z[ch];
                let x = *s;
                let y = c.b0 * x + z[0];
                z[0] = c.b1 * x - c.a1 * y + z[1];
                z[1] = c.b2 * x - c.a2 * y;
                *s = y;
            }
        }
        // Flush denormals / recover from numeric blow-ups.
        for z in self.z.iter_mut().flatten() {
            if !z.is_finite() || z.abs() < 1e-25 {
                *z = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, sr: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = (2.0 * PI * freq * i as f32 / sr).sin();
                [v, v]
            })
            .collect()
    }

    fn peak_after(buf: &[f32], skip_frames: usize) -> f32 {
        buf[skip_frames * 2..]
            .iter()
            .fold(0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn highpass_attenuates_low_frequencies() {
        let sr = 48_000.0;
        let mut f = Biquad::new(Coefficients::new(
            BiquadType::HighPass,
            sr,
            1000.0,
            0.707,
            0.0,
        ));
        let mut low = sine(50.0, sr, 48_000);
        f.process_stereo(&mut low);
        assert!(peak_after(&low, 4800) < 0.01);
        f.reset();
        let mut high = sine(12_000.0, sr, 48_000);
        f.process_stereo(&mut high);
        assert!(peak_after(&high, 4800) > 0.95);
    }

    #[test]
    fn peaking_magnitude_matches_gain_at_centre() {
        let c = Coefficients::new(BiquadType::Peaking, 48_000.0, 1000.0, 1.0, 6.0);
        assert!((c.magnitude_db(48_000.0, 1000.0) - 6.0).abs() < 0.05);
        assert!(c.magnitude_db(48_000.0, 20.0).abs() < 0.1);
    }

    #[test]
    fn invalid_params_do_not_produce_nan() {
        let c = Coefficients::new(BiquadType::LowPass, 48_000.0, 1e9, -1.0, f32::NAN.min(0.0));
        let mut f = Biquad::new(c);
        let mut b = sine(440.0, 48_000.0, 1024);
        f.process_stereo(&mut b);
        assert!(b.iter().all(|s| s.is_finite()));
    }
}
