//! Per-application capture probe (process loopback). Read-only: it only
//! captures, nothing is played or sent to any device.
//!
//! ```text
//! cargo run -p audioflow-windows --example app_probe            # list audio apps
//! cargo run -p audioflow-windows --example app_probe -- --app Spotify.exe --secs 5
//! cargo run -p audioflow-windows --example app_probe -- --engine --app Spotify.exe
//! ```
//! `--engine` runs the full engine (channel with the application source, no
//! output bus) and prints the channel meter instead of the raw stream peak.

#[cfg(windows)]
fn main() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use audioflow_engine::backend::{CaptureSink, DeviceBackend, StreamInfo};

    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let secs: u64 = arg("--secs").and_then(|s| s.parse().ok()).unwrap_or(5);

    let Some(app) = arg("--app") else {
        let sessions = audioflow_windows::sessions::list_sessions().expect("sessions");
        println!("Aplicaciones con sesión de audio:");
        for s in sessions
            .iter()
            .filter(|s| !s.is_system_sounds && !s.exe.is_empty())
        {
            println!(
                "  {:<28} {:<20} activa={} raíz={:?} en «{}»",
                s.exe,
                s.label(),
                s.active,
                audioflow_windows::app_capture::find_root_process(&s.exe),
                s.endpoint_name
            );
        }
        return;
    };

    if args.iter().any(|a| a == "--engine") {
        use audioflow_config::{DeviceSettings, EngineSettings};
        use audioflow_routing::{Graph, Input, InputSource};
        let mut g = Graph::default();
        let id = g
            .add_input(Input {
                name: "App".into(),
                source: InputSource::Application {
                    process_name: app.clone(),
                    label: app.clone(),
                },
                ..Input::default()
            })
            .expect("input");
        let backend = Arc::new(audioflow_windows::WasapiBackend::new());
        let mut e = audioflow_engine::Engine::start(
            backend,
            EngineSettings::default(),
            DeviceSettings::default(),
            g,
        )
        .expect("engine");
        let t = Instant::now();
        let mut last = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            e.tick();
            std::thread::sleep(Duration::from_millis(50));
            if last.elapsed() >= Duration::from_millis(500) {
                last = Instant::now();
                let st = e.input_stream(id).map(|r| r.state);
                let m = e.meter(id).map(|m| m.take().peak);
                println!("estado={st:?} medidor={m:?}");
            }
        }
        return;
    }

    struct Peak(Arc<AtomicU32>, Arc<AtomicU32>);
    impl CaptureSink for Peak {
        fn on_start(&mut self, info: &StreamInfo) {
            println!("abierto: {info:?}");
        }
        fn on_frames(&mut self, data: &[f32]) {
            let p = data.iter().fold(0f32, |m, s| m.max(s.abs()));
            self.0.fetch_max(p.to_bits(), Ordering::Relaxed);
            self.1.fetch_add(data.len() as u32, Ordering::Relaxed);
        }
    }
    let peak = Arc::new(AtomicU32::new(0));
    let samples = Arc::new(AtomicU32::new(0));
    let backend = audioflow_windows::WasapiBackend::new();
    println!("en ejecución: {}", backend.app_running(&app));
    let h = backend
        .open_app_capture(&app, Box::new(Peak(peak.clone(), samples.clone())))
        .expect("open");
    for _ in 0..secs * 2 {
        std::thread::sleep(Duration::from_millis(500));
        let p = f32::from_bits(peak.swap(0, Ordering::Relaxed));
        let db = 20.0 * p.max(1e-9).log10();
        println!(
            "pico {p:.4} ({db:.1} dBFS), muestras {} , estado {:?}",
            samples.swap(0, Ordering::Relaxed),
            h.status()
        );
    }
}

#[cfg(not(windows))]
fn main() {}
