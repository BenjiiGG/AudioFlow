//! Changing speed without changing pitch, and the other way round.
//!
//! The speed is changed by joining overlapping slices where they look most
//! alike (WSOLA), which suits speech and short sounds; the pitch, by combining
//! that with a change of playback rate.

use audioflow_dsp::resampler::AdaptiveResampler;

/// Slice, crossfade and search lengths, in seconds.
const SLICE: f64 = 0.050;
const FADE: f64 = 0.012;
const SEEK: f64 = 0.015;

/// Streaming stereo processor.
pub struct Stretcher {
    /// Input kept: `buf[0]` is frame `base`.
    buf: Vec<f32>,
    base: u64,
    /// Where the next slice should start.
    want: f64,
    tempo: f64,
    /// End of the previous slice, to crossfade with the next.
    tail: Vec<f32>,
    slice: usize,
    fade: usize,
    seek: usize,
    resampler: Option<AdaptiveResampler>,
}

impl Stretcher {
    /// `speed`: 2.0 = twice as fast. `pitch`: 2.0 = an octave higher. If
    /// `together`, the pitch follows the speed like a tape and `pitch` is ignored.
    pub fn new(rate: u32, speed: f64, pitch: f64, together: bool) -> Self {
        let n = |s: f64| (s * f64::from(rate)) as usize;
        let step = if together { speed } else { pitch };
        Self {
            buf: Vec::new(),
            base: 0,
            want: 0.0,
            tempo: if together { 1.0 } else { speed / pitch },
            tail: Vec::new(),
            slice: n(SLICE),
            fade: n(FADE),
            seek: n(SEEK),
            resampler: ((step - 1.0).abs() > 1e-6).then(|| AdaptiveResampler::new(1 << 15, step)),
        }
    }

    /// Adds input and appends the output that is ready.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let mut mid = Vec::new();
        if (self.tempo - 1.0).abs() < 1e-6 {
            mid.extend_from_slice(input);
        } else {
            self.buf.extend_from_slice(input);
            while self.step(&mut mid) {}
        }
        match &mut self.resampler {
            None => out.append(&mut mid),
            Some(r) => {
                let mut tmp = [0f32; 4_096];
                for c in mid.chunks(8_192) {
                    r.push_input(c);
                    loop {
                        let n = r.pull_output(&mut tmp);
                        if n == 0 {
                            break;
                        }
                        out.extend_from_slice(&tmp[..n * 2]);
                    }
                }
            }
        }
    }

    fn step(&mut self, out: &mut Vec<f32>) -> bool {
        let need = self.seek + self.slice + self.fade;
        let from = (self.want as u64).saturating_sub(self.base) as usize;
        if self.buf.len() / 2 < from + need {
            return false;
        }
        let best = from
            + if self.tail.is_empty() {
                0
            } else {
                self.match_tail(from)
            };
        let at = |i: usize| (best + i) * 2;
        for i in 0..self.fade {
            let t = i as f32 / self.fade as f32;
            for c in 0..2 {
                let new = self.buf[at(i) + c];
                let old = self.tail.get(i * 2 + c).copied().unwrap_or(new);
                out.push(old + (new - old) * t);
            }
        }
        out.extend_from_slice(&self.buf[at(self.fade)..at(self.slice)]);
        self.tail.clear();
        self.tail
            .extend_from_slice(&self.buf[at(self.slice)..at(self.slice + self.fade)]);
        self.want += self.slice as f64 * self.tempo;
        // Drop what no later slice can need.
        let old = (self.want as u64)
            .saturating_sub(self.base)
            .min(self.buf.len() as u64 / 2) as usize;
        self.buf.drain(..old * 2);
        self.base += old as u64;
        true
    }

    /// Offset within the search window that best continues the previous slice.
    fn match_tail(&self, from: usize) -> usize {
        let score = |off: usize, skip: usize| {
            let (mut dot, mut energy) = (0f32, 1e-9f32);
            for i in (0..self.fade).step_by(skip) {
                let k = (from + off + i) * 2;
                let new = self.buf[k] + self.buf[k + 1];
                let old = self.tail[i * 2] + self.tail[i * 2 + 1];
                dot += new * old;
                energy += new * new;
            }
            dot / energy.sqrt()
        };
        let best = |it: &mut dyn Iterator<Item = usize>, skip| {
            it.map(|o| (score(o, skip), o))
                .fold((f32::MIN, 0), |a, b| if b.0 > a.0 { b } else { a })
                .1
        };
        let rough = best(&mut (0..self.seek).step_by(6), 4);
        let around = rough.saturating_sub(6)..(rough + 7).min(self.seek);
        best(&mut around.into_iter(), 1)
    }

    /// Silence to push at the end so everything comes out.
    pub fn flush_len(&self) -> usize {
        (self.slice + self.fade + self.seek) * 2 + 4_096
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frequency from the zero crossings of the left channel.
    fn pitch(v: &[f32], rate: f64) -> f64 {
        let l: Vec<f32> = v.chunks_exact(2).map(|f| f[0]).collect();
        let l = &l[l.len() / 8..l.len() * 7 / 8];
        let n = l.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        n as f64 * rate / l.len() as f64
    }

    #[test]
    fn speed_and_pitch_are_independent() {
        let rate = 48_000u32;
        let tone: Vec<f32> = (0..rate as usize * 3)
            .flat_map(|i| {
                let t = i as f64 / f64::from(rate);
                [(t * 220.0 * std::f64::consts::TAU).sin() as f32 * 0.5; 2]
            })
            .collect();
        for (speed, shift, together, want_hz) in [
            (1.5, 1.0, false, 220.0),
            (0.7, 1.0, false, 220.0),
            (1.0, 1.5, false, 330.0),
            (1.25, 0.8, false, 176.0),
            (2.0, 9.0, true, 440.0),
        ] {
            let mut s = Stretcher::new(rate, speed, shift, together);
            let mut out = Vec::new();
            for c in tone.chunks(6_000) {
                s.push(c, &mut out);
            }
            s.push(&vec![0.0; s.flush_len() * 2], &mut out);
            let want = (tone.len() as f64 / speed) as usize;
            assert!(
                out.len() >= want,
                "{speed}/{shift}: all the audio comes out"
            );
            let hz = pitch(&out[..want / 2 * 2], f64::from(rate));
            assert!(
                (hz - want_hz).abs() < want_hz * 0.02,
                "{speed}/{shift}: {hz}"
            );
            // No clicks: neighbouring samples never jump.
            let jump = out[..want]
                .chunks_exact(2)
                .map(|f| f[0])
                .collect::<Vec<_>>()
                .windows(2)
                .fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
            assert!(jump < 0.06, "{speed}/{shift}: {jump}");
        }
    }
}
