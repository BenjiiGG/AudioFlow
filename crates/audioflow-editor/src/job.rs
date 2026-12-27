//! Long operations on their own thread.

use audioflow_i18n::{tr, trf};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use audioflow_recording::{Depth, SessionInfo, WavReader, WavWriter};
use audioflow_soundboard::decode::{Decoder, OUT_RATE};

use crate::doc::{Clip, Doc, Segment, Track};
use crate::peaks::{Peaks, BASE};
use crate::render::Mixer;
use crate::source::{temp_path, Source};
use crate::stretch::Stretcher;
use crate::Error;

const BLOCK: u64 = BASE * 128;

/// Progress and cancellation, seen from the worker.
#[derive(Debug, Clone, Default)]
pub struct Ctl {
    /// Thousandths.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl Ctl {
    fn step(&self, done: u64, total: u64) -> Result<(), Error> {
        let p = done.min(total) * 1000 / total.max(1);
        self.progress.store(p as u32, Ordering::Relaxed);
        if self.cancel.load(Ordering::Relaxed) {
            return Err(tr!("cancelado").into());
        }
        Ok(())
    }
}

/// A running operation. Dropping it cancels it.
#[derive(Debug)]
pub struct Job<T> {
    ctl: Ctl,
    rx: Receiver<Result<T, Error>>,
}

impl<T: Send + 'static> Job<T> {
    fn spawn(f: impl FnOnce(&Ctl) -> Result<T, Error> + Send + 'static) -> Self {
        let ctl = Ctl::default();
        let (tx, rx) = channel();
        let c = ctl.clone();
        // If the thread cannot start, `tx` is dropped and `poll` reports it.
        let _ = std::thread::Builder::new()
            .name("audioflow-editor".into())
            .spawn(move || {
                let _ = tx.send(f(&c));
            });
        Self { ctl, rx }
    }
}

impl<T> Job<T> {
    pub fn progress(&self) -> f32 {
        self.ctl.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn cancel(&self) {
        self.ctl.cancel.store(true, Ordering::Relaxed);
    }

    /// The result, once.
    pub fn poll(&self) -> Option<Result<T, Error>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(tr!("la operación no se pudo terminar").into()))
            }
        }
    }

    pub fn wait(&self) -> Result<T, Error> {
        self.rx
            .recv()
            .unwrap_or_else(|_| Err(tr!("la operación no se pudo terminar").into()))
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Writes stereo float audio to a temporary file while building its peaks.
struct Bake {
    path: PathBuf,
    writer: WavWriter,
    peaks: Peaks,
    pending: Vec<f32>,
    rate: u32,
    mono: bool,
    done: bool,
}

impl Bake {
    fn new(rate: u32) -> Result<Self, Error> {
        let path = temp_path()?;
        let writer = WavWriter::create_as(&path, rate, 2, Depth::F32).map_err(|e| e.to_string())?;
        Ok(Self {
            path,
            writer,
            peaks: Peaks::default(),
            pending: Vec::new(),
            rate,
            mono: true,
            done: false,
        })
    }

    fn write(&mut self, v: &[f32]) -> Result<(), Error> {
        self.writer.write(v).map_err(|e| e.to_string())?;
        self.mono = self.mono && v.chunks_exact(2).all(|f| f[0] == f[1]);
        self.pending.extend_from_slice(v);
        let whole = self.pending.len() / (BASE as usize * 2) * (BASE as usize * 2);
        self.peaks.push(&self.pending[..whole]);
        self.pending.drain(..whole);
        Ok(())
    }

    fn finish(mut self) -> Result<Arc<Source>, Error> {
        self.peaks.push(&self.pending);
        self.writer.finish().map_err(|e| e.to_string())?;
        self.done = true;
        Ok(Source::temporary(
            self.path.clone(),
            self.rate,
            self.writer.frames(),
            if self.mono { 1 } else { 2 },
            std::mem::take(&mut self.peaks),
        ))
    }
}

impl Drop for Bake {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Opens any supported audio file as a one-track document. WAV files are used
/// as they are; others are converted to a temporary file.
pub fn import(path: &Path) -> Job<Doc> {
    let path = path.to_path_buf();
    Job::spawn(move |ctl| {
        let source = if WavReader::open(&path).is_ok_and(|r| r.channels <= 2) {
            Source::open(&path)?
        } else {
            let mut d = Decoder::open(&path).map_err(|e| e.to_string())?;
            let total = (d.duration_s.unwrap_or(0.0) * f64::from(OUT_RATE)) as u64;
            let mut bake = Bake::new(OUT_RATE)?;
            let mut buf = vec![0f32; BLOCK as usize * 2];
            loop {
                let n = d.read(&mut buf);
                if n == 0 {
                    break;
                }
                bake.write(&buf[..n * 2])?;
                ctl.step(bake.writer.frames(), total.max(1))?;
            }
            bake.finish()?
        };
        if source.frames == 0 {
            return Err(tr!("el archivo no contiene audio").into());
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Doc::new(
            source.rate,
            vec![Track {
                name,
                muted: false,
                segments: vec![Segment::whole(source)],
            }],
        ))
    })
}

impl Doc {
    /// A recorded session, one track per channel. It may still be recording.
    pub fn from_session(s: &SessionInfo) -> Result<Self, Error> {
        let mut tracks = Vec::new();
        for t in &s.manifest.tracks {
            let source = Source::open(&s.dir.join(&t.file))?;
            tracks.push(Track {
                name: t.name.clone(),
                muted: false,
                segments: vec![Segment::silence(t.offset_frames), Segment::whole(source)],
            });
        }
        let mut d = Doc::new(s.manifest.sample_rate, tracks);
        if d.is_empty() {
            return Err(tr!("la grabación todavía no tiene audio").into());
        }
        for m in &s.manifest.markers {
            d.mark(m.frame, m.name.clone());
        }
        Ok(d)
    }
}

/// Highest level of a range of some tracks, each on its own.
pub fn measure_peak(doc: Arc<Doc>, r: Range<u64>, tracks: Vec<usize>) -> Job<f32> {
    Job::spawn(move |ctl| {
        let mut m = Mixer::new(doc);
        let mut peak = 0f32;
        let mut buf = Vec::new();
        for at in r.clone().step_by(BLOCK as usize) {
            for t in &tracks {
                buf.clear();
                buf.resize(BLOCK.min(r.end - at) as usize * 2, 0.0);
                m.add_track(*t, at, &mut buf)?;
                peak = buf.iter().fold(peak, |m, v| m.max(v.abs()));
            }
            ctl.step(at - r.start, r.end - r.start)?;
        }
        Ok(peak)
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SilenceSpec {
    pub threshold_db: f32,
    pub min_s: f64,
    /// Silence left at each side of what sounds.
    pub margin_s: f64,
}

impl Default for SilenceSpec {
    fn default() -> Self {
        Self {
            threshold_db: -45.0,
            min_s: 0.8,
            margin_s: 0.15,
        }
    }
}

/// Ranges where none of the tracks sounds, from the peaks already analysed.
pub fn silences(doc: &Doc, r: Range<u64>, tracks: &[usize], spec: SilenceSpec) -> Vec<Range<u64>> {
    let hop = BASE * 2;
    let mut edges: Vec<u64> = r.clone().step_by(hop as usize).collect();
    edges.push(r.end);
    let mut loud = vec![false; edges.len().saturating_sub(1)];
    let level = 10f32.powf(spec.threshold_db / 20.0);
    for t in tracks.iter().filter_map(|i| doc.tracks.get(*i)) {
        for (l, p) in loud.iter_mut().zip(t.peaks(&edges)) {
            *l |= p.abs() >= level;
        }
    }
    let frames = |s: f64| (s * f64::from(doc.rate)) as u64;
    let (min, margin) = (frames(spec.min_s).max(hop), frames(spec.margin_s));
    let mut out = Vec::new();
    let mut from = None;
    for (i, l) in loud.iter().chain([&true]).enumerate() {
        match (from, l) {
            (None, false) => from = Some(edges[i]),
            (Some(a), true) => {
                let b = edges[i.min(edges.len() - 1)];
                from = None;
                if b - a < min {
                    continue;
                }
                // The margin is not needed at the ends of the range.
                let a = if a == r.start { a } else { a + margin };
                let b = if b == r.end {
                    b
                } else {
                    b.saturating_sub(margin)
                };
                if b > a {
                    out.push(a..b);
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedSpec {
    /// 2.0 = twice as fast.
    pub speed: f64,
    pub semitones: f64,
    /// The pitch follows the speed, like a tape.
    pub together: bool,
}

/// New audio for a range of the given tracks, for [`Doc::replace`].
pub fn change_speed(
    doc: Arc<Doc>,
    r: Range<u64>,
    tracks: Vec<usize>,
    spec: SpeedSpec,
) -> Job<Vec<(usize, Vec<Segment>)>> {
    Job::spawn(move |ctl| {
        let spec = SpeedSpec {
            speed: spec.speed.clamp(0.25, 4.0),
            semitones: spec.semitones.clamp(-24.0, 24.0),
            ..spec
        };
        let mut out = Vec::new();
        for (n, t) in tracks.iter().enumerate() {
            let part = (n as u64, tracks.len() as u64);
            let s = stretch(&doc, &r, *t, spec, doc.rate, ctl, part)?;
            out.push((*t, vec![Segment::whole(s)]));
        }
        Ok(out)
    })
}

/// What was copied, at another sample rate.
pub fn convert(clip: Clip, rate: u32) -> Job<Clip> {
    Job::spawn(move |ctl| {
        let track = |segments| Track {
            segments,
            ..Track::default()
        };
        let doc = Doc::new(clip.rate, clip.tracks.into_iter().map(track).collect());
        let doc = Arc::new(doc);
        let spec = SpeedSpec {
            speed: f64::from(clip.rate) / f64::from(rate.max(1)),
            semitones: 0.0,
            together: true,
        };
        let mut tracks = Vec::new();
        for t in 0..doc.tracks.len() {
            let part = (t as u64, doc.tracks.len() as u64);
            let s = stretch(&doc, &(0..doc.len()), t, spec, rate, ctl, part)?;
            tracks.push(vec![Segment::whole(s)]);
        }
        let len = tracks.iter().flatten().map(|s| s.len).max().unwrap_or(0);
        Ok(Clip { tracks, len, rate })
    })
}

/// Bakes a range of a track with `spec` into a new source.
fn stretch(
    doc: &Arc<Doc>,
    r: &Range<u64>,
    track: usize,
    spec: SpeedSpec,
    rate: u32,
    ctl: &Ctl,
    (part, parts): (u64, u64),
) -> Result<Arc<Source>, Error> {
    let len = r.end - r.start;
    let want = ((len as f64 / spec.speed).round() as u64).max(1);
    let pitch = 2f64.powf(spec.semitones / 12.0);
    let mut m = Mixer::new(doc.clone());
    let mut bake = Bake::new(rate)?;
    let mut s = Stretcher::new(doc.rate, spec.speed, pitch, spec.together);
    let mut ready = Vec::new();
    let put = |ready: &mut Vec<f32>, bake: &mut Bake| {
        ready.truncate((want - bake.writer.frames()) as usize * 2);
        let r = bake.write(ready);
        ready.clear();
        r
    };
    for at in r.clone().step_by(BLOCK as usize) {
        let mut buf = vec![0.0; BLOCK.min(r.end - at) as usize * 2];
        m.add_track(track, at, &mut buf)?;
        s.push(&buf, &mut ready);
        put(&mut ready, &mut bake)?;
        ctl.step(part * len + at - r.start, parts * len)?;
    }
    while bake.writer.frames() < want {
        s.push(&vec![0.0; s.flush_len() * 2], &mut ready);
        put(&mut ready, &mut bake)?;
    }
    bake.finish()
}

#[derive(Debug, Clone)]
pub struct Export {
    pub range: Range<u64>,
    pub stereo: bool,
    pub depth: Depth,
    /// Lower the volume if the mix would clip.
    pub avoid_clipping: bool,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            range: 0..u64::MAX,
            stereo: true,
            depth: Depth::I16,
            avoid_clipping: true,
        }
    }
}

/// Writes one file: the whole thing or nothing, and never on top of a file the
/// document reads from.
fn write_file(
    m: &mut Mixer,
    spec: &Export,
    path: &Path,
    ctl: &Ctl,
    (done, total): (u64, u64),
) -> Result<(), Error> {
    let used = m
        .doc()
        .tracks
        .iter()
        .flat_map(|t| &t.segments)
        .filter_map(|s| s.source.as_ref())
        .any(|s| same_file(&s.path, path));
    if used {
        return Err(tr!("no se puede escribir encima del archivo que se está editando").into());
    }
    let end = spec.range.end.min(m.doc().len());
    let start = spec.range.start.min(end);
    if start == end {
        return Err(tr!("no hay audio que exportar").into());
    }
    let steps = || (start..end).step_by(BLOCK as usize);
    let mut gain = 1.0;
    let half = if spec.avoid_clipping {
        let mut peak = 0f32;
        for at in steps() {
            let v = m.mix(at, BLOCK.min(end - at) as usize)?;
            peak = v.iter().fold(peak, |m, v| m.max(v.abs()));
            ctl.step(done + (at - start) / 2, total)?;
        }
        if peak > 1.0 {
            gain = 0.999 / peak;
        }
        (end - start) / 2
    } else {
        0
    };
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut write = || -> Result<(), Error> {
        let ch = if spec.stereo { 2 } else { 1 };
        let mut w = WavWriter::create_as(&tmp, m.doc().rate, ch, spec.depth)
            .map_err(|e| trf!("no se puede crear {}: {e}", path.display()))?;
        for at in steps() {
            let mut v = m.mix(at, BLOCK.min(end - at) as usize)?;
            v.iter_mut().for_each(|s| *s *= gain);
            if ch == 1 {
                v = v.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect();
            }
            w.write(&v).map_err(|e| e.to_string())?;
            let part = if half > 0 {
                (at - start) / 2
            } else {
                at - start
            };
            ctl.step(done + half + part, total)?;
        }
        w.finish().map_err(|e| e.to_string())?;
        drop(w);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    };
    let r = write();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Exports the mix of the tracks that are not muted.
pub fn export(doc: Arc<Doc>, spec: Export, path: &Path) -> Job<Vec<PathBuf>> {
    export_files(vec![(doc, spec, path.to_path_buf())])
}

/// Exports several files, each from its document (so a track can go alone) and
/// range.
pub fn export_files(files: Vec<(Arc<Doc>, Export, PathBuf)>) -> Job<Vec<PathBuf>> {
    Job::spawn(move |ctl| {
        let size = |d: &Doc, e: &Export| e.range.end.min(d.len()).saturating_sub(e.range.start);
        let total: u64 = files.iter().map(|(d, e, _)| size(d, e)).sum();
        let mut done = 0;
        let mut out = Vec::new();
        for (doc, spec, path) in &files {
            let mut m = Mixer::new(doc.clone());
            write_file(&mut m, spec, path, ctl, (done, total))?;
            done += size(doc, spec);
            out.push(path.clone());
        }
        Ok(out)
    })
}
