//! Playing sounds ("voices") and the mixer that sums them.

use audioflow_i18n::trf;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use audioflow_dsp::db_to_gain;
use rtrb::{Consumer, RingBuffer};

use crate::decode::{Decoder, OUT_RATE};

pub type VoiceId = u64;

enum Source {
    /// Preloaded, decoded audio (short sounds: lowest latency).
    Buffer {
        data: Arc<Vec<f32>>,
        pos: usize,
        start: usize,
        end: usize,
    },
    /// Long files: a decoder thread fills a bounded ring.
    Stream {
        cons: Consumer<f32>,
        done: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    },
}

pub struct Voice {
    pub id: VoiceId,
    pub sound_id: u32,
    source: Source,
    gain: f32,
    looped: bool,
    fade_in: u32,
    fade_out: u32,
    played: u64,
    /// Frames of fade-out remaining after a stop request (None = not stopping).
    stopping: Option<u32>,
    finished: bool,
}

impl Drop for Voice {
    fn drop(&mut self) {
        if let Source::Stream { stop, .. } = &self.source {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

pub struct VoiceParams {
    pub sound_id: u32,
    pub volume_db: f32,
    pub looped: bool,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
    pub start_s: f32,
    pub end_s: f32,
}

fn ms_to_frames(ms: f32) -> u32 {
    (ms.max(0.0) * 0.001 * OUT_RATE as f32) as u32
}

impl Voice {
    pub fn from_buffer(id: VoiceId, data: Arc<Vec<f32>>, p: &VoiceParams) -> Self {
        let total = data.len() / 2;
        let start = ((p.start_s.max(0.0) * OUT_RATE as f32) as usize).min(total);
        let end = if p.end_s > p.start_s {
            ((p.end_s * OUT_RATE as f32) as usize).min(total)
        } else {
            total
        };
        Self::new(
            id,
            Source::Buffer {
                data,
                pos: start,
                start,
                end: end.max(start),
            },
            p,
        )
    }

    /// Spawns a decoder thread streaming `path` into a ~2 s ring.
    pub fn streamed(id: VoiceId, path: PathBuf, p: &VoiceParams) -> Self {
        let (mut prod, cons) = RingBuffer::<f32>::new(OUT_RATE as usize * 2 * 2);
        let done = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (d2, s2, looped) = (done.clone(), stop.clone(), p.looped);
        let skip = (p.start_s.max(0.0) * OUT_RATE as f32) as usize;
        let limit = if p.end_s > p.start_s {
            Some(((p.end_s - p.start_s) * OUT_RATE as f32) as usize)
        } else {
            None
        };
        let spawned = std::thread::Builder::new()
            .name("audioflow-decoder".into())
            .spawn(move || {
                let mut chunk = vec![0.0f32; 4096];
                'files: loop {
                    let mut dec = match Decoder::open(&path) {
                        Ok(d) => d,
                        Err(e) => {
                            tracing::warn!(
                                "{}",
                                trf!("no se pudo reproducir {}: {e}", path.display())
                            );
                            break;
                        }
                    };
                    let mut to_skip = skip;
                    let mut emitted = 0usize;
                    loop {
                        if s2.load(Ordering::Relaxed) {
                            break 'files;
                        }
                        let n = dec.read(&mut chunk);
                        if n == 0 {
                            break;
                        }
                        let mut slice = &chunk[..n * 2];
                        if to_skip > 0 {
                            let s = to_skip.min(n);
                            to_skip -= s;
                            slice = &slice[s * 2..];
                        }
                        if let Some(l) = limit {
                            let left = l.saturating_sub(emitted);
                            if slice.len() / 2 > left {
                                slice = &slice[..left * 2];
                            }
                        }
                        emitted += slice.len() / 2;
                        while !slice.is_empty() {
                            if s2.load(Ordering::Relaxed) {
                                break 'files;
                            }
                            let (_, rest) = prod.push_partial_slice(slice);
                            slice = rest;
                            if !slice.is_empty() {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                        }
                        if limit.is_some_and(|l| emitted >= l) {
                            break;
                        }
                    }
                    if !looped {
                        break;
                    }
                }
                d2.store(true, Ordering::Relaxed);
            });
        if spawned.is_err() {
            done.store(true, Ordering::Relaxed);
        }
        Self::new(id, Source::Stream { cons, done, stop }, p)
    }

    fn new(id: VoiceId, source: Source, p: &VoiceParams) -> Self {
        Self {
            id,
            sound_id: p.sound_id,
            source,
            gain: db_to_gain(p.volume_db),
            looped: p.looped,
            fade_in: ms_to_frames(p.fade_in_ms),
            fade_out: ms_to_frames(p.fade_out_ms).max(64),
            played: 0,
            stopping: None,
            finished: false,
        }
    }

    pub fn stop(&mut self) {
        if self.stopping.is_none() {
            self.stopping = Some(self.fade_out);
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn played_frames(&self) -> u64 {
        self.played
    }

    /// Adds this voice into `out` (stereo, OUT_RATE).
    fn mix_into(&mut self, out: &mut [f32], master: f32) {
        let frames = out.len() / 2;
        for f in 0..frames {
            let (l, r) = match &mut self.source {
                Source::Buffer {
                    data,
                    pos,
                    start,
                    end,
                } => {
                    if *pos >= *end {
                        if self.looped && *end > *start {
                            *pos = *start;
                        } else {
                            self.finished = true;
                            return;
                        }
                    }
                    let s = (data[*pos * 2], data[*pos * 2 + 1]);
                    *pos += 1;
                    s
                }
                Source::Stream { cons, done, .. } => match (cons.pop(), cons.pop()) {
                    (Ok(l), Ok(r)) => (l, r),
                    _ => {
                        if done.load(Ordering::Relaxed) {
                            self.finished = true;
                            return;
                        }
                        (0.0, 0.0) // decoder briefly behind: insert silence
                    }
                },
            };
            let mut g = self.gain * master;
            if self.fade_in > 0 && self.played < self.fade_in as u64 {
                g *= self.played as f32 / self.fade_in as f32;
            }
            if let Some(left) = self.stopping.as_mut() {
                if *left == 0 {
                    self.finished = true;
                    return;
                }
                g *= *left as f32 / self.fade_out as f32;
                *left -= 1;
            }
            out[f * 2] += l * g;
            out[f * 2 + 1] += r * g;
            self.played += 1;
        }
    }
}

/// Sums active voices. Lives behind a mutex shared with the UI; the internal
/// source thread locks it once per 10 ms period.
pub struct VoiceMixer {
    voices: Vec<Voice>,
    pub max_voices: usize,
    pub master_db: f32,
    pub paused: bool,
    next_id: VoiceId,
}

impl Default for VoiceMixer {
    fn default() -> Self {
        Self {
            voices: Vec::new(),
            max_voices: 16,
            master_db: 0.0,
            paused: false,
            next_id: 1,
        }
    }
}

impl VoiceMixer {
    pub fn with_max_voices(max_voices: usize) -> Self {
        Self {
            max_voices,
            ..Self::default()
        }
    }

    pub fn alloc_id(&mut self) -> VoiceId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn add(&mut self, v: Voice) {
        // Enforce the simultaneous limit by fading out the oldest voices.
        let active = self.voices.iter().filter(|v| v.stopping.is_none()).count();
        if active >= self.max_voices.max(1) {
            if let Some(old) = self.voices.iter_mut().find(|v| v.stopping.is_none()) {
                old.stop();
            }
        }
        self.voices.push(v);
    }

    pub fn stop_all(&mut self) {
        self.voices.iter_mut().for_each(Voice::stop);
    }

    pub fn stop_sound(&mut self, sound_id: u32) {
        self.voices
            .iter_mut()
            .filter(|v| v.sound_id == sound_id)
            .for_each(Voice::stop);
    }

    pub fn is_playing(&self, sound_id: u32) -> bool {
        self.voices
            .iter()
            .any(|v| v.sound_id == sound_id && v.stopping.is_none() && !v.finished)
    }

    pub fn voice(&self, id: VoiceId) -> Option<&Voice> {
        self.voices.iter().find(|v| v.id == id)
    }

    pub fn voice_mut(&mut self, id: VoiceId) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.id == id)
    }

    pub fn active_count(&self) -> usize {
        self.voices.len()
    }

    /// Mixes one period. Finished voices are removed (their decoder threads are
    /// told to stop; buffers are freed here, which is fine: this is not the
    /// engine's real-time thread).
    pub fn mix(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if self.paused {
            return;
        }
        let master = db_to_gain(self.master_db);
        for v in self.voices.iter_mut() {
            v.mix_into(out, master);
        }
        self.voices.retain(|v| !v.finished);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> VoiceParams {
        VoiceParams {
            sound_id: 1,
            volume_db: 0.0,
            looped: false,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
            start_s: 0.0,
            end_s: 0.0,
        }
    }

    #[test]
    fn buffer_voice_plays_once_and_finishes() {
        let mut m = VoiceMixer::default();
        let data = Arc::new(vec![0.5f32; 100 * 2]);
        let id = m.alloc_id();
        m.add(Voice::from_buffer(id, data, &params()));
        let mut out = vec![0.0; 160];
        m.mix(&mut out);
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6));
        m.mix(&mut out);
        assert!((out[0] - 0.5).abs() < 1e-6 && out[159] == 0.0);
        assert_eq!(m.active_count(), 0);
    }

    #[test]
    fn simultaneous_voices_sum_and_limit_is_enforced() {
        let mut m = VoiceMixer {
            max_voices: 2,
            ..VoiceMixer::default()
        };
        let data = Arc::new(vec![0.25f32; 48_000 * 2]);
        for _ in 0..2 {
            let id = m.alloc_id();
            m.add(Voice::from_buffer(id, data.clone(), &params()));
        }
        let mut out = vec![0.0; 64];
        m.mix(&mut out);
        assert!((out[10] - 0.5).abs() < 1e-6);
        let id = m.alloc_id();
        m.add(Voice::from_buffer(id, data, &params()));
        // Oldest is fading out (fade_out min 64 frames) and then removed.
        let mut long = vec![0.0; 4096];
        m.mix(&mut long);
        assert_eq!(m.active_count(), 2);
    }

    #[test]
    fn trim_and_loop_work_on_buffers() {
        let mut m = VoiceMixer::default();
        let data: Vec<f32> = (0..48_000).flat_map(|i| [i as f32, i as f32]).collect();
        let p = VoiceParams {
            start_s: 0.5,
            end_s: 0.5 + 10.0 / 48_000.0,
            looped: true,
            ..params()
        };
        let id = m.alloc_id();
        m.add(Voice::from_buffer(id, Arc::new(data), &p));
        let mut out = vec![0.0; 40];
        m.mix(&mut out);
        assert_eq!(out[0], 24_000.0);
        assert_eq!(out[2 * 10], 24_000.0, "loops back to trimmed start");
    }

    #[test]
    fn stop_fades_out_then_removes() {
        let mut m = VoiceMixer::default();
        let id = m.alloc_id();
        m.add(Voice::from_buffer(
            id,
            Arc::new(vec![1.0; 48_000 * 2]),
            &VoiceParams {
                fade_out_ms: 10.0,
                ..params()
            },
        ));
        m.stop_sound(1);
        let mut out = vec![0.0; 960 * 2];
        m.mix(&mut out);
        assert!(out[0] > 0.9 && out[0] <= 1.0);
        assert!(out[478 * 2] < 0.02);
        assert_eq!(m.active_count(), 0);
    }
}
