//! Minimal WAV support: a streaming writer and a random-access reader.
//!
//! Hours of audio are read a slice at a time, never loaded whole.

use audioflow_i18n::{tr, trf};
use std::fs::File;
use std::io::{BufWriter, Error, Read, Result, Seek, SeekFrom, Write};
use std::path::Path;

const HEADER: u64 = 44;

/// Sample format of the files we write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Depth {
    #[default]
    I16,
    I24,
    F32,
}

impl Depth {
    fn bytes(self) -> u16 {
        match self {
            Depth::I16 => 2,
            Depth::I24 => 3,
            Depth::F32 => 4,
        }
    }
}

fn header(rate: u32, channels: u16, depth: Depth, data_bytes: u32) -> [u8; 44] {
    let block = channels * depth.bytes();
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    let tag: u16 = if depth == Depth::F32 { 3 } else { 1 };
    h[20..22].copy_from_slice(&tag.to_le_bytes());
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * u32::from(block)).to_le_bytes());
    h[32..34].copy_from_slice(&block.to_le_bytes());
    h[34..36].copy_from_slice(&(depth.bytes() * 8).to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

pub(crate) fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32_767.0) as i16
}

/// Appends interleaved samples; the header is rewritten by `flush_header` /
/// `finish` so the file stays playable if the process dies.
pub struct WavWriter {
    file: BufWriter<File>,
    rate: u32,
    channels: u16,
    depth: Depth,
    frames: u64,
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32, channels: u16) -> Result<Self> {
        Self::create_as(path, rate, channels, Depth::I16)
    }

    pub fn create_as(path: &Path, rate: u32, channels: u16, depth: Depth) -> Result<Self> {
        let channels = channels.clamp(1, 2);
        let mut file = BufWriter::with_capacity(1 << 16, File::create(path)?);
        file.write_all(&header(rate, channels, depth, 0))?;
        Ok(Self {
            file,
            rate,
            channels,
            depth,
            frames: 0,
        })
    }

    fn block(&self) -> u64 {
        u64::from(self.channels * self.depth.bytes())
    }

    /// Whole frames of `samples` samples, if they fit.
    fn reserve(&self, samples: usize) -> Result<usize> {
        // WAV sizes are 32-bit: refuse to grow past 4 GB instead of corrupting it.
        let room = (u64::from(u32::MAX) - HEADER) / self.block() - self.frames;
        let frames = samples / usize::from(self.channels);
        if frames as u64 > room {
            return Err(Error::other(tr!("el archivo WAV ha llegado a 4 GB")));
        }
        Ok(frames)
    }

    pub fn write_i16(&mut self, samples: &[i16]) -> Result<()> {
        if self.depth != Depth::I16 {
            let v: Vec<f32> = samples.iter().map(|s| f32::from(*s) / 32_768.0).collect();
            return self.write(&v);
        }
        let frames = self.reserve(samples.len())?;
        for s in &samples[..frames * usize::from(self.channels)] {
            self.file.write_all(&s.to_le_bytes())?;
        }
        self.frames += frames as u64;
        Ok(())
    }

    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let frames = self.reserve(samples.len())?;
        for s in &samples[..frames * usize::from(self.channels)] {
            match self.depth {
                Depth::I16 => self.file.write_all(&to_i16(*s).to_le_bytes())?,
                Depth::I24 => {
                    let v = (f64::from(s.clamp(-1.0, 1.0)) * 8_388_607.0) as i32;
                    self.file.write_all(&v.to_le_bytes()[..3])?;
                }
                Depth::F32 => self.file.write_all(&s.to_le_bytes())?,
            }
        }
        self.frames += frames as u64;
        Ok(())
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn flush_header(&mut self) -> Result<()> {
        self.file.flush()?;
        let bytes = (self.frames * self.block()) as u32;
        let f = self.file.get_mut();
        let pos = f.stream_position()?;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.rate, self.channels, self.depth, bytes))?;
        f.seek(SeekFrom::Start(pos))?;
        f.flush()
    }

    pub fn finish(&mut self) -> Result<()> {
        self.flush_header()
    }
}

/// Writes a complete 16-bit WAV from interleaved samples.
pub fn write_wav(path: &Path, samples: &[f32], rate: u32, channels: u16) -> Result<()> {
    let mut w = WavWriter::create(path, rate, channels)?;
    w.write(samples)?;
    w.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sample {
    I16,
    I24,
    I32,
    F32,
}

/// An open WAV file (PCM 16/24/32 or float) read by position.
#[derive(Debug)]
pub struct WavReader {
    file: File,
    pub rate: u32,
    pub channels: u16,
    pub frames: u64,
    data: u64,
    sample: Sample,
}

impl WavReader {
    /// `growing`: the length comes from the file size instead of the header,
    /// for recordings in progress or cut short.
    fn parse(path: &Path, growing: bool) -> Result<Self> {
        let bad = |m: &str| Error::other(trf!("WAV no válido: {m}"));
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut riff = [0u8; 12];
        file.read_exact(&mut riff)?;
        if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
            return Err(bad(tr!("no es RIFF/WAVE")));
        }
        let mut fmt: Option<(u32, u16, Sample)> = None;
        let mut pos = 12u64;
        loop {
            let mut h = [0u8; 8];
            file.seek(SeekFrom::Start(pos))?;
            file.read_exact(&mut h).map_err(|_| bad(tr!("sin datos")))?;
            let size = u64::from(u32::from_le_bytes([h[4], h[5], h[6], h[7]]));
            pos += 8;
            match &h[0..4] {
                b"fmt " => {
                    let mut f = vec![0u8; size.clamp(16, 64) as usize];
                    file.read_exact(&mut f)?;
                    let u16_at = |i: usize| u16::from_le_bytes([f[i], f[i + 1]]);
                    let mut tag = u16_at(0);
                    if tag == 0xFFFE && f.len() >= 26 {
                        tag = u16_at(24); // WAVE_FORMAT_EXTENSIBLE
                    }
                    let sample = match (tag, u16_at(14)) {
                        (1, 16) => Sample::I16,
                        (1, 24) => Sample::I24,
                        (1, 32) => Sample::I32,
                        (3, 32) => Sample::F32,
                        _ => return Err(bad(tr!("codificación no compatible"))),
                    };
                    let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                    if u16_at(2) == 0 || rate == 0 {
                        return Err(bad(tr!("formato vacío")));
                    }
                    fmt = Some((rate, u16_at(2), sample));
                }
                b"data" => {
                    let (rate, channels, sample) = fmt.ok_or_else(|| bad(tr!("sin formato")))?;
                    let real = len.saturating_sub(pos);
                    let bytes = if growing { real } else { size.min(real) };
                    let block = u64::from(channels) * Self::width(sample);
                    return Ok(Self {
                        file,
                        rate,
                        channels,
                        frames: bytes / block,
                        data: pos,
                        sample,
                    });
                }
                _ => {}
            }
            pos += size + (size & 1);
        }
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::parse(path, false)
    }

    pub fn open_recording(path: &Path) -> Result<Self> {
        Self::parse(path, true)
    }

    fn width(s: Sample) -> u64 {
        match s {
            Sample::I16 => 2,
            Sample::I24 => 3,
            Sample::I32 | Sample::F32 => 4,
        }
    }

    /// Up to `count` frames from `start`, interleaved (`self.channels`).
    pub fn read(&mut self, start: u64, count: usize) -> Result<Vec<f32>> {
        let start = start.min(self.frames);
        let count = (count as u64).min(self.frames - start) as usize;
        let ch = usize::from(self.channels);
        let w = Self::width(self.sample) as usize;
        self.file
            .seek(SeekFrom::Start(self.data + start * (ch * w) as u64))?;
        let mut bytes = vec![0u8; count * ch * w];
        self.file.read_exact(&mut bytes)?;
        Ok(match self.sample {
            Sample::I16 => bytes
                .chunks_exact(2)
                .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32_768.0)
                .collect(),
            Sample::I24 => bytes
                .chunks_exact(3)
                .map(|c| (i32::from_le_bytes([0, c[0], c[1], c[2]]) as f32) / 2_147_483_648.0)
                .collect(),
            Sample::I32 => bytes
                .chunks_exact(4)
                .map(|c| (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32) / 2_147_483_648.0)
                .collect(),
            Sample::F32 => bytes
                .chunks_exact(4)
                .map(|c| {
                    let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    if v.is_finite() {
                        v
                    } else {
                        0.0
                    }
                })
                .collect(),
        })
    }

    /// Like [`WavReader::read`], always as stereo.
    pub fn read_stereo(&mut self, start: u64, count: usize) -> Result<Vec<f32>> {
        let v = self.read(start, count)?;
        let ch = usize::from(self.channels);
        Ok(match ch {
            2 => v,
            _ => v
                .chunks_exact(ch)
                .flat_map(|f| [f[0], f[ch.min(2) - 1]])
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_roundtrip_reads_by_position_and_survives_a_crash() {
        let p = std::env::temp_dir().join(format!("audioflow-wav-{}.wav", std::process::id()));
        let mut w = WavWriter::create(&p, 48_000, 2).expect("create");
        let s: Vec<f32> = (0..2_000).map(|i| i as f32 / 4_000.0).collect();
        w.write(&s).expect("write");
        w.file.flush().expect("flush");
        // Header never updated, as after a crash.
        assert_eq!(WavReader::open(&p).expect("open").frames, 0);
        let mut r = WavReader::open_recording(&p).expect("open");
        assert_eq!((r.frames, r.channels, r.rate), (1_000, 2, 48_000));
        w.finish().expect("finish");
        assert_eq!(WavReader::open(&p).expect("open").frames, 1_000);
        let got = r.read_stereo(500, 10).expect("read");
        assert_eq!(got.len(), 20);
        assert!((got[0] - 0.25).abs() < 1e-3);
        assert!(r.read(990, 100).expect("tail").len() == 20);
        assert!(r.read(5_000, 100).expect("past the end").is_empty());
        for (depth, error) in [(Depth::I24, 1e-6), (Depth::F32, 0.0)] {
            let mut w = WavWriter::create_as(&p, 44_100, 1, depth).expect("create");
            w.write(&s).expect("write");
            w.finish().expect("finish");
            let mut r = WavReader::open(&p).expect("open");
            assert_eq!((r.frames, r.rate), (2_000, 44_100));
            let v = r.read(0, 2_000).expect("read");
            assert!(v.iter().zip(&s).all(|(a, b)| (a - b).abs() <= error));
        }
        std::fs::write(&p, b"RIFFnope").expect("bad");
        assert!(WavReader::open(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
