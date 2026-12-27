//! End-to-end engine tests on the simulated backend (real threads, real timing,
//! independent device clocks with skew). No hardware involved.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use audioflow_config::{DeviceSettings, EngineSettings};
use audioflow_engine::sim::SimulatedBackend;
use audioflow_engine::{Engine, ParamChange, StreamState};
use audioflow_routing::{Bus, EndpointRef, Graph, Input, InputSource, NodeId, Output};

fn ep(id: &str) -> EndpointRef {
    EndpointRef {
        id: id.into(),
        name: id.into(),
    }
}

fn run_for(engine: &mut Engine, d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d {
        engine.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn mic_to_headphones() -> (Graph, NodeId, NodeId) {
    let mut g = Graph::default();
    let mic = g
        .add_input(Input {
            name: "Mic".into(),
            source: InputSource::Capture {
                endpoint: ep("sim-mic"),
            },
            ..Input::default()
        })
        .expect("mic");
    let hp = g
        .add_bus(Bus {
            name: "HP".into(),
            output: Output {
                endpoint: Some(ep("sim-headphones")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("hp");
    g.connect(mic, hp).expect("route");
    (g, mic, hp)
}

fn settings() -> EngineSettings {
    EngineSettings {
        block_frames: 128,
        ..EngineSettings::default()
    }
}

#[test]
fn mic_reaches_headphones_and_mute_silences_it() {
    let sim = Arc::new(SimulatedBackend::new());
    let probe = sim.headphones_probe();
    let (g, mic, _) = mic_to_headphones();
    let mut e =
        Engine::start(sim.clone(), settings(), DeviceSettings::default(), g).expect("start");
    run_for(&mut e, Duration::from_millis(1500));
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(300));
    let peak = probe.take_peak();
    assert!(
        (peak - 0.5).abs() < 0.05,
        "expected -6 dBFS sine at headphones, got {peak}"
    );

    e.set_param(ParamChange::InputMute(mic, true))
        .expect("mute");
    run_for(&mut e, Duration::from_millis(400));
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(200));
    assert!(probe.take_peak() < 1e-4, "mute must silence the output");
    assert!(e.stats().blocks.load(Ordering::Relaxed) > 100);
}

#[test]
fn drift_between_device_clocks_stays_bounded() {
    let sim = Arc::new(SimulatedBackend::with_skew(400.0, -400.0));
    let (g, _, _) = mic_to_headphones();
    let mut e = Engine::start(sim, settings(), DeviceSettings::default(), g).expect("start");
    run_for(&mut e, Duration::from_secs(4));
    for r in e.stream_reports() {
        assert_eq!(r.state, StreamState::Running, "{}", r.name);
        let fill = r.stats.fill_frames.load(Ordering::Relaxed) as i64;
        let target = r.stats.target_frames.load(Ordering::Relaxed) as i64;
        assert!(
            fill < target * 3,
            "{}: ring grew to {fill} (target {target})",
            r.name
        );
        let under = r.stats.underruns.load(Ordering::Relaxed);
        assert!(under <= 3, "{}: {under} underruns", r.name);
    }
}

#[test]
fn audio_travels_through_virtual_cable_pair() {
    // mic -> bus(cable-in) ; cable-out -> bus(headphones)
    let sim = Arc::new(SimulatedBackend::new());
    let probe = sim.headphones_probe();
    let mut g = Graph::default();
    let mic = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep("sim-mic"),
            },
            ..Input::default()
        })
        .expect("mic");
    let ret = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep("sim-cable-out"),
            },
            ..Input::default()
        })
        .expect("ret");
    let vmic = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep("sim-cable-in")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("vmic");
    let hp = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep("sim-headphones")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("hp");
    g.connect(mic, vmic).expect("r1");
    g.connect(ret, hp).expect("r2");
    let mut e = Engine::start(sim, settings(), DeviceSettings::default(), g).expect("start");
    assert!(e.wait_ready(Duration::from_secs(5)));
    assert!(e.issues().is_empty(), "{:?}", e.issues());
    run_for(&mut e, Duration::from_millis(2000));
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(300));
    let peak = probe.take_peak();
    assert!(
        (peak - 0.5).abs() < 0.08,
        "signal through 44.1 kHz cable: {peak}"
    );
}

#[test]
fn feedback_loop_through_cable_is_reported() {
    let sim = Arc::new(SimulatedBackend::new());
    let mut g = Graph::default();
    let ret = g
        .add_input(Input {
            source: InputSource::Capture {
                endpoint: ep("sim-cable-out"),
            },
            ..Input::default()
        })
        .expect("ret");
    let b = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep("sim-cable-in")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("bus");
    g.connect(ret, b).expect("route");
    let mut e = Engine::start(sim, settings(), DeviceSettings::default(), g).expect("start");
    assert!(e.wait_ready(Duration::from_secs(5)));
    assert_eq!(e.cable_pairs().len(), 1);
    assert!(e
        .issues()
        .iter()
        .any(|i| matches!(i.kind, audioflow_routing::IssueKind::FeedbackLoop { .. })));
}

#[test]
fn unplugged_output_recovers_and_fallback_is_used() {
    let sim = Arc::new(SimulatedBackend::new());
    let probe = sim.headphones_probe();
    let (mut g, _, hp) = mic_to_headphones();
    // Fallback explicitly configured by the user: the virtual cable.
    g.bus_mut(hp).expect("hp").output.fallback = Some(ep("sim-cable-in"));
    let mut e =
        Engine::start(sim.clone(), settings(), DeviceSettings::default(), g).expect("start");
    run_for(&mut e, Duration::from_millis(800));

    sim.set_present("sim-headphones", false);
    run_for(&mut e, Duration::from_millis(3000));
    let res = e.bus_output(hp).expect("resolution");
    assert!(res.using_fallback, "should switch to configured fallback");
    assert_eq!(res.key.endpoint_id, "sim-cable-in");

    sim.set_present("sim-headphones", true);
    run_for(&mut e, Duration::from_millis(3500));
    let res = e.bus_output(hp).expect("resolution");
    assert!(
        !res.using_fallback,
        "should return to primary when it comes back"
    );
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(1500));
    assert!(probe.take_peak() > 0.4, "audio restored on primary");
}

#[test]
fn application_capture_survives_app_restart() {
    let sim = Arc::new(SimulatedBackend::new());
    let probe = sim.headphones_probe();
    let mut g = Graph::default();
    let app = g
        .add_input(Input {
            name: "Música".into(),
            source: InputSource::Application {
                process_name: "SimApp.exe".into(),
                label: "SimApp".into(),
            },
            ..Input::default()
        })
        .expect("app");
    let hp = g
        .add_bus(Bus {
            output: Output {
                endpoint: Some(ep("sim-headphones")),
                ..Output::default()
            },
            ..Bus::default()
        })
        .expect("hp");
    g.connect(app, hp).expect("route");
    let mut e =
        Engine::start(sim.clone(), settings(), DeviceSettings::default(), g).expect("start");
    run_for(&mut e, Duration::from_millis(1500));
    assert_eq!(
        e.input_stream(app).expect("stream").state,
        StreamState::Running
    );
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(300));
    let peak = probe.take_peak();
    assert!((peak - 0.5).abs() < 0.05, "app audio at headphones: {peak}");

    // The app exits: the channel goes silent and waits for it.
    sim.set_app_running("simapp.exe", false);
    run_for(&mut e, Duration::from_millis(2500));
    assert_eq!(
        e.input_stream(app).expect("stream").state,
        StreamState::Waiting
    );
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(200));
    assert!(probe.take_peak() < 1e-4, "silence while the app is closed");

    // The app starts again: capture resumes on its own.
    sim.set_app_running("simapp.exe", true);
    run_for(&mut e, Duration::from_millis(3500));
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(300));
    assert!(probe.take_peak() > 0.4, "app audio back after restart");
}

#[test]
fn record_bus_exposes_post_fader_tap() {
    use audioflow_routing::BusRole;
    let sim = Arc::new(SimulatedBackend::new());
    let (mut g, mic, _) = mic_to_headphones();
    let rec = g
        .add_bus(Bus {
            name: "Grabación".into(),
            role: BusRole::Record,
            ..Bus::default()
        })
        .expect("rec");
    g.connect(mic, rec).expect("route");
    let mut e = Engine::start(sim, settings(), DeviceSettings::default(), g).expect("start");
    let tone = InputSource::TestTone {
        freq_hz: 100.0,
        level_db: -20.0,
    };
    let mut g2 = e.graph().clone();
    let extra = g2
        .add_input(Input {
            source: tone,
            ..Input::default()
        })
        .expect("tone");
    e.apply_graph(g2).expect("graph");
    let taps = e.record_taps();
    assert_eq!(taps.len(), 1, "only the routed input is tapped");
    // Rule triggers can ask for channels that go nowhere; both share a clock.
    e.set_extra_taps([extra].into()).expect("extra");
    let both = e.record_taps();
    assert_eq!(both.len(), 2);
    assert!(Arc::ptr_eq(&both[0].1, &taps[0].1), "existing tap is kept");
    run_for(&mut e, Duration::from_millis(100));
    assert!(both[0].1.clock().abs_diff(both[1].1.clock()) <= 256);
    assert!(both[1].1.clock() > 1000);
    e.set_extra_taps(Default::default()).expect("none");
    assert_eq!(e.record_taps().len(), 1);
    let (id, tap) = &taps[0];
    assert_eq!(*id, mic);
    let mut cur = tap.arm();
    run_for(&mut e, Duration::from_millis(1000));
    let mut out = Vec::new();
    tap.pull(&mut cur, &mut out);
    // ~1 s of interleaved stereo at 48 kHz, the -6 dBFS sine.
    assert!(
        out.len() > 70_000 && out.len() < 110_000,
        "{} samples",
        out.len()
    );
    let peak = out[out.len() / 2..]
        .iter()
        .fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.05, "peak {peak}");

    e.set_param(ParamChange::InputMute(mic, true))
        .expect("mute");
    run_for(&mut e, Duration::from_millis(400));
    out.clear();
    tap.pull(&mut cur, &mut out);
    run_for(&mut e, Duration::from_millis(200));
    out.clear();
    tap.pull(&mut cur, &mut out);
    assert!(
        out.iter().all(|s| s.abs() < 1e-4),
        "muted channel records silence"
    );
}

/// Longest time the caller of the engine was kept waiting.
fn timed<R>(worst: &mut Duration, f: impl FnOnce() -> R) -> R {
    let t = Instant::now();
    let r = f();
    *worst = (*worst).max(t.elapsed());
    r
}

/// Generous for a loaded machine, far below the simulated 1.2 s driver.
const NOT_BLOCKED: Duration = Duration::from_millis(400);

#[test]
fn a_slow_device_never_blocks_the_caller() {
    let sim = Arc::new(SimulatedBackend::new());
    sim.set_open_delay("sim-headphones", Duration::from_millis(1200));
    let probe = sim.headphones_probe();
    let (g, mic, hp) = mic_to_headphones();
    let mut worst = Duration::ZERO;
    let mut e = timed(&mut worst, || {
        Engine::start(
            sim.clone(),
            settings(),
            DeviceSettings::default(),
            g.clone(),
        )
        .expect("start")
    });
    let mut seen_starting = false;
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(800) {
        timed(&mut worst, || e.tick());
        timed(&mut worst, || {
            e.apply_graph(g.clone()).expect("rebuild");
            e.set_param(ParamChange::InputFader(mic, 0.0))
                .expect("param");
        });
        seen_starting |= e
            .output_stream(hp)
            .is_some_and(|r| r.state == StreamState::Starting);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(worst < NOT_BLOCKED, "caller waited {worst:?}");
    assert!(seen_starting);
    // The rest keeps working while one device is slow.
    assert_eq!(
        e.input_stream(mic).expect("mic").state,
        StreamState::Running
    );
    run_for(&mut e, Duration::from_millis(1500));
    let _ = probe.take_peak();
    run_for(&mut e, Duration::from_millis(300));
    assert!((probe.take_peak() - 0.5).abs() < 0.05);
    assert_eq!(sim.open_streams("sim-headphones"), 1);
    // What piled up while attaching does not stay as extra latency.
    let r = e.output_stream(hp).expect("output");
    let fill = r.stats.fill_frames.load(Ordering::Relaxed);
    let target = r.stats.target_frames.load(Ordering::Relaxed);
    assert!(fill < target * 3, "fill {fill}, target {target}");

    sim.set_open_delay("sim-headphones", Duration::ZERO);
    let done = timed(&mut worst, || e.shutdown());
    assert!(worst < NOT_BLOCKED, "caller waited {worst:?}");
    done.recv_timeout(Duration::from_secs(5)).expect("closed");
    assert_eq!(sim.open_streams("sim-headphones"), 0);
    assert_eq!(sim.open_streams("sim-mic"), 0);
}

#[test]
fn results_for_an_old_selection_are_discarded() {
    let sim = Arc::new(SimulatedBackend::new());
    sim.set_open_delay("sim-headphones", Duration::from_millis(500));
    let probe = sim.headphones_probe();
    let (g, _, hp) = mic_to_headphones();
    let mut to_cable = g.clone();
    to_cable.bus_mut(hp).expect("hp").output.endpoint = Some(ep("sim-cable-in"));
    let mut e = Engine::start(
        sim.clone(),
        settings(),
        DeviceSettings::default(),
        g.clone(),
    )
    .expect("start");
    run_for(&mut e, Duration::from_millis(150));
    assert_eq!(sim.open_streams("sim-headphones"), 0, "still opening");

    // The user picks another output before the first one is ready.
    e.apply_graph(to_cable.clone()).expect("cable");
    run_for(&mut e, Duration::from_millis(900));
    assert_eq!(sim.open_streams("sim-headphones"), 0, "stale device closed");
    assert_eq!(sim.open_streams("sim-cable-in"), 1);
    assert_eq!(
        e.output_stream(hp).expect("out").key.endpoint_id,
        "sim-cable-in"
    );
    assert_eq!(probe.take_peak(), 0.0, "nothing was played on it");

    // Back and forth: only the last request survives, once.
    e.apply_graph(g.clone()).expect("hp");
    run_for(&mut e, Duration::from_millis(100));
    e.apply_graph(to_cable).expect("cable");
    run_for(&mut e, Duration::from_millis(100));
    e.apply_graph(g).expect("hp");
    run_for(&mut e, Duration::from_millis(1200));
    assert_eq!(sim.open_streams("sim-headphones"), 1);
    assert_eq!(sim.open_streams("sim-cable-in"), 0);
    assert!(probe.take_peak() > 0.4);
}

#[test]
fn disabling_or_quitting_while_opening_leaves_nothing_open() {
    use audioflow_config::DeviceMeta;
    let sim = Arc::new(SimulatedBackend::new());
    sim.set_open_delay("sim-headphones", Duration::from_millis(400));
    let (g, _, _) = mic_to_headphones();
    let mut e = Engine::start(
        sim.clone(),
        settings(),
        DeviceSettings::default(),
        g.clone(),
    )
    .expect("start");
    run_for(&mut e, Duration::from_millis(100));
    let mut d = DeviceSettings::default();
    d.meta.insert(
        "sim-headphones".into(),
        DeviceMeta {
            disabled: true,
            ..DeviceMeta::default()
        },
    );
    e.set_device_settings(d).expect("disable");
    run_for(&mut e, Duration::from_millis(700));
    assert_eq!(sim.open_streams("sim-headphones"), 0);

    // Quit with an open in flight.
    e.set_device_settings(DeviceSettings::default())
        .expect("enable");
    run_for(&mut e, Duration::from_millis(100));
    drop(e);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(sim.open_streams("sim-headphones"), 0);
    assert_eq!(sim.open_streams("sim-mic"), 0);
}
