use audioflow_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use audioflow_config::SoundDef;
use audioflow_routing::{EndpointRef, Input, InputRole, InputSource};
use audioflow_soundboard::{is_supported, EXTENSIONS, SOUNDBOARD_ENDPOINT};
use egui::{Color32, RichText, Ui};

use crate::app::AudioFlowApp;
use crate::folders::{self, stored_in};
use crate::hotkeys::{self, Capture, Target};
use crate::theme::{palette, rgb};

const MAX_IMPORT: usize = 1000;

/// Which sounds the page shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum View {
    #[default]
    All,
    /// Own voice takes and clips cut from recordings.
    Recorded,
    /// Sounds saved from the online browser.
    Downloaded,
    /// Online browser.
    Online,
}

impl View {
    fn shows(self, s: &SoundDef) -> bool {
        match self {
            View::All => true,
            View::Recorded => {
                stored_in(&s.path, folders::CLIPS) || stored_in(&s.path, folders::MY_VOICE)
            }
            View::Downloaded => stored_in(&s.path, folders::ONLINE),
            View::Online => false,
        }
    }
}

fn view_tabs(app: &mut AudioFlowApp, ui: &mut Ui) {
    let count = |v: View| {
        let list = &app.cfg.soundboard.sounds;
        list.iter().filter(|s| v.shows(s)).count()
    };
    let tabs = [
        (View::All, trf!("🔊 Todos ({})", count(View::All))),
        (
            View::Recorded,
            trf!("🎤 Mis grabaciones ({})", count(View::Recorded)),
        ),
        (
            View::Downloaded,
            trf!("💾 Descargados ({})", count(View::Downloaded)),
        ),
        (View::Online, tr!("🌐 Explorar MyInstants").to_string()),
    ];
    ui.horizontal_wrapped(|ui| {
        for (v, label) in tabs {
            ui.selectable_value(&mut app.sb_view, v, RichText::new(label).size(15.0));
        }
    });
    ui.add_space(6.0);
}

/// Expands folders (recursively) and keeps supported audio files only.
pub fn collect_audio(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        if out.len() >= MAX_IMPORT {
            return;
        }
        if p.is_dir() {
            if depth > 6 {
                return;
            }
            if let Ok(rd) = std::fs::read_dir(p) {
                let mut entries: Vec<PathBuf> =
                    rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
                entries.sort();
                for e in entries {
                    walk(&e, out, depth + 1);
                }
            }
        } else if is_supported(p) {
            out.push(p.to_path_buf());
        }
    }
    let mut out = Vec::new();
    for p in paths {
        walk(&p, &mut out, 0);
    }
    out
}

pub fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr!("Elegir archivos de audio"))
        .add_filter("Audio", EXTENSIONS)
        .pick_files()
        .unwrap_or_default()
}

pub fn pick_folder() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .set_title(tr!("Elegir carpeta"))
        .pick_folder()
        .map(|p| collect_audio([p]))
        .unwrap_or_default()
}

pub fn dropped_files(ui: &Ui) -> Vec<PathBuf> {
    let paths: Vec<PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    collect_audio(paths)
}

fn import(app: &mut AudioFlowApp, files: Vec<PathBuf>) {
    let (mut ok, mut bad) = (0, Vec::new());
    for f in files {
        if app.cfg.soundboard.sounds.iter().any(|s| s.path == f) {
            continue;
        }
        // Validate (decodes short files into the cache; probes long ones).
        match app.sources.preload(&f) {
            Ok(()) => {
                app.cfg.soundboard.ignored.retain(|i| *i != f);
                let name = f
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let category = f
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let hue = (app.cfg.soundboard.sounds.len() * 47) % 360;
                let c = egui::ecolor::Hsva::new(hue as f32 / 360.0, 0.45, 0.65, 1.0);
                let c: Color32 = c.into();
                app.cfg.soundboard.add(SoundDef {
                    name,
                    path: f,
                    category,
                    color: [c.r(), c.g(), c.b()],
                    ..SoundDef::default()
                });
                ok += 1;
            }
            Err(e) => bad.push(format!("{}: {e}", f.display())),
        }
    }
    if ok > 0 {
        app.mark_dirty();
    }
    if !bad.is_empty() {
        app.toast(
            trf!(
                "{ok} añadidos, {} no válidos:\n{}",
                bad.len(),
                bad.into_iter().take(5).collect::<Vec<_>>().join("\n")
            ),
            true,
        );
    } else if ok > 0 {
        app.toast(trf!("{ok} sonidos añadidos"), false);
    }
}

/// Legible text colour on a sound button.
fn text_on(c: [u8; 3]) -> Color32 {
    let lum = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    if lum > 140.0 {
        Color32::from_gray(25)
    } else {
        Color32::WHITE
    }
}

/// Window that waits for the key of a sound.
pub fn assign_window(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some(target @ Target::Sound(id)) = app.capture_hotkey else {
        return;
    };
    let Some((name, current)) = app
        .cfg
        .soundboard
        .sounds
        .iter()
        .find(|s| s.id == id)
        .map(|s| (s.name.clone(), s.hotkey.clone()))
    else {
        app.capture_hotkey = None;
        return;
    };
    let mut result = hotkeys::capture(ui);
    egui::Modal::new(egui::Id::unique("sb-assign")).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new(trf!("Tecla para «{name}»")).size(17.0).strong());
        ui.add_space(6.0);
        ui.label(tr!("Pulsa ahora la tecla o combinación."));
        ui.label(
            RichText::new(
                tr!("Teclado numérico (con Bloq Num encendido) solo o con Ctrl/Alt, F1–F24, o Ctrl/Alt + otra tecla. Una tecla sola deja de escribir en los demás programas mientras AudioFlow esté abierto y las teclas de sonidos activadas."),
            )
            .weak()
            .small(),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tr!("Cancelar (Esc)")).clicked() {
                result = Some(Capture::Cancelled);
            }
            if !current.is_empty()
                && ui
                    .button(trf!("Quitar {}", hotkeys::pretty(&current)))
                    .clicked()
            {
                result = Some(Capture::Keys(String::new()));
            }
        });
    });
    match result {
        Some(Capture::Keys(keys)) => {
            app.capture_hotkey = None;
            app.assign_hotkey(target, &keys);
        }
        Some(Capture::Cancelled) => app.capture_hotkey = None,
        // Keep polling often enough not to miss a tap.
        None => ui
            .ctx()
            .request_repaint_after(std::time::Duration::from_millis(30)),
    }
}

pub fn remove_sound(app: &mut AudioFlowApp, id: u32) {
    app.sources.stop_sound(id);
    let downloads = super::online::downloads_dir(app);
    if let Some(s) = app.cfg.soundboard.sounds.iter().find(|s| s.id == id) {
        // Our own copy of a downloaded sound goes too; otherwise the folder
        // scan would bring it back. It can always be downloaded again.
        if s.path.starts_with(&downloads) {
            let _ = std::fs::remove_file(&s.path);
        } else if s.path.starts_with(super::voices::sounds_dir(app)) {
            // Kept on disk: only the board forgets it.
            let path = s.path.clone();
            app.cfg.soundboard.ignored.push(path);
        }
    }
    app.cfg.soundboard.sounds.retain(|s| s.id != id);
    app.mark_dirty();
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(ui, "Soundboard", tr!("Clic: reproducir · Clic derecho: editar · Arrastra archivos o carpetas a la ventana para importarlos."));

    let dropped = dropped_files(ui);
    if !dropped.is_empty() {
        import(app, dropped);
    }

    // Once per run, fold any audio files sitting in the `sonidos` folder into the
    // soundboard (dedup by path, so renames and settings are kept). This makes
    // clips dropped straight into the folder appear without an explicit import,
    // and keeps the board in sync with what is on disk.
    if !app.sb_synced {
        let mut found = collect_audio([super::voices::sounds_dir(app)]);
        found.retain(|f| !app.cfg.soundboard.ignored.contains(f));
        import(app, found);
        app.sb_synced = true;
    }

    view_tabs(app, ui);
    let view = app.sb_view;
    if view != View::Online {
        super::voices::show(app, ui);
        ui.add_space(6.0);
    }

    if !app.uses_endpoint(SOUNDBOARD_ENDPOINT) {
        super::card(ui, pal.card, |ui| {
            ui.colored_label(
                pal.warn,
                tr!("Ningún canal del mezclador usa el soundboard: los sonidos no se oirán."),
            );
            if ui
                .button(tr!(
                    "Crear canal «Soundboard» (enviado a auriculares y micrófono virtual)"
                ))
                .clicked()
            {
                let input = Input {
                    name: "Soundboard".into(),
                    icon: "🔊".into(),
                    role: InputRole::Soundboard,
                    color: [255, 220, 100],
                    source: InputSource::Capture {
                        endpoint: EndpointRef {
                            id: SOUNDBOARD_ENDPOINT.into(),
                            name: "AudioFlow Soundboard".into(),
                        },
                    },
                    ..Input::default()
                };
                if let Ok(id) = app.graph_mut().add_input(input) {
                    let targets: Vec<_> = app
                        .graph()
                        .buses
                        .iter()
                        .filter(|b| !matches!(b.role, audioflow_routing::BusRole::Record))
                        .map(|b| b.id)
                        .collect();
                    for b in targets {
                        let _ = app.graph_mut().connect(id, b);
                    }
                    app.structural();
                }
            }
        });
        ui.add_space(6.0);
    }

    if view == View::Online {
        super::online::show(app, ui);
        return;
    }
    assign_window(app, ui);

    ui.horizontal_wrapped(|ui| {
        if ui.button(tr!("+ Archivos…")).clicked() {
            let f = pick_files();
            import(app, f);
        }
        if ui.button(tr!("+ Carpeta…")).clicked() {
            let f = pick_folder();
            import(app, f);
        }
        let stop = egui::Button::new(
            RichText::new(tr!("⏹ Detener todo"))
                .strong()
                .color(Color32::WHITE),
        )
        .fill(pal.danger);
        if ui.add(stop).clicked() {
            app.sources.stop_all_sounds();
        }
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut app.sb_search)
                .hint_text(tr!("🔍 Buscar…"))
                .desired_width(160.0),
        );
        let mut cats: Vec<String> = app
            .cfg
            .soundboard
            .sounds
            .iter()
            .map(|s| s.category.clone())
            .filter(|c| !c.is_empty())
            .collect();
        cats.sort();
        cats.dedup();
        egui::ComboBox::from_id_salt("sb-cat")
            .selected_text(
                app.sb_category
                    .clone()
                    .unwrap_or_else(|| tr!("Todas las categorías").into()),
            )
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(app.sb_category.is_none(), tr!("Todas las categorías"))
                    .clicked()
                {
                    app.sb_category = None;
                }
                for c in cats {
                    if ui
                        .selectable_label(app.sb_category.as_deref() == Some(&c), &c)
                        .clicked()
                    {
                        app.sb_category = Some(c);
                    }
                }
            });
        ui.toggle_value(&mut app.sb_favorites_only, tr!("★ Favoritos"));
        ui.separator();
        ui.toggle_value(&mut app.sb_assign, tr!("Asignar teclas"))
            .on_hover_text(tr!(
            "Con esto activado, al hacer clic en un sonido eliges su tecla en vez de reproducirlo"
        ));
        let mut on = app.cfg.soundboard.hotkeys_enabled;
        if ui
            .checkbox(&mut on, tr!("Teclas activas"))
            .on_hover_text(tr!(
                "Desactívalo para usar esas teclas con normalidad (por ejemplo, escribir números)"
            ))
            .changed()
        {
            app.set_sound_keys(on);
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr!("Volumen"));
        let mut master = app.cfg.soundboard.master_db;
        let mut maxv = app.cfg.soundboard.max_voices;
        let a = ui
            .add(egui::Slider::new(&mut master, -40.0..=6.0).suffix(" dB"))
            .changed();
        let b = ui
            .add(
                egui::DragValue::new(&mut maxv)
                    .range(1..=64)
                    .prefix(tr!("Máx. simultáneos: ")),
            )
            .changed();
        if a || b {
            app.cfg.soundboard.master_db = master;
            app.cfg.soundboard.max_voices = maxv;
            app.sync_sources();
            app.mark_dirty();
        }
        ui.label(RichText::new(trf!("{} sonando", app.sources.soundboard_voices())).weak());
    });
    ui.add_space(8.0);

    if !app.cfg.soundboard.sounds.iter().any(|s| view.shows(s)) {
        let hint = match view {
            View::Recorded => tr!("Aún no hay grabaciones. Usa «Voces → Grabar mi voz» o recorta un trozo en la página Grabaciones."),
            View::Downloaded => tr!("Aún no has descargado sonidos. Búscalos en «Explorar MyInstants»."),
            _ => tr!("Aún no hay sonidos. Añade archivos WAV, MP3, FLAC, OGG o AAC, o búscalos en «Explorar MyInstants»."),
        };
        ui.label(RichText::new(hint).weak());
        return;
    }

    if app.sb_assign {
        ui.label(
            RichText::new(tr!("Haz clic en un sonido y pulsa su tecla. Vuelve a pulsar «Asignar teclas» para terminar."))
                .color(pal.accent),
        );
    }
    let search = app.sb_search.to_lowercase();
    let mut play = None;
    let mut remove = None;
    let mut assign = None;
    let mut open = None;
    let assigning = app.sb_assign;
    let keys_on = app.cfg.soundboard.hotkeys_enabled;
    let mut edited = false;
    let cat = app.sb_category.clone();
    let favs = app.sb_favorites_only;
    let sources = app.sources.clone();
    let hotkey_errors = app.hotkeys.as_ref();
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for s in app.cfg.soundboard.sounds.iter_mut() {
                    if !view.shows(s) {
                        continue;
                    }
                    if !search.is_empty() && !s.name.to_lowercase().contains(&search) {
                        continue;
                    }
                    if cat.as_ref().is_some_and(|c| *c != s.category) || (favs && !s.favorite) {
                        continue;
                    }
                    let playing = sources.is_playing(s.id);
                    let mut text = s.name.clone();
                    if !s.icon.is_empty() {
                        text = format!("{} {text}", crate::widgets::safe_icon(&s.icon));
                    }
                    if s.favorite {
                        text = format!("★ {text}");
                    }
                    if s.looped {
                        text.push_str(" ⟲");
                    }
                    let key_error = hotkey_errors.and_then(|h| h.errors.get(s.hotkey.trim()));
                    if !s.hotkey.trim().is_empty() {
                        let mark = if key_error.is_some() {
                            " ⚠"
                        } else if keys_on {
                            ""
                        } else {
                            " (off)"
                        };
                        text.push_str(&format!("\n[{}]{mark}", hotkeys::pretty(&s.hotkey)));
                    }
                    let btn =
                        egui::Button::new(RichText::new(text).strong().color(text_on(s.color)))
                            .fill(if playing {
                                rgb(s.color).gamma_multiply(1.4)
                            } else {
                                rgb(s.color)
                            })
                            .stroke(if playing {
                                egui::Stroke::new(2.0, Color32::WHITE)
                            } else {
                                egui::Stroke::NONE
                            })
                            .min_size(egui::vec2(150.0, 64.0));
                    let r = ui.add(btn).on_hover_text(s.path.display().to_string());
                    if r.clicked() {
                        if assigning {
                            assign = Some(s.id);
                        } else if playing && s.looped {
                            sources.stop_sound(s.id);
                        } else {
                            play = Some(s.clone());
                        }
                    }
                    r.context_menu(|ui| {
                        edited |= ui.text_edit_singleline(&mut s.name).changed();
                        ui.horizontal(|ui| {
                            ui.label(tr!("Categoría"));
                            edited |= ui.text_edit_singleline(&mut s.category).changed();
                        });
                        ui.menu_button(tr!("Icono ⏷"), |ui| {
                            ui.set_max_width(230.0);
                            ui.horizontal_wrapped(|ui| {
                                edited |= super::editor::icon_picker(ui, &mut s.icon);
                            });
                        });
                        edited |= ui
                            .add(
                                egui::Slider::new(&mut s.volume_db, -40.0..=12.0)
                                    .suffix(" dB")
                                    .text(tr!("Volumen")),
                            )
                            .changed();
                        edited |= ui.checkbox(&mut s.looped, tr!("Bucle")).changed();
                        edited |= ui.checkbox(&mut s.favorite, tr!("Favorito")).changed();
                        edited |= ui
                            .add(
                                egui::Slider::new(&mut s.fade_in_ms, 0.0..=3000.0)
                                    .suffix(" ms")
                                    .text("Fade in"),
                            )
                            .changed();
                        edited |= ui
                            .add(
                                egui::Slider::new(&mut s.fade_out_ms, 0.0..=3000.0)
                                    .suffix(" ms")
                                    .text("Fade out"),
                            )
                            .changed();
                        ui.label(
                            RichText::new(tr!("Recorte (no destructivo, 0 = sin recorte)")).weak(),
                        );
                        edited |= ui
                            .add(
                                egui::DragValue::new(&mut s.start_s)
                                    .range(0.0..=3600.0)
                                    .speed(0.01)
                                    .prefix(tr!("Inicio "))
                                    .suffix(" s"),
                            )
                            .changed();
                        edited |= ui
                            .add(
                                egui::DragValue::new(&mut s.end_s)
                                    .range(0.0..=3600.0)
                                    .speed(0.01)
                                    .prefix(tr!("Fin "))
                                    .suffix(" s"),
                            )
                            .changed();
                        let mut c = rgb(s.color);
                        ui.horizontal(|ui| {
                            ui.label("Color");
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                s.color = [c.r(), c.g(), c.b()];
                                edited = true;
                            }
                        });
                        let key = if s.hotkey.trim().is_empty() {
                            tr!("sin asignar").to_string()
                        } else {
                            hotkeys::pretty(&s.hotkey)
                        };
                        if ui.button(trf!("Asignar tecla… ({key})")).clicked() {
                            assign = Some(s.id);
                            ui.close();
                        }
                        if let Some(err) = key_error {
                            ui.colored_label(pal.danger, format!("⚠ {err}"));
                        }
                        ui.separator();
                        if ui
                            .button(tr!("✂ Abrir en el editor"))
                            .on_hover_text(tr!(
                                "Recorta o mejora el sonido y guárdalo como variante."
                            ))
                            .clicked()
                        {
                            open = Some(s.id);
                            ui.close();
                        }
                        if ui.button(tr!("⏹ Detener este sonido")).clicked() {
                            sources.stop_sound(s.id);
                            ui.close();
                        }
                        if ui
                            .button(RichText::new(tr!("🗑 Quitar del soundboard")).color(pal.danger))
                            .clicked()
                        {
                            remove = Some(s.id);
                            ui.close();
                        }
                    });
                }
            });
        });
    if edited {
        app.mark_dirty();
    }
    if let Some(id) = assign {
        app.start_capture(Target::Sound(id));
    }
    if let Some(id) = open {
        super::editor::open_sound(app, id);
    }
    if let Some(id) = remove {
        remove_sound(app, id);
    }
    if let Some(s) = play {
        if let Err(e) = app.sources.play_sound(&s) {
            app.toast(trf!("No se pudo reproducir «{}»: {e}", s.name), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_split_recorded_and_downloaded_sounds() {
        let dir = Path::new("x/sonidos");
        let s = |p: &str| SoundDef {
            path: dir.join(p),
            ..SoundDef::default()
        };
        let (rec, own, down) = (
            s("Grabaciones/a.wav"),
            s("Mi voz/b.wav"),
            s("MyInstants/c.mp3"),
        );
        assert!(View::Recorded.shows(&rec) && View::Recorded.shows(&own));
        assert!(!View::Recorded.shows(&down) && View::Downloaded.shows(&down));
        assert!([&rec, &own, &down].iter().all(|x| View::All.shows(x)));
    }

    #[test]
    fn collect_audio_finds_wavs_recursively_and_skips_non_audio() {
        let root = std::env::temp_dir().join(format!("af-sb-scan-{}", std::process::id()));
        let sub = root.join("Grabaciones");
        std::fs::create_dir_all(&sub).expect("dir");
        std::fs::write(sub.join("clip.wav"), b"RIFF").expect("wav");
        std::fs::write(sub.join("clip.wav.synthetic.json"), b"{}").expect("json");
        std::fs::write(root.join("note.txt"), b"x").expect("txt");

        let found = collect_audio([root.clone()]);

        assert!(found
            .iter()
            .any(|p| p.ends_with("Grabaciones/clip.wav") || p.ends_with("Grabaciones\\clip.wav")));
        assert!(
            found
                .iter()
                .all(|p| p.extension().is_some_and(|e| e == "wav")),
            "only audio files, got {found:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
