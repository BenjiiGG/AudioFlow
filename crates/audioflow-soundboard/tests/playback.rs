//! Decoding + playback through the real engine (simulated devices).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use audioflow_config::{DeviceSettings, EngineSettings, SoundDef};
use audioflow_engine::sim::SimulatedBackend;
use audioflow_engine::Engine;
use audioflow_routing::{Bus, EndpointRef, Graph, Input, InputSource, Output};
use audioflow_soundboard::{decode, AudioSources, WithInternalSources, SOUNDBOARD_ENDPOINT};

fn wav(name: &str, rate: u32, channels: u16, secs: f32, amp: f32) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("audioflow-test-{name}-{}.wav", std::process::id()));
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).expect("create wav");
    for i in 0..(rate as f32 * secs) as usize {
        let v = amp * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin();
        for _ in 0..channels {
            w.write_sample((v * 32767.0) as i16).expect("sample");
        }
    }
    w.finalize().expect("finalize");
    path
}

#[test]
fn decodes_and_resamples_wav_to_48k_stereo() {
    let p = wav("dec", 44_100, 1, 1.0, 0.5);
    let data = decode::decode_all(&p, 20.0)
        .expect("decode")
        .expect("preloaded");
    let frames = data.len() / 2;
    assert!((frames as i64 - 48_000).abs() < 50, "{frames} frames");
    let peak = data.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
    assert_eq!(data[1000], data[1001], "mono duplicated to both channels");
    let _ = std::fs::remove_file(p);
}

#[test]
fn rejects_non_audio_file() {
    let p = std::env::temp_dir().join(format!("audioflow-test-bad-{}.wav", std::process::id()));
    std::fs::write(&p, b"definitely not audio").expect("write");
    assert!(decode::decode_all(&p, 20.0).is_err());
    let _ = std::fs::remove_file(p);
}

#[test]
fn soundboard_plays_through_engine_to_headphones() {
    let sources = AudioSources::new();
    let sim = Arc::new(SimulatedBackend::new());
    let probe = sim.headphones_probe();
    let backend = Arc::new(WithInternalSources::new(sim, sources.clone()));
    let ep = |id: &str| EndpointRef {
        id: id.into(),
        name: id.into(),
    };
    let mut g = Graph::default();
    let sb = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep(SOUNDBOARD_ENDPOINT),
            },
            ..Input::default()
        })
        .expect("in");
    let hp = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep("sim-headphones")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("bus");
    g.connect(sb, hp).expect("route");
    let mut e = Engine::start(
        backend,
        EngineSettings {
            block_frames: 128,
            ..EngineSettings::default()
        },
        DeviceSettings::default(),
        g,
    )
    .expect("engine");
    let run = |e: &mut Engine, ms: u64| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(ms) {
            e.tick();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    run(&mut e, 800);
    let _ = probe.take_peak();
    run(&mut e, 200);
    assert!(probe.take_peak() < 1e-4, "silent before playing");

    let path = wav("sb", 48_000, 2, 2.0, 0.4);
    let s = SoundDef {
        id: 7,
        path: path.clone(),
        ..SoundDef::default()
    };
    sources.play_sound(&s).expect("play");
    assert!(sources.is_playing(7));
    run(&mut e, 500);
    let peak = probe.take_peak();
    assert!((peak - 0.4).abs() < 0.03, "sound at headphones: {peak}");
    sources.stop_all_sounds();
    run(&mut e, 400);
    let _ = probe.take_peak();
    run(&mut e, 200);
    assert!(probe.take_peak() < 1e-4, "stop all silences");
    let _ = std::fs::remove_file(path);
}

#[test]
fn long_file_is_streamed_and_player_advances() {
    let a = wav("pa", 48_000, 2, 0.3, 0.3);
    let b = wav("pb", 48_000, 2, 0.3, 0.3);
    let sources = AudioSources::new();
    sources.with_player(|p| {
        p.playlist = vec![a.clone(), b.clone()];
        p.repeat = audioflow_config::RepeatMode::Off;
        p.fade_ms = 0.0;
        p.play_index(0);
    });
    // Drive the player mixer directly (what the source thread does).
    let mut buf = vec![0.0f32; 960];
    let mut saw_second = false;
    for _ in 0..200 {
        sources.with_player(|p| {
            p.mixer.mix(&mut buf);
            p.after_mix();
            if p.current_index() == Some(1) {
                saw_second = true;
            }
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(saw_second, "advanced to the second track");
    assert_eq!(
        sources.with_player(|p| p.current_index()),
        None,
        "stopped after last track (repeat off)"
    );
    let _ = (std::fs::remove_file(a), std::fs::remove_file(b));
}
