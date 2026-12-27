//! The editor against a naive one that really moves the samples around.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use audioflow_editor::*;
use audioflow_recording::{write_wav, Depth, WavReader};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("audioflow-edit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dir");
        Self(d)
    }
    fn wav(&self, name: &str, v: &[f32], rate: u32) -> PathBuf {
        let p = self.0.join(name);
        write_wav(&p, v, rate, 1).expect("wav");
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
    fn range(&mut self, len: u64) -> Range<u64> {
        let (a, b) = (self.below(len + 1), self.below(len + 1));
        a.min(b)..a.max(b)
    }
}

fn noise(n: usize, seed: u64) -> Vec<f32> {
    let mut r = Rng(seed);
    (0..n)
        .map(|_| (r.below(60_000) as f32 - 30_000.0) / 32_768.0)
        .collect()
}

fn open(paths: &[PathBuf]) -> Doc {
    let tracks = paths
        .iter()
        .map(|p| Track {
            name: "t".into(),
            muted: false,
            segments: vec![Segment::whole(Source::open(p).expect("open"))],
        })
        .collect();
    Doc::new(8_000, tracks)
}

fn render(doc: &Doc, track: usize) -> Vec<f32> {
    let mut m = Mixer::new(Arc::new(doc.clone()));
    let mut out = vec![0.0; doc.len() as usize * 2];
    // In uneven blocks, as playing and exporting do.
    let mut at = 0usize;
    let mut n = 1;
    while at < out.len() / 2 {
        let end = (at + n).min(out.len() / 2);
        m.add_track(track, at as u64, &mut out[at * 2..end * 2])
            .expect("render");
        at = end;
        n = n * 3 % 1_009 + 1;
    }
    out.chunks_exact(2).map(|f| f[0]).collect()
}

fn wait_analysed(d: &Doc) {
    let t = Instant::now();
    while !d.tracks.iter().all(Track::analysed) {
        assert!(t.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn random_edits_match_a_naive_editor_and_undo_restores_everything() {
    let dir = Dir::new("random");
    let mut model = [noise(6_000, 11), noise(4_000, 22)];
    let paths = [
        dir.wav("a.wav", &model[0], 8_000),
        dir.wav("b.wav", &model[1], 8_000),
    ];
    model[1].resize(6_000, 0.0);
    let mut ed = Editor::new(open(&paths));
    let mut rng = Rng(0x5EED);
    let mut past = Vec::new();
    for step in 0..250 {
        let len = ed.doc().len();
        let r = rng.range(len);
        let (a, b) = (r.start as usize, r.end as usize);
        let track = rng.below(2) as usize;
        let op = rng.below(9);
        past.push(model.clone());
        ed.edit("x", |d| match op {
            0 if len > 3_000 => {
                d.delete(r.clone(), false);
                model.iter_mut().for_each(|m| {
                    m.drain(a..b);
                });
            }
            1 | 2 if len < 12_000 => {
                let c = d.copy(r.clone());
                let at = rng.below(len + 1);
                d.insert(at, &c, false);
                for m in &mut model {
                    let piece = m[a..b].to_vec();
                    m.splice(at as usize..at as usize, piece);
                }
            }
            3 => {
                let at = rng.below(len + 1);
                let n = rng.below(500);
                d.insert_silence(at, n);
                for m in &mut model {
                    m.splice(at as usize..at as usize, vec![0.0; n as usize]);
                }
            }
            4 => {
                d.silence(r.clone(), &[track]);
                model[track][a..b].fill(0.0);
            }
            5 => {
                let g = 0.5 + rng.below(100) as f32 / 100.0;
                d.gain(r.clone(), &[track], g);
                model[track][a..b].iter_mut().for_each(|v| *v *= g);
            }
            6 => {
                d.fade(r.clone(), &[track], 0.2, 0.9);
                let n = (b - a).max(1) as f32;
                for (i, v) in model[track][a..b].iter_mut().enumerate() {
                    *v *= 0.2 + 0.7 * (i as f32 / n);
                }
            }
            7 | 8 => {
                d.reverse(r.clone(), &[track]);
                // The naive reversal keeps gains with their samples.
                model[track][a..b].reverse();
            }
            _ => {}
        });
        // A reversed fade moves by one frame: compare those loosely.
        for (t, m) in model.iter().enumerate() {
            let got = render(ed.doc(), t);
            assert_eq!(got.len(), m.len(), "step {step} op {op}");
            for (i, (x, y)) in got.iter().zip(m).enumerate() {
                assert!(
                    (x - y).abs() < 0.02 * (1.0 + y.abs()),
                    "step {step} op {op} track {t} frame {i}: {x} {y}"
                );
            }
        }
    }
    // Peaks never miss anything that sounds.
    wait_analysed(ed.doc());
    let d = ed.doc().clone();
    let edges: Vec<u64> = (0..=20).map(|i| i * d.len() / 20).collect();
    for (t, m) in model.iter().enumerate() {
        for (w, p) in edges.windows(2).zip(d.tracks[t].peaks(&edges)) {
            let real = m[w[0] as usize..w[1] as usize]
                .iter()
                .fold(0f32, |a, v| a.max(v.abs()));
            // Fades are drawn with their gain in the middle of the column.
            assert!(p.abs() >= real * 0.5, "{} < {real}", p.abs());
        }
    }
    let last = model.clone();
    for old in past.iter().rev().take(200) {
        assert!(ed.undo());
        assert_eq!(ed.doc().len() as usize, old[0].len());
    }
    assert!(!ed.undo(), "history is bounded");
    ed.mark_saved();
    ed.set_muted(0, true);
    assert!(!ed.is_modified(), "listening is not editing");
    while ed.redo() {}
    assert!(ed.is_modified() && ed.doc().tracks[0].muted);
    assert_eq!(ed.doc().len() as usize, last[0].len());
    let got = render(ed.doc(), 1);
    assert!(got.iter().zip(&last[1]).all(|(a, b)| (a - b).abs() < 0.03));
    // The files were never touched.
    let mut r = WavReader::open(&paths[0]).expect("open");
    assert_eq!(r.frames, 6_000);
    assert!((r.read(0, 1).expect("read")[0] - noise(1, 11)[0]).abs() < 1e-3);
}

#[test]
fn marks_and_cuts_follow_the_audio() {
    let dir = Dir::new("marks");
    let p = dir.wav("a.wav", &noise(8_000, 3), 8_000);
    let mut d = open(&[p]);
    for f in [1_000, 3_000, 6_000] {
        d.mark(f, f.to_string());
        d.cut(f);
    }
    d.cut(0);
    assert_eq!(
        d.pieces(),
        [0..1_000, 1_000..3_000, 3_000..6_000, 6_000..8_000]
    );
    d.delete(2_000..4_000, true);
    let at = |d: &Doc| d.marks.iter().map(|m| m.frame).collect::<Vec<_>>();
    assert_eq!(at(&d), [1_000, 4_000]);
    assert_eq!(d.cuts, [1_000, 4_000]);
    // Joins fade for an instant so they do not click.
    let v = render(&d, 0);
    assert!(v[1_999].abs() < 0.06 && v[2_000].abs() < 0.001);
    d.insert_silence(500, 100);
    assert_eq!(at(&d), [1_100, 4_100]);
    d.join(0..2_000);
    assert_eq!(d.cuts, [4_100]);
    d.keep(1_000..5_000);
    assert_eq!((d.len(), at(&d)), (4_000, vec![100, 3_100]));
    let clip = d.copy(0..100);
    let mut other = Doc::new(8_000, vec![]);
    other.insert(0, &clip, false);
    assert_eq!((other.tracks.len(), other.len()), (1, 100));
}

#[test]
fn silences_are_found_and_removed_with_margin() {
    let dir = Dir::new("silence");
    // Speech, a second and a half of noise floor, speech, two seconds, speech.
    let mut v = Vec::new();
    for (secs, level) in [(1.0, 0.3), (1.5, 0.001), (1.0, 0.3), (2.0, 0.0), (1.0, 0.3)] {
        let n = (8_000.0 * secs) as usize;
        v.extend(noise(n, 9).iter().map(|x| x * level));
    }
    let mut mic = vec![0.0; v.len()];
    mic[8_000 * 4..8_000 * 4 + 100].fill(0.5);
    let mut d = open(&[dir.wav("a.wav", &v, 8_000), dir.wav("b.wav", &mic, 8_000)]);
    wait_analysed(&d);
    let spec = SilenceSpec::default();
    let found = silences(&d, 0..d.len(), &[0], spec);
    assert_eq!(found.len(), 2);
    for (r, want) in found.iter().zip([9_200..18_800, 29_200..42_800]) {
        assert!(
            r.start.abs_diff(want.start) < 1_100 && r.end.abs_diff(want.end) < 1_100,
            "{r:?}"
        );
    }
    // Somebody else speaks in the second one.
    let both = silences(&d, 0..d.len(), &[0, 1], spec);
    assert!(both.iter().all(|r| !r.contains(&32_050)), "{both:?}");
    let before = d.len();
    let gone: u64 = found.iter().map(|r| r.end - r.start).sum();
    d.delete_all(&found, true);
    assert_eq!(d.len(), before - gone);
}

#[test]
fn speed_normalise_zero_crossing_and_export() {
    let dir = Dir::new("export");
    let tone: Vec<f32> = (0..16_000)
        .map(|i| (i as f32 * 100.0 * std::f32::consts::TAU / 8_000.0).sin() * 0.25)
        .collect();
    let path = dir.wav("tono.wav", &tone, 8_000);
    let mut ed = Editor::new(import(&path).wait().expect("import"));
    assert_eq!(ed.doc().tracks[0].name, "tono");
    let peak = measure_peak(ed.doc().clone(), 0..16_000, vec![0])
        .wait()
        .expect("peak");
    assert!((peak - 0.25).abs() < 0.001);
    ed.edit("Normalizar", |d| d.gain(0..16_000, &[0], 1.0 / peak));

    let spec = SpeedSpec {
        speed: 2.0,
        semitones: 0.0,
        together: false,
    };
    let new = change_speed(ed.doc().clone(), 4_000..12_000, vec![0], spec)
        .wait()
        .expect("speed");
    ed.edit("Velocidad", |d| {
        d.mark(16_000, "fin".into());
        d.mark(8_000, "mitad".into());
        d.replace(4_000..12_000, new);
    });
    let d = ed.doc().clone();
    assert_eq!(d.len(), 12_000);
    let marks: Vec<u64> = d.marks.iter().map(|m| m.frame).collect();
    assert_eq!(marks, [6_000, 12_000]);
    wait_analysed(&d);

    let mut m = Mixer::new(d.clone());
    let z = nearest_zero(&mut m, 1_013, 80);
    assert!(z.abs_diff(1_013) <= 40);
    assert!(m.mix(z, 1).expect("mix")[0].abs() < 0.08);

    // Pasting audio of another rate converts it.
    let clip = Editor::new(import(&path).wait().expect("import"))
        .doc()
        .copy(0..8_000);
    let clip = convert(clip, 48_000).wait().expect("convert");
    assert_eq!(
        (clip.len, clip.rate, clip.tracks.len()),
        (48_000, 48_000, 1)
    );
    let mut other = Doc::new(48_000, vec![]);
    other.insert(0, &clip, false);
    let v = render(&other, 0);
    let (a, b) = (v[6 * 1_010], tone[1_010]);
    assert!((a - b).abs() < 0.02, "{a} {b}");

    // Two tracks add up to more than 0 dBFS: exporting turns it down.
    let mut two = (*d).clone();
    two.tracks.push(two.tracks[0].clone());
    let out = dir.0.join("mezcla.wav");
    let two = Arc::new(two);
    export(
        two.clone(),
        Export {
            stereo: false,
            ..Export::default()
        },
        &out,
    )
    .wait()
    .expect("export");
    let mut r = WavReader::open(&out).expect("open");
    assert_eq!((r.channels, r.frames), (1, 12_000));
    let v = r.read(0, 3_000).expect("read");
    let peak = v.iter().fold(0f32, |m, x| m.max(x.abs()));
    assert!((peak - 0.999).abs() < 0.01, "{peak}");
    let ratio = v[1_020] / v[1_010];
    assert!(
        (ratio - tone[1_020] / tone[1_010]).abs() < 0.01,
        "not distorted"
    );

    // Muted tracks stay out, pieces go to their own files.
    let mut one = (*two).clone();
    one.tracks[1].muted = true;
    let one = Arc::new(one);
    let files: Vec<_> = [0..1_000, 1_000..4_000]
        .into_iter()
        .enumerate()
        .map(|(i, range)| {
            let e = Export {
                range,
                depth: Depth::F32,
                avoid_clipping: false,
                ..Export::default()
            };
            (one.clone(), e, dir.0.join(format!("{i}.wav")))
        })
        .collect();
    assert_eq!(export_files(files).wait().expect("pieces").len(), 2);
    let mut r = WavReader::open(&dir.0.join("1.wav")).expect("open");
    assert_eq!((r.frames, r.channels), (3_000, 2));
    assert!((r.read(10, 1).expect("read")[0] - tone[1_010] * 4.0).abs() < 0.01);

    // The original is protected, and errors leave nothing behind.
    let e = export(d.clone(), Export::default(), &path).wait();
    assert!(e.is_err(), "never over a file in use");
    let bad = dir.0.join("no existe").join("x.wav");
    assert!(export(d, Export::default(), &bad).wait().is_err());
    let names = std::fs::read_dir(&dir.0).expect("dir").count();
    assert_eq!(names, 4, "tono, mezcla, 0, 1");
}

#[test]
fn temporary_audio_disappears_when_it_is_not_needed() {
    let dir = Dir::new("temp");
    let p = dir.wav("a.wav", &noise(9_000, 5), 8_000);
    let mut ed = Editor::new(import(&p).wait().expect("import"));
    let spec = SpeedSpec {
        speed: 1.0,
        semitones: 3.0,
        together: false,
    };
    let new = change_speed(ed.doc().clone(), 0..9_000, vec![0], spec)
        .wait()
        .expect("pitch");
    let temp = new[0].1[0].source.as_ref().expect("source").path.clone();
    ed.edit("Tono", |d| d.replace(0..9_000, new));
    assert_eq!(ed.doc().len(), 9_000);
    ed.undo();
    assert!(temp.exists(), "redo needs it");
    ed.redo();
    drop(ed);
    assert!(!temp.exists());
}

/// A three-hour recording opens at once and editing it stays instant.
#[test]
fn hours_of_audio_are_not_loaded() {
    let dir = Dir::new("long");
    let p = dir.0.join("largo.wav");
    // A sparse file: only the header takes space and time.
    let rate = 48_000u32;
    let frames = u64::from(rate) * 3 * 3_600;
    write_wav(&p, &[0.5; 4_800], rate, 1).expect("wav");
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .expect("open");
    f.set_len(44 + frames * 2).expect("grow");
    drop(f);
    let t = Instant::now();
    let mut ed = Editor::new(open(&[p]));
    assert_eq!(ed.doc().len(), frames);
    ed.edit("Cortar", |d| d.delete(1_000_000..400_000_000, true));
    for i in 0..2_000 {
        ed.edit("Cortar", |d| d.delete(i * 50_000..i * 50_000 + 100, false));
    }
    assert!(ed.undo());
    let mut m = Mixer::new(ed.doc().clone());
    assert!(m.mix(0, 48_000).expect("mix")[200] > 0.4);
    let edges: Vec<u64> = (0..=1_500).map(|i| i * ed.doc().len() / 1_500).collect();
    ed.doc().tracks[0].peaks(&edges);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}
