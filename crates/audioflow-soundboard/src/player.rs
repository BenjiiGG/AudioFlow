//! Playlist media player built on the voice mixer. Advancing to the next track
//! happens in the source thread, so it keeps working with the window minimized.

use std::path::PathBuf;

use audioflow_config::RepeatMode;

use crate::decode::{Decoder, OUT_RATE};
use crate::voice::{Voice, VoiceId, VoiceMixer, VoiceParams};

pub struct PlayerState {
    pub mixer: VoiceMixer,
    pub playlist: Vec<PathBuf>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub fade_ms: f32,
    current: Option<(usize, VoiceId)>,
    duration_s: Option<f64>,
    rng: u64,
    pub last_error: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9);
        Self {
            mixer: VoiceMixer::with_max_voices(4),
            playlist: Vec::new(),
            shuffle: false,
            repeat: RepeatMode::All,
            fade_ms: 800.0,
            current: None,
            duration_s: None,
            rng: seed | 1,
            last_error: None,
        }
    }
}

impl PlayerState {
    fn rand(&mut self, n: usize) -> usize {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) % n.max(1) as u64) as usize
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current.map(|c| c.0)
    }

    pub fn is_playing(&self) -> bool {
        self.current.is_some() && !self.mixer.paused
    }

    /// (position, duration) in seconds.
    pub fn position(&self) -> Option<(f64, Option<f64>)> {
        let (_, vid) = self.current?;
        let v = self.mixer.voice(vid)?;
        Some((v.played_frames() as f64 / OUT_RATE as f64, self.duration_s))
    }

    pub fn play_index(&mut self, i: usize) {
        let Some(path) = self.playlist.get(i).cloned() else {
            return;
        };
        if let Some((_, old)) = self.current.take() {
            if let Some(v) = self.mixer.voice_mut(old) {
                v.stop(); // fades out with the track fade: crossfade on manual skips
            }
        }
        self.duration_s = Decoder::open(&path).ok().and_then(|d| d.duration_s);
        match Decoder::open(&path) {
            Ok(_) => self.last_error = None,
            Err(e) => {
                self.last_error = Some(format!("{}: {e}", path.display()));
                return;
            }
        }
        let id = self.mixer.alloc_id();
        let p = VoiceParams {
            sound_id: 0,
            volume_db: 0.0,
            looped: false,
            fade_in_ms: self.fade_ms,
            fade_out_ms: self.fade_ms,
            start_s: 0.0,
            end_s: 0.0,
        };
        self.mixer.add(Voice::streamed(id, path, &p));
        self.mixer.paused = false;
        self.current = Some((i, id));
    }

    fn next_index(&mut self, manual: bool) -> Option<usize> {
        let n = self.playlist.len();
        if n == 0 {
            return None;
        }
        let cur = self.current.map(|c| c.0);
        if !manual && self.repeat == RepeatMode::One {
            return cur;
        }
        if self.shuffle && n > 1 {
            let mut i = self.rand(n);
            if Some(i) == cur {
                i = (i + 1) % n;
            }
            return Some(i);
        }
        match cur {
            None => Some(0),
            Some(c) if c + 1 < n => Some(c + 1),
            Some(_) if self.repeat == RepeatMode::Off && !manual => None,
            Some(_) => Some(0),
        }
    }

    pub fn next(&mut self) {
        if let Some(i) = self.next_index(true) {
            self.play_index(i);
        }
    }

    pub fn prev(&mut self) {
        let n = self.playlist.len();
        if n == 0 {
            return;
        }
        // Like most players: restart the track if more than 3 s in.
        if let (Some((i, _)), Some((pos, _))) = (self.current, self.position()) {
            if pos > 3.0 {
                self.play_index(i);
                return;
            }
            self.play_index((i + n - 1) % n);
        } else {
            self.play_index(0);
        }
    }

    pub fn stop(&mut self) {
        self.mixer.stop_all();
        self.current = None;
        self.duration_s = None;
    }

    pub fn toggle_pause(&mut self) {
        if self.current.is_none() {
            let start = if self.shuffle {
                self.rand(self.playlist.len())
            } else {
                0
            };
            self.play_index(start);
        } else {
            self.mixer.paused = !self.mixer.paused;
        }
    }

    /// Called by the source thread after each mix: auto-advance.
    pub fn after_mix(&mut self) {
        if let Some((_, vid)) = self.current {
            if self.mixer.voice(vid).is_none() {
                // `current` still names the finished track so next_index can
                // honour repeat/end-of-list correctly.
                match self.next_index(false) {
                    Some(i) => self.play_index(i),
                    None => {
                        self.current = None;
                        self.duration_s = None;
                    }
                }
            }
        }
    }

    /// Removes a playlist entry, keeping the current index consistent.
    pub fn remove(&mut self, i: usize) {
        if i >= self.playlist.len() {
            return;
        }
        self.playlist.remove(i);
        if let Some((c, vid)) = self.current {
            if c == i {
                self.stop();
            } else if c > i {
                self.current = Some((c - 1, vid));
            }
        }
    }
}
