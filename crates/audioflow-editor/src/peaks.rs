//! Multi-level peaks of a source, for drawing any zoom level quickly.

use std::sync::RwLock;

/// Frames per entry of the finest level.
pub const BASE: u64 = 256;
/// Entries of a level per entry of the next one.
const STEP: u64 = 16;
const LEVELS: usize = 3;

/// Lowest and highest sample, left and right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Default for Peak {
    fn default() -> Self {
        Self {
            min: [0.0; 2],
            max: [0.0; 2],
        }
    }
}

impl Peak {
    pub fn add(&mut self, f: [f32; 2]) {
        for (c, v) in f.into_iter().enumerate() {
            self.min[c] = self.min[c].min(v);
            self.max[c] = self.max[c].max(v);
        }
    }

    pub fn merge(&mut self, o: &Peak) {
        self.add(o.min);
        self.add(o.max);
    }

    pub fn scaled(mut self, g: f32) -> Self {
        for c in 0..2 {
            self.min[c] *= g;
            self.max[c] *= g;
        }
        self
    }

    /// Largest absolute value.
    pub fn abs(&self) -> f32 {
        self.max[0]
            .max(self.max[1])
            .max(-self.min[0])
            .max(-self.min[1])
    }
}

#[derive(Debug, Default)]
struct State {
    levels: [Vec<Peak>; LEVELS],
    frames: u64,
    done: bool,
}

/// Filled from one thread while others draw what is ready.
#[derive(Debug, Default)]
pub struct Peaks(RwLock<State>);

impl Peaks {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.0.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Adds interleaved stereo. Every call but the last has to be a multiple of
    /// [`BASE`] frames long.
    pub fn push(&self, stereo: &[f32]) {
        let mut fresh: Vec<Peak> = Vec::with_capacity(stereo.len() / (BASE as usize * 2) + 1);
        for block in stereo.chunks(BASE as usize * 2) {
            let mut p = Peak::default();
            for f in block.chunks_exact(2) {
                p.add([f[0], f[1]]);
            }
            fresh.push(p);
        }
        let mut s = self.0.write().unwrap_or_else(|p| p.into_inner());
        s.frames += stereo.len() as u64 / 2;
        let mut at = s.levels[0].len();
        s.levels[0].extend(fresh);
        for l in 1..LEVELS {
            let (low, high) = s.levels.split_at_mut(l);
            let (low, high) = (&low[l - 1], &mut high[0]);
            let first = at / STEP as usize;
            high.truncate(first);
            for c in low[first * STEP as usize..].chunks(STEP as usize) {
                let mut p = Peak::default();
                c.iter().for_each(|x| p.merge(x));
                high.push(p);
            }
            at = first;
        }
    }

    pub fn finish(&self) {
        self.0.write().unwrap_or_else(|p| p.into_inner()).done = true;
    }

    /// Frames already analysed, and whether that is all.
    pub fn progress(&self) -> (u64, bool) {
        let s = self.read();
        (s.frames, s.done)
    }

    /// Peaks of consecutive ranges: `edges[i]..edges[i + 1]`, rounded outwards to
    /// [`BASE`]. What is not analysed yet reads as silence.
    pub fn ranges(&self, edges: &[u64]) -> Vec<Peak> {
        let s = self.read();
        edges
            .windows(2)
            .map(|w| {
                let mut p = Peak::default();
                if w[1] > w[0] {
                    s.add(w[0] / BASE, w[1].div_ceil(BASE), 0, &mut p);
                }
                p
            })
            .collect()
    }
}

impl State {
    /// Merges entries `[a, b)` of `level`, using the next one for the middle.
    fn add(&self, a: u64, b: u64, level: usize, p: &mut Peak) {
        let v = &self.levels[level];
        let b = b.min(v.len() as u64);
        if a >= b {
            return;
        }
        let (ca, cb) = (a.div_ceil(STEP), b / STEP);
        let mut flat = |a: u64, b: u64| {
            v[a as usize..b as usize].iter().for_each(|x| p.merge(x));
        };
        if level + 1 < LEVELS && ca < cb {
            flat(a, ca * STEP);
            flat(cb * STEP, b);
            self.add(ca, cb, level + 1, p);
        } else {
            flat(a, b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_agrees_with_the_samples() {
        let n = 300_000usize;
        let wave: Vec<f32> = (0..n)
            .flat_map(|i| {
                let v = ((i * 7_919) % 2_003) as f32 / 2_003.0 - 0.5;
                [v, -v * 0.5]
            })
            .collect();
        let p = Peaks::default();
        // Uneven blocks, as they come from a file being read.
        let mut at = 0;
        for k in [1usize, 300, 5, 64, 800] {
            let end = at + k * BASE as usize * 2;
            p.push(&wave[at..end]);
            at = end;
        }
        p.push(&wave[at..]);
        p.finish();
        assert_eq!(p.progress(), (n as u64, true));
        for (a, b) in [
            (0, n as u64),
            (256, 512),
            (10_000 / 256 * 256, 290_048),
            (4_096, 8_192),
            (3_840, 70_144),
        ] {
            let b = b.min(n as u64);
            let mut want = Peak::default();
            for f in wave[a as usize * 2..b as usize * 2].chunks_exact(2) {
                want.add([f[0], f[1]]);
            }
            assert_eq!(p.ranges(&[a, b]), [want], "{a}..{b}");
        }
        assert_eq!(p.ranges(&[n as u64 + 999, n as u64 + 9_999])[0].abs(), 0.0);
    }
}
