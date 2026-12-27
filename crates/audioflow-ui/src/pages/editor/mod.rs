//! Audio editor: cuts and improves recordings and sounds without touching the
//! original file. The editing itself is in `audioflow-editor`; here are the
//! page, the shortcuts and the private listening.

mod tools;
mod wave;

use audioflow_i18n::{tr, trf};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use audioflow_editor::{
    import, nearest_zero, Clip, Doc, Editor, Job, Mixer, Segment, SilenceSpec, SpeedSpec,
};
use audioflow_recording::SessionInfo;
use egui::{Event, Key, Modifiers, RichText, Ui};

use crate::app::{AudioFlowApp, Page};
use crate::pages::recordings::hms;
use crate::theme::palette;

pub use tools::icon_picker;

/// Where the audio being edited comes from.
#[derive(Debug, Clone, PartialEq)]
enum Origin {
    Session(PathBuf),
    File(PathBuf),
    Sound(u32),
}

/// Something to open.
struct Request {
    title: String,
    origin: Origin,
    what: What,
}

enum What {
    Session(SessionInfo),
    /// File and, in seconds, the part to select (0 = to the end).
    File(PathBuf, f64, f64),
}

struct Opening {
    title: String,
    origin: Origin,
    select: (f64, f64),
    job: Job<Doc>,
}

/// Questions before losing something.
enum Confirm {
    Open(Box<Request>),
    Close,
    Quit,
    Overwrite,
}

/// Long operations. Editing waits for them.
enum Task {
    Normalize {
        job: Job<f32>,
        range: Range<u64>,
        tracks: Vec<usize>,
        target_db: f32,
    },
    Speed {
        job: Job<Vec<(usize, Vec<Segment>)>>,
        range: Range<u64>,
        /// Only listen to it.
        listen: bool,
    },
    Paste {
        job: Job<Clip>,
        at: Range<u64>,
    },
    Export {
        job: Job<Vec<PathBuf>>,
        then: Then,
    },
}

/// What to do with exported files.
enum Then {
    Files,
    Sound(Box<tools::SoundForm>),
    Overwrite { original: PathBuf, backup: bool },
}

impl Task {
    fn progress(&self) -> (f32, &'static str) {
        match self {
            Task::Normalize { job, .. } => (job.progress(), tr!("Midiendo el volumen…")),
            Task::Speed { job, .. } => (job.progress(), tr!("Cambiando velocidad y tono…")),
            Task::Paste { job, .. } => (job.progress(), tr!("Adaptando lo copiado…")),
            Task::Export { job, .. } => (job.progress(), tr!("Guardando…")),
        }
    }
}

struct Playing {
    id: u64,
    start: u64,
    len: u64,
    looped: bool,
}

/// The document on screen.
struct Project {
    title: String,
    origin: Origin,
    ed: Editor,
    /// Selection: where it began and where the cursor is.
    anchor: u64,
    head: u64,
    /// Tracks that volume, fades, silence… act on.
    chosen: Vec<bool>,
    view: wave::View,
    cache: wave::Cache,
    /// Reads audio for the window, for the version it was made for.
    reader: Option<(u64, Mixer)>,
    /// Move edges to where the wave crosses zero.
    snap: bool,
    /// Tiny fades at the joins.
    soften: bool,
    looped: bool,
    playing: Option<Playing>,
    task: Option<Task>,
    tool: Option<tools::Tool>,
    /// Silences found, for the version and options they were found with.
    silences: Option<(u64, u64, SilenceSpec, Vec<Range<u64>>)>,
}

impl Project {
    fn new(title: String, origin: Origin, doc: Doc) -> Self {
        Self {
            title,
            origin,
            anchor: 0,
            head: 0,
            chosen: vec![true; doc.tracks.len()],
            ed: Editor::new(doc),
            view: Default::default(),
            cache: Default::default(),
            reader: None,
            snap: true,
            soften: true,
            looped: false,
            playing: None,
            task: None,
            tool: None,
            silences: None,
        }
    }

    fn sel(&self) -> Range<u64> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// The selection or, without one, everything.
    fn range(&self) -> Range<u64> {
        let r = self.sel();
        if r.is_empty() {
            0..self.ed.doc().len()
        } else {
            r
        }
    }

    fn select(&mut self, r: Range<u64>) {
        let len = self.ed.doc().len();
        self.anchor = r.start.min(len);
        self.head = r.end.min(len);
    }

    fn tracks(&self) -> Vec<usize> {
        (0..self.ed.doc().tracks.len())
            .filter(|i| self.chosen.get(*i).copied().unwrap_or(true))
            .collect()
    }

    fn secs(&self, frames: u64) -> f64 {
        frames as f64 / f64::from(self.ed.doc().rate.max(1))
    }

    fn mixer(&mut self) -> &mut Mixer {
        let v = self.ed.version();
        if self.reader.as_ref().is_none_or(|r| r.0 != v) {
            self.reader = Some((v, Mixer::new(self.ed.doc().clone())));
        }
        &mut self.reader.as_mut().expect("just set").1
    }

    /// Moves a position to the closest zero crossing, if that is enabled.
    fn snapped(&mut self, pos: u64) -> u64 {
        let len = self.ed.doc().len();
        if !self.snap || pos == 0 || pos >= len {
            return pos.min(len);
        }
        let reach = u64::from(self.ed.doc().rate) / 100;
        nearest_zero(self.mixer(), pos, reach).min(len)
    }

    fn snap_selection(&mut self) {
        let a = self.snapped(self.anchor);
        let h = if self.head == self.anchor {
            a
        } else {
            self.snapped(self.head)
        };
        (self.anchor, self.head) = (a, h);
    }

    fn edit(&mut self, name: &str, f: impl FnOnce(&mut Doc)) {
        self.ed.edit(name, f);
        self.clamp();
    }

    fn clamp(&mut self) {
        let d = self.ed.doc();
        let (len, n) = (d.len(), d.tracks.len());
        self.anchor = self.anchor.min(len);
        self.head = self.head.min(len);
        self.chosen.resize(n, true);
    }
}

#[derive(Default)]
pub struct EditorState {
    project: Option<Project>,
    opening: Option<Opening>,
    clip: Clip,
    confirm: Option<Confirm>,
    /// Keep the original when replacing a file.
    backup: bool,
}

impl EditorState {
    /// There is work that closing would lose.
    pub fn has_unsaved(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.ed.is_modified())
    }

    /// The session or file is open here, or on its way.
    pub fn uses(&self, path: &Path) -> bool {
        let doc = |p: &Project| p.ed.doc().uses(path);
        self.project.as_ref().is_some_and(doc)
            || self.opening.as_ref().is_some_and(|o| {
                matches!(&o.origin, Origin::File(f) | Origin::Session(f) if f.starts_with(path))
            })
    }

    /// Recorded session open here.
    pub fn session(&self) -> Option<&Path> {
        match self.project.as_ref().map(|p| &p.origin) {
            Some(Origin::Session(d)) => Some(d),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        self.project.as_ref().is_some_and(|p| p.task.is_some())
    }
}

/// Streams a part of the document to the private monitor.
struct DocFeed {
    mixer: Mixer,
    range: Range<u64>,
    pos: u64,
    looped: bool,
}

impl crate::preview::Feed for DocFeed {
    fn rate(&self) -> u32 {
        self.mixer.doc().rate
    }

    fn read(&mut self, frames: usize, out: &mut Vec<f32>) {
        if self.pos >= self.range.end {
            if !self.looped {
                return;
            }
            self.pos = self.range.start;
        }
        let n = (self.range.end - self.pos).min(frames as u64) as usize;
        if let Ok(v) = self.mixer.mix(self.pos, n) {
            out.extend(v.iter().map(|s| s.clamp(-1.0, 1.0)));
            self.pos += n as u64;
        }
    }
}

/// Everything the toolbar, the menus and the keyboard can do.
#[derive(Debug, Clone, PartialEq)]
enum Cmd {
    Play,
    Loop,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    Keep,
    Silence,
    Reverse,
    FadeIn,
    FadeOut,
    Split,
    Join,
    Marker,
    SelectAll,
    SelectNone,
    Select(Range<u64>),
    Snap,
    Zoom(f64),
    ZoomSelection,
    Fit,
    /// Cursor to a position; extends the selection if true.
    Go(u64, bool),
    Tool(tools::Tool),
}

// ---------------------------------------------------------------- opening --

pub fn open_session(app: &mut AudioFlowApp, s: &SessionInfo) {
    let r = Request {
        title: s.manifest.label.clone(),
        origin: Origin::Session(s.dir.clone()),
        what: What::Session(s.clone()),
    };
    request(app, r);
}

pub fn open_file(app: &mut AudioFlowApp, path: PathBuf) {
    let r = Request {
        title: stem(&path),
        origin: Origin::File(path.clone()),
        what: What::File(path, 0.0, 0.0),
    };
    request(app, r);
}

pub fn open_sound(app: &mut AudioFlowApp, id: u32) {
    let Some(s) = app.cfg.soundboard.sounds.iter().find(|s| s.id == id) else {
        return;
    };
    let r = Request {
        title: s.name.clone(),
        origin: Origin::Sound(id),
        what: What::File(s.path.clone(), f64::from(s.start_s), f64::from(s.end_s)),
    };
    request(app, r);
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn request(app: &mut AudioFlowApp, r: Request) {
    app.page = Page::Editor;
    let same = |p: &Project| p.origin == r.origin;
    if app.editor.project.as_ref().is_some_and(same) {
        // Already open: go back to it instead of starting over.
        return;
    }
    if app.editor.has_unsaved() || app.editor.busy() {
        app.editor.confirm = Some(Confirm::Open(Box::new(r)));
    } else {
        open(app, r);
    }
}

fn open(app: &mut AudioFlowApp, r: Request) {
    stop(app);
    app.editor.project = None;
    app.editor.opening = None;
    match r.what {
        What::Session(s) => match Doc::from_session(&s) {
            Ok(doc) => app.editor.project = Some(Project::new(r.title, r.origin, doc)),
            Err(e) => app.toast(trf!("No se pudo abrir «{}»: {e}", r.title), true),
        },
        What::File(path, from, to) => {
            app.editor.opening = Some(Opening {
                title: r.title,
                origin: r.origin,
                select: (from, to),
                job: import(&path),
            });
        }
    }
}

/// Finishes what runs in the background. Called from `App::logic`, so it also
/// works with the window hidden.
pub fn background(app: &mut AudioFlowApp) {
    if let Some(r) = app.editor.opening.as_ref().and_then(|o| o.job.poll()) {
        if let Some(o) = app.editor.opening.take() {
            match r {
                Ok(doc) => {
                    let mut p = Project::new(o.title, o.origin, doc);
                    if o.select != (0.0, 0.0) {
                        let rate = f64::from(p.ed.doc().rate);
                        let to = if o.select.1 > 0.0 {
                            (o.select.1 * rate) as u64
                        } else {
                            u64::MAX
                        };
                        p.select((o.select.0 * rate) as u64..to);
                    }
                    app.editor.project = Some(p);
                }
                Err(e) => app.toast(trf!("No se pudo abrir «{}»: {e}", o.title), true),
            }
        }
    }
    finish_task(app);
}

fn finish_task(app: &mut AudioFlowApp) {
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let Some(task) = p.task.take() else { return };
    let mut error = None;
    match task {
        Task::Normalize {
            job,
            range,
            tracks,
            target_db,
        } => match job.poll() {
            None => {
                p.task = Some(Task::Normalize {
                    job,
                    range,
                    tracks,
                    target_db,
                });
            }
            Some(Ok(peak)) if peak > 0.0 => {
                let g = 10f32.powf(target_db / 20.0) / peak;
                p.edit(tr!("Normalizar"), |d| d.gain(range, &tracks, g));
            }
            Some(Ok(_)) => error = Some(tr!("Ahí solo hay silencio.").into()),
            Some(Err(e)) => error = Some(e),
        },
        Task::Speed { job, range, listen } => match job.poll() {
            None => p.task = Some(Task::Speed { job, range, listen }),
            Some(Ok(new)) if listen => {
                let mut d = (**p.ed.doc()).clone();
                for t in &mut d.tracks {
                    t.segments.clear();
                }
                for (i, s) in new {
                    d.tracks[i].segments = s;
                }
                let d = Doc::new(d.rate, d.tracks);
                let all = 0..d.len();
                listen_to(app, Arc::new(d), all, false);
            }
            Some(Ok(new)) => {
                let len = new.iter().flat_map(|n| &n.1).map(|s| s.len).max();
                p.edit(tr!("Velocidad y tono"), |d| d.replace(range.clone(), new));
                p.select(range.start..range.start + len.unwrap_or(0));
            }
            Some(Err(e)) => error = Some(e),
        },
        Task::Paste { job, at } => match job.poll() {
            None => p.task = Some(Task::Paste { job, at }),
            Some(Ok(clip)) => {
                paste(p, &clip, at);
                app.editor.clip = clip;
            }
            Some(Err(e)) => error = Some(e),
        },
        Task::Export { job, then } => match job.poll() {
            None => p.task = Some(Task::Export { job, then }),
            Some(Ok(files)) => tools::exported(app, files, then),
            Some(Err(e)) => error = Some(e),
        },
    }
    // Cancelling is not an error.
    if let Some(e) = error.filter(|e| e != tr!("cancelado")) {
        app.toast(format!("Editor: {e}"), true);
    }
}

// ---------------------------------------------------------------- playing --

/// Stops the listening started here, if it is what is sounding.
fn stop(app: &mut AudioFlowApp) {
    if let Some(p) = app.editor.project.as_mut() {
        if let Some(pl) = p.playing.take() {
            if app.preview.id() == pl.id {
                app.preview.stop();
            }
        }
    }
}

/// Called while another page is shown: its controls are the only way to stop.
pub fn leave(app: &mut AudioFlowApp) {
    stop(app);
}

fn listen_to(app: &mut AudioFlowApp, doc: Arc<Doc>, r: Range<u64>, looped: bool) -> bool {
    let feed = DocFeed {
        mixer: Mixer::new(doc),
        pos: r.start,
        range: r,
        looped,
    };
    crate::preview::play_feed(app, Box::new(feed), None)
}

/// Selection or, without one, from the cursor to the end.
fn play(app: &mut AudioFlowApp) {
    let Some(p) = app.editor.project.as_ref() else {
        return;
    };
    let doc = p.ed.doc().clone();
    let mut r = p.sel();
    if r.is_empty() {
        r = if p.head >= doc.len() { 0 } else { p.head }..doc.len();
    }
    let looped = p.looped;
    if listen_to(app, doc, r.clone(), looped) {
        let id = app.preview.id();
        if let Some(p) = app.editor.project.as_mut() {
            p.playing = Some(Playing {
                id,
                start: r.start,
                len: r.end - r.start,
                looped,
            });
        }
    }
}

/// Frame that is sounding now.
fn position(app: &mut AudioFlowApp) -> Option<u64> {
    let p = app.editor.project.as_mut()?;
    let pl = p.playing.as_ref()?;
    if app.preview.id() != pl.id || !app.preview.is_playing() {
        p.playing = None;
        return None;
    }
    let at = app.preview.position();
    Some(
        pl.start
            + if pl.looped {
                at % pl.len.max(1)
            } else {
                at.min(pl.len)
            },
    )
}

// --------------------------------------------------------------- commands --

fn paste(p: &mut Project, clip: &Clip, at: Range<u64>) {
    let soft = p.soften;
    p.edit(tr!("Pegar"), |d| {
        d.delete(at.clone(), false);
        d.insert(at.start, clip, soft);
    });
    p.select(at.start..at.start + clip.len);
}

fn run(app: &mut AudioFlowApp, ui: &Ui, cmd: Cmd) {
    if cmd == Cmd::Play {
        if position(app).is_some() {
            stop(app);
        } else {
            play(app);
        }
        return;
    }
    let busy = app.editor.busy();
    let clip = &app.editor.clip;
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let useful = matches!(cmd, Cmd::Undo | Cmd::Redo | Cmd::Paste | Cmd::Loop);
    if p.ed.doc().is_empty() && !useful {
        return;
    }
    let version = p.ed.version();
    let sel = p.sel();
    let has = !sel.is_empty();
    let (tracks, all, soft) = (p.tracks(), p.range(), p.soften);
    let mut note = None;
    match cmd {
        // Nothing changes under a running operation.
        Cmd::Undo
        | Cmd::Redo
        | Cmd::Cut
        | Cmd::Paste
        | Cmd::Delete
        | Cmd::Keep
        | Cmd::Silence
        | Cmd::Reverse
        | Cmd::FadeIn
        | Cmd::FadeOut
        | Cmd::Split
        | Cmd::Join
        | Cmd::Marker
            if busy =>
        {
            note = Some(tr!(
                "Espera a que termine la operación en curso, o cancélala."
            ));
        }
        Cmd::Undo => {
            p.ed.undo();
            p.clamp();
        }
        Cmd::Redo => {
            p.ed.redo();
            p.clamp();
        }
        Cmd::Cut | Cmd::Copy | Cmd::Delete | Cmd::Keep if !has => {
            note = Some(tr!("Selecciona antes un tramo arrastrando sobre la onda."));
        }
        Cmd::Cut | Cmd::Copy => {
            let c = p.ed.doc().copy(sel.clone());
            let (a, b) = (p.secs(sel.start), p.secs(sel.end));
            // Windows only sends "paste" when the clipboard has something.
            ui.ctx().copy_text(trf!(
                "Audio de AudioFlow: «{}» {}–{}",
                p.title,
                hms(a),
                hms(b)
            ));
            if cmd == Cmd::Cut {
                p.edit(tr!("Cortar"), |d| d.delete(sel.clone(), soft));
                p.select(sel.start..sel.start);
            }
            app.editor.clip = c;
        }
        Cmd::Paste if clip.len == 0 => note = Some(tr!("Todavía no has copiado audio.")),
        Cmd::Paste if p.ed.accepts(clip) => {
            let c = clip.clone();
            paste(p, &c, sel);
        }
        Cmd::Paste => {
            p.task = Some(Task::Paste {
                job: audioflow_editor::convert(clip.clone(), p.ed.doc().rate),
                at: sel,
            });
        }
        Cmd::Delete => {
            p.edit(tr!("Borrar"), |d| d.delete(sel.clone(), soft));
            p.select(sel.start..sel.start);
        }
        Cmd::Keep => {
            p.edit(tr!("Conservar selección"), |d| d.keep(sel.clone()));
            p.select(0..0);
            p.view.fit = true;
        }
        _ if tracks.is_empty()
            && matches!(
                cmd,
                Cmd::Silence | Cmd::Reverse | Cmd::FadeIn | Cmd::FadeOut
            ) =>
        {
            note = Some(tr!("Marca al menos una pista a la izquierda."));
        }
        Cmd::Silence if !has => {
            note = Some(tr!("Selecciona antes el tramo que quieres silenciar."))
        }
        Cmd::Silence => p.edit(tr!("Silenciar"), |d| d.silence(sel, &tracks)),
        Cmd::Reverse => p.edit(tr!("Invertir"), |d| d.reverse(all, &tracks)),
        Cmd::FadeIn | Cmd::FadeOut => {
            // Without a selection, half a second at the start or the end.
            let len = p.ed.doc().len();
            let half = (u64::from(p.ed.doc().rate) / 2).min(len);
            let (name, r, a, b) = if cmd == Cmd::FadeIn {
                (tr!("Fundido de entrada"), 0..half, 0.0, 1.0)
            } else {
                (tr!("Fundido de salida"), len - half..len, 1.0, 0.0)
            };
            let r = if has { sel } else { r };
            p.edit(name, |d| d.fade(r, &tracks, a, b));
        }
        Cmd::Split if sel.start == 0 && (!has || sel.end == p.ed.doc().len()) => {
            note = Some(tr!(
                "Pon antes el cursor dentro del audio, donde quieras dividirlo."
            ));
        }
        Cmd::Split => p.edit(tr!("Dividir"), |d| {
            d.cut(sel.start);
            d.cut(sel.end);
        }),
        Cmd::Join => {
            // Without a selection, the closest cut.
            let near = p.ed.doc().cuts.iter().min_by_key(|c| c.abs_diff(sel.start));
            match near.copied() {
                None => note = Some(tr!("No hay divisiones que unir.")),
                Some(c) => p.edit(tr!("Unir"), |d| d.join(if has { sel } else { c..c })),
            }
        }
        Cmd::Marker => {
            let n = p.ed.doc().marks.len() + 1;
            p.edit(tr!("Marcador"), |d| d.mark(sel.start, trf!("Marcador {n}")));
        }
        Cmd::SelectAll => p.select(0..u64::MAX),
        Cmd::SelectNone => p.anchor = p.head,
        Cmd::Select(r) => p.select(r),
        Cmd::Snap => p.snap_selection(),
        Cmd::Loop => p.looped = !p.looped,
        Cmd::Zoom(f) => p.view.zoom_at(f, None, p.ed.doc().len()),
        Cmd::ZoomSelection => p.view.show(all, p.ed.doc().len()),
        Cmd::Fit => p.view.fit = true,
        Cmd::Go(to, extend) => {
            p.head = to.min(p.ed.doc().len());
            if !extend {
                p.anchor = p.head;
            }
            p.view.reveal(p.head, p.ed.doc().len());
        }
        Cmd::Tool(t) => p.tool = Some(t),
        Cmd::Play => {}
    }
    let edited = p.ed.version() != version;
    if edited {
        // What sounds is no longer what is on screen.
        stop(app);
    }
    if let Some(n) = note {
        app.toast(n, true);
    }
}

fn shortcuts(app: &AudioFlowApp, ui: &Ui) -> Vec<Cmd> {
    let mut out = Vec::new();
    let Some(p) = app.editor.project.as_ref() else {
        return out;
    };
    if ui.ctx().egui_wants_keyboard_input()
        || app.editor.confirm.is_some()
        || app.capture_hotkey.is_some()
    {
        return out;
    }
    let (len, rate) = (p.ed.doc().len(), u64::from(p.ed.doc().rate));
    let (ctrl, shift, none) = (Modifiers::COMMAND, Modifiers::SHIFT, Modifiers::NONE);
    ui.input_mut(|i| {
        for e in &i.events {
            match e {
                Event::Cut => out.push(Cmd::Cut),
                Event::Copy => out.push(Cmd::Copy),
                Event::Paste(_) | Event::PasteImage(_) => out.push(Cmd::Paste),
                _ => {}
            }
        }
        // One pixel or a tenth of a second, whichever is easier to see.
        let step = (p.view.fpp * 8.0).max(1.0) as u64;
        let keys = [
            (none, Key::Space, Cmd::Play),
            (none, Key::L, Cmd::Loop),
            (ctrl | shift, Key::Z, Cmd::Redo),
            (ctrl, Key::Z, Cmd::Undo),
            (ctrl, Key::Y, Cmd::Redo),
            (none, Key::Delete, Cmd::Delete),
            (none, Key::Backspace, Cmd::Delete),
            (ctrl, Key::T, Cmd::Keep),
            (ctrl, Key::L, Cmd::Silence),
            (ctrl, Key::I, Cmd::Split),
            (none, Key::S, Cmd::Split),
            (ctrl, Key::J, Cmd::Join),
            (none, Key::M, Cmd::Marker),
            (ctrl, Key::A, Cmd::SelectAll),
            (none, Key::Escape, Cmd::SelectNone),
            (none, Key::Z, Cmd::Snap),
            (none, Key::F, Cmd::Fit),
            (none, Key::E, Cmd::ZoomSelection),
            (none, Key::Plus, Cmd::Zoom(0.5)),
            (none, Key::Minus, Cmd::Zoom(2.0)),
            (shift, Key::Home, Cmd::Go(0, true)),
            (shift, Key::End, Cmd::Go(len, true)),
            (none, Key::Home, Cmd::Go(0, false)),
            (none, Key::End, Cmd::Go(len, false)),
            (
                ctrl,
                Key::ArrowLeft,
                Cmd::Go(p.head.saturating_sub(rate), false),
            ),
            (ctrl, Key::ArrowRight, Cmd::Go(p.head + rate, false)),
            (
                shift,
                Key::ArrowLeft,
                Cmd::Go(p.head.saturating_sub(step), true),
            ),
            (shift, Key::ArrowRight, Cmd::Go(p.head + step, true)),
            (
                none,
                Key::ArrowLeft,
                Cmd::Go(p.head.saturating_sub(step), false),
            ),
            (none, Key::ArrowRight, Cmd::Go(p.head + step, false)),
        ];
        for (m, k, c) in keys {
            if i.consume_key(m, k) {
                out.push(c);
            }
        }
    });
    out
}

// ------------------------------------------------------------------- page --

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let dropped = super::soundboard::dropped_files(ui);
    if let Some(f) = dropped.into_iter().next() {
        open_file(app, f);
    }
    super::soundboard::assign_window(app, ui);
    confirm_window(app, ui);
    if let Some(o) = &app.editor.opening {
        let (text, part) = (trf!("Abriendo «{}»…", o.title), o.job.progress());
        super::heading(ui, "Editor", &text);
        ui.add(egui::ProgressBar::new(part).show_percentage());
        if ui.button(tr!("Cancelar")).clicked() {
            app.editor.opening = None;
        }
        return;
    }
    if app.editor.project.is_none() {
        welcome(app, ui);
        return;
    }
    let mut cmds = shortcuts(app, ui);
    header(app, ui, &mut cmds);
    toolbar(app, ui, &mut cmds);
    tools::show(app, ui, &mut cmds);
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let now = position(app);
    if let Some(p) = app.editor.project.as_mut() {
        numbers(p, ui, now);
        wave::show(p, ui, &pal, now, &mut cmds);
    }
    for c in cmds {
        run(app, ui, c);
    }
}

fn welcome(app: &mut AudioFlowApp, ui: &mut Ui) {
    super::heading(
        ui,
        "Editor",
        tr!("Recorta y mejora grabaciones y sonidos. El archivo original no cambia: guardas el resultado donde quieras."),
    );
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(tr!("Abre algo para empezar"))
                .strong()
                .size(16.0),
        );
        ui.label(tr!(
            "También puedes arrastrar un archivo de audio a la ventana."
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .button(RichText::new(tr!("📂 Abrir archivo…")).strong())
                .clicked()
            {
                pick(app);
            }
            if ui.button(tr!("Ver mis grabaciones")).clicked() {
                app.page = Page::Recordings;
            }
        });
    });
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let recent: Vec<_> = super::recordings::recent(app)
                .iter()
                .take(6)
                .cloned()
                .collect();
            if !recent.is_empty() {
                ui.label(RichText::new(tr!("Últimas grabaciones")).strong());
                for s in recent {
                    let t = format!("{} · {}", s.manifest.label, hms(s.manifest.seconds()));
                    if ui.button(t).clicked() {
                        open_session(app, &s);
                    }
                }
                ui.add_space(8.0);
            }
            let sounds: Vec<(u32, String)> = app
                .cfg
                .soundboard
                .sounds
                .iter()
                .map(|s| (s.id, s.name.clone()))
                .collect();
            if !sounds.is_empty() {
                ui.label(RichText::new(tr!("Sonidos del soundboard")).strong());
                ui.horizontal_wrapped(|ui| {
                    for (id, name) in sounds {
                        if ui.button(name).clicked() {
                            open_sound(app, id);
                        }
                    }
                });
            }
        });
}

fn pick(app: &mut AudioFlowApp) {
    let f = rfd::FileDialog::new()
        .set_title(tr!("Abrir audio en el editor"))
        .add_filter("Audio", audioflow_soundboard::decode::EXTENSIONS)
        .pick_file();
    if let Some(f) = f {
        open_file(app, f);
    }
}

/// Whether the waveform is still being worked out.
#[cfg(debug_assertions)]
pub fn drawing(app: &AudioFlowApp) -> bool {
    let p = app.editor.project.as_ref();
    p.is_some_and(|p| {
        let (done, total) = p.ed.doc().analysis();
        done < total
    })
}

fn header(app: &mut AudioFlowApp, ui: &mut Ui, cmds: &mut Vec<Cmd>) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some(p) = app.editor.project.as_ref() else {
        return;
    };
    let (title, modified) = (p.title.clone(), p.ed.is_modified());
    let (done, total) = p.ed.doc().analysis();
    let origin = match &p.origin {
        Origin::Session(_) => tr!("Grabación"),
        Origin::File(_) => tr!("Archivo"),
        Origin::Sound(_) => tr!("Sonido"),
    };
    let form = tools::SoundForm::new(app);
    let left = |ui: &mut Ui| {
        ui.label(RichText::new(title).size(20.0).strong());
        ui.label(RichText::new(origin).weak());
        if modified {
            crate::widgets::chip(ui, tr!("Sin guardar"), pal.warn);
        }
        if done < total {
            ui.label(RichText::new(trf!("Dibujando la onda: {} %", done * 100 / total)).weak());
        }
    };
    // The buttons always fit; a long title is the one that gives way.
    egui::Sides::new()
        .shrink_left()
        .truncate()
        .show(ui, left, |ui| {
            if ui
                .button(tr!("Cerrar"))
                .on_hover_text(tr!("Cierra el audio. El original queda como estaba."))
                .clicked()
            {
                if modified {
                    app.editor.confirm = Some(Confirm::Close);
                } else {
                    close(app);
                }
            }
            if ui.button(tr!("Abrir…")).clicked() {
                pick(app);
            }
            if ui.button(tr!("Exportar…")).clicked() {
                cmds.push(Cmd::Tool(tools::Tool::Export(Default::default())));
            }
            if ui
                .button(RichText::new(tr!("🔊 Guardar en el soundboard…")).strong())
                .clicked()
            {
                cmds.push(Cmd::Tool(tools::Tool::Sound(Box::new(form))));
            }
        });
    ui.add_space(4.0);
}

fn close(app: &mut AudioFlowApp) {
    stop(app);
    app.editor.project = None;
}

/// Asked by the window before closing the program.
pub fn confirm_quit(app: &mut AudioFlowApp) {
    app.page = Page::Editor;
    app.editor.confirm = Some(Confirm::Quit);
}

fn confirm_window(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some(c) = app.editor.confirm.take() else {
        return;
    };
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let title = app.editor.project.as_ref().map(|p| p.title.clone());
    let title = title.unwrap_or_default();
    let (question, yes) = match &c {
        Confirm::Open(r) => (
            trf!("Hay cambios sin guardar en «{title}». Si abres «{}», se pierden.", r.title),
            tr!("Descartar y abrir"),
        ),
        Confirm::Close => (
            trf!("Hay cambios sin guardar en «{title}». Si lo cierras, se pierden."),
            tr!("Descartar cambios"),
        ),
        Confirm::Quit => (
            trf!("Hay cambios sin guardar en «{title}». Si sales de AudioFlow, se pierden."),
            tr!("Salir sin guardar"),
        ),
        Confirm::Overwrite => (
            trf!("El archivo original de «{title}» se sustituirá por el resultado, y ya no podrás deshacer lo editado."),
            tr!("Sobrescribir el original"),
        ),
    };
    let mut answer = None;
    let ((), esc) = super::modal(ui, "editor-confirm", 400.0, |ui| {
        ui.label(question);
        if matches!(c, Confirm::Overwrite) {
            ui.checkbox(
                &mut app.editor.backup,
                tr!("Conservar una copia del original al lado"),
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Cancelar")).clicked() {
                answer = Some(false);
            }
            if ui
                .button(RichText::new(yes).color(pal.danger).strong())
                .clicked()
            {
                answer = Some(true);
            }
        });
    });
    match (answer, c) {
        (Some(true), Confirm::Open(r)) => open(app, *r),
        (Some(true), Confirm::Close) => close(app),
        (Some(true), Confirm::Quit) => {
            close(app);
            app.quit(ui.ctx());
        }
        (Some(true), Confirm::Overwrite) => tools::overwrite(app),
        (Some(false), _) => {}
        (None, _) if esc => {}
        (None, c) => app.editor.confirm = Some(c),
    }
}

fn toolbar(app: &mut AudioFlowApp, ui: &mut Ui, cmds: &mut Vec<Cmd>) {
    let playing = position(app).is_some();
    let has_clip = app.editor.clip.len > 0;
    let busy = app.editor.busy();
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let has = !p.sel().is_empty();
    let first_speed = SpeedSpec {
        speed: 1.0,
        semitones: 0.0,
        together: false,
    };
    ui.horizontal_wrapped(|ui| {
        // Buttons go whole to the next row instead of breaking their text.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let mut button = |ui: &mut Ui, on: bool, text: &str, help: &str, c: Cmd| {
            let r = ui.add_enabled(on, egui::Button::new(text));
            if r.on_hover_text(help).on_disabled_hover_text(help).clicked() {
                cmds.push(c);
            }
        };
        let (text, help) = if playing {
            (tr!("⏹ Parar"), tr!("Barra espaciadora"))
        } else if has {
            (
                tr!("▶ Escuchar selección"),
                tr!("Barra espaciadora. Solo en tus auriculares: ni el soundboard ni el micrófono virtual lo reciben."),
            )
        } else {
            (
                tr!("▶ Escuchar"),
                tr!("Barra espaciadora. Desde el cursor, solo en tus auriculares: ni el soundboard ni el micrófono virtual lo reciben."),
            )
        };
        button(ui, true, text, help, Cmd::Play);
        ui.toggle_value(&mut p.looped, tr!("🔁 Bucle")).on_hover_text("L");
        ui.separator();
        let edit = !busy;
        let undo = match p.ed.undo_name() {
            Some(n) => trf!("Deshacer: {n} (Ctrl+Z)"),
            None => tr!("Nada que deshacer").into(),
        };
        button(ui, edit && p.ed.undo_name().is_some(), tr!("⟲ Deshacer"), &undo, Cmd::Undo);
        let redo = match p.ed.redo_name() {
            Some(n) => trf!("Rehacer: {n} (Ctrl+Y)"),
            None => tr!("Nada que rehacer").into(),
        };
        button(ui, edit && p.ed.redo_name().is_some(), tr!("⟳ Rehacer"), &redo, Cmd::Redo);
        ui.separator();
        button(ui, edit && has, tr!("Cortar"), tr!("Ctrl+X. Afecta a todas las pistas para que sigan sincronizadas."), Cmd::Cut);
        button(ui, has, tr!("Copiar"), "Ctrl+C", Cmd::Copy);
        button(ui, edit && has_clip, tr!("Pegar"), tr!("Ctrl+V. En el cursor o en lugar de la selección."), Cmd::Paste);
        button(ui, edit && has, tr!("🗑 Borrar"), tr!("Supr. Quita la selección y junta los extremos."), Cmd::Delete);
        button(ui, edit && has, tr!("Conservar"), tr!("Ctrl+T. Deja solo la selección."), Cmd::Keep);
        ui.separator();
        button(ui, edit, tr!("Dividir"), tr!("S. Marca dónde empieza y acaba un trozo; doble clic lo selecciona y al exportar puede ir a su propio archivo."), Cmd::Split);
        button(ui, edit && !p.ed.doc().cuts.is_empty(), tr!("Unir"), tr!("Ctrl+J. Quita las divisiones de la selección o la más cercana al cursor."), Cmd::Join);
        button(ui, edit, tr!("Marcador"), "M", Cmd::Marker);
        ui.separator();
        ui.add_enabled_ui(edit, |ui| {
            ui.menu_button(tr!("Sonido ⏷"), |ui| {
                ui.set_min_width(210.0);
                let mut item = |ui: &mut Ui, on: bool, t: &str, c: Cmd| {
                    if ui.add_enabled(on, egui::Button::new(t)).clicked() {
                        cmds.push(c);
                        ui.close();
                    }
                };
                use tools::Tool as T;
                item(ui, true, tr!("Ganancia…"), Cmd::Tool(T::Gain(0.0)));
                item(ui, true, tr!("Normalizar…"), Cmd::Tool(T::Normalize(-1.0)));
                item(ui, true, tr!("Fundido de entrada"), Cmd::FadeIn);
                item(ui, true, tr!("Fundido de salida"), Cmd::FadeOut);
                item(ui, true, tr!("Velocidad y tono…"), Cmd::Tool(T::Speed(first_speed)));
                item(ui, true, tr!("Invertir (al revés)"), Cmd::Reverse);
                ui.separator();
                item(ui, has, tr!("Silenciar selección"), Cmd::Silence);
                item(ui, true, tr!("Insertar silencio…"), Cmd::Tool(T::Insert(1.0)));
                item(ui, true, tr!("Quitar silencios…"), Cmd::Tool(T::Silences(Default::default())));
            });
        });
        ui.menu_button(tr!("Opciones ⏷"), |ui| {
            ui.checkbox(&mut p.snap, tr!("Ajustar a los cruces por cero"))
                .on_hover_text(tr!("Mueve los bordes de la selección menos de 10 ms para que los cortes no hagan «clic»."));
            ui.checkbox(&mut p.soften, tr!("Suavizar las uniones"))
                .on_hover_text(tr!("Funde 3 ms a cada lado al cortar o pegar."));
            if ui.button(tr!("Marcadores…")).clicked() {
                cmds.push(Cmd::Tool(tools::Tool::Marks));
                ui.close();
            }
            if ui.button(tr!("Atajos de teclado…")).clicked() {
                cmds.push(Cmd::Tool(tools::Tool::Help));
                ui.close();
            }
        });
        ui.separator();
        let mut button = |ui: &mut Ui, on: bool, text: &str, help: &str, c: Cmd| {
            if ui
                .add_enabled(on, egui::Button::new(text))
                .on_hover_text(help)
                .clicked()
            {
                cmds.push(c);
            }
        };
        button(ui, true, "+", tr!("Acercar (+ o la rueda del ratón)"), Cmd::Zoom(0.5));
        button(ui, true, "−", tr!("Alejar (− o la rueda del ratón)"), Cmd::Zoom(2.0));
        button(ui, has, tr!("Ver selección"), "E", Cmd::ZoomSelection);
        button(ui, true, tr!("Ver todo"), "F", Cmd::Fit);
    });
    if let Some(t) = &p.task {
        let (part, text) = t.progress();
        ui.horizontal(|ui| {
            ui.label(text);
            ui.add(
                egui::ProgressBar::new(part)
                    .desired_width(240.0)
                    .show_percentage(),
            );
            if ui.button(tr!("Cancelar")).clicked() {
                p.task = None;
            }
        });
    }
    ui.add_space(4.0);
}

/// Exact positions and durations.
fn numbers(p: &mut Project, ui: &mut Ui, now: Option<u64>) {
    let len = p.ed.doc().len();
    let rate = f64::from(p.ed.doc().rate.max(1));
    let speed = p.view.fpp / rate;
    let mut sel = p.sel();
    ui.horizontal_wrapped(|ui| {
        let mut changed = false;
        ui.label(tr!("Comienzo"));
        changed |= time_field(ui, &mut sel.start, 0..=len, rate, speed);
        ui.label(tr!("Fin"));
        let from = sel.start;
        sel.end = sel.end.max(from);
        changed |= time_field(ui, &mut sel.end, from..=len, rate, speed);
        ui.label(tr!("Duración"));
        let mut d = sel.end - sel.start;
        if time_field(ui, &mut d, 0..=len - from, rate, speed) {
            sel.end = from + d;
            changed = true;
        }
        if changed {
            p.select(sel);
        }
        ui.separator();
        ui.label(
            RichText::new(trf!(
                "Original {} · Resultado {}",
                clock(p.secs(p.ed.original_len())),
                clock(p.secs(len))
            ))
            .weak(),
        );
        if let Some(n) = now {
            ui.label(RichText::new(format!("▶ {}", clock(p.secs(n)))).strong());
        }
    });
    ui.add_space(4.0);
}

fn time_field(
    ui: &mut Ui,
    v: &mut u64,
    range: std::ops::RangeInclusive<u64>,
    rate: f64,
    speed: f64,
) -> bool {
    let mut s = *v as f64 / rate;
    let limits = *range.start() as f64 / rate..=*range.end() as f64 / rate;
    let r = ui
        .add(
            egui::DragValue::new(&mut s)
                .range(limits)
                .speed(speed)
                .update_while_editing(false)
                .custom_formatter(|v, _| clock(v))
                .custom_parser(parse_clock),
        )
        .on_hover_text(tr!("Arrastra o haz clic para escribir: 1:02.500 o 62,5"));
    let changed = r.changed();
    if changed {
        *v = ((s * rate).round() as u64).clamp(*range.start(), *range.end());
    }
    changed
}

/// Hours, minutes, seconds and milliseconds.
pub(crate) fn clock(s: f64) -> String {
    let ms = (s.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, ms) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{ms:03}")
    } else {
        format!("{m}:{s:02}.{ms:03}")
    }
}

fn parse_clock(t: &str) -> Option<f64> {
    let t = t.trim().trim_end_matches('s').trim().replace(',', ".");
    let mut total = 0.0;
    for part in t.split(':') {
        let v: f64 = part.trim().parse().ok()?;
        if !v.is_finite() || v < 0.0 {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// States worth a screenshot.
#[cfg(debug_assertions)]
pub fn scenes() -> Vec<(&'static str, crate::tour::Setup)> {
    fn with(app: &mut AudioFlowApp, tool: Option<tools::Tool>) {
        if app.editor.project.is_none() {
            let s = super::recordings::recent(app)
                .iter()
                .max_by_key(|s| s.manifest.tracks.len());
            if let Some(s) = s.cloned() {
                open_session(app, &s);
            }
        }
        app.page = Page::Editor;
        if let Some(p) = app.editor.project.as_mut() {
            let r = u64::from(p.ed.doc().rate);
            p.select(14 * r..21 * r);
            p.view.fit = true;
            p.tool = tool;
        }
    }
    fn session(app: &mut AudioFlowApp) {
        with(app, None);
    }
    fn zoom(app: &mut AudioFlowApp) {
        with(app, None);
        if let Some(p) = app.editor.project.as_mut() {
            let r = u64::from(p.ed.doc().rate);
            p.edit(tr!("Dividir"), |d| d.cut(16 * r));
            p.view.show(15 * r..17 * r, p.ed.doc().len());
        }
    }
    fn samples(app: &mut AudioFlowApp) {
        with(app, None);
        if let Some(p) = app.editor.project.as_mut() {
            let r = u64::from(p.ed.doc().rate);
            p.select(16 * r..16 * r + 40);
            p.view.show(16 * r..16 * r + 100, p.ed.doc().len());
        }
    }
    fn silences(app: &mut AudioFlowApp) {
        with(app, Some(tools::Tool::Silences(Default::default())));
        if let Some(p) = app.editor.project.as_mut() {
            p.select(0..0);
            p.chosen = vec![false, true, true];
        }
    }
    fn sound(app: &mut AudioFlowApp) {
        with(app, None);
        let f = tools::SoundForm::new(app);
        with(app, Some(tools::Tool::Sound(Box::new(f))));
    }
    fn export(app: &mut AudioFlowApp) {
        with(app, Some(tools::Tool::Export(Default::default())));
    }
    fn speed(app: &mut AudioFlowApp) {
        let s = SpeedSpec {
            speed: 1.25,
            semitones: -2.0,
            together: false,
        };
        with(app, Some(tools::Tool::Speed(s)));
    }
    fn help(app: &mut AudioFlowApp) {
        with(app, Some(tools::Tool::Help));
    }
    fn confirm(app: &mut AudioFlowApp) {
        with(app, None);
        app.editor.confirm = Some(Confirm::Close);
    }
    vec![
        ("session", session),
        ("zoom", zoom),
        ("samples", samples),
        ("silences", silences),
        ("sound", sound),
        ("export", export),
        ("speed", speed),
        ("help", help),
        ("confirm", confirm),
    ]
}

#[cfg(test)]
mod tests;
