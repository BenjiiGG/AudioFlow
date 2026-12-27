//! The last seconds of one channel, kept in memory.
//!
//! One buffer per channel serves everything that needs recent audio: the
//! seconds before a rule starts, the replay buffer and the running sessions.
//! Positions are frames of the recorder's timeline, shared by all channels.

use crate::wav::to_i16;

#[derive(Debug)]
pub struct History {
    /// Interleaved stereo ring. Zeroed pages are only committed when used.
    data: Vec<i16>,
    cap: u64,
    /// `[from, end)` is available.
    from: u64,
    end: u64,
    empty: bool,
}

impl History {
    pub fn new(frames: usize) -> Self {
        let cap = frames.max(1);
        Self {
            data: vec![0; cap * 2],
            cap: cap as u64,
            from: 0,
            end: 0,
            empty: true,
        }
    }

    pub fn capacity(&self) -> usize {
        self.cap as usize
    }

    pub fn bytes(&self) -> usize {
        self.data.len() * 2
    }

    /// First and last+1 frame held, or `None` before the first audio.
    pub fn range(&self) -> Option<(u64, u64)> {
        (!self.empty).then_some((self.from, self.end))
    }

    /// Changes the capacity keeping the most recent audio.
    pub fn resize(&mut self, frames: usize) {
        if frames.max(1) as u64 == self.cap {
            return;
        }
        let mut n = Self::new(frames);
        if let Some((a, b)) = self.range() {
            let a = a.max(b.saturating_sub(n.cap));
            let mut v = Vec::new();
            self.read(a, b, &mut v);
            n.empty = false;
            n.from = a;
            n.end = a;
            n.put(&v);
        }
        *self = n;
    }

    /// Forgets everything held, overwriting it.
    pub fn clear(&mut self) {
        self.data.fill(0);
        self.from = self.end;
    }

    fn put(&mut self, samples: &[i16]) {
        for f in samples.chunks_exact(2) {
            let i = ((self.end % self.cap) * 2) as usize;
            self.data[i..i + 2].copy_from_slice(f);
            self.end += 1;
        }
        self.from = self.from.max(self.end.saturating_sub(self.cap));
    }

    /// Appends interleaved stereo starting at frame `at`. A gap is silence.
    pub fn append(&mut self, at: u64, samples: &[f32]) {
        let mut v: Vec<i16> = samples.iter().map(|s| to_i16(*s)).collect();
        if self.empty || at > self.end + self.cap {
            self.empty = false;
            self.from = at;
            self.end = at;
        }
        if at > self.end {
            let gap = vec![0i16; ((at - self.end) * 2) as usize];
            self.put(&gap);
        } else {
            let known = (((self.end - at) * 2) as usize).min(v.len());
            v.drain(..known);
        }
        self.put(&v);
    }

    /// Appends `[a, b)` to `out`; what is not held reads as silence.
    pub fn read(&self, a: u64, b: u64, out: &mut Vec<i16>) {
        out.reserve(((b.saturating_sub(a)) * 2) as usize);
        for f in a..b {
            if !self.empty && f >= self.from && f < self.end {
                let i = ((f % self.cap) * 2) as usize;
                out.extend_from_slice(&self.data[i..i + 2]);
            } else {
                out.extend_from_slice(&[0, 0]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: u64, n: u64) -> Vec<f32> {
        (from..from + n)
            .flat_map(|i| [i as f32 / 32_767.0; 2])
            .collect()
    }

    #[test]
    fn keeps_the_latest_audio_before_and_after_wrapping() {
        let mut h = History::new(100);
        assert_eq!(h.range(), None);
        h.append(1_000, &ramp(1_000, 40));
        assert_eq!(h.range(), Some((1_000, 1_040)), "half full");
        h.append(1_040, &ramp(1_040, 100));
        assert_eq!(h.range(), Some((1_040, 1_140)), "over capacity");
        let mut v = Vec::new();
        h.read(1_035, 1_045, &mut v);
        let left: Vec<i16> = v.iter().step_by(2).copied().collect();
        assert_eq!(left[..5], [0; 5], "overwritten audio is not returned");
        assert!((left[5] - 1_040).abs() <= 1 && (left[9] - 1_044).abs() <= 1);

        // Overlap is ignored, gaps are silence, capacity changes keep the end.
        h.append(1_130, &ramp(1_130, 20));
        assert_eq!(h.range(), Some((1_050, 1_150)));
        h.append(1_160, &ramp(1_160, 5));
        v.clear();
        h.read(1_149, 1_161, &mut v);
        assert!(v[0] > 1_100 && v[2] == 0 && v[20] == 0 && v[22] > 1_100);
        h.resize(10);
        assert_eq!(h.range(), Some((1_155, 1_165)));
        h.resize(50);
        assert_eq!(h.range(), Some((1_155, 1_165)));
        h.clear();
        assert_eq!(h.range(), Some((1_165, 1_165)));
        assert!(h.data.iter().all(|s| *s == 0));
        h.append(1_165, &ramp(1_165, 5));
        assert_eq!(h.range(), Some((1_165, 1_170)));
    }
}
