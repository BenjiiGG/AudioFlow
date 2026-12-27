//! Lists the Windows voices and synthesizes a phrase to a WAV file (no playback).
//!
//! `cargo run -p audioflow-windows --example tts_probe -- [salida.wav]`
#[cfg(windows)]
fn main() {
    let voices = audioflow_windows::tts::voices().expect("voices");
    for v in &voices {
        println!("{:<8} {}  ({})", v.language, v.name, v.id);
    }
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tts_probe.wav".into());
    let t = std::time::Instant::now();
    let wav = audioflow_windows::tts::synthesize_wav(
        "Hola, esto es una prueba de AudioFlow.",
        voices.first().map(|v| v.id.as_str()),
        1.0,
    )
    .expect("synthesize");
    std::fs::write(&out, &wav).expect("write");
    println!("{} bytes en {:?} -> {out}", wav.len(), t.elapsed());
}

#[cfg(not(windows))]
fn main() {}
