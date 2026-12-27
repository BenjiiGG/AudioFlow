//! The edited timeline. Every operation works on lists of pieces, so a cut in a
//! three-hour recording costs the same as in a jingle.

use audioflow_i18n::trf;
use std::ops::Range;
use std::sync::Arc;

use crate::peaks::Peak;
use crate::source::Source;

/// Straight gain change between two moments of a segment; constant outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ramp {
    /// Relative to the start of the segment (negative after a split).
    pub start: i64,
    pub len: u64,
    pub from: f32,
    pub to: f32,
}

impl Ramp {
    pub fn at(&self, pos: u64) -> f32 {
        let t = (pos as i64 - self.start) as f32 / self.len.max(1) as f32;
        self.from + (self.to - self.from) * t.clamp(0.0, 1.0)
    }
}

/// A piece of a source, or silence.
#[derive(Debug, Clone)]
pub struct Segment {
    pub source: Option<Arc<Source>>,
    /// First source frame used (the last one heard if `reversed`).
    pub start: u64,
    pub len: u64,
    pub reversed: bool,
    pub gain: f32,
    pub ramps: Vec<Ramp>,
}

impl Segment {
    pub fn silence(len: u64) -> Self {
        Self {
            source: None,
            start: 0,
            len,
            reversed: false,
            gain: 1.0,
            ramps: Vec::new(),
        }
    }

    pub fn whole(source: Arc<Source>) -> Self {
        Self {
            len: source.frames,
            source: Some(source),
            ..Self::silence(0)
        }
    }

    pub fn gain_at(&self, pos: u64) -> f32 {
        self.ramps.iter().fold(self.gain, |g, r| g * r.at(pos))
    }

    /// Source frames behind `[a, b)` of the segment.
    pub fn source_range(&self, a: u64, b: u64) -> Range<u64> {
        if self.reversed {
            self.start + self.len - b..self.start + self.len - a
        } else {
            self.start + a..self.start + b
        }
    }

    fn split(self, at: u64) -> (Self, Self) {
        let mut a = self.clone();
        let mut b = self;
        a.start = b.source_range(0, at).start;
        b.start = b.source_range(at, b.len).start;
        a.len = at;
        b.len -= at;
        for r in &mut b.ramps {
            r.start -= at as i64;
        }
        (a, b)
    }

    fn reverse(&mut self) {
        self.reversed = !self.reversed;
        for r in &mut self.ramps {
            let end = r.start + r.len as i64;
            r.start = self.len as i64 - end;
            std::mem::swap(&mut r.from, &mut r.to);
        }
    }

    /// Whether `next` continues this piece exactly.
    fn continues(&self, next: &Self) -> bool {
        let same = match (&self.source, &next.source) {
            (None, None) => return true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        same && !self.reversed
            && !next.reversed
            && self.start + self.len == next.start
            && self.gain == next.gain
            && self.ramps.is_empty()
            && next.ramps.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Track {
    pub name: String,
    pub muted: bool,
    pub segments: Vec<Segment>,
}

impl Track {
    pub fn len(&self) -> u64 {
        self.segments.iter().map(|s| s.len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Makes `pos` the start of a segment and returns its index.
    fn split(&mut self, pos: u64) -> usize {
        let mut at = 0;
        for i in 0..self.segments.len() {
            let len = self.segments[i].len;
            if pos <= at {
                return i;
            }
            if pos < at + len {
                let (a, b) = self.segments[i].clone().split(pos - at);
                self.segments.splice(i..=i, [a, b]);
                return i + 1;
            }
            at += len;
        }
        self.segments.len()
    }

    fn isolate(&mut self, r: &Range<u64>) -> Range<usize> {
        let a = self.split(r.start);
        let b = self.split(r.end);
        a..b
    }

    fn replace(&mut self, r: &Range<u64>, with: Vec<Segment>) {
        let i = self.isolate(r);
        self.segments.splice(i, with);
        self.tidy();
    }

    /// Joins pieces that were split for nothing.
    fn tidy(&mut self) {
        self.segments.retain(|s| s.len > 0);
        self.segments.dedup_by(|b, a| {
            let join = a.continues(b);
            if join {
                a.len += b.len;
            }
            join
        });
    }

    fn pad(&mut self, len: u64) {
        let have = self.len();
        if have < len {
            self.segments.push(Segment::silence(len - have));
            self.tidy();
        }
    }

    /// Peaks of consecutive ranges `edges[i]..edges[i + 1]`, from the analysis of
    /// the sources (see [`Peaks::ranges`](crate::Peaks::ranges)).
    pub fn peaks(&self, edges: &[u64]) -> Vec<Peak> {
        let mut out = vec![Peak::default(); edges.len().saturating_sub(1)];
        let (Some(first), Some(last)) = (edges.first(), edges.last()) else {
            return out;
        };
        let mut at = 0;
        for s in &self.segments {
            let (from, to) = (at, at + s.len);
            at = to;
            if to <= *first {
                continue;
            }
            if from >= *last {
                break;
            }
            let Some(src) = &s.source else { continue };
            // Columns this piece touches.
            let i0 = edges.partition_point(|e| *e <= from).saturating_sub(1);
            let i1 = edges.partition_point(|e| *e < to).min(out.len());
            for i in i0..i1 {
                let a = edges[i].max(from) - from;
                let b = edges[i + 1].min(to) - from;
                if a >= b {
                    continue;
                }
                let r = s.source_range(a, b);
                let p = src.peaks.ranges(&[r.start, r.end])[0];
                out[i].merge(&p.scaled(s.gain_at((a + b) / 2)));
            }
        }
        out
    }

    fn sources(&self) -> impl Iterator<Item = &Arc<Source>> {
        self.segments.iter().filter_map(|s| s.source.as_ref())
    }

    /// Whether the peaks of all its sources are complete.
    pub fn analysed(&self) -> bool {
        self.sources().all(|s| s.peaks.progress().1)
    }

    /// Whether left and right may differ.
    pub fn stereo(&self) -> bool {
        self.sources().any(|s| s.channels > 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub frame: u64,
    pub name: String,
}

/// Something copied: one list of pieces per track.
#[derive(Debug, Clone, Default)]
pub struct Clip {
    pub tracks: Vec<Vec<Segment>>,
    pub len: u64,
    pub rate: u32,
}

/// Tracks of equal length with markers and cuts. Cloning it is cheap, which is
/// what undo relies on.
#[derive(Debug, Clone, Default)]
pub struct Doc {
    pub rate: u32,
    pub tracks: Vec<Track>,
    pub marks: Vec<Mark>,
    /// Where the user divided the timeline into pieces, in order.
    pub cuts: Vec<u64>,
}

/// Fade applied at each side of a join so it does not click.
const JOIN_S: f64 = 0.003;

impl Doc {
    pub fn new(rate: u32, mut tracks: Vec<Track>) -> Self {
        let len = tracks.iter().map(Track::len).max().unwrap_or(0);
        for t in &mut tracks {
            t.pad(len);
        }
        Self {
            rate,
            tracks,
            marks: Vec::new(),
            cuts: Vec::new(),
        }
    }

    pub fn len(&self) -> u64 {
        self.tracks.first().map_or(0, Track::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Frames analysed and in total, to follow the progress of the waveforms.
    pub fn analysis(&self) -> (u64, u64) {
        let all = self.tracks.iter().flat_map(Track::sources);
        all.fold((0, 0), |(done, total), s| match s.peaks.progress() {
            (_, true) => (done + s.frames, total + s.frames),
            (n, false) => (done + n, total + s.frames),
        })
    }

    /// Whether any piece comes from this file or folder.
    pub fn uses(&self, path: &std::path::Path) -> bool {
        let mut all = self.tracks.iter().flat_map(Track::sources);
        all.any(|s| s.path.starts_with(path))
    }

    fn clip_range(&self, r: Range<u64>) -> Range<u64> {
        let end = r.end.min(self.len());
        r.start.min(end)..end
    }

    pub fn copy(&self, r: Range<u64>) -> Clip {
        let r = self.clip_range(r);
        let tracks = self
            .tracks
            .iter()
            .map(|t| {
                let mut t = t.clone();
                let i = t.isolate(&r);
                t.segments[i].to_vec()
            })
            .collect();
        Clip {
            tracks,
            len: r.end - r.start,
            rate: self.rate,
        }
    }

    fn shift(&mut self, f: impl Fn(u64) -> Option<u64>) {
        self.marks.retain_mut(|m| match f(m.frame) {
            Some(v) => {
                m.frame = v;
                true
            }
            None => false,
        });
        self.cuts = self.cuts.iter().filter_map(|c| f(*c)).collect();
        self.cuts.dedup();
        let len = self.len();
        self.cuts.retain(|c| *c > 0 && *c < len);
    }

    /// Fades out and in around a join.
    fn soften(&mut self, pos: u64) {
        let n = (JOIN_S * f64::from(self.rate)) as u64;
        let len = self.len();
        if pos == 0 || pos >= len {
            return;
        }
        let all: Vec<usize> = (0..self.tracks.len()).collect();
        self.fade(pos.saturating_sub(n)..pos, &all, 1.0, 0.0);
        self.fade(pos..(pos + n).min(len), &all, 0.0, 1.0);
    }

    /// Removes a range from every track, so they stay in sync.
    pub fn delete(&mut self, r: Range<u64>, soft: bool) {
        let r = self.clip_range(r);
        if r.is_empty() {
            return;
        }
        for t in &mut self.tracks {
            t.replace(&r, Vec::new());
        }
        self.shift(|p| {
            if p < r.start {
                Some(p)
            } else if p >= r.end {
                Some(p - (r.end - r.start))
            } else {
                None
            }
        });
        if soft {
            self.soften(r.start);
        }
    }

    /// Removes several ranges (in order, not overlapping).
    pub fn delete_all(&mut self, ranges: &[Range<u64>], soft: bool) {
        for r in ranges.iter().rev() {
            self.delete(r.clone(), soft);
        }
    }

    /// Keeps only a range.
    pub fn keep(&mut self, r: Range<u64>) {
        let r = self.clip_range(r);
        let len = self.len();
        self.delete(r.end..len, false);
        self.delete(0..r.start, false);
    }

    /// Inserts a copy at `pos`. Its tracks go to the same positions; if it has
    /// more than the document, new ones are created.
    pub fn insert(&mut self, pos: u64, clip: &Clip, soft: bool) {
        let pos = pos.min(self.len());
        if clip.len == 0 {
            return;
        }
        while self.tracks.len() < clip.tracks.len() {
            let mut t = Track {
                name: trf!("Pista {}", self.tracks.len() + 1),
                ..Track::default()
            };
            t.pad(self.len());
            self.tracks.push(t);
        }
        for (i, t) in self.tracks.iter_mut().enumerate() {
            let with = match clip.tracks.get(i) {
                Some(s) => s.clone(),
                None => vec![Segment::silence(clip.len)],
            };
            t.replace(&(pos..pos), with);
        }
        self.shift(|p| Some(if p >= pos { p + clip.len } else { p }));
        if soft {
            self.soften(pos);
            self.soften(pos + clip.len);
        }
    }

    pub fn insert_silence(&mut self, pos: u64, len: u64) {
        let clip = Clip {
            len,
            rate: self.rate,
            tracks: Vec::new(),
        };
        self.insert(pos, &clip, false);
    }

    /// Applies `f` to the pieces inside a range of some tracks.
    fn each(
        &mut self,
        r: Range<u64>,
        tracks: &[usize],
        mut f: impl FnMut(&mut Vec<Segment>, Range<usize>, u64),
    ) {
        let r = self.clip_range(r);
        if r.is_empty() {
            return;
        }
        for i in tracks {
            if let Some(t) = self.tracks.get_mut(*i) {
                let idx = t.isolate(&r);
                f(&mut t.segments, idx, r.end - r.start);
                t.tidy();
            }
        }
    }

    pub fn silence(&mut self, r: Range<u64>, tracks: &[usize]) {
        self.each(r, tracks, |v, i, len| {
            v.splice(i, [Segment::silence(len)]);
        });
    }

    pub fn gain(&mut self, r: Range<u64>, tracks: &[usize], gain: f32) {
        self.each(r, tracks, |v, i, _| {
            v[i].iter_mut().for_each(|s| s.gain *= gain);
        });
    }

    /// Gain that goes from `from` to `to` along the range.
    pub fn fade(&mut self, r: Range<u64>, tracks: &[usize], from: f32, to: f32) {
        self.each(r, tracks, |v, i, len| {
            let mut at = 0;
            for s in &mut v[i] {
                s.ramps.push(Ramp {
                    start: -(at as i64),
                    len,
                    from,
                    to,
                });
                at += s.len;
            }
        });
    }

    pub fn reverse(&mut self, r: Range<u64>, tracks: &[usize]) {
        self.each(r, tracks, |v, i, _| {
            v[i.clone()].reverse();
            v[i].iter_mut().for_each(Segment::reverse);
        });
    }

    /// Replaces a range with other audio. All tracks have to be given if the
    /// length changes.
    pub fn replace(&mut self, r: Range<u64>, with: Vec<(usize, Vec<Segment>)>) {
        let r = self.clip_range(r);
        let old = self.len();
        for (i, segs) in with {
            if let Some(t) = self.tracks.get_mut(i) {
                t.replace(&r, segs);
            }
        }
        let len = self.tracks.iter().map(Track::len).max().unwrap_or(0);
        for t in &mut self.tracks {
            t.pad(len);
        }
        let (was, now) = (r.end - r.start, (r.end - r.start + len).saturating_sub(old));
        self.shift(|p| {
            Some(if p <= r.start {
                p
            } else if p >= r.end {
                p - was + now
            } else {
                r.start + ((p - r.start) as f64 * now as f64 / was.max(1) as f64) as u64
            })
        });
    }

    /// Divides the timeline at `pos`.
    pub fn cut(&mut self, pos: u64) {
        if pos > 0 && pos < self.len() {
            if let Err(i) = self.cuts.binary_search(&pos) {
                self.cuts.insert(i, pos);
            }
        }
    }

    /// Joins the pieces of a range again.
    pub fn join(&mut self, r: Range<u64>) {
        self.cuts.retain(|c| *c < r.start || *c > r.end);
    }

    /// Pieces between cuts.
    pub fn pieces(&self) -> Vec<Range<u64>> {
        let mut v = Vec::new();
        let mut at = 0;
        for c in self.cuts.iter().copied().chain([self.len()]) {
            if c > at {
                v.push(at..c);
            }
            at = c;
        }
        v
    }

    pub fn mark(&mut self, frame: u64, name: String) {
        let frame = frame.min(self.len());
        let i = self.marks.partition_point(|m| m.frame <= frame);
        self.marks.insert(i, Mark { frame, name });
    }
}
