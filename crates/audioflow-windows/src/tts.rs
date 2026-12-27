//! Text to speech with the Windows voices (`Windows.Media.SpeechSynthesis`).
//!
//! Produces a complete WAV file in memory; the soundboard plays or stores it
//! like any other sound. Blocking: call from a worker thread.

use windows::core::HSTRING;
use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;

use crate::com::ComGuard;

#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub id: String,
    /// e.g. "Microsoft Helena".
    pub name: String,
    /// BCP-47 tag, e.g. "es-ES".
    pub language: String,
}

fn info(v: &VoiceInformation) -> windows::core::Result<Voice> {
    Ok(Voice {
        id: v.Id()?.to_string_lossy(),
        name: v.DisplayName()?.to_string_lossy(),
        language: v.Language()?.to_string_lossy(),
    })
}

/// Installed voices (Spanish ones first).
pub fn voices() -> windows::core::Result<Vec<Voice>> {
    let _com = ComGuard::new();
    let all = SpeechSynthesizer::AllVoices()?;
    let mut out = Vec::new();
    for i in 0..all.Size()? {
        if let Ok(v) = all.GetAt(i).and_then(|v| info(&v)) {
            out.push(v);
        }
    }
    out.sort_by_key(|v| (!v.language.starts_with("es"), v.name.clone()));
    Ok(out)
}

/// Speaks `text` with `voice_id` (or the default voice) into a WAV file image.
/// `rate` is the speaking rate, 0.5..3.0 (1 = normal).
pub fn synthesize_wav(
    text: &str,
    voice_id: Option<&str>,
    rate: f64,
) -> windows::core::Result<Vec<u8>> {
    let _com = ComGuard::new();
    let synth = SpeechSynthesizer::new()?;
    if let Some(id) = voice_id {
        let all = SpeechSynthesizer::AllVoices()?;
        for i in 0..all.Size()? {
            let v = all.GetAt(i)?;
            if v.Id()?.to_string_lossy() == id {
                synth.SetVoice(&v)?;
                break;
            }
        }
    }
    synth.Options()?.SetSpeakingRate(rate.clamp(0.5, 3.0))?;
    let stream = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
        .join()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}
