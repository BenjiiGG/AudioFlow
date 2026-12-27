//! The recorder end to end with invented signals: hours of audio are pushed
//! through real taps in moments and the resulting files are read back.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use audioflow_config::{
    ChannelRef, Condition, Detection, Logic, RecordingRule, TrackFormat, TrackSelection,
};
use audioflow_engine::TapSlot;
use audioflow_recording::*;

const RATE: u32 = 8_000;
const BLOCK: u64 = 400;
const DISCORD: u32 = 1;
const MIC: u32 = 2;
const GAME: u32 = 3;

#[derive(Default)]
struct World {
    running: Vec<String>,
    free: Option<u64>,
}

struct FakeEnv(Arc<Mutex<World>>, u32);

impl Env for FakeEnv {
    fn app_running(&mut self, exe: &str) -> bool {
        let w = self.0.lock().expect("world");
        w.running.iter().any(|r| r.eq_ignore_ascii_case(exe))
    }
    fn free_bytes(&mut self, _: &Path) -> Option<u64> {
        self.0.lock().expect("world").free
    }
    fn label(&mut self) -> String {
        self.1 += 1;
        format!("2030-01-01 10-00-{:02}", self.1)
    }
}

/// What a channel plays: silence, a constant level or a ramp that identifies
/// every frame of the engine clock.
#[derive(Clone, Copy)]
enum Sig {
    Level(f32),
    Clock,
}
use Sig::{Clock, Level};

const OFF: Sig = Level(0.0);
const TALK: Sig = Level(0.2);

struct Rig {
    core: HubCore,
    world: Arc<Mutex<World>>,
    plan: Plan,
    clock: u64,
    root: PathBuf,
    events: Vec<Event>,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

impl Rig {
    fn new(channels: &[(u32, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "audioflow-hub-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let world = Arc::new(Mutex::new(World::default()));
        let sources = channels
            .iter()
            .map(|(key, name)| TrackSource {
                key: *key,
                name: (*name).into(),
                tap: Arc::new(TapSlot::new(RATE)),
            })
            .collect();
        Self {
            core: HubCore::new(Box::new(FakeEnv(world.clone(), 0))),
            world,
            plan: Plan {
                epoch: 1,
                sample_rate: RATE,
                sources,
                manual_tracks: channels.iter().map(|c| c.0).collect(),
                root: root.clone(),
                min_free: 1_000,
                ..Plan::default()
            },
            clock: 0,
            root,
            events: Vec::new(),
        }
    }

    fn apply(&mut self) {
        self.core.command(Cmd::Plan(Box::new(self.plan.clone())));
    }

    fn add_rule(&mut self, id: u32, mut rule: RecordingRule) {
        rule.id = id;
        rule.enabled = true;
        rule.sanitize();
        let channels = rule
            .conditions
            .iter()
            .map(|c| match c {
                Condition::Audio { channel, .. } | Condition::Voice { channel, .. } => {
                    Some(channel.id)
                }
                _ => None,
            })
            .collect();
        let tracks = match &rule.tracks {
            TrackSelection::Channels(v) => v.iter().map(|c| c.id).collect(),
            TrackSelection::RecordBus => self.plan.manual_tracks.clone(),
        };
        self.plan.rules.push(PlanRule {
            devices: vec![false; rule.conditions.len()],
            channels,
            tracks,
            missing: Vec::new(),
            rule,
        });
    }

    fn run(&mut self, secs: f64, sig: &[(u32, Sig)]) {
        let end = self.clock + (secs * f64::from(RATE)) as u64;
        let mut n = 0;
        while self.clock < end {
            let len = BLOCK.min(end - self.clock);
            for s in &self.plan.sources {
                let what = sig.iter().find(|x| x.0 == s.key).map_or(OFF, |x| x.1);
                let data: Vec<f32> = (0..len)
                    .flat_map(|i| {
                        let v = match what {
                            Level(v) => v,
                            Clock => ramp(self.clock + i),
                        };
                        [v, v]
                    })
                    .collect();
                s.tap.push(self.clock, &data);
            }
            self.clock += len;
            n += 1;
            if n % 2 == 0 {
                self.poll();
            }
        }
        self.poll();
    }

    fn poll(&mut self) {
        self.core.poll();
        self.events.extend(self.core.take_events());
    }

    fn cmd(&mut self, c: Cmd) {
        self.core.command(c);
        self.poll();
    }

    /// Finished sessions, oldest first.
    fn sessions(&self) -> Vec<SessionInfo> {
        let mut v = list_sessions(&self.root);
        v.sort_by(|a, b| a.dir.cmp(&b.dir));
        v
    }

    fn state(&self, rule: u32) -> RuleState {
        let st = self.core.status();
        st.rules
            .iter()
            .find(|r| r.id == rule)
            .map(|r| r.state)
            .unwrap_or_default()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn ramp(clock: u64) -> f32 {
    ((clock % 20_000) + 1) as f32 / 32_767.0
}

fn track(s: &SessionInfo, name: &str) -> Vec<f32> {
    let t = s
        .manifest
        .tracks
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no track {name}"));
    let mut r = WavReader::open(&s.dir.join(&t.file)).expect("wav");
    assert_eq!(r.frames, t.frames, "the manifest matches the file");
    r.read(0, t.frames as usize).expect("read")
}

fn secs(frames: usize) -> f64 {
    frames as f64 / f64::from(RATE)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.25
}

fn ch(id: u32, name: &str) -> ChannelRef {
    ChannelRef {
        id,
        name: name.into(),
    }
}

/// "If Discord plays audio for more than two seconds, record Discord and my mic
/// on separate tracks. Include the ten seconds before the activity started.
/// End the session after five minutes of silence on Discord."
fn conversation() -> RecordingRule {
    RecordingRule::conversation(ch(DISCORD, "Discord"), ch(MIC, "Micrófono"))
}

fn talk_rig() -> Rig {
    let mut r = Rig::new(&[(DISCORD, "Discord"), (MIC, "Micrófono"), (GAME, "Juego")]);
    r.add_rule(1, conversation());
    r.apply();
    r
}

#[test]
fn acceptance_discord_conversation() {
    let mut r = talk_rig();
    // Somebody talks to their microphone all the time: that starts nothing.
    let mic = (MIC, Level(0.1));
    r.run(60.0, &[mic]);
    // A notification of a second and a half neither.
    r.run(1.5, &[mic, (DISCORD, TALK)]);
    r.run(30.0, &[mic]);
    assert!(r.events.is_empty() && !r.root.exists(), "nothing recorded");
    assert_eq!(r.core.status().memory.len(), 2, "only what the rule needs");

    r.run(20.0, &[mic, (DISCORD, TALK)]);
    assert_eq!(r.events.len(), 1);
    assert_eq!(r.state(1), RuleState::Recording);
    // Four minutes of silence and somebody speaks: it is the same session.
    r.run(240.0, &[mic]);
    r.run(5.0, &[mic, (DISCORD, TALK)]);
    r.run(299.0, &[mic]);
    assert_eq!(r.events.len(), 1);
    // The microphone, still talking, does not make it any longer.
    r.run(10.0, &[mic]);
    assert!(
        matches!(&r.events[1], Event::Finished { seconds, .. } if near(*seconds, 575.0)),
        "{:?}",
        r.events
    );
    r.run(60.0, &[mic]);

    let all = r.sessions();
    assert_eq!(all.len(), 1);
    let s = &all[0];
    assert!(s.manifest.finished && s.manifest.kind == SessionKind::Rule);
    let names: Vec<_> = s.manifest.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Discord", "Micrófono"], "separate tracks, no game");
    let (d, m) = (track(s, "Discord"), track(s, "Micrófono"));
    assert_eq!(d.len(), m.len());
    let first = d.iter().position(|v| *v > 0.1).expect("discord");
    assert!(
        near(secs(first), 10.0),
        "ten seconds before: {}",
        secs(first)
    );
    assert!(m.iter().all(|v| (*v - 0.1).abs() < 0.001), "mic is whole");
}

#[test]
fn nothing_is_recorded_nor_kept_by_default() {
    let mut r = Rig::new(&[(DISCORD, "Discord"), (MIC, "Micrófono")]);
    let mut off = conversation();
    off.enabled = false;
    r.add_rule(1, off);
    r.plan.rules[0].rule.enabled = false;
    r.apply();
    r.run(30.0, &[(DISCORD, TALK), (MIC, TALK)]);
    assert!(r.core.is_idle());
    assert!(r.plan.sources.iter().all(|s| !s.tap.is_armed()));
    assert_eq!(r.core.status().memory_bytes, 0);
    assert!(!r.root.exists());

    // Suspending everything stops listening too.
    r.plan.rules[0].rule.enabled = true;
    r.apply();
    r.run(5.0, &[(DISCORD, TALK)]);
    assert_eq!(r.state(1), RuleState::Recording);
    r.plan.suspended = true;
    r.apply();
    r.poll();
    assert!(r.core.is_idle(), "the session was closed");
    assert_eq!(r.state(1), RuleState::Suspended);
    assert_eq!(r.sessions().len(), 1);
    r.run(5.0, &[(DISCORD, TALK)]);
    assert_eq!(r.sessions().len(), 1);
}

#[test]
fn stopping_by_hand_is_immediate_and_final() {
    let mut r = talk_rig();
    r.run(15.0, &[(DISCORD, TALK)]);
    r.cmd(Cmd::Stop);
    assert!(matches!(r.events.last(), Some(Event::Finished { .. })));
    r.run(30.0, &[(DISCORD, TALK)]);
    assert_eq!(r.state(1), RuleState::Stopped);
    assert_eq!(r.sessions().len(), 1, "the rule does not start again");
    r.cmd(Cmd::Rearm(1));
    r.run(3.0, &[(DISCORD, TALK)]);
    assert_eq!(r.sessions().len(), 2, "unless asked to");
}

#[test]
fn manual_session_pause_markers_and_channel_changes() {
    let mut r = Rig::new(&[(DISCORD, "Discord"), (MIC, "Micrófono"), (GAME, "Juego")]);
    r.plan.manual_tracks = vec![DISCORD];
    r.plan.manual_format = TrackFormat {
        separate: true,
        mixed: true,
        stereo: true,
    };
    r.apply();
    r.run(1.0, &[]);
    assert!(r.core.is_idle());
    r.cmd(Cmd::Start);
    r.cmd(Cmd::Start);
    r.run(4.0, &[(DISCORD, Clock)]);
    r.cmd(Cmd::Marker("gol".into()));
    r.cmd(Cmd::TogglePause);
    assert!(r.core.status().all_paused());
    r.run(10.0, &[(DISCORD, Level(0.9))]);
    r.cmd(Cmd::TogglePause);
    // A channel added half way starts where it should.
    r.plan.manual_tracks = vec![DISCORD, MIC];
    r.apply();
    r.run(4.0, &[(DISCORD, Clock), (MIC, Clock)]);
    r.cmd(Cmd::Stop);
    let s = &r.sessions()[0];
    let names: Vec<_> = s.manifest.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Discord", "Mezcla", "Micrófono"]);
    // Eight seconds, less the instant it takes to start listening.
    let len = s.manifest.seconds();
    assert!(len > 7.7 && len <= 8.01, "{len}");
    let d = track(s, "Discord");
    assert!(d.iter().all(|v| *v < 0.7), "the pause is not in the file");
    let marks: Vec<_> = s
        .manifest
        .markers
        .iter()
        .map(|m| (m.name.as_str(), secs(m.frame as usize)))
        .collect();
    assert_eq!(marks.len(), 2);
    assert!(marks[0].0 == "gol" && near(marks[0].1, 3.8), "{marks:?}");
    assert_eq!(marks[1].0, "Reanudado");
    let mic = &s.manifest.tracks[2];
    assert_eq!(mic.offset_frames + mic.frames, s.manifest.frames());
    // Both channels carry the same signal: they line up frame by frame.
    let (off, m) = (mic.offset_frames as usize * 2, track(s, "Micrófono"));
    let skip = m.iter().position(|v| *v > 0.0).expect("mic audio");
    assert!(secs(skip / 2) < 0.4, "listening starts at once");
    assert_eq!(m[skip..], d[off + skip..]);
    // And the mix is their sum.
    let mix = track(s, "Mezcla");
    let i = off + skip + 200;
    assert!((mix[i] - d[i] - m[i - off]).abs() < 0.001);
}

#[test]
fn replay_buffer_half_full_over_capacity_and_cleared() {
    let mut r = Rig::new(&[(DISCORD, "Discord"), (MIC, "Micrófono")]);
    r.plan.replay = Some(PlanReplay {
        tracks: vec![DISCORD, MIC],
        seconds: 30.0,
        format: TrackFormat::default(),
    });
    r.apply();
    let both = [(DISCORD, Clock), (MIC, Clock)];
    r.run(12.0, &both);
    r.cmd(Cmd::SaveReplay);
    r.run(60.0, &both);
    assert!(near(f64::from(r.core.status().replay_seconds), 30.0));
    assert!(!r.core.status().recording());
    let at = r.clock;
    r.cmd(Cmd::SaveReplay);
    r.cmd(Cmd::ClearMemory);
    assert!(r.core.status().replay_seconds < 0.1);
    r.cmd(Cmd::SaveReplay);

    let saved: Vec<f64> = r
        .events
        .iter()
        .filter_map(|e| match e {
            Event::ReplaySaved { seconds, .. } => Some(*seconds),
            _ => None,
        })
        .collect();
    assert_eq!(
        saved.len(),
        2,
        "an empty buffer saves nothing: {:?}",
        r.events
    );
    assert!(saved[0] > 11.4 && saved[0] < 12.1, "half full: {saved:?}");
    assert!(near(saved[1], 30.0), "over capacity: {saved:?}");
    let all = r.sessions();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].manifest.kind, SessionKind::Replay);
    let (d, m) = (track(&all[1], "Discord"), track(&all[1], "Micrófono"));
    assert_eq!(d, m, "in sync");
    // The last frame of the file is the last one played, none is missing.
    let from = at - d.len() as u64;
    for (i, v) in d.iter().enumerate() {
        assert!((v - ramp(from + i as u64)).abs() < 1e-4, "frame {i}");
    }
}

#[test]
fn simultaneous_rules_share_memory_and_write_their_own_sessions() {
    let mut r = talk_rig();
    r.world.lock().expect("world").running = vec!["juego.exe".into()];
    r.add_rule(
        2,
        RecordingRule {
            name: "Partidas".into(),
            logic: Logic::All,
            conditions: vec![
                Condition::AppRunning {
                    exe: "Juego.exe".into(),
                },
                Condition::Audio {
                    channel: ch(GAME, "Juego"),
                    detect: Detection {
                        min_active_s: 1.0,
                        ..Detection::default()
                    },
                },
            ],
            tracks: TrackSelection::Channels(vec![ch(GAME, "Juego"), ch(MIC, "Micrófono")]),
            pre_s: 3.0,
            silence_s: 10.0,
            ..RecordingRule::default()
        },
    );
    r.apply();
    r.run(20.0, &[(MIC, Clock)]);
    r.run(20.0, &[(MIC, Clock), (DISCORD, TALK), (GAME, TALK)]);
    let st = r.core.status();
    assert_eq!(st.sessions.len(), 2);
    assert_eq!(st.memory.len(), 3);
    // The game closes: only its session ends.
    r.world.lock().expect("world").running.clear();
    r.run(5.0, &[(MIC, Clock), (DISCORD, TALK)]);
    assert_eq!(r.core.status().sessions.len(), 1);
    r.cmd(Cmd::Stop);
    let all = r.sessions();
    let by = |n: &str| {
        let s = all.iter().find(|s| s.manifest.label.ends_with(n));
        track(s.expect("session"), "Micrófono")
    };
    let (talk, game) = (by("Conversaciones de Discord"), by("Partidas"));
    let shift = talk.len() - (secs(talk.len()) as usize) * RATE as usize;
    assert!(shift < talk.len());
    // The same microphone, seven seconds apart, frame by frame.
    let at = 7 * RATE as usize;
    assert_eq!(
        game[..RATE as usize * 15],
        talk[at..at + RATE as usize * 15]
    );
}

#[test]
fn low_disk_space_stops_cleanly_and_recovers() {
    let mut r = talk_rig();
    r.world.lock().expect("world").free = Some(1 << 40);
    r.run(20.0, &[(DISCORD, TALK)]);
    r.world.lock().expect("world").free = Some(10);
    r.run(5.0, &[(DISCORD, TALK)]);
    assert_eq!(r.state(1), RuleState::NoSpace);
    assert!(r.core.status().sessions.is_empty());
    assert!(
        r.sessions()[0].manifest.finished,
        "what was recorded is kept"
    );
    let n = r.events.iter().filter(|e| **e == Event::LowSpace).count();
    assert_eq!(n, 1, "told once: {:?}", r.events);
    r.cmd(Cmd::Start);
    assert!(r.core.status().sessions.is_empty(), "nor by hand");
    r.world.lock().expect("world").free = Some(1 << 40);
    r.run(8.0, &[(DISCORD, TALK)]);
    assert_eq!(r.state(1), RuleState::Recording);
}

#[test]
fn an_unwritable_folder_is_reported_once() {
    let mut r = talk_rig();
    std::fs::write(&r.root, b"a file, not a folder").expect("file");
    r.run(30.0, &[(DISCORD, TALK)]);
    assert_eq!(r.events.len(), 1, "{:?}", r.events);
    assert!(matches!(&r.events[0], Event::Error(_)));
    std::fs::remove_file(&r.root).expect("remove");
}

#[test]
fn engine_restarts_and_lost_channels_do_not_break_the_session() {
    let mut r = talk_rig();
    r.run(20.0, &[(DISCORD, TALK), (MIC, Level(0.1))]);
    // A restarted engine (another device or latency) has new taps and clock.
    r.plan.epoch = 2;
    for s in &mut r.plan.sources {
        s.tap = Arc::new(TapSlot::new(RATE));
    }
    r.clock = 0;
    r.apply();
    r.run(10.0, &[(DISCORD, TALK), (MIC, Level(0.1))]);
    assert_eq!(r.core.status().sessions.len(), 1, "same session");
    // The Discord channel is deleted: nothing left to hear, the rule closes.
    r.plan.sources.retain(|s| s.key != DISCORD);
    r.plan.rules[0].missing = vec!["Discord".into()];
    r.apply();
    r.run(1.0, &[(MIC, Level(0.1))]);
    assert_eq!(r.state(1), RuleState::Incomplete);
    let s = &r.sessions()[0];
    assert!(s.manifest.finished);
    assert!(
        s.manifest.seconds() > 28.5 && s.manifest.seconds() < 31.0,
        "{}",
        s.manifest.seconds()
    );
    let m = track(s, "Micrófono");
    let gaps = m.iter().filter(|v| **v < 0.05).count();
    assert!(secs(gaps) < 0.5, "only the restart is missing");
}

#[test]
fn long_sessions_split_without_losing_a_frame_and_short_ones_are_discarded() {
    let mut r = Rig::new(&[(DISCORD, "Discord"), (MIC, "Micrófono")]);
    let mut rule = conversation();
    rule.max_session_min = 1.0;
    rule.min_session_s = 30.0;
    rule.silence_s = 10.0;
    r.add_rule(1, rule);
    r.apply();
    r.run(15.0, &[]);
    r.run(5.0, &[(DISCORD, TALK)]);
    r.run(20.0, &[]);
    assert!(matches!(r.events.last(), Some(Event::Discarded { .. })));
    assert!(r.sessions().is_empty(), "ten seconds before do not count");

    r.run(150.0, &[(DISCORD, TALK), (MIC, Clock)]);
    r.run(20.0, &[(MIC, Clock)]);
    let all = r.sessions();
    assert_eq!(all.len(), 3);
    assert!(all[1].manifest.label.ends_with("(parte 2)"));
    let whole: Vec<f32> = all.iter().flat_map(|s| track(s, "Micrófono")).collect();
    assert!(near(secs(whole.len()), 170.0), "{}", secs(whole.len()));
    let audible = &whole[whole.iter().position(|v| *v > 0.0).expect("audio")..];
    for (i, w) in audible.windows(2).enumerate() {
        let step = ((w[1] - w[0]) * 32_767.0).round();
        assert!(
            step == 1.0 || step < -19_000.0 || w[1] * 32_767.0 < 3.0 || step == 0.0 || step == 2.0,
            "frame {i}: {step}"
        );
    }
}

#[test]
fn quitting_and_rate_changes_finish_the_files() {
    let mut r = Rig::new(&[(MIC, "Micrófono")]);
    r.apply();
    r.cmd(Cmd::Start);
    r.run(5.0, &[(MIC, TALK)]);
    r.plan.sample_rate = 16_000;
    r.plan.epoch = 2;
    r.plan.sources[0].tap = Arc::new(TapSlot::new(16_000));
    r.clock = 0;
    r.apply();
    r.run(5.0, &[(MIC, TALK)]);
    r.core.close_all();
    let all = r.sessions();
    let rates: Vec<_> = all.iter().map(|s| s.manifest.sample_rate).collect();
    assert_eq!(rates, [8_000, 16_000], "one rate per file, nothing lost");
    assert!(all.iter().all(|s| s.manifest.finished));
}

#[test]
fn budget_deletes_oldest_but_never_kept_or_recording_ones() {
    let mut r = Rig::new(&[(MIC, "Micrófono")]);
    r.apply();
    for _ in 0..4 {
        r.cmd(Cmd::Start);
        r.run(5.0, &[(MIC, TALK)]);
        r.cmd(Cmd::Stop);
    }
    let mut all = r.sessions();
    for (i, s) in all.iter_mut().enumerate() {
        s.update(|m| {
            m.started_unix = i as u64;
            m.keep = i == 0;
        })
        .expect("update");
    }
    // Room for two: the kept one and the newest survive.
    let gone = enforce_budget(&r.root, all[0].bytes * 5 / 2, &[]);
    assert_eq!(gone, [all[1].dir.clone(), all[2].dir.clone()]);
    let gone = enforce_budget(&r.root, 0, &[all[3].dir.clone()]);
    assert!(gone.is_empty() && r.sessions().len() == 2);
    assert!(delete_session(&std::env::temp_dir()).is_err());
}

#[test]
fn old_sessions_without_the_new_fields_still_open_and_paths_are_checked() {
    let root = std::env::temp_dir().join(format!("audioflow-v1-{}", std::process::id()));
    let dir = root.join("vieja");
    std::fs::create_dir_all(&dir).expect("dir");
    let old = r#"{"version":1,"label":"vieja","started_unix":5,"sample_rate":8000,
        "tracks":[{"name":"a","file":"01 - a.wav","offset_frames":2,"frames":4}],"finished":true}"#;
    std::fs::write(dir.join(MANIFEST), old).expect("json");
    write_wav(&dir.join("01 - a.wav"), &[0.5; 4], 8_000, 1).expect("wav");
    let s = &list_sessions(&root)[0];
    assert_eq!(s.manifest.tracks[0].channels, 1);
    assert_eq!(s.manifest.kind, SessionKind::Manual);
    let mix = mix_range(s, &[true], 0, 6);
    assert!(mix[..4].iter().all(|v| *v == 0.0) && (mix[4] - 0.5).abs() < 0.001);
    let evil = old.replace("01 - a.wav", "../../secreto.wav");
    std::fs::write(dir.join(MANIFEST), evil).expect("json");
    assert!(list_sessions(&root).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// The thread around the logic: closing the application finishes the files.
#[test]
fn dropping_the_recorder_finishes_the_session() {
    let mut r = Rig::new(&[(MIC, "Micrófono")]);
    let hub = Hub::new(Box::new(FakeEnv(r.world.clone(), 0))).expect("thread");
    hub.send(Cmd::Plan(Box::new(r.plan.clone())));
    hub.send(Cmd::Start);
    let clock = AtomicU64::new(0);
    for _ in 0..40 {
        let at = clock.fetch_add(BLOCK, Ordering::Relaxed);
        r.plan.sources[0]
            .tap
            .push(at, &vec![0.2; BLOCK as usize * 2]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(hub.status().recording());
    drop(hub);
    r.clock = clock.into_inner();
    let s = &r.sessions()[0];
    assert!(s.manifest.finished && s.manifest.seconds() > 1.0);
    assert!(!r.plan.sources[0].tap.is_armed());
}
