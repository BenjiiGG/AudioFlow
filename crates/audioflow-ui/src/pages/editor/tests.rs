use std::time::{Duration, Instant};

use audioflow_recording::{write_wav, WavReader};
use egui::{pos2, PointerButton, Pos2, RawInput, Rect};

use super::tools::{ExportForm, SoundForm, Tool};
use super::*;
use crate::app::tests::simulated;

struct Bench {
    app: AudioFlowApp,
    ctx: egui::Context,
    dir: PathBuf,
    time: f64,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("af-ui-edit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (app, _) = simulated();
        Self {
            app,
            ctx: egui::Context::default(),
            dir,
            time: 0.0,
        }
    }

    /// Two seconds: quiet, then loud.
    fn wav(&self, name: &str) -> PathBuf {
        let v: Vec<f32> = (0..96_000)
            .map(|i| {
                let a = if i < 48_000 { 0.1 } else { 0.5 };
                (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * a
            })
            .collect();
        let p = self.dir.join(name);
        write_wav(&p, &v, 48_000, 1).expect("wav");
        p
    }

    fn frame(&mut self, mut events: Vec<Event>) {
        self.time += 0.1;
        let modifiers = events.iter().find_map(|e| match e {
            Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        });
        events.insert(0, Event::ModifiersChanged(modifiers.unwrap_or_default()));
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1_400.0, 700.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        background(&mut self.app);
        let app = &mut self.app;
        let out = self.ctx.run_ui(input, |ui| {
            if app.page == Page::Editor {
                show(app, ui);
            }
        });
        out.drop_without_applying_deltas();
    }

    fn until(&mut self, what: &str, f: impl Fn(&AudioFlowApp) -> bool) {
        let t = Instant::now();
        while !f(&self.app) {
            assert!(t.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }

    fn open(&mut self, p: PathBuf) {
        open_file(&mut self.app, p);
        self.until("open", |a| a.editor.project.is_some());
        self.frame(vec![]);
    }

    fn p(&mut self) -> &mut Project {
        self.app.editor.project.as_mut().expect("project")
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        self.frame(vec![Event::PointerMoved(from + (to - from) * 0.5)]);
        self.frame(vec![Event::PointerMoved(to)]);
        self.frame(vec![button(to, false)]);
        self.frame(vec![]);
    }

    fn save_as(&mut self, change: impl FnOnce(&mut SoundForm)) {
        let mut f = SoundForm::new(&self.app);
        change(&mut f);
        tools::save_sound(&mut self.app, &f);
        self.until("saved", |a| !a.editor.busy());
    }
}

#[test]
fn times_are_typed_as_people_write_them() {
    for (t, want) in [
        ("1:02.500", 62.5),
        ("62,5", 62.5),
        ("1:00:00", 3600.0),
        (" 3 s", 3.0),
        ("0:00.001", 0.001),
    ] {
        assert_eq!(parse_clock(t), Some(want), "{t}");
        assert_eq!(parse_clock(&clock(want)), Some(want));
    }
    for t in ["", "a", "1:-2", "nan", "inf"] {
        assert_eq!(parse_clock(t), None, "{t}");
    }
    assert_eq!(clock(3_725.04), "1:02:05.040");
}

/// Selecting with the mouse, shortcuts, undo and every panel.
#[test]
fn mouse_and_keyboard_edit_the_audio() {
    let mut b = Bench::new("mouse");
    let path = b.wav("voz.wav");
    b.open(path);
    let len = |b: &mut Bench| b.p().ed.doc().len();
    assert_eq!(len(&mut b), 96_000);
    // Over the only track.
    b.drag(pos2(400.0, 300.0), pos2(700.0, 300.0));
    let sel = b.p().sel();
    let fpp = b.p().view.fpp;
    let want = (300.0 * fpp) as u64;
    assert!(
        (sel.end - sel.start).abs_diff(want) < 1_000,
        "{sel:?} {want}"
    );
    // Dragging an end moves only that end.
    let x = 700.0;
    b.drag(pos2(x, 300.0), pos2(x + 100.0, 300.0));
    let wider = b.p().sel();
    assert!(wider.start == sel.start && wider.end > sel.end + 1_000);
    b.key(Key::Delete, Modifiers::NONE);
    let left = 96_000 - (wider.end - wider.start);
    assert_eq!(len(&mut b), left);
    b.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(len(&mut b), 96_000);
    assert!(!b.app.editor.has_unsaved(), "undone: nothing to lose");
    b.key(Key::Y, Modifiers::COMMAND);
    assert_eq!(len(&mut b), left);
    b.key(Key::A, Modifiers::COMMAND);
    b.frame(vec![Event::Copy]);
    b.key(Key::End, Modifiers::NONE);
    b.frame(vec![Event::Paste("x".into())]);
    assert_eq!(len(&mut b), left * 2);
    b.key(Key::S, Modifiers::NONE);
    b.key(Key::M, Modifiers::NONE);
    assert_eq!(b.p().ed.doc().marks.len(), 1);
    // The wheel zooms under the pointer.
    let before = b.p().view.fpp;
    b.frame(vec![Event::PointerMoved(pos2(600.0, 300.0))]);
    b.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }]);
    b.frame(vec![]);
    assert!(b.p().view.fpp < before);
    // As close as it gets, and every panel, with nothing selected.
    for _ in 0..30 {
        b.key(Key::Plus, Modifiers::NONE);
    }
    let sound = Tool::Sound(Box::new(SoundForm::new(&b.app)));
    for t in [
        Tool::Gain(3.0),
        Tool::Normalize(-1.0),
        Tool::Insert(1.0),
        Tool::Speed(SpeedSpec {
            speed: 1.5,
            semitones: 2.0,
            together: false,
        }),
        Tool::Silences(SilenceSpec::default()),
        Tool::Export(ExportForm::default()),
        sound,
        Tool::Marks,
        Tool::Help,
    ] {
        b.p().tool = Some(t.clone());
        b.frame(vec![]);
        b.frame(vec![]);
        assert_eq!(b.p().tool, Some(t));
    }
    // Emptying the document is not a dead end.
    b.key(Key::A, Modifiers::COMMAND);
    b.key(Key::Delete, Modifiers::NONE);
    assert_eq!(len(&mut b), 0);
    for k in [Key::Plus, Key::F, Key::E, Key::Space, Key::M, Key::S] {
        b.key(k, Modifiers::NONE);
    }
    b.key(Key::Z, Modifiers::COMMAND);
    assert!(len(&mut b) > 0);
}

/// A recording's piece becomes a sound; a sound, a variant or a new version.
/// The files they came from stay as they were.
#[test]
fn pieces_become_sounds_and_originals_survive() {
    let mut b = Bench::new("sound");
    let path = b.wav("tertulia.wav");
    let original = std::fs::read(&path).expect("read");
    b.open(path.clone());
    b.p().select(48_000..72_000);
    let name = format!("Prueba {}", std::process::id());
    b.save_as(|f| {
        f.name = name.clone();
        f.category = "Amigos".into();
        f.icon = "🔥".into();
        f.key = true;
    });
    let s = b.app.cfg.soundboard.sounds.last().cloned().expect("sound");
    assert_eq!(
        (s.name.as_str(), s.category.as_str(), s.icon.as_str()),
        (name.as_str(), "Amigos", "🔥")
    );
    assert_eq!(WavReader::open(&s.path).expect("wav").frames, 24_000);
    assert_eq!(
        b.app.capture_hotkey,
        Some(crate::hotkeys::Target::Sound(s.id)),
        "asks for its key"
    );
    b.app.capture_hotkey = None;
    assert!(!b.app.editor.has_unsaved());

    // The sound itself, trimmed from the board, replaced with a new version.
    if let Some(s) = b.app.cfg.soundboard.sounds.last_mut() {
        (s.start_s, s.end_s, s.volume_db) = (0.1, 0.4, -6.0);
        s.hotkey = "Ctrl+Alt+F9".into();
    }
    open_sound(&mut b.app, s.id);
    let file = s.path.clone();
    b.until("sound", |a| a.editor.uses(&file));
    assert_eq!(b.p().sel(), 4_800..19_200);
    b.save_as(|f| f.replace = true);
    let new = b.app.cfg.soundboard.sounds.last().cloned().expect("sound");
    assert_eq!((new.id, new.name.clone()), (s.id, s.name.clone()));
    assert_eq!((new.start_s, new.end_s, new.volume_db), (0.0, 0.0, -6.0));
    assert_eq!(new.hotkey, "Ctrl+Alt+F9");
    assert_ne!(new.path, s.path);
    assert_eq!(WavReader::open(&new.path).expect("wav").frames, 14_400);
    assert!(s.path.exists() && b.app.cfg.soundboard.ignored.contains(&s.path));
    // And as a variant: another sound, without the key of the first.
    b.save_as(|_| {});
    let sb = &b.app.cfg.soundboard;
    let var = sb.sounds.last().cloned().expect("variant");
    assert!(var.id != s.id && var.hotkey.is_empty() && var.name.ends_with("(variante)"));
    assert_eq!(std::fs::read(&path).expect("read"), original);
    for p in [s.path, new.path, var.path] {
        let _ = std::fs::remove_file(p);
    }
}

#[test]
fn unsaved_work_is_never_lost_without_asking() {
    let mut b = Bench::new("confirm");
    let (one, two) = (b.wav("uno.wav"), b.wav("dos.wav"));
    b.open(one.clone());
    b.p().select(0..48_000);
    b.key(Key::Delete, Modifiers::NONE);
    open_file(&mut b.app, two.clone());
    b.frame(vec![]);
    assert!(matches!(b.app.editor.confirm, Some(Confirm::Open(_))));
    assert_eq!(b.p().title, "uno");
    // Shortcuts do not reach the document behind the question.
    b.key(Key::Z, Modifiers::COMMAND);
    assert!(b.app.editor.has_unsaved());
    b.key(Key::Escape, Modifiers::NONE);
    assert!(b.app.editor.confirm.is_none() && b.app.editor.has_unsaved());
    // Opening what is already open keeps the work.
    open_file(&mut b.app, one.clone());
    assert!(b.app.editor.confirm.is_none() && b.app.editor.has_unsaved());

    // Overwriting keeps a copy if asked, and opens the result.
    b.app.editor.backup = true;
    tools::overwrite(&mut b.app);
    let copy = b.dir.join("uno (original).wav");
    let made = copy.clone();
    b.until("swapped", |a| {
        made.exists() && a.editor.project.is_some() && !a.editor.has_unsaved()
    });
    assert_eq!(WavReader::open(&one).expect("new").frames, 48_000);
    assert_eq!(WavReader::open(&copy).expect("old").frames, 96_000);
    assert_eq!(b.p().ed.doc().len(), 48_000);
    // Without a copy, nothing else is left in the folder.
    b.open(two.clone());
    b.p().select(0..24_000);
    b.key(Key::Delete, Modifiers::NONE);
    b.app.editor.backup = false;
    tools::overwrite(&mut b.app);
    b.until("again", |a| {
        a.editor.project.is_some() && !a.editor.has_unsaved() && !a.editor.busy()
    });
    assert_eq!(WavReader::open(&two).expect("new").frames, 72_000);
    let files = std::fs::read_dir(&b.dir).expect("dir").count();
    assert_eq!(files, 3, "uno, its copy and dos");
}

#[test]
fn separate_files_never_collide() {
    let mut b = Bench::new("separate");
    let path = b.wav("a.wav");
    b.open(path);
    b.p().edit("x", |d| {
        d.cut(10_000);
        d.cut(50_000);
        let t = d.tracks[0].clone();
        d.tracks.push(t.clone());
        d.tracks.push(audioflow_editor::Track { muted: true, ..t });
    });
    let doc = b.p().ed.doc().clone();
    std::fs::write(b.dir.join("t 02.wav"), b"mine").expect("busy name");
    let spec = audioflow_editor::Export::default();
    let names = |c| {
        tools::separate(&doc, c, &spec, &b.dir, "t")
            .into_iter()
            .map(|(_, e, p)| (e.range, stem(&p)))
            .collect::<Vec<_>>()
    };
    let pieces = names(tools::Content::Pieces);
    assert_eq!(pieces[0], (0..10_000, "t 01".into()));
    assert_eq!(pieces[1], (10_000..50_000, "t 02 (2)".into()));
    let tracks = names(tools::Content::Tracks);
    assert_eq!(tracks.len(), 2, "muted tracks stay out");
    assert_ne!(tracks[0].1, tracks[1].1);
}

/// Listening goes to the headphones only, loops, and follows the position.
#[test]
fn listening_is_private() {
    use audioflow_routing::{BusRole, EndpointRef};
    let dir;
    let (mut app, sim) = simulated();
    {
        let b = Bench::new("listen");
        dir = b.dir.clone();
        let path = b.wav("a.wav");
        let doc = import(&path).wait().expect("import");
        app.editor.project = Some(Project::new("a".into(), Origin::File(path), doc));
        for bus in app.graph_mut().buses.iter_mut() {
            if bus.role == BusRole::Monitor {
                bus.output.enabled = true;
                bus.output.endpoint = Some(EndpointRef {
                    id: "sim-headphones".into(),
                    name: "sim".into(),
                });
            }
        }
        app.endpoints = app.backend.list_endpoints().expect("endpoints");
        let virtual_before = sim.open_streams("sim-cable-in");
        let p = app.editor.project.as_mut().expect("project");
        p.select(48_000..52_800);
        p.looped = true;
        let probe = sim.headphones_probe();
        play(&mut app);
        let t = Instant::now();
        let mut seen = Vec::new();
        while t.elapsed() < Duration::from_millis(600) {
            seen.extend(position(&mut app));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(seen.iter().all(|f| (48_000..=52_800).contains(f)));
        assert!(seen.windows(2).any(|w| w[1] < w[0]), "it loops");
        assert!(probe.take_peak() > 0.4);
        assert_eq!(sim.open_streams("sim-cable-in"), virtual_before);
        leave(&mut app);
        assert!(!app.preview.is_playing() && position(&mut app).is_none());
    }
    assert!(!dir.exists());
}
