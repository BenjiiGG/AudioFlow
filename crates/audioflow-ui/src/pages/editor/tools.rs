//! Panels with options under the toolbar: volume, speed, silences, exporting,
//! saving to the soundboard, markers and help.

use audioflow_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use audioflow_config::SoundDef;
use audioflow_editor::{
    change_speed, export, export_files, measure_peak, silences, Doc, Export, SilenceSpec, SpeedSpec,
};
use audioflow_recording::Depth;
use egui::{RichText, Ui};

use super::{clock, listen_to, stop, time_field, Cmd, Confirm, Origin, Task, Then};
use crate::app::AudioFlowApp;
use crate::hotkeys::Target;
use crate::pages::voices::{file_safe, sounds_dir, unique_path};
use crate::theme::palette;

/// Icons for sounds, all of them drawable with egui's fonts.
pub const ICONS: [&str; 24] = [
    "", "🔊", "🎵", "🎤", "🎮", "🎬", "🎉", "🎁", "🔔", "📢", "💥", "🔥", "⚡", "💀", "👏", "👍",
    "👎", "😂", "😱", "😭", "😎", "🐶", "🚨", "❤",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    /// dB.
    Gain(f32),
    /// dBFS of the loudest point.
    Normalize(f32),
    /// Seconds.
    Insert(f64),
    Speed(SpeedSpec),
    Silences(SilenceSpec),
    Export(ExportForm),
    Sound(Box<SoundForm>),
    Marks,
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Content {
    #[default]
    Mix,
    Tracks,
    Pieces,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportForm {
    content: Content,
    selection: bool,
    stereo: bool,
    depth: Depth,
    avoid_clipping: bool,
}

impl Default for ExportForm {
    fn default() -> Self {
        Self {
            content: Content::Mix,
            selection: false,
            stereo: true,
            depth: Depth::I16,
            avoid_clipping: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SoundForm {
    pub name: String,
    pub category: String,
    pub icon: String,
    selection: bool,
    /// Ask for a key once it is saved.
    pub key: bool,
    /// Sound it comes from, and whether to change it instead of adding another.
    origin: Option<u32>,
    pub replace: bool,
}

impl SoundForm {
    pub fn new(app: &AudioFlowApp) -> Self {
        let p = app.editor.project.as_ref();
        let origin = match p.map(|p| &p.origin) {
            Some(Origin::Sound(id)) => Some(*id),
            _ => None,
        };
        let sounds = &app.cfg.soundboard.sounds;
        let old = origin.and_then(|id| sounds.iter().find(|s| s.id == id));
        Self {
            name: match (old, p) {
                (Some(s), _) => trf!("{} (variante)", s.name),
                (None, Some(p)) => p.title.clone(),
                _ => String::new(),
            },
            category: old.map_or(tr!("Grabaciones").into(), |s| s.category.clone()),
            icon: old.map_or(String::new(), |s| s.icon.clone()),
            selection: p.is_some_and(|p| !p.sel().is_empty()),
            key: false,
            origin: old.map(|s| s.id),
            replace: false,
        }
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui, cmds: &mut Vec<Cmd>) {
    let Some(mut tool) = app.editor.project.as_mut().and_then(|p| p.tool.take()) else {
        return;
    };
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut keep = true;
    super::super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            match &mut tool {
                Tool::Gain(db) => gain(app, ui, db),
                Tool::Normalize(db) => normalize(app, ui, db),
                Tool::Insert(s) => insert(app, ui, s),
                Tool::Speed(s) => speed(app, ui, s),
                Tool::Silences(s) => silence(app, ui, s),
                Tool::Export(f) => export_panel(app, ui, f),
                Tool::Sound(f) => sound_panel(app, ui, f),
                Tool::Marks => marks(app, ui, cmds),
                Tool::Help => help(ui),
            }
            if ui.button(tr!("Cerrar panel")).clicked() {
                keep = false;
            }
        });
    });
    ui.add_space(6.0);
    if let Some(p) = app.editor.project.as_mut() {
        // A panel may have replaced itself or closed the document.
        if keep && p.tool.is_none() {
            p.tool = Some(tool);
        }
    }
}

/// What a tool acts on, in words.
fn scope(app: &AudioFlowApp, ui: &mut Ui) {
    let Some(p) = &app.editor.project else { return };
    let r = p.range();
    let part = if p.sel().is_empty() {
        tr!("todo el audio").into()
    } else {
        trf!("la selección ({})", clock(p.secs(r.end - r.start)))
    };
    let (n, all) = (p.tracks().len(), p.ed.doc().tracks.len());
    let tracks = match n {
        _ if all == 1 => String::new(),
        0 => tr!(" · ninguna pista marcada").into(),
        n if n == all => tr!(" · todas las pistas").into(),
        n => trf!(" · {n} de {all} pistas"),
    };
    ui.label(RichText::new(trf!("Se aplica a {part}{tracks}.")).weak());
}

/// Whether an operation can start now.
fn ready(app: &AudioFlowApp) -> bool {
    let p = app.editor.project.as_ref();
    p.is_some_and(|p| p.task.is_none() && !p.tracks().is_empty())
}

fn gain(app: &mut AudioFlowApp, ui: &mut Ui, db: &mut f32) {
    scope(app, ui);
    let on = ready(app);
    ui.horizontal(|ui| {
        ui.label(tr!("Ganancia"));
        ui.add(egui::Slider::new(db, -40.0..=24.0).suffix(" dB"));
        if ui
            .add_enabled(on, egui::Button::new(tr!("Aplicar")))
            .clicked()
        {
            stop(app);
            if let Some(p) = app.editor.project.as_mut() {
                let (r, t, g) = (p.range(), p.tracks(), 10f32.powf(*db / 20.0));
                p.edit(tr!("Ganancia"), |d| d.gain(r, &t, g));
            }
        }
    });
}

fn normalize(app: &mut AudioFlowApp, ui: &mut Ui, db: &mut f32) {
    scope(app, ui);
    let on = ready(app);
    ui.horizontal(|ui| {
        ui.label(tr!("Punto más alto"));
        ui.add(
            egui::Slider::new(db, -24.0..=0.0)
                .suffix(" dBFS"),
        )
        .on_hover_text(tr!("Sube o baja el volumen hasta que lo más fuerte llegue justo aquí. −1 evita distorsión."));
        if ui
            .add_enabled(on, egui::Button::new(tr!("Normalizar")))
            .clicked()
        {
            stop(app);
            if let Some(p) = app.editor.project.as_mut() {
                let (range, tracks) = (p.range(), p.tracks());
                p.task = Some(Task::Normalize {
                    job: measure_peak(p.ed.doc().clone(), range.clone(), tracks.clone()),
                    range,
                    tracks,
                    target_db: *db,
                });
            }
        }
    });
}

fn insert(app: &mut AudioFlowApp, ui: &mut Ui, s: &mut f64) {
    ui.label(RichText::new(tr!("Se inserta en el cursor, en todas las pistas.")).weak());
    let on = app
        .editor
        .project
        .as_ref()
        .is_some_and(|p| p.task.is_none());
    ui.horizontal(|ui| {
        ui.label(tr!("Silencio de"));
        ui.add(
            egui::DragValue::new(s)
                .range(0.001..=3600.0)
                .speed(0.05)
                .suffix(" s"),
        );
        if ui
            .add_enabled(on, egui::Button::new(tr!("Insertar")))
            .clicked()
        {
            stop(app);
            if let Some(p) = app.editor.project.as_mut() {
                let at = p.sel().start;
                let n = (*s * f64::from(p.ed.doc().rate)) as u64;
                p.edit(tr!("Insertar silencio"), |d| d.insert_silence(at, n));
                p.select(at..at + n);
            }
        }
    });
}

fn speed(app: &mut AudioFlowApp, ui: &mut Ui, s: &mut SpeedSpec) {
    let changes_len = s.together || (s.speed - 1.0).abs() > 1e-4;
    scope(app, ui);
    if changes_len
        && app
            .editor
            .project
            .as_ref()
            .is_some_and(|p| p.chosen.len() > 1)
    {
        ui.label(
            RichText::new(tr!("Al cambiar la duración se aplica a todas las pistas, para que sigan sincronizadas."))
                .weak(),
        );
    }
    ui.horizontal(|ui| {
        ui.label(tr!("Velocidad"));
        ui.add(
            egui::Slider::new(&mut s.speed, 0.25..=4.0)
                .logarithmic(true)
                .suffix("×"),
        );
        ui.checkbox(&mut s.together, tr!("El tono sigue a la velocidad"))
            .on_hover_text(tr!("Como una cinta: más rápido suena más agudo."));
        ui.label(tr!("Tono"));
        ui.add_enabled(
            !s.together,
            egui::Slider::new(&mut s.semitones, -12.0..=12.0)
                .step_by(0.5)
                .suffix(tr!(" semitonos")),
        );
    });
    let nothing = !changes_len && s.semitones == 0.0;
    let on = ready(app) && !nothing;
    ui.horizontal(|ui| {
        let listen = ui
            .add_enabled(on, egui::Button::new(tr!("▶ Probar")))
            .on_hover_text(tr!(
                "Escucha los primeros 10 segundos en privado, sin cambiar nada."
            ))
            .clicked();
        let apply = ui
            .add_enabled(on, egui::Button::new(tr!("Aplicar")))
            .clicked();
        if !listen && !apply {
            return;
        }
        stop(app);
        if let Some(p) = app.editor.project.as_mut() {
            let tracks = if changes_len {
                (0..p.ed.doc().tracks.len()).collect()
            } else {
                p.tracks()
            };
            let mut range = p.range();
            if listen {
                let most = u64::from(p.ed.doc().rate) * 10;
                range.end = range.end.min(range.start + most);
            }
            p.task = Some(Task::Speed {
                job: change_speed(p.ed.doc().clone(), range.clone(), tracks, *s),
                range,
                listen,
            });
        }
    });
}

fn silence(app: &mut AudioFlowApp, ui: &mut Ui, s: &mut SilenceSpec) {
    ui.label(
        RichText::new(
            tr!("Un silencio cuenta si ninguna de las pistas marcadas suena. En rojo, lo que se quitaría de todas las pistas."),
        )
        .weak(),
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("Por debajo de"));
        ui.add(egui::Slider::new(&mut s.threshold_db, -70.0..=-15.0).suffix(" dBFS"));
        ui.label(tr!("Desde"));
        ui.add(
            egui::Slider::new(&mut s.min_s, 0.1..=10.0)
                .logarithmic(true)
                .suffix(" s"),
        );
        ui.label(tr!("Margen"));
        ui.add(egui::Slider::new(&mut s.margin_s, 0.0..=1.0).suffix(" s"))
            .on_hover_text(tr!(
                "Silencio que se deja a cada lado de lo que suena, para que no parezca cortado."
            ));
    });
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let (done, total) = p.ed.doc().analysis();
    if done < total {
        ui.label(tr!("Analizando el audio…"));
        return;
    }
    let sel = p.range();
    // Chosen tracks and selection matter as much as the options.
    let tracks = p.tracks();
    let stamp = tracks
        .iter()
        .fold(sel.start.wrapping_mul(31) ^ sel.end, |a, t| {
            a.wrapping_mul(131).wrapping_add(*t as u64 + 1)
        });
    let version = p.ed.version();
    let fresh = p
        .silences
        .as_ref()
        .is_some_and(|(v, t, o, _)| *v == version && *t == stamp && o == s);
    if !fresh {
        let found = if tracks.is_empty() {
            Vec::new()
        } else {
            silences(p.ed.doc(), sel, &tracks, *s)
        };
        p.silences = Some((version, stamp, *s, found));
    }
    let found = p.silences.as_ref().map(|x| x.3.clone()).unwrap_or_default();
    let gone: u64 = found.iter().map(|r| r.end - r.start).sum();
    let (head, soft, idle) = (p.head, p.soften, p.task.is_none());
    let text = trf!(
        "{} silencios · se quitarían {} · quedaría en {}",
        found.len(),
        clock(p.secs(gone)),
        clock(p.secs(p.ed.doc().len() - gone))
    );
    let doc = p.ed.doc().clone();
    ui.horizontal(|ui| {
        ui.label(text);
        let on = !found.is_empty() && idle;
        if ui
            .add_enabled(on, egui::Button::new(tr!("▶ Escuchar resultado")))
            .on_hover_text(tr!("Desde el cursor, en privado y sin cambiar nada."))
            .clicked()
        {
            let mut d = (*doc).clone();
            d.delete_all(&found, soft);
            let before = |r: &std::ops::Range<u64>| r.end.min(head).saturating_sub(r.start);
            let from = head - found.iter().map(before).sum::<u64>();
            let end = d.len();
            stop(app);
            listen_to(app, Arc::new(d), from.min(end)..end, false);
        }
        if ui
            .add_enabled(on, egui::Button::new(tr!("Quitar silencios")))
            .clicked()
        {
            stop(app);
            if let Some(p) = app.editor.project.as_mut() {
                p.edit(tr!("Quitar silencios"), |d| d.delete_all(&found, soft));
                p.select(0..0);
            }
        }
    });
}

fn export_panel(app: &mut AudioFlowApp, ui: &mut Ui, f: &mut ExportForm) {
    let Some(p) = app.editor.project.as_ref() else {
        return;
    };
    let doc = p.ed.doc().clone();
    let (has, idle) = (!p.sel().is_empty(), p.task.is_none());
    let original = match &p.origin {
        Origin::File(path) if is_wav(path) => Some(path.clone()),
        _ => None,
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("Guardar"));
        ui.selectable_value(&mut f.content, Content::Mix, tr!("la mezcla en un archivo"));
        if doc.tracks.len() > 1 {
            ui.selectable_value(
                &mut f.content,
                Content::Tracks,
                tr!("cada pista por separado"),
            );
        }
        if !doc.cuts.is_empty() {
            ui.selectable_value(
                &mut f.content,
                Content::Pieces,
                tr!("cada trozo por separado"),
            );
        }
        if f.content != Content::Pieces {
            ui.add_enabled(
                has,
                egui::Checkbox::new(&mut f.selection, tr!("Solo la selección")),
            );
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("Formato WAV"));
        for (d, name, tip) in [
            (Depth::I16, "16 bits", tr!("Compatible con todo.")),
            (
                Depth::I24,
                "24 bits",
                tr!("Más detalle, para seguir editando."),
            ),
            (
                Depth::F32,
                tr!("32 bits flotante"),
                tr!("Sin pérdidas aunque pase de 0 dBFS."),
            ),
        ] {
            ui.selectable_value(&mut f.depth, d, name)
                .on_hover_text(tip);
        }
        ui.separator();
        ui.selectable_value(&mut f.stereo, true, tr!("Estéreo"));
        ui.selectable_value(&mut f.stereo, false, "Mono");
        ui.separator();
        ui.checkbox(&mut f.avoid_clipping, tr!("Evitar distorsión"))
            .on_hover_text(tr!(
                "Si la mezcla pasa de 0 dBFS, baja el volumen lo justo."
            ));
    });
    let (mut go, mut over) = (false, false);
    ui.horizontal(|ui| {
        go = ui
            .add_enabled(
                idle,
                egui::Button::new(RichText::new(tr!("Elegir dónde guardar…")).strong()),
            )
            .clicked();
        if original.is_some() && f.content == Content::Mix {
            over = ui
                .add_enabled(idle, egui::Button::new(tr!("Sobrescribir el original…")))
                .on_hover_text(tr!(
                    "Pide confirmación. Con las demás opciones, el original nunca cambia."
                ))
                .clicked();
        }
    });
    if over {
        app.editor.backup = true;
        app.editor.confirm = Some(Confirm::Overwrite);
    }
    if go {
        start_export(app, f);
    }
}

fn is_wav(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

fn start_export(app: &mut AudioFlowApp, f: &ExportForm) {
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let doc = p.ed.doc().clone();
    let spec = Export {
        range: if f.selection { p.range() } else { 0..doc.len() },
        stereo: f.stereo,
        depth: f.depth,
        avoid_clipping: f.avoid_clipping,
    };
    let title = file_safe(&p.title);
    let job = if f.content == Content::Mix {
        let to = rfd::FileDialog::new()
            .set_title(tr!("Exportar audio"))
            .add_filter("WAV", &["wav"])
            .set_file_name(trf!("{title} (editado).wav"))
            .save_file();
        let Some(to) = to else { return };
        export(doc, spec, &to.with_extension("wav"))
    } else {
        let dir = rfd::FileDialog::new()
            .set_title(tr!("Carpeta donde guardar los archivos"))
            .pick_folder();
        let Some(dir) = dir else { return };
        export_files(separate(&doc, f.content, &spec, &dir, &title))
    };
    p.task = Some(Task::Export {
        job,
        then: Then::Files,
    });
}

/// One file per track or per piece, never on top of an existing one.
pub(super) fn separate(
    doc: &Arc<Doc>,
    content: Content,
    spec: &Export,
    dir: &Path,
    title: &str,
) -> Vec<(Arc<Doc>, Export, PathBuf)> {
    let mut used: Vec<PathBuf> = Vec::new();
    let mut path = |name: String| {
        let mut p = unique_path(dir, &name);
        let mut n = 2;
        while used.contains(&p) {
            p = unique_path(dir, &format!("{name} {n}"));
            n += 1;
        }
        used.push(p.clone());
        p
    };
    if content == Content::Pieces {
        let pieces = doc.pieces().into_iter().enumerate();
        return pieces
            .map(|(i, range)| {
                let e = Export {
                    range,
                    ..spec.clone()
                };
                (doc.clone(), e, path(format!("{title} {:02}", i + 1)))
            })
            .collect();
    }
    (0..doc.tracks.len())
        .filter(|i| !doc.tracks[*i].muted)
        .map(|i| {
            let mut d = (**doc).clone();
            for (k, t) in d.tracks.iter_mut().enumerate() {
                t.muted = k != i;
            }
            let name = format!("{title} - {}", file_safe(&doc.tracks[i].name));
            (Arc::new(d), spec.clone(), path(name))
        })
        .collect()
}

/// Exports next to the original and then swaps them.
pub(super) fn overwrite(app: &mut AudioFlowApp) {
    stop(app);
    let backup = app.editor.backup;
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let (Origin::File(original), form) = (
        p.origin.clone(),
        match &p.tool {
            Some(Tool::Export(f)) => f.clone(),
            _ => ExportForm::default(),
        },
    ) else {
        return;
    };
    let doc = p.ed.doc().clone();
    let spec = Export {
        range: if form.selection {
            p.range()
        } else {
            0..doc.len()
        },
        stereo: form.stereo,
        depth: form.depth,
        avoid_clipping: form.avoid_clipping,
    };
    let dir = original.parent().map(Path::to_path_buf).unwrap_or_default();
    let new = unique_path(&dir, &trf!("{} (nuevo)", super::stem(&original)));
    p.task = Some(Task::Export {
        job: export(doc, spec, &new),
        then: Then::Overwrite { original, backup },
    });
}

/// Puts `new` in the place of `original`. The original is moved aside first, so
/// there is always a good file, whatever fails.
pub(super) fn swap_files(new: &Path, original: &Path, backup: bool) -> std::io::Result<()> {
    let dir = original.parent().unwrap_or(Path::new("."));
    let aside = unique_path(dir, &format!("{} (original)", super::stem(original)));
    std::fs::rename(original, &aside)?;
    if let Err(e) = std::fs::rename(new, original) {
        std::fs::rename(&aside, original)?;
        return Err(e);
    }
    if !backup {
        let _ = std::fs::remove_file(&aside);
    }
    Ok(())
}

pub(super) fn exported(app: &mut AudioFlowApp, files: Vec<PathBuf>, then: Then) {
    let Some(first) = files.first().cloned() else {
        return;
    };
    match then {
        Then::Files => {
            if let Some(p) = app.editor.project.as_mut() {
                p.ed.mark_saved();
            }
            let text = match files.len() {
                1 => trf!("Guardado en {}", first.display()),
                n => trf!(
                    "{n} archivos guardados en {}",
                    first.with_file_name("").display()
                ),
            };
            app.toast(text, false);
        }
        Then::Sound(form) => add_sound(app, *form, first),
        Then::Overwrite { original, backup } => {
            // The document reads from the original: it cannot outlive it.
            stop(app);
            app.editor.project = None;
            match swap_files(&first, &original, backup) {
                Ok(()) => {
                    super::open_file(app, original);
                    app.toast(tr!("Archivo original sustituido"), false);
                }
                Err(e) => {
                    super::open_file(app, original);
                    app.toast(
                        trf!(
                            "No se pudo sustituir el original ({e}). El resultado está en {}",
                            first.display()
                        ),
                        true,
                    );
                }
            }
        }
    }
}

fn sound_panel(app: &mut AudioFlowApp, ui: &mut Ui, f: &mut SoundForm) {
    let Some(p) = app.editor.project.as_ref() else {
        return;
    };
    let (sel, idle) = (p.sel(), p.task.is_none());
    let len = if f.selection {
        p.range()
    } else {
        0..p.ed.doc().len()
    };
    let seconds = p.secs(len.end - len.start);
    let origin = f
        .origin
        .and_then(|id| app.cfg.soundboard.sounds.iter().find(|s| s.id == id));
    if let Some(s) = origin {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut f.replace, false, tr!("Guardar como sonido nuevo"));
            ui.selectable_value(&mut f.replace, true, trf!("Cambiar «{}»", s.name))
                .on_hover_text(tr!("Conserva su nombre, tecla y volumen. El archivo anterior no se borra del disco."));
        });
    }
    if !f.replace {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Nombre"));
            ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(220.0));
            ui.label(tr!("Categoría"));
            ui.add(egui::TextEdit::singleline(&mut f.category).desired_width(140.0));
            ui.checkbox(&mut f.key, tr!("Asignar una tecla al guardar"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Icono"));
            icon_picker(ui, &mut f.icon);
        });
    }
    ui.horizontal(|ui| {
        ui.add_enabled(
            !sel.is_empty(),
            egui::Checkbox::new(&mut f.selection, tr!("Solo la selección")),
        );
        ui.label(RichText::new(trf!("Durará {}", clock(seconds))).weak());
        let on = idle && seconds > 0.0 && (f.replace || !f.name.trim().is_empty());
        let b = egui::Button::new(RichText::new(tr!("Guardar en el soundboard")).strong());
        if ui.add_enabled(on, b).clicked() {
            save_sound(app, f);
        }
    });
}

/// Row of buttons to choose the icon of a sound. True if it changed.
pub fn icon_picker(ui: &mut Ui, icon: &mut String) -> bool {
    let before = icon.clone();
    ui.spacing_mut().item_spacing.x = 2.0;
    for i in ICONS {
        let text = if i.is_empty() { tr!("ninguno") } else { i };
        ui.selectable_value(icon, i.to_string(), text);
    }
    *icon != before
}

pub(super) fn save_sound(app: &mut AudioFlowApp, f: &SoundForm) {
    let dir = crate::folders::named(&sounds_dir(app), crate::folders::CLIPS);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        app.toast(trf!("No se pudo crear {}: {e}", dir.display()), true);
        return;
    }
    let sounds = &app.cfg.soundboard.sounds;
    let old = f.origin.and_then(|id| sounds.iter().find(|s| s.id == id));
    let name = match old {
        Some(s) if f.replace => s.name.as_str(),
        _ => f.name.trim(),
    };
    let path = unique_path(&dir, &file_safe(name));
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let doc = p.ed.doc().clone();
    let spec = Export {
        range: if f.selection { p.range() } else { 0..doc.len() },
        stereo: doc.tracks.iter().any(|t| !t.muted && t.stereo()),
        ..Export::default()
    };
    p.task = Some(Task::Export {
        job: export(doc, spec, &path),
        then: Then::Sound(Box::new(f.clone())),
    });
}

fn add_sound(app: &mut AudioFlowApp, f: SoundForm, path: PathBuf) {
    if let Err(e) = app.sources.preload(&path) {
        app.toast(trf!("No se pudo añadir el sonido: {e}"), true);
        return;
    }
    let sb = &mut app.cfg.soundboard;
    let old = f
        .origin
        .and_then(|id| sb.sounds.iter_mut().find(|s| s.id == id));
    // The trim is already in the new file.
    let base = SoundDef {
        path,
        start_s: 0.0,
        end_s: 0.0,
        ..old.as_deref().cloned().unwrap_or(SoundDef {
            color: [120, 90, 200],
            ..SoundDef::default()
        })
    };
    let (name, id) = match old {
        Some(s) if f.replace => {
            let before = std::mem::replace(s, base);
            let (name, id) = (s.name.clone(), s.id);
            // It stays on disk; the folder scan must not add it again.
            sb.ignored.push(before.path);
            (name, id)
        }
        _ => {
            let name = f.name.trim().to_string();
            let id = sb.add(SoundDef {
                name: name.clone(),
                category: f.category.trim().to_string(),
                icon: f.icon.clone(),
                hotkey: String::new(),
                favorite: false,
                ..base
            });
            (name, id)
        }
    };
    app.mark_dirty();
    if let Some(p) = app.editor.project.as_mut() {
        p.ed.mark_saved();
        p.tool = None;
    }
    let verb = if f.replace {
        tr!("actualizado")
    } else {
        tr!("añadido al soundboard")
    };
    app.toast(trf!("«{name}» {verb}"), false);
    if f.key && !f.replace && app.page == crate::app::Page::Editor {
        app.start_capture(Target::Sound(id));
    }
}

fn marks(app: &mut AudioFlowApp, ui: &mut Ui, cmds: &mut Vec<Cmd>) {
    let Some(p) = app.editor.project.as_mut() else {
        return;
    };
    let doc = p.ed.doc().clone();
    if doc.marks.is_empty() {
        ui.label(tr!(
            "No hay marcadores. Pulsa M para poner uno en el cursor."
        ));
        return;
    }
    let rate = f64::from(doc.rate.max(1));
    egui::ScrollArea::vertical()
        .max_height(150.0)
        .show(ui, |ui| {
            for (i, m) in doc.marks.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (mut name, mut at) = (m.name.clone(), m.frame);
                    if ui.button(tr!("Ir")).clicked() {
                        cmds.push(Cmd::Go(m.frame, false));
                    }
                    let moved = time_field(ui, &mut at, 0..=doc.len(), rate, 0.01);
                    // Kept apart until it is confirmed: one undo step per change.
                    let id = ui.scope_id().with(("mark", i));
                    name = ui.data(|d| d.get_temp(id)).unwrap_or(name);
                    let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(220.0));
                    if r.changed() {
                        ui.data_mut(|d| d.insert_temp(id, name.clone()));
                    }
                    let renamed = r.lost_focus() && name != m.name;
                    if r.lost_focus() {
                        ui.data_mut(|d| d.remove::<String>(id));
                    }
                    if moved || renamed {
                        p.edit(tr!("Marcador"), |d| {
                            d.marks.remove(i);
                            d.mark(at, name);
                        });
                    }
                    if ui.button(tr!("Quitar")).clicked() {
                        p.edit(tr!("Quitar marcador"), |d| {
                            d.marks.remove(i);
                        });
                    }
                });
            }
        });
}

fn help(ui: &mut Ui) {
    let rows = [
        (
            tr!("Arrastrar"),
            tr!("seleccionar; arrastra los bordes para ajustarlos"),
        ),
        (tr!("Mayús + clic"), tr!("extender la selección")),
        (
            tr!("Doble clic"),
            tr!("seleccionar el trozo entre divisiones"),
        ),
        (tr!("Rueda"), tr!("acercar o alejar bajo el puntero")),
        (tr!("Mayús + rueda, botón central"), tr!("desplazarse")),
        (tr!("Alt + rueda"), tr!("altura de la onda")),
        (tr!("Espacio · L"), tr!("escuchar o parar · bucle")),
        (
            tr!("Ctrl+X, C, V · Supr"),
            tr!("cortar, copiar, pegar · borrar"),
        ),
        (
            "Ctrl+T · Ctrl+L",
            tr!("conservar la selección · silenciarla"),
        ),
        (tr!("S o Ctrl+I · Ctrl+J"), tr!("dividir · unir")),
        ("M · Z", tr!("marcador · ajustar a los cruces por cero")),
        ("Ctrl+A · Esc", tr!("seleccionar todo · nada")),
        ("Ctrl+Z · Ctrl+Y", tr!("deshacer · rehacer")),
        (
            "F · E · + −",
            tr!("ver todo · ver la selección · acercar y alejar"),
        ),
        (
            tr!("← → (con Mayús, Ctrl)"),
            tr!("mover el cursor (seleccionando, de segundo en segundo)"),
        ),
    ];
    egui::Grid::new("editor-keys")
        .num_columns(2)
        .spacing([18.0, 2.0])
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(k).strong());
                ui.label(v);
                ui.end_row();
            }
        });
}
