//! Real-hardware check of MVP 10: a sound file played on the soundboard reaches a
//! virtual cable (what Discord would receive) and is measured on its capture end.
//! Never plays to speakers/headphones.
//!
//! cargo run -p audioflow-soundboard --example vmic_probe -- "<cable>"
//! Use a cable that nothing else is using; `--scan` only measures them all.

#[cfg(windows)]
fn main() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use audioflow_config::{DeviceSettings, SoundDef};
    use audioflow_engine::{devices::cable_pairs, DeviceBackend, Engine};
    use audioflow_routing::{Bus, BusRole, EndpointRef, Graph, Input, InputSource, Output};
    use audioflow_soundboard::{AudioSources, WithInternalSources, SOUNDBOARD_ENDPOINT};

    let Some(needle) = std::env::args().nth(1).map(|n| n.to_lowercase()) else {
        println!("missing argument: part of the name of a cable, or --scan");
        return;
    };
    // -12 dBFS 440 Hz stereo WAV, 3 s.
    let path = std::env::temp_dir().join("audioflow-vmic-probe.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).expect("wav");
    for i in 0..44_100 * 3 {
        let v = 0.251 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin();
        w.write_sample((v * 32767.0) as i16).expect("s");
        w.write_sample((v * 32767.0) as i16).expect("s");
    }
    w.finalize().expect("finalize");

    let sources = AudioSources::new();
    let backend: Arc<dyn DeviceBackend> = Arc::new(WithInternalSources::new(
        Arc::new(audioflow_windows::WasapiBackend::new()),
        sources.clone(),
    ));
    let eps = backend.list_endpoints().expect("endpoints");
    let pairs = cable_pairs(&eps, &DeviceSettings::default());
    if needle == "--scan" {
        // Read-only: open every cable's capture end and report its idle level.
        let ep = |id: &str| EndpointRef {
            id: id.into(),
            name: eps
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.name.clone())
                .unwrap_or_default(),
        };
        let mut g = Graph::default();
        let mut ids = Vec::new();
        let mut seen = Vec::new();
        for p in &pairs {
            if seen.contains(&p.capture_id)
                || !eps.iter().any(|e| e.id == p.capture_id && e.is_active())
            {
                continue;
            }
            seen.push(p.capture_id.clone());
            let id = g
                .add_input(Input {
                    source: InputSource::Capture {
                        endpoint: ep(&p.capture_id),
                    },
                    ..Input::default()
                })
                .expect("in");
            ids.push((id, ep(&p.capture_id).name));
        }
        let mut e = Engine::start(backend, Default::default(), DeviceSettings::default(), g)
            .expect("engine");
        let t = Instant::now();
        let mut best = vec![0f32; ids.len()];
        while t.elapsed() < Duration::from_millis(2500) {
            e.tick();
            std::thread::sleep(Duration::from_millis(50));
            if t.elapsed() > Duration::from_millis(1000) {
                for (k, (id, _)) in ids.iter().enumerate() {
                    if let Some(m) = e.meter(*id) {
                        best[k] = best[k].max(m.take().peak[0]);
                    }
                }
            }
        }
        for ((_, name), b) in ids.iter().zip(best) {
            println!("{:>7.1} dBFS  {name}", 20.0 * b.max(1e-9).log10());
        }
        return;
    }
    let Some(pair) = pairs.iter().find(|p| {
        eps.iter()
            .any(|e| e.id == p.render_id && e.name.to_lowercase().contains(&needle))
    }) else {
        println!("no cable matching {needle}");
        return;
    };
    let ep = |id: &str| EndpointRef {
        id: id.into(),
        name: eps
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.name.clone())
            .unwrap_or_default(),
    };
    let mut g = Graph::default();
    let sb = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep(SOUNDBOARD_ENDPOINT),
            },
            ..Input::default()
        })
        .expect("sb");
    let ret = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep(&pair.capture_id),
            },
            ..Input::default()
        })
        .expect("ret");
    let vmic = g
        .add_bus(Bus {
            role: BusRole::VirtualMic,
            output: Output {
                endpoint: Some(ep(&pair.render_id)),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("vmic");
    let meter = g.add_bus(Bus::default()).expect("meter");
    g.connect(sb, vmic).expect("r1");
    g.connect(ret, meter).expect("r2");
    let mut e =
        Engine::start(backend, Default::default(), DeviceSettings::default(), g).expect("engine");
    let run = |e: &mut Engine, ms: u64, id| {
        let t = Instant::now();
        let mut best = 0f32;
        while t.elapsed() < Duration::from_millis(ms) {
            e.tick();
            std::thread::sleep(Duration::from_millis(50));
            if let Some(m) = e.meter(id) {
                best = best.max(m.take().peak[0]);
            }
        }
        best
    };
    // Warm-up: let the render stream replace whatever the cable buffered before.
    let _ = run(&mut e, 1500, ret);
    let before = run(&mut e, 1000, ret);
    let t0 = Instant::now();
    sources
        .play_sound(&SoundDef {
            id: 1,
            path: path.clone(),
            ..SoundDef::default()
        })
        .expect("play");
    println!("decode+queue took {:?}", t0.elapsed());
    let during = run(&mut e, 2000, ret);
    let db = |x: f32| 20.0 * x.max(1e-9).log10();
    println!(
        "cable capture before: {:.1} dBFS, while playing: {:.1} dBFS (expected ~-12)",
        db(before),
        db(during)
    );
    println!(
        "{}",
        if (db(during) + 12.0).abs() < 1.5 && before < 0.01 {
            "VIRTUAL MIC SOUNDBOARD OK"
        } else {
            "FAILED"
        }
    );
    let _ = std::fs::remove_file(path);
}

#[cfg(not(windows))]
fn main() {}
