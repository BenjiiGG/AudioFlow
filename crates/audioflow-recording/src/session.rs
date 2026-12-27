//! Recorded sessions on disk: a folder with one WAV per track and a
//! `sesion.json` manifest.

use audioflow_i18n::tr;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::wav::WavReader;

pub const MANIFEST: &str = "sesion.json";

fn one() -> u16 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackInfo {
    pub name: String,
    pub file: String,
    /// Where the track starts on the session timeline (frames).
    pub offset_frames: u64,
    pub frames: u64,
    #[serde(default = "one")]
    pub channels: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SessionKind {
    #[default]
    Manual,
    Rule,
    Replay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub frame: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// Human label, e.g. "2026-12-08 21-30-05 - Discord".
    pub label: String,
    pub started_unix: u64,
    pub sample_rate: u32,
    pub tracks: Vec<TrackInfo>,
    pub finished: bool,
    #[serde(default)]
    pub kind: SessionKind,
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Never deleted to make room.
    #[serde(default)]
    pub keep: bool,
}

impl Manifest {
    /// Length of the session timeline in frames.
    pub fn frames(&self) -> u64 {
        self.tracks
            .iter()
            .map(|t| t.offset_frames + t.frames)
            .max()
            .unwrap_or(0)
    }

    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / self.sample_rate.max(1) as f64
    }
}

pub fn file_safe(name: &str) -> String {
    let s: String = name
        .chars()
        .take(80)
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        tr!("pista").into()
    } else {
        s
    }
}

pub(crate) fn save_manifest(dir: &Path, m: &Manifest) -> std::io::Result<()> {
    let tmp = dir.join("sesion.json.tmp");
    let json = serde_json::to_vec_pretty(m).map_err(std::io::Error::other)?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, dir.join(MANIFEST))
}

/// A recorded session on disk.
#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub bytes: u64,
}

impl SessionInfo {
    pub fn open(dir: &Path) -> Option<Self> {
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()?;
        // Track files never point outside the session folder.
        let safe = |t: &TrackInfo| Path::new(&t.file).file_name() == Some(t.file.as_ref());
        manifest.tracks.iter().all(safe).then(|| Self {
            bytes: dir_size(dir),
            dir: dir.to_path_buf(),
            manifest,
        })
    }

    /// Changes the manifest of a finished session (markers, name, keep).
    pub fn update(&mut self, f: impl FnOnce(&mut Manifest)) -> std::io::Result<()> {
        f(&mut self.manifest);
        save_manifest(&self.dir, &self.manifest)
    }
}

fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Sessions under `root`, newest first.
pub fn list_sessions(root: &Path) -> Vec<SessionInfo> {
    let mut v: Vec<SessionInfo> = fs::read_dir(root)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .filter_map(|dir| SessionInfo::open(&dir))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|s| std::cmp::Reverse(s.manifest.started_unix));
    v
}

/// Deletes a session folder (only if it contains a manifest, as a guard).
pub fn delete_session(dir: &Path) -> std::io::Result<()> {
    if !dir.join(MANIFEST).is_file() {
        return Err(std::io::Error::other(tr!("no es una carpeta de grabación")));
    }
    fs::remove_dir_all(dir)
}

/// Deletes the oldest sessions until the total size fits `max_bytes`. Sessions
/// in `keep` (the ones being recorded) or marked to be kept are never deleted.
pub fn enforce_budget(root: &Path, max_bytes: u64, keep: &[PathBuf]) -> Vec<PathBuf> {
    let mut sessions = list_sessions(root);
    let mut total: u64 = sessions.iter().map(|s| s.bytes).sum();
    let mut removed = Vec::new();
    while total > max_bytes {
        let Some(pos) = sessions
            .iter()
            .rposition(|s| !s.manifest.keep && !keep.contains(&s.dir))
        else {
            break;
        };
        let s = sessions.remove(pos);
        if delete_session(&s.dir).is_ok() {
            total = total.saturating_sub(s.bytes);
            removed.push(s.dir);
        } else {
            break;
        }
    }
    removed
}

/// Mixes the selected tracks over `[start, end)` frames of the session timeline
/// as interleaved stereo.
pub fn mix_range(session: &SessionInfo, enabled: &[bool], start: u64, end: u64) -> Vec<f32> {
    let len = end.saturating_sub(start) as usize;
    let mut out = vec![0f32; len * 2];
    for (i, t) in session.manifest.tracks.iter().enumerate() {
        let a = start.max(t.offset_frames);
        let b = end.min(t.offset_frames + t.frames);
        if a >= b || !enabled.get(i).copied().unwrap_or(false) {
            continue;
        }
        let audio = WavReader::open_recording(&session.dir.join(&t.file))
            .and_then(|mut r| r.read_stereo(a - t.offset_frames, (b - a) as usize));
        if let Ok(s) = audio {
            let dst = (a - start) as usize * 2;
            for (o, v) in out[dst..].iter_mut().zip(s) {
                *o += v;
            }
        }
    }
    for s in out.iter_mut() {
        *s = s.clamp(-1.0, 1.0);
    }
    out
}
