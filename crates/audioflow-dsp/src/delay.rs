//! Fixed-length stereo delay line (allocated once, used for per-send delay).

#[derive(Debug, Clone)]
pub struct DelayLine {
    buf: Vec<f32>,
    pos: usize,
}

impl DelayLine {
    /// `frames == 0` yields a pass-through line that never allocates.
    pub fn new(frames: usize) -> Self {
        Self {
            buf: vec![0.0; frames * 2],
            pos: 0,
        }
    }

    pub fn len_frames(&self) -> usize {
        self.buf.len() / 2
    }

    #[inline]
    pub fn process(&mut self, block: &mut [f32]) {
        if self.buf.is_empty() {
            return;
        }
        let len = self.buf.len();
        for s in block.iter_mut() {
            std::mem::swap(&mut self.buf[self.pos], s);
            self.pos += 1;
            if self.pos == len {
                self.pos = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulse_is_delayed_by_exact_frames() {
        let mut d = DelayLine::new(3);
        let mut b = vec![0.0f32; 16];
        b[0] = 1.0;
        b[1] = -1.0;
        d.process(&mut b);
        assert_eq!(&b[6..8], &[1.0, -1.0]);
        assert!(b[..6].iter().all(|s| *s == 0.0));
    }
}
