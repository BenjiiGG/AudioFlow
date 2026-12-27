//! Hardware probe: lists endpoints, cable pairs and app sessions, and optionally
//! runs a 2-second real round trip through a virtual cable.
//!
//! cargo run -p audioflow-windows --example probe
//! cargo run -p audioflow-windows --example probe -- --cable "<cable>"
//!
//! The round trip plays a quiet (-20 dBFS) 1 kHz tone into the cable's render end
//! only (never to speakers) and measures it on the cable's capture end.

#[cfg(windows)]
fn main() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use audioflow_config::DeviceSettings;
    use audioflow_engine::backend::Direction;
    use audioflow_engine::{devices::cable_pairs, DeviceBackend, Engine};
    use audioflow_routing::{Bus, EndpointRef, Graph, Input, InputSource, Output};
    use audioflow_windows::WasapiBackend;

    let backend = Arc::new(WasapiBackend::new());
    let eps = backend.list_endpoints().expect("enumeration");
    println!("== {} endpoints ==", eps.len());
    for e in &eps {
        let fmt = e
            .mix_format
            .map(|f| format!("{} Hz {}ch {:?}", f.sample_rate, f.channels, f.format))
            .unwrap_or_default();
        println!(
            "{:<7} {:<10} {:<8} {}{} | iface='{}' | {}",
            if e.direction == Direction::Render {
                "RENDER"
            } else {
                "CAPTURE"
            },
            format!("{:?}", e.state),
            format!("{:?}", e.kind),
            e.name,
            if e.is_default { " [default]" } else { "" },
            e.interface_name,
            fmt
        );
    }
    let pairs = cable_pairs(&eps, &DeviceSettings::default());
    println!("== {} cable pairs ==", pairs.len());
    for p in &pairs {
        let n = |id: &str| {
            eps.iter()
                .find(|e| e.id == id)
                .map(|e| e.name.clone())
                .unwrap_or_default()
        };
        println!("  {}  ->  {}", n(&p.render_id), n(&p.capture_id));
    }
    match audioflow_windows::sessions::list_sessions() {
        Ok(s) => {
            println!("== {} app sessions ==", s.len());
            for x in s {
                println!(
                    "  {:<28} pid={:<6} vol={:.2} mute={} active={} on '{}'",
                    x.label(),
                    x.pid,
                    x.volume,
                    x.muted,
                    x.active,
                    x.endpoint_name
                );
            }
        }
        Err(e) => println!("sessions error: {e}"),
    }

    let args: Vec<String> = std::env::args().collect();
    let Some(pos) = args.iter().position(|a| a == "--cable") else {
        return;
    };
    let Some(needle) = args.get(pos + 1).map(|n| n.to_lowercase()) else {
        println!("--cable needs part of the name of a cable");
        return;
    };
    let Some(pair) = pairs.iter().find(|p| {
        eps.iter()
            .any(|e| e.id == p.render_id && e.name.to_lowercase().contains(&needle))
    }) else {
        println!("no cable pair matching '{needle}'");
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
    let tone = g
        .add_input(Input {
            source: InputSource::TestTone {
                freq_hz: 1000.0,
                level_db: -20.0,
            },
            ..Input::default()
        })
        .expect("tone");
    let ret = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep(&pair.capture_id),
            },
            ..Input::default()
        })
        .expect("ret");
    let out = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep(&pair.render_id)),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("bus");
    let sink = g.add_bus(Bus::default()).expect("sink"); // metering only, no device
    g.connect(tone, out).expect("r1");
    g.connect(ret, sink).expect("r2");
    let mut engine =
        Engine::start(backend, Default::default(), DeviceSettings::default(), g).expect("engine");
    let t = Instant::now();
    let mut best = 0f32;
    let secs: u64 = args
        .iter()
        .position(|a| a == "--secs")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let mut last_report = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if last_report.elapsed() >= Duration::from_secs(1) {
            last_report = Instant::now();
            for r in engine.stream_reports() {
                print!(
                    "[{}: u={} fill={}/{}] ",
                    r.name.split(" (").next().unwrap_or(""),
                    r.stats.underruns.load(std::sync::atomic::Ordering::Relaxed),
                    r.stats
                        .fill_frames
                        .load(std::sync::atomic::Ordering::Relaxed),
                    r.stats
                        .target_frames
                        .load(std::sync::atomic::Ordering::Relaxed)
                );
            }
            println!();
        }
        engine.tick();
        std::thread::sleep(Duration::from_millis(50));
        if t.elapsed() > Duration::from_secs(1) {
            if let Some(m) = engine.meter(ret) {
                best = best.max(m.take().peak[0]);
            }
        }
    }
    for r in engine.stream_reports() {
        println!(
            "stream '{}' {:?} {:?} underruns={} overruns={} drift={}ppm latency~{:.1}ms",
            r.name,
            r.state,
            r.info.map(|i| (i.sample_rate, i.channels, i.period_frames)),
            r.stats.underruns.load(std::sync::atomic::Ordering::Relaxed),
            r.stats.overruns.load(std::sync::atomic::Ordering::Relaxed),
            r.stats
                .correction_ppm
                .load(std::sync::atomic::Ordering::Relaxed),
            engine.estimated_latency_ms(&r).unwrap_or(0.0),
        );
    }
    let db = 20.0 * best.max(1e-9).log10();
    println!("round trip peak: {best:.4} ({db:.1} dBFS, expected ~-20 dBFS)");
    println!(
        "{}",
        if (db + 20.0).abs() < 1.5 {
            "ROUND TRIP OK"
        } else {
            "ROUND TRIP FAILED"
        }
    );
}

#[cfg(not(windows))]
fn main() {
    eprintln!("probe requires Windows");
}
