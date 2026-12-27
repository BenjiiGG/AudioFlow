//! Audio files the editor reads from.

use audioflow_i18n::trf;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};

use audioflow_recording::WavReader;

use crate::peaks::{Peaks, BASE};
use crate::Error;

/// A WAV file. Several documents, undo steps and threads share it; nobody
/// writes to it.
#[derive(Debug)]
pub struct Source {
    pub path: PathBuf,
    pub rate: u32,
    pub frames: u64,
    /// 1 if left and right are the same.
    pub channels: u16,
    pub peaks: Peaks,
    /// Created by the editor: deleted when nobody uses it any more.
    temporary: bool,
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Source {
    /// Opens a WAV file and starts analysing it in the background. It may still
    /// be growing (a recording in progress): what it has now is used.
    pub fn open(path: &Path) -> Result<Arc<Self>, Error> {
        let r = WavReader::open_recording(path).map_err(|e| e.to_string())?;
        let s = Arc::new(Self {
            path: path.into(),
            rate: r.rate,
            frames: r.frames,
            channels: r.channels,
            peaks: Peaks::default(),
            temporary: false,
        });
        let weak = Arc::downgrade(&s);
        std::thread::Builder::new()
            .name("audioflow-peaks".into())
            .spawn(move || analyse(r, &weak))
            .map_err(|e| e.to_string())?;
        Ok(s)
    }

    /// A file written by the editor itself, whose peaks are already known.
    pub(crate) fn temporary(
        path: PathBuf,
        rate: u32,
        frames: u64,
        channels: u16,
        peaks: Peaks,
    ) -> Arc<Self> {
        peaks.finish();
        Arc::new(Self {
            path,
            rate,
            frames,
            channels,
            peaks,
            temporary: true,
        })
    }

    pub(crate) fn reader(&self) -> Result<WavReader, Error> {
        WavReader::open_recording(&self.path)
            .map_err(|e| trf!("no se puede leer {}: {e}", self.path.display()))
    }
}

/// Stops by itself when the source is no longer used.
fn analyse(mut r: WavReader, source: &Weak<Source>) {
    let chunk = BASE * 256;
    let mut at = 0;
    loop {
        let Some(s) = source.upgrade() else { return };
        if at >= s.frames {
            s.peaks.finish();
            return;
        }
        let n = chunk.min(s.frames - at);
        match r.read_stereo(at, n as usize) {
            Ok(v) if !v.is_empty() => s.peaks.push(&v),
            _ => {
                s.peaks.finish();
                return;
            }
        }
        at += n;
    }
}

const TEMP: &str = "AudioFlow editor";

/// A new file for intermediate audio.
pub fn temp_path() -> Result<PathBuf, Error> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(TEMP);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Ok(dir.join(format!("{}-{n}.wav", std::process::id())))
}

/// Deletes intermediate audio left by a run that did not close well. Only files
/// from other days, in case another copy of AudioFlow is using its own.
pub fn clean_temp_files() {
    let old = |e: &std::fs::DirEntry| {
        let age = e.metadata().and_then(|m| m.modified()).ok();
        age.and_then(|t| t.elapsed().ok())
            .is_some_and(|a| a.as_secs() > 86_400)
    };
    let own = format!("{}-", std::process::id());
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir().join(TEMP)) else {
        return;
    };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name
            .strip_suffix(".wav")
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit() || c == '-'));
        if ours && !name.starts_with(&own) && old(&e) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
