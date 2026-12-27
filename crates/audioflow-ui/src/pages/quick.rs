//! Quick mixer: compact, always-on-top layout of the main window for fast
//! volume / mute / profile / sound changes without opening the full UI.

use audioflow_dsp::{db_to_fader, fader_to_db, MIN_DB};
use audioflow_engine::ParamChange;
use audioflow_i18n::{tr, trf};
use audioflow_routing::NodeId;
use egui::{Color32, RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::{palette, rgb};
use crate::widgets::db_label;

pub enum QuickAction {
    OpenFull,
    Hide,
}

/// Horizontal perceptual fader with mute toggle and level bar. Returns
/// (new fader dB if changed, mute toggled).
#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut Ui,
    name: &str,
    color: Color32,
    db: f32,
    mute: bool,
    level_db: f32,
    locked: bool,
    mute_color: Color32,
) -> (Option<f32>, bool) {
    let mut out = (None, false);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(4.0, 18.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2, color);
        ui.add_sized(
            [96.0, 18.0],
            egui::Label::new(RichText::new(name).strong()).truncate(),
        );
        let m = egui::Button::new(RichText::new("M").strong())
            .fill(if mute {
                mute_color
            } else {
                ui.visuals().widgets.inactive.bg_fill
            })
            .min_size(egui::vec2(26.0, 20.0));
        if ui.add(m).on_hover_text(tr!("Silenciar el canal")).clicked() {
            out.1 = true;
        }
        let mut pos = db_to_fader(db);
        let r = ui.add_enabled(
            !locked,
            egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false),
        );
        if r.changed() {
            let v = fader_to_db(pos);
            out.0 = Some(if v.is_finite() {
                (v * 10.0).round() / 10.0
            } else {
                MIN_DB
            });
        }
        if r.double_clicked() {
            out.0 = Some(0.0);
        }
        ui.label(RichText::new(db_label(db)).small().monospace());
        // Tiny level indicator.
        let (bar, _) = ui.allocate_exact_size(egui::vec2(6.0, 18.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar, 2, ui.visuals().extreme_bg_color);
        let f = ((level_db + 60.0) / 66.0).clamp(0.0, 1.0);
        if f > 0.0 {
            let c = if level_db > -0.5 {
                Color32::from_rgb(235, 87, 87)
            } else if level_db > -12.0 {
                Color32::from_rgb(242, 190, 70)
            } else {
                Color32::from_rgb(80, 200, 120)
            };
            let top = bar.bottom() - f * bar.height();
            ui.painter().rect_filled(
                egui::Rect::from_min_max(egui::pos2(bar.left(), top), bar.right_bottom()),
                2,
                c,
            );
        }
    });
    out
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) -> Option<QuickAction> {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr!("◉ Mezclador rápido"))
                .strong()
                .color(pal.accent),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("✕")
                .on_hover_text(tr!("Ocultar en la bandeja"))
                .clicked()
            {
                action = Some(QuickAction::Hide);
            }
            if ui.small_button(tr!("⛶ Abrir completo")).clicked() {
                action = Some(QuickAction::OpenFull);
            }
        });
    });
    ui.separator();

    // Microphone + panic.
    ui.horizontal(|ui| {
        let muted = app.mic_muted();
        let b = egui::Button::new(
            RichText::new(if muted {
                tr!("🔇 Micro silenciado")
            } else {
                tr!("🎤 Micro activo")
            })
            .strong()
            .color(Color32::WHITE),
        )
        .fill(if muted {
            pal.danger
        } else {
            pal.ok.gamma_multiply(0.8)
        })
        .min_size(egui::vec2(150.0, 30.0));
        if ui.add(b).clicked() {
            app.set_mic_muted(!muted);
        }
        let emergency = app.with_engine(|e| e.emergency()).unwrap_or(false);
        let p = egui::Button::new(
            RichText::new(if emergency {
                tr!("▶ Reactivar")
            } else {
                tr!("⏹ Pánico")
            })
            .strong()
            .color(Color32::WHITE),
        )
        .fill(if emergency { pal.warn } else { pal.danger })
        .min_size(egui::vec2(100.0, 30.0));
        if ui
            .add(p)
            .on_hover_text(tr!("Cortar/reactivar todos los envíos virtuales"))
            .clicked()
        {
            app.with_engine(|e| e.set_emergency(!emergency));
        }
    });

    // Profile.
    if app.cfg.profiles.len() > 1 {
        let mut sel = app.cfg.active_profile;
        egui::ComboBox::from_id_salt("quick-profile")
            .selected_text(trf!("Perfil: {}", app.cfg.profiles[sel].name))
            .show_ui(ui, |ui| {
                for (i, p) in app.cfg.profiles.iter().enumerate() {
                    ui.selectable_value(&mut sel, i, &p.name);
                }
            });
        if sel != app.cfg.active_profile {
            super::devices::stop_tests(app);
            app.cfg.active_profile = sel;
            app.structural();
        }
    }
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.label(RichText::new(tr!("Canales")).weak());
            let inputs: Vec<(NodeId, String, [u8; 3], f32, bool, bool)> = app
                .graph()
                .inputs
                .iter()
                .filter(|i| !i.hidden)
                .map(|i| (i.id, i.name.clone(), i.color, i.fader_db, i.mute, i.locked))
                .collect();
            for (id, name, color, db, mute, locked) in inputs {
                let lvl = app.meters.get(&id).map(|m| m.peak_db()).unwrap_or(-90.0);
                let (new_db, toggle) =
                    row(ui, &name, rgb(color), db, mute, lvl, locked, pal.danger);
                if let Some(v) = new_db {
                    if let Some(i) = app.graph_mut().input_mut(id) {
                        i.fader_db = v;
                    }
                    app.param(ParamChange::InputFader(id, v));
                }
                if toggle {
                    if let Some(i) = app.graph_mut().input_mut(id) {
                        i.mute = !mute;
                    }
                    app.param(ParamChange::InputMute(id, !mute));
                }
            }
            ui.add_space(4.0);
            ui.label(RichText::new(tr!("Salidas")).weak());
            let buses: Vec<(NodeId, String, [u8; 3], f32, bool, bool)> = app
                .graph()
                .buses
                .iter()
                .filter(|b| !b.hidden)
                .map(|b| (b.id, b.name.clone(), b.color, b.fader_db, b.mute, b.locked))
                .collect();
            for (id, name, color, db, mute, locked) in buses {
                let lvl = app.meters.get(&id).map(|m| m.peak_db()).unwrap_or(-90.0);
                let (new_db, toggle) =
                    row(ui, &name, rgb(color), db, mute, lvl, locked, pal.danger);
                if let Some(v) = new_db {
                    if let Some(b) = app.graph_mut().bus_mut(id) {
                        b.fader_db = v;
                    }
                    app.param(ParamChange::BusFader(id, v));
                }
                if toggle {
                    if let Some(b) = app.graph_mut().bus_mut(id) {
                        b.mute = !mute;
                    }
                    app.param(ParamChange::BusMute(id, !mute));
                }
            }

            let favs: Vec<audioflow_config::SoundDef> = app
                .cfg
                .soundboard
                .sounds
                .iter()
                .filter(|s| s.favorite)
                .cloned()
                .collect();
            if !favs.is_empty() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr!("Sonidos favoritos")).weak());
                    if ui
                        .small_button("⏹")
                        .on_hover_text(tr!("Detener todos"))
                        .clicked()
                    {
                        app.sources.stop_all_sounds();
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    for s in favs {
                        let b = egui::Button::new(RichText::new(&s.name).color(Color32::WHITE))
                            .fill(rgb(s.color))
                            .min_size(egui::vec2(90.0, 30.0));
                        if ui.add(b).clicked() {
                            if let Err(e) = app.sources.play_sound(&s) {
                                app.toast(trf!("No se pudo reproducir «{}»: {e}", s.name), true);
                            }
                        }
                    }
                });
            }
        });
    action
}
