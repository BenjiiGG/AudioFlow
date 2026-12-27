use audioflow_config::RepeatMode;
use audioflow_i18n::{tr, trf};
use audioflow_routing::{BusRole, EndpointRef, Input, InputRole, InputSource};
use audioflow_soundboard::PLAYER_ENDPOINT;
use egui::{RichText, Ui};

use super::soundboard::{dropped_files, pick_files, pick_folder};
use crate::app::AudioFlowApp;
use crate::theme::palette;

fn mmss(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn add_files(app: &mut AudioFlowApp, files: Vec<std::path::PathBuf>) {
    if files.is_empty() {
        return;
    }
    let n = files.len();
    app.cfg.player.playlist.extend(files);
    app.sync_sources();
    app.mark_dirty();
    app.toast(trf!("{n} pistas añadidas a la lista"), false);
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(ui, tr!("Reproductor"), tr!("Música local con lista de reproducción. Decide en el mezclador quién la oye (tú, el micrófono virtual, el streaming)."));

    let dropped = dropped_files(ui);
    add_files(app, dropped);

    if !app.uses_endpoint(PLAYER_ENDPOINT) {
        super::card(ui, pal.card, |ui| {
            ui.colored_label(
                pal.warn,
                tr!("Ningún canal del mezclador usa el reproductor: la música no se oirá."),
            );
            if ui
                .button(tr!(
                    "Crear canal «Reproductor» (enviado a auriculares y streaming)"
                ))
                .clicked()
            {
                let input = Input {
                    name: tr!("Reproductor").into(),
                    icon: "🎵".into(),
                    role: InputRole::Music,
                    color: [255, 170, 60],
                    source: InputSource::Capture {
                        endpoint: EndpointRef {
                            id: PLAYER_ENDPOINT.into(),
                            name: tr!("AudioFlow Reproductor").into(),
                        },
                    },
                    ..Input::default()
                };
                if let Ok(id) = app.graph_mut().add_input(input) {
                    let targets: Vec<_> = app
                        .graph()
                        .buses
                        .iter()
                        .filter(|b| matches!(b.role, BusRole::Monitor | BusRole::Stream))
                        .map(|b| b.id)
                        .take(2)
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

    let sources = app.sources.clone();
    let (cur, playing, pos, err) = sources.with_player(|p| {
        (
            p.current_index(),
            p.is_playing(),
            p.position(),
            p.last_error.clone(),
        )
    });

    super::card(ui, pal.card, |ui| {
        let title = cur
            .and_then(|i| app.cfg.player.playlist.get(i))
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "—".into());
        ui.label(RichText::new(title).size(18.0).strong());
        if let Some((p, d)) = pos {
            let frac = d.map(|d| (p / d.max(0.001)) as f32).unwrap_or(0.0);
            ui.add(egui::ProgressBar::new(frac.clamp(0.0, 1.0)).text(format!(
                "{} / {}",
                mmss(p),
                d.map(mmss).unwrap_or_else(|| "?".into())
            )));
        } else {
            ui.add(egui::ProgressBar::new(0.0));
        }
        ui.horizontal(|ui| {
            let big = egui::vec2(44.0, 32.0);
            if ui.add(egui::Button::new("⏮").min_size(big)).clicked() {
                sources.with_player(|p| p.prev());
            }
            if ui
                .add(egui::Button::new(if playing { "⏸" } else { "▶" }).min_size(big))
                .clicked()
            {
                sources.with_player(|p| p.toggle_pause());
            }
            if ui.add(egui::Button::new("⏹").min_size(big)).clicked() {
                sources.with_player(|p| p.stop());
            }
            if ui.add(egui::Button::new("⏭").min_size(big)).clicked() {
                sources.with_player(|p| p.next());
            }
            ui.separator();
            let s = &mut app.cfg.player;
            let mut changed = ui
                .toggle_value(&mut s.shuffle, tr!("🔀 Aleatorio"))
                .changed();
            egui::ComboBox::from_id_salt("repeat")
                .selected_text(match s.repeat {
                    RepeatMode::Off => tr!("Sin repetir"),
                    RepeatMode::All => tr!("🔁 Repetir lista"),
                    RepeatMode::One => tr!("🔂 Repetir pista"),
                })
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut s.repeat, RepeatMode::Off, tr!("Sin repetir"))
                        .changed();
                    changed |= ui
                        .selectable_value(&mut s.repeat, RepeatMode::All, tr!("Repetir lista"))
                        .changed();
                    changed |= ui
                        .selectable_value(&mut s.repeat, RepeatMode::One, tr!("Repetir pista"))
                        .changed();
                });
            ui.label(tr!("Volumen"));
            changed |= ui
                .add(egui::Slider::new(&mut s.volume_db, -40.0..=6.0).suffix(" dB"))
                .changed();
            ui.label(tr!("Fundido"));
            changed |= ui
                .add(egui::Slider::new(&mut s.fade_ms, 0.0..=5000.0).suffix(" ms"))
                .changed();
            if changed {
                app.sync_sources();
                app.mark_dirty();
            }
        });
        if let Some(e) = err {
            ui.colored_label(pal.danger, e);
        }
    });
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui.button(tr!("+ Archivos…")).clicked() {
            add_files(app, pick_files());
        }
        if ui.button(tr!("+ Carpeta…")).clicked() {
            add_files(app, pick_folder());
        }
        if !app.cfg.player.playlist.is_empty() && ui.button(tr!("Vaciar lista")).clicked() {
            sources.with_player(|p| p.stop());
            app.cfg.player.playlist.clear();
            app.sync_sources();
            app.mark_dirty();
        }
    });

    let mut play = None;
    let mut remove = None;
    let mut swap = None;
    let n = app.cfg.player.playlist.len();
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, p) in app.cfg.player.playlist.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = p
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let r = ui
                        .selectable_label(cur == Some(i), format!("{:>3}. {name}", i + 1))
                        .on_hover_text(p.display().to_string());
                    if r.double_clicked() {
                        play = Some(i);
                    }
                    if i > 0 && ui.small_button("▲").clicked() {
                        swap = Some((i, i - 1));
                    }
                    if i + 1 < n && ui.small_button("▼").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
    if let Some(i) = play {
        sources.with_player(|p| p.play_index(i));
    }
    if let Some(i) = remove {
        sources.with_player(|p| p.remove(i));
        app.cfg.player.playlist.remove(i);
        app.mark_dirty();
    }
    if let Some((a, b)) = swap {
        // Reordering while playing would desync the current index: stop first.
        if cur.is_some() {
            sources.with_player(|p| p.stop());
        }
        app.cfg.player.playlist.swap(a, b);
        app.sync_sources();
        app.mark_dirty();
    }
}
