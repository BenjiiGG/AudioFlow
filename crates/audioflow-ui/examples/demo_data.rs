//! Fills a folder with made-up recordings, sounds and settings, to try
//! AudioFlow or take screenshots without touching anybody's data:
//!
//! ```text
//! cargo run -p audioflow-ui --example demo_data -- target/demo [en]
//! cargo run -p audioflow-app -- --simulated --data-dir target/demo
//! ```
//!
//! Everything is synthesised here: no voices, music or samples of anyone.

use std::f32::consts::TAU;
use std::path::Path;

use audioflow_config::{
    AppConfig, ChannelRef, ConfigStore, Language, Profile, RecordingRule, SoundDef, Template,
};
use audioflow_recording::{write_wav, Manifest, Marker, SessionKind, TrackInfo, MANIFEST};
use audioflow_routing::{BusRole, EndpointRef, InputRole, InputSource};

const RATE: u32 = 48_000;

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

/// Something with the rhythm of speech: syllables, words and pauses.
fn murmur(secs: f32, pitch: f32, talk: f32, seed: u32) -> Vec<f32> {
    let mut r = Rng(seed);
    let mut out = Vec::new();
    let want = (secs * RATE as f32) as usize;
    let mut phase = 0.0f32;
    while out.len() < want {
        for _ in 0..(3.0 + r.next() * 9.0) as usize {
            let n = ((0.09 + r.next() * 0.16) * RATE as f32) as usize;
            let (f, a) = (pitch * (0.85 + r.next() * 0.4), 0.15 + r.next() * 0.4);
            for i in 0..n {
                let t = i as f32 / n as f32;
                phase = (phase + f / RATE as f32).fract();
                let v: f32 = (1..7)
                    .map(|k| (phase * TAU * k as f32).sin() / k as f32)
                    .sum();
                out.push((v * 0.5 + (r.next() - 0.5) * 0.15) * a * (t * TAU / 2.0).sin());
            }
        }
        let pause = 0.2 + r.next() * 2.4 / talk;
        for _ in 0..(pause * RATE as f32) as usize {
            out.push((r.next() - 0.5) * 0.002);
        }
    }
    out.truncate(want);
    out
}

/// Rumble with some bangs, in stereo.
fn battle(secs: f32) -> Vec<f32> {
    let mut r = Rng(77);
    let n = (secs * RATE as f32) as usize;
    let (mut low, mut bang) = (0.0f32, 0.0f32);
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        if r.next() < 0.6 / RATE as f32 {
            bang = 0.5 + r.next() * 0.5;
        }
        bang *= 0.99985;
        low += ((r.next() - 0.5) - low) * 0.04;
        let slow = 0.6 + 0.4 * (i as f32 / RATE as f32 * 0.9).sin();
        let v = (low * 1.2 * slow + (r.next() - 0.5) * bang).clamp(-1.0, 1.0);
        let pan = 0.5 + 0.4 * (i as f32 / RATE as f32 * 0.37).sin();
        out.extend([v * pan, v * (1.0 - pan)]);
    }
    out
}

struct Demo {
    name: &'static str,
    kind: SessionKind,
    day: u64,
    keep: bool,
    tracks: Vec<(&'static str, Vec<f32>, u16, f32)>,
    marks: Vec<(f32, &'static str)>,
}

fn session(root: &Path, d: Demo) -> std::io::Result<()> {
    let dir = root.join(d.name);
    std::fs::create_dir_all(&dir)?;
    let mut tracks = Vec::new();
    for (i, (name, audio, channels, from)) in d.tracks.iter().enumerate() {
        let file = format!("{} - {name}.wav", i + 1);
        write_wav(&dir.join(&file), audio, RATE, *channels)?;
        tracks.push(TrackInfo {
            name: (*name).into(),
            file,
            offset_frames: (from * RATE as f32) as u64,
            frames: audio.len() as u64 / u64::from(*channels),
            channels: *channels,
        });
    }
    let markers = d.marks.iter().map(|(at, name)| Marker {
        frame: (at * RATE as f32) as u64,
        name: (*name).into(),
    });
    let m = Manifest {
        version: 2,
        label: d.name.into(),
        // Days of an ordinary month, at nine in the evening.
        started_unix: 1_767_301_200 + d.day * 86_400,
        sample_rate: RATE,
        tracks,
        finished: true,
        kind: d.kind,
        markers: markers.collect(),
        keep: d.keep,
    };
    let json = serde_json::to_vec_pretty(&m).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(MANIFEST), json)
}

/// A short synthetic sound: name, category, icon, colour, key and audio.
type DemoSound = (
    &'static str,
    &'static str,
    &'static str,
    [u8; 3],
    &'static str,
    Vec<f32>,
);

fn sounds() -> Vec<DemoSound> {
    let make = |secs: f32, f: &dyn Fn(f32) -> f32| -> Vec<f32> {
        (0..(secs * RATE as f32) as usize)
            .map(|i| f(i as f32 / RATE as f32) * 0.6)
            .collect()
    };
    let bell =
        |t: f32| ((t * 880.0 * TAU).sin() + 0.5 * (t * 2_217.0 * TAU).sin()) * (-3.0 * t).exp();
    let horn = |t: f32| ((t * 311.0).fract() - 0.5) * 1.4 * (1.0 - t).max(0.0).sqrt();
    let drum = |t: f32| {
        let t = t % 0.25;
        ((70.0 - 90.0 * t) * t * TAU).sin() * (-14.0 * t).exp()
    };
    let up = |t: f32| (t * (300.0 + 900.0 * t) * TAU).sin() * (1.0 - t / 0.8).max(0.0);
    let level = |t: f32| {
        let note = [523.0, 659.0, 784.0, 1_047.0][((t * 8.0) as usize).min(3)];
        (t * note * TAU).sin().signum() * 0.4 * (1.2 - t).max(0.0)
    };
    let beep = |t: f32| (t * 1_000.0 * TAU).sin();
    let on_air = say("Directo", "Live");
    let games = say("Juegos", "Games");
    vec![
        (
            say("Campana", "Bell"),
            say("Avisos", "Alerts"),
            "🔔",
            [214, 160, 60],
            "Num1",
            make(1.6, &bell),
        ),
        (
            say("Bocina", "Horn"),
            on_air,
            "📢",
            [196, 84, 84],
            "Num2",
            make(1.0, &horn),
        ),
        (
            say("Redoble", "Drum roll"),
            on_air,
            "🎉",
            [120, 90, 200],
            "Num3",
            make(2.0, &drum),
        ),
        (
            say("Subida", "Rise"),
            games,
            "⚡",
            [70, 140, 200],
            "",
            make(0.8, &up),
        ),
        (
            say("Nivel superado", "Level up"),
            games,
            "🎮",
            [70, 160, 110],
            "Ctrl+Alt+N",
            make(1.1, &level),
        ),
        (
            say("Pitido de censura", "Censor beep"),
            on_air,
            "",
            [95, 100, 115],
            "",
            make(1.0, &beep),
        ),
    ]
}

/// The text in the language chosen on the command line.
fn say(es: &'static str, en: &'static str) -> &'static str {
    if audioflow_i18n::index() == 0 {
        es
    } else {
        en
    }
}

/// A mixer in use, on the simulated devices.
fn mixer() -> Profile {
    let mut p = Template::Streaming.profile();
    let device = |id: &str, name: &str| EndpointRef {
        id: id.into(),
        name: name.into(),
    };
    let app = |exe: &str| InputSource::Application {
        process_name: exe.into(),
        label: exe.trim_end_matches(".exe").into(),
    };
    for i in &mut p.graph.inputs {
        let (source, db) = match i.role {
            InputRole::Microphone => (
                InputSource::Capture {
                    endpoint: device("sim-mic", say("Micrófono simulado", "Simulated microphone")),
                },
                -9.0,
            ),
            InputRole::Game => (app("Game.exe"), -8.0),
            InputRole::Chat => (app("Discord.exe"), -3.0),
            InputRole::Music => (app("Spotify.exe"), -14.0),
            InputRole::Browser => (app("Browser.exe"), -6.0),
            _ => continue,
        };
        i.source = source;
        i.fader_db = db;
        if i.role == InputRole::Microphone {
            let presets = audioflow_dsp::chain::mic_presets();
            i.filters = presets.into_iter().next().map(|p| p.1).unwrap_or_default();
        }
    }
    for b in &mut p.graph.buses {
        let (id, name) = match b.role {
            BusRole::Monitor => (
                "sim-headphones",
                say("Auriculares simulados", "Simulated headphones"),
            ),
            BusRole::VirtualMic => ("sim-cable-in", "SIM-CABLE Input"),
            _ => continue,
        };
        b.output.endpoint = Some(device(id, name));
    }
    let record = p.graph.buses.iter().find(|b| b.role == BusRole::Record);
    if let Some(record) = record.map(|b| b.id) {
        let voices = [InputRole::Microphone, InputRole::Chat, InputRole::Game];
        let inputs = p.graph.inputs.iter();
        let ids: Vec<_> = inputs
            .filter(|i| voices.contains(&i.role))
            .map(|i| i.id)
            .collect();
        for id in ids {
            let _ = p.graph.connect(id, record);
        }
    }
    p
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args()
        .nth(1)
        .ok_or("falta la carpeta de destino")?;
    let root = Path::new(&root);
    let english = std::env::args().nth(2).is_some_and(|l| l == "en");
    if english {
        audioflow_i18n::set(audioflow_i18n::Lang::English);
    }
    if root.join("config").exists() {
        return Err(format!("{} ya tiene datos: elige una carpeta nueva", root.display()).into());
    }
    let rec = root.join(say("grabaciones", "recordings"));
    session(
        &rec,
        Demo {
            name: say("Partida del viernes", "Friday match"),
            kind: SessionKind::Rule,
            day: 8,
            keep: true,
            tracks: vec![
                (say("Juego", "Game"), battle(48.0), 2, 0.0),
                (
                    say("Chat de voz", "Voice chat"),
                    murmur(46.0, 180.0, 2.0, 5),
                    1,
                    0.0,
                ),
                (
                    say("Micrófono", "Microphone"),
                    murmur(41.0, 120.0, 1.0, 9),
                    1,
                    5.0,
                ),
            ],
            marks: vec![
                (12.4, say("Jugada", "Great play")),
                (33.0, say("Risas", "Laughs")),
            ],
        },
    )?;
    session(
        &rec,
        Demo {
            name: say("Pódcast, episodio 3", "Podcast, episode 3"),
            kind: SessionKind::Manual,
            day: 5,
            keep: false,
            tracks: vec![
                (
                    say("Presentación", "Host"),
                    murmur(70.0, 130.0, 3.0, 21),
                    1,
                    0.0,
                ),
                (
                    say("Persona invitada", "Guest"),
                    murmur(66.0, 205.0, 2.0, 33),
                    1,
                    4.0,
                ),
            ],
            marks: vec![(30.0, say("Pregunta 2", "Question 2"))],
        },
    )?;
    session(
        &rec,
        Demo {
            name: say("Repetición de las 21-14", "Replay at 21-14"),
            kind: SessionKind::Replay,
            day: 2,
            keep: false,
            tracks: vec![(say("Mezcla", "Mix"), battle(30.0), 2, 0.0)],
            marks: vec![],
        },
    )?;

    let mut cfg = AppConfig::default();
    cfg.ui.language = if english {
        Language::English
    } else {
        Language::Spanish
    };
    cfg.profiles = vec![mixer()];
    let dir = root
        .join(say("sonidos", "sounds"))
        .join(say("Demostración", "Demo"));
    std::fs::create_dir_all(&dir)?;
    for (name, category, icon, color, hotkey, audio) in sounds() {
        let path = std::path::absolute(dir.join(format!("{name}.wav")))?;
        write_wav(&path, &audio, RATE, 1)?;
        cfg.soundboard.add(SoundDef {
            name: name.into(),
            category: category.into(),
            icon: icon.into(),
            color,
            hotkey: hotkey.into(),
            path,
            favorite: icon == "🔔",
            ..SoundDef::default()
        });
    }
    let g = cfg.graph();
    let role = |r| g.inputs.iter().find(|i| i.role == r).map(ChannelRef::of);
    if let (Some(chat), Some(mic)) = (role(InputRole::Chat), role(InputRole::Microphone)) {
        let mut rule = RecordingRule::conversation(chat, mic);
        rule.name = say("Conversaciones", "Conversations").into();
        cfg.recording.add_rule(rule);
    }
    ConfigStore::in_data_dir(root).save(&cfg)?;
    println!("Datos de demostración en {}", root.display());
    Ok(())
}
