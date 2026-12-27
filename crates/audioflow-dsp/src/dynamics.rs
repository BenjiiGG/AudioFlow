//! Dynamics processors: noise gate, compressor and safety limiter (stereo-linked).

use serde::{Deserialize, Serialize};

#[inline]
fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * sample_rate)).exp()
    }
}

#[inline]
fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

#[inline]
fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateParams {
    pub threshold_db: f32,
    /// Attenuation applied when closed, in dB (positive number).
    pub range_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl Default for GateParams {
    fn default() -> Self {
        Self {
            threshold_db: -50.0,
            range_db: 40.0,
            attack_ms: 2.0,
            hold_ms: 80.0,
            release_ms: 150.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NoiseGate {
    p: GateParams,
    sr: f32,
    env: f32,
    gain: f32,
    hold_left: u32,
    att: f32,
    rel: f32,
    env_rel: f32,
    hold_len: u32,
    floor: f32,
    thr: f32,
}

impl NoiseGate {
    pub fn new(p: GateParams, sample_rate: u32) -> Self {
        let mut g = Self {
            p,
            sr: sample_rate as f32,
            env: 0.0,
            gain: 1.0,
            hold_left: 0,
            att: 0.0,
            rel: 0.0,
            env_rel: 0.0,
            hold_len: 0,
            floor: 0.0,
            thr: 0.0,
        };
        g.set_params(p);
        g
    }

    pub fn set_params(&mut self, p: GateParams) {
        self.p = p;
        self.att = time_coeff(p.attack_ms.max(0.1), self.sr);
        self.rel = time_coeff(p.release_ms.max(1.0), self.sr);
        self.env_rel = time_coeff(20.0, self.sr);
        self.hold_len = (p.hold_ms.max(0.0) * 0.001 * self.sr) as u32;
        self.floor = db_to_lin(-p.range_db.abs());
        self.thr = db_to_lin(p.threshold_db);
    }

    /// Current attenuation in dB (positive).
    pub fn gain_reduction_db(&self) -> f32 {
        -lin_to_db(self.gain).min(0.0)
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for f in buf.chunks_exact_mut(2) {
            let x = f[0].abs().max(f[1].abs());
            self.env = if x > self.env {
                x
            } else {
                x + self.env_rel * (self.env - x)
            };
            let target = if self.env >= self.thr {
                self.hold_left = self.hold_len;
                1.0
            } else if self.hold_left > 0 {
                self.hold_left -= 1;
                1.0
            } else {
                self.floor
            };
            let c = if target > self.gain {
                self.att
            } else {
                self.rel
            };
            self.gain = target + c * (self.gain - target);
            f[0] *= self.gain;
            f[1] *= self.gain;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompressorParams {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Default for CompressorParams {
    /// Deliberately gentle default (no aggressive compression out of the box).
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 2.5,
            knee_db: 6.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            makeup_db: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Compressor {
    p: CompressorParams,
    sr: f32,
    att: f32,
    rel: f32,
    gr_db: f32,
    makeup: f32,
}

impl Compressor {
    pub fn new(p: CompressorParams, sample_rate: u32) -> Self {
        let mut c = Self {
            p,
            sr: sample_rate as f32,
            att: 0.0,
            rel: 0.0,
            gr_db: 0.0,
            makeup: 1.0,
        };
        c.set_params(p);
        c
    }

    pub fn set_params(&mut self, p: CompressorParams) {
        self.p = CompressorParams {
            ratio: p.ratio.clamp(1.0, 100.0),
            knee_db: p.knee_db.clamp(0.0, 24.0),
            ..p
        };
        self.att = time_coeff(p.attack_ms.max(0.05), self.sr);
        self.rel = time_coeff(p.release_ms.max(1.0), self.sr);
        self.makeup = db_to_lin(p.makeup_db.clamp(-24.0, 24.0));
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.gr_db
    }

    /// Static gain computer: returns the desired gain reduction (positive dB).
    pub fn static_curve(&self, in_db: f32) -> f32 {
        let t = self.p.threshold_db;
        let r = self.p.ratio;
        let k = self.p.knee_db;
        let over = in_db - t;
        let out_db = if k > 0.0 && over.abs() <= k / 2.0 {
            in_db + (1.0 / r - 1.0) * (over + k / 2.0).powi(2) / (2.0 * k)
        } else if over > 0.0 {
            t + over / r
        } else {
            in_db
        };
        (in_db - out_db).max(0.0)
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for f in buf.chunks_exact_mut(2) {
            let x = f[0].abs().max(f[1].abs());
            let target = self.static_curve(lin_to_db(x));
            let c = if target > self.gr_db {
                self.att
            } else {
                self.rel
            };
            self.gr_db = target + c * (self.gr_db - target);
            let g = db_to_lin(-self.gr_db) * self.makeup;
            f[0] *= g;
            f[1] *= g;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeEsserParams {
    /// Where the "s" sounds start.
    pub freq: f32,
    /// Level of the highs against the whole voice that counts as an "s". Being
    /// relative, it works the same with a quiet and with a loud microphone.
    pub threshold_db: f32,
    /// Most it lowers the highs (positive number).
    pub range_db: f32,
}

impl Default for DeEsserParams {
    fn default() -> Self {
        Self {
            freq: 5500.0,
            threshold_db: -10.0,
            range_db: 6.0,
        }
    }
}

/// Lowers the highs only while an "s" lasts.
#[derive(Debug, Clone)]
pub struct DeEsser {
    p: DeEsserParams,
    sr: f32,
    /// Coefficient of the first-order split at `freq`.
    split: f32,
    /// Smoothing of the level detectors.
    det: f32,
    att: f32,
    rel: f32,
    low: [f32; 2],
    side: [f32; 2],
    highs: f32,
    whole: f32,
    gr_db: f32,
}

impl DeEsser {
    pub fn new(p: DeEsserParams, sample_rate: u32) -> Self {
        let sr = sample_rate as f32;
        let mut d = Self {
            p,
            sr,
            split: 0.0,
            det: time_coeff(3.0, sr),
            att: time_coeff(1.0, sr),
            rel: time_coeff(60.0, sr),
            low: [0.0; 2],
            side: [0.0; 2],
            highs: 0.0,
            whole: 0.0,
            gr_db: 0.0,
        };
        d.set_params(p);
        d
    }

    pub fn set_params(&mut self, p: DeEsserParams) {
        self.p = DeEsserParams {
            freq: p.freq.clamp(1000.0, self.sr * 0.45),
            threshold_db: p.threshold_db.clamp(-40.0, 0.0),
            range_db: p.range_db.clamp(0.0, 24.0),
        };
        let g = (std::f32::consts::PI * self.p.freq / self.sr).tan();
        self.split = g / (1.0 + g);
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.gr_db
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        /// Below this the microphone is silent: its hiss is not an "s".
        const SILENCE: f32 = 1e-6;
        /// What is above the split. Subtracting it from the input gives the
        /// rest, so with no reduction the sound comes out untouched.
        #[inline]
        fn above(x: f32, state: &mut f32, split: f32) -> f32 {
            let v = (x - *state) * split;
            let low = v + *state;
            *state = low + v;
            x - low
        }
        let split = self.split;
        for f in buf.chunks_exact_mut(2) {
            let (mut highs, mut whole) = (0.0f32, 0.0f32);
            let mut band = [0.0f32; 2];
            for c in 0..2 {
                band[c] = above(f[c], &mut self.low[c], split);
                // Once more, so that the vowels hardly reach the detector.
                let s = above(band[c], &mut self.side[c], split);
                highs = highs.max(s * s);
                whole = whole.max(f[c] * f[c]);
            }
            self.highs = highs + self.det * (self.highs - highs);
            self.whole = whole + self.det * (self.whole - whole);
            let target = if self.whole > SILENCE {
                let share = 10.0 * (self.highs / self.whole).max(1e-9).log10();
                (share - self.p.threshold_db).clamp(0.0, self.p.range_db)
            } else {
                0.0
            };
            let c = if target > self.gr_db {
                self.att
            } else {
                self.rel
            };
            self.gr_db = target + c * (self.gr_db - target);
            let cut = 1.0 - db_to_lin(-self.gr_db);
            f[0] -= band[0] * cut;
            f[1] -= band[1] * cut;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimiterParams {
    pub ceiling_db: f32,
    pub release_ms: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            ceiling_db: -0.3,
            release_ms: 80.0,
        }
    }
}

/// Peak limiter with instantaneous attack and a hard ceiling guard.
/// Guarantees `|out| <= ceiling` for every sample; used as the safety
/// limiter on output buses.
#[derive(Debug, Clone)]
pub struct Limiter {
    ceiling: f32,
    rel: f32,
    env: f32,
    sr: f32,
}

impl Limiter {
    pub fn new(p: LimiterParams, sample_rate: u32) -> Self {
        let mut l = Self {
            ceiling: 1.0,
            rel: 0.0,
            env: 0.0,
            sr: sample_rate as f32,
        };
        l.set_params(p);
        l
    }

    pub fn set_params(&mut self, p: LimiterParams) {
        self.ceiling = db_to_lin(p.ceiling_db.clamp(-30.0, 0.0));
        self.rel = time_coeff(p.release_ms.max(1.0), self.sr);
    }

    pub fn gain_reduction_db(&self) -> f32 {
        if self.env > self.ceiling {
            lin_to_db(self.env / self.ceiling)
        } else {
            0.0
        }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        let ceil = self.ceiling;
        for f in buf.chunks_exact_mut(2) {
            let x = f[0].abs().max(f[1].abs());
            self.env = if x > self.env {
                x
            } else {
                x + self.rel * (self.env - x)
            };
            if self.env > ceil {
                let g = ceil / self.env;
                f[0] *= g;
                f[1] *= g;
            }
            f[0] = f[0].clamp(-ceil, ceil);
            f[1] = f[1].clamp(-ceil, ceil);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amp: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = amp * (i as f32 * 0.05).sin();
                [v, v]
            })
            .collect()
    }

    fn peak(b: &[f32]) -> f32 {
        b.iter().fold(0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn limiter_never_exceeds_ceiling() {
        let mut l = Limiter::new(
            LimiterParams {
                ceiling_db: -1.0,
                release_ms: 50.0,
            },
            48_000,
        );
        let mut b = tone(4.0, 48_000);
        l.process(&mut b);
        assert!(peak(&b) <= db_to_lin(-1.0) + 1e-6);
    }

    #[test]
    fn compressor_reduces_loud_signal_and_leaves_quiet_alone() {
        let p = CompressorParams {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            makeup_db: 0.0,
        };
        let mut c = Compressor::new(p, 48_000);
        // 0 dBFS input -> 20 dB over -> 15 dB reduction at 4:1.
        assert!((c.static_curve(0.0) - 15.0).abs() < 1e-3);
        assert_eq!(c.static_curve(-30.0), 0.0);
        let mut loud = tone(1.0, 48_000);
        c.process(&mut loud);
        assert!(c.gain_reduction_db() > 10.0);
        let mut c2 = Compressor::new(p, 48_000);
        let mut quiet = tone(0.01, 48_000);
        let before = peak(&quiet);
        c2.process(&mut quiet);
        assert!((peak(&quiet) - before).abs() < 1e-4);
    }

    fn sine(freq: f32, amp: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = amp * (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin();
                [v, v]
            })
            .collect()
    }

    #[test]
    fn de_esser_lowers_an_s_and_leaves_vowels_alone() {
        // The same decision for a loud voice and for a quiet one.
        for amp in [0.5, 0.02] {
            let mut d = DeEsser::new(DeEsserParams::default(), 48_000);
            let mut s = sine(8000.0, amp, 24_000);
            d.process(&mut s);
            let power = s[24_000..].iter().map(|v| v * v).sum::<f32>() / 24_000.0;
            let left = (2.0 * power).sqrt() / amp;
            assert!((0.5..0.75).contains(&left), "{amp}: {left}");
            assert!((d.gain_reduction_db() - 6.0).abs() < 0.5);

            let mut d = DeEsser::new(DeEsserParams::default(), 48_000);
            let before = sine(400.0, amp, 24_000);
            let mut vowel = before.clone();
            d.process(&mut vowel);
            // The very first samples of any sound have highs.
            let changed = before.iter().zip(&vowel).skip(24_000);
            let changed = changed.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(changed < 0.002 * amp, "{amp}: {changed}");
        }
    }

    #[test]
    fn de_esser_lets_go_after_the_s_and_ignores_silence() {
        let mut d = DeEsser::new(DeEsserParams::default(), 48_000);
        d.process(&mut sine(8000.0, 0.5, 24_000));
        d.process(&mut sine(400.0, 0.5, 24_000));
        assert!(d.gain_reduction_db() < 0.1);
        d.process(&mut sine(8000.0, 0.0005, 24_000));
        assert!(d.gain_reduction_db() < 0.1);
        // No input can leave it broken.
        d.set_params(DeEsserParams {
            freq: 1e9,
            threshold_db: -1e9,
            range_db: 1e9,
        });
        let mut b = sine(8000.0, 1.0, 4800);
        d.process(&mut b);
        assert!(b.iter().all(|v| v.is_finite()) && peak(&b) <= 1.01);
    }

    #[test]
    fn gate_closes_on_silence_and_opens_on_signal() {
        let mut g = NoiseGate::new(
            GateParams {
                threshold_db: -40.0,
                range_db: 60.0,
                attack_ms: 1.0,
                hold_ms: 10.0,
                release_ms: 20.0,
            },
            48_000,
        );
        let mut noise = tone(0.001, 48_000); // -60 dBFS
        g.process(&mut noise);
        assert!(peak(&noise[48_000..]) < 1e-5);
        let mut voice = tone(0.5, 48_000);
        g.process(&mut voice);
        assert!(peak(&voice[48_000..]) > 0.49);
    }
}
