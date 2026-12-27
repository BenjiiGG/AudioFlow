//! File decoding (symphonia) to interleaved stereo f32 at [`OUT_RATE`].

use audioflow_i18n::{tr, trf};
use std::fs::File;
use std::path::Path;

use audioflow_dsp::resampler::AdaptiveResampler;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Rate of everything produced by this crate. The engine adapters convert to
/// the engine rate if it differs.
pub const OUT_RATE: u32 = 48_000;

/// Supported extensions (what symphonia's enabled codecs/containers handle).
pub const EXTENSIONS: &[&str] = &[
    "wav", "mp3", "flac", "ogg", "oga", "m4a", "aac", "mp4", "mka", "mkv", "aiff", "aif", "caf",
];

#[derive(Debug, thiserror::Error)]
pub enum SoundError {
    #[error("{}", trf!("no se pudo abrir el archivo: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error("{}", trf!("formato no reconocido o archivo dañado: {0}", .0))]
    Format(String),
    #[error("{}", tr!("el archivo no contiene audio"))]
    NoAudio,
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    channels: usize,
    resampler: AdaptiveResampler,
    pending: Vec<f32>,
    raw: Vec<f32>,
    eof: bool,
    flushed: bool,
    /// Total duration if the container reports it.
    pub duration_s: Option<f64>,
}

const RESAMPLER_FRAMES: usize = 1 << 16;

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, SoundError> {
        let file = File::open(path)?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| SoundError::Format(e.to_string()))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or(SoundError::NoAudio)?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(SoundError::NoAudio)?;
        let rate = params.sample_rate.unwrap_or(OUT_RATE);
        let channels = params
            .channels
            .as_ref()
            .map(|c| c.count())
            .unwrap_or(2)
            .max(1);
        let duration_s = track.num_frames.map(|n| n as f64 / rate.max(1) as f64);
        let track_id = track.id;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| SoundError::Format(e.to_string()))?;
        Ok(Self {
            format,
            decoder,
            track_id,
            channels,
            resampler: AdaptiveResampler::new(RESAMPLER_FRAMES, rate as f64 / OUT_RATE as f64),
            pending: Vec::new(),
            raw: Vec::new(),
            eof: false,
            flushed: false,
            duration_s,
        })
    }

    /// Decodes the next packet into `self.pending` (stereo). Returns false at end.
    fn decode_more(&mut self) -> bool {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return false,
                Err(SymError::IoError(_)) => return false,
                Err(e) => {
                    tracing::warn!("{}", trf!("error leyendo audio: {e}"));
                    return false;
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    // The stream's channel count may differ from the header.
                    let ch = buf.spec().channels().count().max(1);
                    self.channels = ch;
                    self.raw.resize(buf.samples_interleaved(), 0.0);
                    buf.copy_to_slice_interleaved(&mut self.raw);
                    let frames = self.raw.len() / ch;
                    for f in 0..frames {
                        let l = self.raw[f * ch];
                        let r = if ch > 1 { self.raw[f * ch + 1] } else { l };
                        self.pending.push(l);
                        self.pending.push(r);
                    }
                    return true;
                }
                Err(SymError::DecodeError(e)) => {
                    tracing::debug!("{}", trf!("paquete corrupto ignorado: {e}"));
                    continue;
                }
                Err(e) => {
                    tracing::warn!("{}", trf!("error de decodificación: {e}"));
                    return false;
                }
            }
        }
    }

    /// Fills `out` (stereo @ OUT_RATE). Returns frames written; fewer than
    /// requested only at end of file.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        let want = out.len() / 2;
        let mut written = 0;
        while written < want {
            written += self.resampler.pull_output(&mut out[written * 2..want * 2]);
            if written >= want {
                break;
            }
            if !self.pending.is_empty() {
                let n = self.resampler.push_input(&self.pending);
                self.pending.drain(..n * 2);
                continue;
            }
            if self.eof {
                if self.flushed {
                    break;
                }
                // Push a few silent frames so the interpolator emits the tail.
                self.resampler.push_input(&[0.0; 8]);
                self.flushed = true;
                continue;
            }
            if !self.decode_more() {
                self.eof = true;
            }
        }
        written
    }
}

/// Decodes a whole file (bounded by `max_secs`) — used to preload short sounds.
/// Returns `None` if the file is longer than `max_secs` (stream it instead).
pub fn decode_all(path: &Path, max_secs: f64) -> Result<Option<Vec<f32>>, SoundError> {
    let mut d = Decoder::open(path)?;
    if d.duration_s.is_some_and(|s| s > max_secs) {
        return Ok(None);
    }
    let limit = (max_secs * OUT_RATE as f64) as usize * 2;
    let mut out = Vec::new();
    let mut chunk = vec![0.0f32; 8192];
    loop {
        let n = d.read(&mut chunk);
        out.extend_from_slice(&chunk[..n * 2]);
        if out.len() > limit {
            return Ok(None);
        }
        if n * 2 < chunk.len() {
            break;
        }
    }
    Ok(Some(out))
}
