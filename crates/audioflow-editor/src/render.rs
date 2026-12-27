//! Turns a document into audio.

use audioflow_i18n::trf;
use std::collections::HashMap;
use std::sync::Arc;

use audioflow_recording::WavReader;

use crate::doc::{Doc, Track};
use crate::Error;

/// Reads any part of a document. Each thread uses its own.
pub struct Mixer {
    doc: Arc<Doc>,
    /// One open file per source.
    readers: HashMap<usize, WavReader>,
}

impl Mixer {
    pub fn new(doc: Arc<Doc>) -> Self {
        Self {
            doc,
            readers: HashMap::new(),
        }
    }

    pub fn doc(&self) -> &Arc<Doc> {
        &self.doc
    }

    /// Adds `[start, start + out.len() / 2)` of a track to `out` (stereo).
    pub fn add_track(&mut self, track: usize, start: u64, out: &mut [f32]) -> Result<(), Error> {
        let doc = self.doc.clone();
        match doc.tracks.get(track) {
            Some(t) => self.add(t, start, out),
            None => Ok(()),
        }
    }

    fn add(&mut self, t: &Track, start: u64, out: &mut [f32]) -> Result<(), Error> {
        let end = start + out.len() as u64 / 2;
        let mut at = 0;
        for s in &t.segments {
            let (from, to) = (at, at + s.len);
            at = to;
            if to <= start {
                continue;
            }
            if from >= end {
                break;
            }
            let Some(src) = &s.source else { continue };
            let (a, b) = (start.max(from) - from, end.min(to) - from);
            let r = s.source_range(a, b);
            let key = Arc::as_ptr(src) as usize;
            let reader = match self.readers.entry(key) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(src.reader()?),
            };
            let audio = reader
                .read_stereo(r.start, (r.end - r.start) as usize)
                .map_err(|e| trf!("no se puede leer {}: {e}", src.path.display()))?;
            let n = (b - a) as usize;
            let dst = (from + a - start) as usize;
            let flat = s.ramps.is_empty();
            for i in 0..n {
                let k = if s.reversed { n - 1 - i } else { i } * 2;
                let Some(f) = audio.get(k..k + 2) else {
                    continue;
                };
                let g = if flat {
                    s.gain
                } else {
                    s.gain_at(a + i as u64)
                };
                out[(dst + i) * 2] += f[0] * g;
                out[(dst + i) * 2 + 1] += f[1] * g;
            }
        }
        Ok(())
    }

    /// Stereo mix of the tracks that are not muted. May exceed 0 dBFS.
    pub fn mix(&mut self, start: u64, frames: usize) -> Result<Vec<f32>, Error> {
        let doc = self.doc.clone();
        let frames = frames.min(doc.len().saturating_sub(start) as usize);
        let mut out = vec![0.0; frames * 2];
        for t in doc.tracks.iter().filter(|t| !t.muted) {
            self.add(t, start, &mut out)?;
        }
        Ok(out)
    }
}

/// Position closest to `pos`, at most `reach` frames away, where the mix crosses
/// zero: cutting there does not click.
pub fn nearest_zero(mixer: &mut Mixer, pos: u64, reach: u64) -> u64 {
    let from = pos.saturating_sub(reach);
    let Ok(v) = mixer.mix(from, (pos - from + reach + 1) as usize) else {
        return pos;
    };
    let mono: Vec<f32> = v.chunks_exact(2).map(|f| f[0] + f[1]).collect();
    mono.windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] == 0.0 || (w[0] < 0.0) != (w[1] < 0.0))
        .map(|(i, w)| from + i as u64 + u64::from(w[1].abs() < w[0].abs()))
        .min_by_key(|p| p.abs_diff(pos))
        .unwrap_or(pos)
}
