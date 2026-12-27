//! Diagnostic report to paste in a public issue: enough to understand an audio
//! problem and nothing about who sends it. It is written in English for
//! everybody, and it never contains names: devices, applications, profiles,
//! channels and folders often carry the name of a person or say what they use.

use std::fmt::Write as _;
use std::sync::atomic::Ordering;

use audioflow_config::AppConfig;
use audioflow_engine::backend::DeviceKind;
use audioflow_engine::{Engine, StreamKind, StreamState};
use audioflow_routing::InputSource;

/// Codes such as 0x88890008 in a Windows message: the only part of an error that
/// is kept, because the rest may name a device or a folder.
fn codes(message: &str) -> String {
    let found: Vec<&str> = message
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| {
            let hex = w.strip_prefix("0x").or_else(|| w.strip_prefix("0X"));
            hex.is_some_and(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .collect();
    if found.is_empty() {
        "no code".into()
    } else {
        found.join(" ")
    }
}

pub fn text(engine: Option<&Engine>, simulated: bool, cfg: &AppConfig) -> String {
    let mut t = String::new();
    // Writing to a String cannot fail.
    let _ = write(&mut t, engine, simulated, cfg);
    t
}

fn write(
    t: &mut String,
    engine: Option<&Engine>,
    simulated: bool,
    cfg: &AppConfig,
) -> std::fmt::Result {
    writeln!(t, "AudioFlow {}", env!("CARGO_PKG_VERSION"))?;
    #[cfg(windows)]
    writeln!(t, "Windows {}", audioflow_windows::language::version())?;
    let s = &cfg.engine;
    writeln!(
        t,
        "Engine: {} Hz, block {}, margin {}, low latency {}",
        s.sample_rate, s.block_frames, s.buffer_margin_blocks, s.low_latency_devices
    )?;
    let g = cfg.graph();
    let count = |f: fn(&InputSource) -> bool| g.inputs.iter().filter(|i| f(&i.source)).count();
    writeln!(
        t,
        "Mixer: {} inputs ({} applications), {} buses, {} sends",
        g.inputs.len(),
        count(|s| matches!(s, InputSource::Application { .. })),
        g.buses.len(),
        g.sends.len()
    )?;
    let filters = g.inputs.iter().map(|i| &i.filters);
    let filters = filters.chain(g.buses.iter().map(|b| &b.filters));
    let filters = filters.flatten().filter(|f| f.enabled);
    // The name of the variant, without its parameters.
    let mut kinds: Vec<String> = filters
        .map(|f| format!("{:?}", f.kind))
        .filter_map(|k| Some(k.split([' ', '(']).next()?.to_owned()))
        .collect();
    kinds.sort();
    kinds.dedup();
    writeln!(t, "Filters in use: {}", or_none(&kinds.join(", ")))?;
    let r = &cfg.recording;
    writeln!(
        t,
        "Recording: {} rules on, replay buffer {}",
        r.rules.iter().filter(|r| r.enabled).count(),
        if r.replay.enabled { "on" } else { "off" }
    )?;

    let Some(e) = engine else {
        return writeln!(t, "Engine not started");
    };
    let st = e.stats();
    writeln!(
        t,
        "Running: {}, load {:.1} % (max {:.1} %), resyncs {}, rejected parameters {}, simulated {simulated}",
        st.running.load(Ordering::Relaxed),
        st.load_permille.load(Ordering::Relaxed) as f32 / 10.0,
        st.max_load_permille.load(Ordering::Relaxed) as f32 / 10.0,
        st.late_resyncs.load(Ordering::Relaxed),
        st.rejected_params.load(Ordering::Relaxed),
    )?;
    let kind = |k| e.endpoints().iter().filter(|d| d.kind == k).count();
    writeln!(
        t,
        "Devices: {} physical, {} virtual",
        kind(DeviceKind::Physical),
        kind(DeviceKind::Virtual)
    )?;
    writeln!(t, "Streams:")?;
    for (n, r) in e.stream_reports().iter().enumerate() {
        let what = match r.key.kind {
            StreamKind::Capture => "input",
            StreamKind::Loopback => "loopback",
            StreamKind::Application => "application",
            StreamKind::Render => "output",
        };
        let device = e.endpoints().iter().find(|d| d.id == r.key.endpoint_id);
        let class = match device.map(|d| d.kind) {
            Some(DeviceKind::Physical) => " physical",
            Some(DeviceKind::Virtual) => " virtual",
            Some(DeviceKind::Internal) => " internal",
            None => "",
        };
        let state = match &r.state {
            StreamState::Running => "running".to_owned(),
            StreamState::Starting => "starting".to_owned(),
            StreamState::Waiting => "waiting".to_owned(),
            StreamState::Failed(m) => format!("FAILED ({})", codes(m)),
        };
        write!(t, "  {}. {what}{class}: {state}", n + 1)?;
        if let Some(i) = r.info {
            write!(
                t,
                ", {} Hz {} ch, period {}, buffer {}, latency {:.1} ms",
                i.sample_rate,
                i.channels,
                i.period_frames,
                i.buffer_frames,
                e.estimated_latency_ms(r).unwrap_or_default()
            )?;
        }
        writeln!(
            t,
            ", drift {:+} ppm, underruns {}, overruns {}",
            r.stats.correction_ppm.load(Ordering::Relaxed),
            r.stats.underruns.load(Ordering::Relaxed),
            r.stats.overruns.load(Ordering::Relaxed)
        )?;
    }
    Ok(())
}

fn or_none(s: &str) -> &str {
    if s.is_empty() {
        "none"
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use audioflow_engine::sim::SimulatedBackend;
    use audioflow_routing::EndpointRef;
    use std::sync::Arc;

    #[test]
    fn only_the_code_of_an_error_is_kept() {
        let m = r"error del sistema de audio: Cascos de Ana (0x88890008) C:\Users\ejemplo 0x12";
        assert_eq!(codes(m), "0x88890008");
        assert_eq!(codes("dispositivo no encontrado: Cascos de Ana"), "no code");
    }

    #[test]
    fn the_report_never_names_anything() {
        let mut cfg = AppConfig::default();
        cfg.profiles[0].name = "Perfil de Ana".into();
        cfg.recording.folder = r"D:\Ana\Grabaciones".into();
        let g = cfg.graph_mut();
        g.inputs[0].name = "Micro de Ana".into();
        g.inputs[0].source = InputSource::Capture {
            endpoint: EndpointRef {
                id: "ana-headset".into(),
                name: "Cascos de Ana".into(),
            },
        };
        g.inputs[1].source = InputSource::Application {
            process_name: "AnaChat.exe".into(),
            label: "AnaChat".into(),
        };
        let sim = Arc::new(SimulatedBackend::new().with_apps(&["AnaChat.exe"]));
        let graph = cfg.graph().clone();
        let mut e = Engine::start(sim, cfg.engine.clone(), cfg.devices.clone(), graph).unwrap();
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < 300 {
            e.tick();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let t = text(Some(&e), true, &cfg);
        assert!(t.contains("1. "), "{t}");
        assert!(t.contains("application"), "{t}");
        assert!(!t.to_lowercase().contains("ana"), "{t}");
        for d in e.endpoints() {
            assert!(!t.contains(&d.name) && !t.contains(&d.id), "{t}");
        }
        assert!(text(None, true, &cfg).contains("Engine not started"));
    }
}
