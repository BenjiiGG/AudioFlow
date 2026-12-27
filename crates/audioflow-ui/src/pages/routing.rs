use audioflow_engine::ParamChange;
use audioflow_i18n::{tr, trf};
use audioflow_routing::{creates_feedback, NodeId, Severity};
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::{palette, rgb};

/// Enables/disables a send, refusing internal cycles and audible feedback loops
/// through virtual cables.
pub fn toggle_route(app: &mut AudioFlowApp, from: NodeId, to: NodeId, on: bool) {
    if !on {
        app.graph_mut().disconnect(from, to);
        app.param(ParamChange::SendEnabled {
            from,
            to,
            enabled: false,
        });
        return;
    }
    let pairs = app
        .with_engine(|e| e.cable_pairs().to_vec())
        .unwrap_or_default();
    if creates_feedback(app.graph(), from, to, &pairs) {
        app.toast(
            trf!(
                "Ruta bloqueada: «{}» → «{}» crearía un bucle de realimentación a través de un cable virtual.",
                app.graph().node_name(from),
                app.graph().node_name(to)
            ),
            true,
        );
        return;
    }
    let existed = app.graph().send(from, to).is_some();
    match app.graph_mut().connect(from, to) {
        Ok(()) if existed => app.param(ParamChange::SendEnabled {
            from,
            to,
            enabled: true,
        }),
        Ok(()) => app.structural(),
        Err(e) => app.toast(e.to_string(), true),
    }
}

fn ducking(app: &mut AudioFlowApp, ui: &mut Ui) {
    use audioflow_routing::{DuckRule, InputRole};
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let inputs: Vec<(NodeId, String)> = app
        .graph()
        .inputs
        .iter()
        .map(|i| (i.id, i.name.clone()))
        .collect();
    let name = |id: NodeId| {
        inputs
            .iter()
            .find(|i| i.0 == id)
            .map(|i| i.1.clone())
            .unwrap_or_else(|| "?".into())
    };
    egui::CollapsingHeader::new(
        RichText::new(trf!(
            "Ducking: bajar un canal cuando suena otro ({})",
            app.graph().ducking.len()
        ))
        .strong(),
    )
    .default_open(!app.graph().ducking.is_empty())
    .show(ui, |ui| {
        super::card(ui, pal.card, |ui| {
            let mut changed = false;
            let mut remove = None;
            let mut rules = app.graph().ducking.clone();
            for (k, r) in rules.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut r.enabled, "").changed();
                    ui.label(tr!("Cuando suena"));
                    egui::ComboBox::from_id_salt(("dk-t", k))
                        .selected_text(name(r.trigger))
                        .show_ui(ui, |ui| {
                            for (id, n) in &inputs {
                                changed |= ui.selectable_value(&mut r.trigger, *id, n).changed();
                            }
                        });
                    ui.label(tr!("bajar"));
                    egui::ComboBox::from_id_salt(("dk-g", k))
                        .selected_text(name(r.target))
                        .show_ui(ui, |ui| {
                            for (id, n) in &inputs {
                                changed |= ui.selectable_value(&mut r.target, *id, n).changed();
                            }
                        });
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut r.depth_db)
                                .range(1.0..=60.0)
                                .suffix(" dB"),
                        )
                        .changed();
                    ui.label(tr!("si supera"));
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut r.threshold_db)
                                .range(-80.0..=0.0)
                                .suffix(" dBFS"),
                        )
                        .changed();
                    ui.label(tr!("· vuelve en"));
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut r.release_ms)
                                .range(10.0..=5000.0)
                                .suffix(" ms"),
                        )
                        .changed();
                    if ui.small_button("✕").clicked() {
                        remove = Some(k);
                    }
                });
            }
            if let Some(k) = remove {
                rules.remove(k);
                changed = true;
            }
            ui.horizontal(|ui| {
                let mic = app
                    .graph()
                    .inputs
                    .iter()
                    .find(|i| i.role == InputRole::Microphone)
                    .map(|i| i.id);
                let music: Vec<NodeId> = app
                    .graph()
                    .inputs
                    .iter()
                    .filter(|i| i.role == InputRole::Music)
                    .map(|i| i.id)
                    .collect();
                if let (Some(m), false) = (mic, music.is_empty()) {
                    if ui.button(tr!("🎵 Bajar la música cuando hablo")).clicked() {
                        for t in music {
                            if !rules.iter().any(|r| r.trigger == m && r.target == t) {
                                rules.push(DuckRule {
                                    trigger: m,
                                    target: t,
                                    ..DuckRule::default()
                                });
                            }
                        }
                        changed = true;
                    }
                }
                if inputs.len() >= 2 && ui.button(tr!("+ Regla")).clicked() {
                    rules.push(DuckRule {
                        trigger: inputs[0].0,
                        target: inputs[1].0,
                        ..DuckRule::default()
                    });
                    changed = true;
                }
            });
            if changed {
                app.graph_mut().ducking = rules;
                app.structural();
            }
        });
    });
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(ui, "Routing", tr!("Matriz muchos-a-muchos: cada celda es un envío con su propia ganancia. Clic derecho en una celda para más opciones."));

    let issues = app.with_engine(|e| e.issues().to_vec()).unwrap_or_default();
    if !issues.is_empty() {
        super::card(ui, pal.card, |ui| {
            ui.label(RichText::new(tr!("Avisos del grafo")).strong());
            for i in &issues {
                let c = match i.severity {
                    Severity::Error => pal.danger,
                    Severity::Warning => pal.warn,
                    Severity::Info => pal.text_dim,
                };
                ui.colored_label(c, format!("• {}", i.describe(app.graph())));
            }
        });
        ui.add_space(8.0);
    }

    ducking(app, ui);
    ui.add_space(8.0);

    let advanced = app.cfg.ui.advanced_mode;
    let buses: Vec<(NodeId, String, egui::Color32)> = app
        .graph()
        .buses
        .iter()
        .filter(|b| !b.hidden)
        .map(|b| (b.id, b.name.clone(), rgb(b.color)))
        .collect();
    let mut sources: Vec<(NodeId, String, egui::Color32)> = app
        .graph()
        .inputs
        .iter()
        .filter(|i| !i.hidden)
        .map(|i| {
            (
                i.id,
                format!("{} {}", crate::widgets::safe_icon(&i.icon), i.name),
                rgb(i.color),
            )
        })
        .collect();
    if advanced {
        sources.extend(app.graph().buses.iter().filter(|b| !b.hidden).map(|b| {
            (
                b.id,
                trf!("[{}] {} (submezcla)", b.short, b.name),
                rgb(b.color),
            )
        }));
    }

    let mut toggles = Vec::new();
    let mut params = Vec::new();
    let mut structural = false;
    egui::ScrollArea::both()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            super::card(ui, pal.card, |ui| {
                egui::Grid::new("matrix")
                    .striped(true)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr!("Fuente → destino")).weak());
                        for (_, name, c) in &buses {
                            ui.label(RichText::new(name).strong().color(*c));
                        }
                        ui.end_row();
                        for (sid, sname, sc) in &sources {
                            ui.horizontal(|ui| {
                                super::color_swatch(ui, *sc);
                                ui.label(sname);
                            });
                            for (bid, bname, bc) in &buses {
                                if sid == bid {
                                    ui.label("—");
                                    continue;
                                }
                                let send = app.graph().send(*sid, *bid).cloned();
                                let on = send.as_ref().is_some_and(|s| s.enabled);
                                ui.horizontal(|ui| {
                                    let btn = egui::Button::new(if on { "●" } else { "○" })
                                        .fill(if on {
                                            bc.gamma_multiply(0.8)
                                        } else {
                                            pal.card_hi
                                        })
                                        .min_size(egui::vec2(26.0, 22.0));
                                    let r =
                                        ui.add(btn).on_hover_text(format!("{} → {}", sname, bname));
                                    if r.clicked() {
                                        toggles.push((*sid, *bid, !on));
                                    }
                                    if let Some(mut s) = send {
                                        if on {
                                            let mut db = s.gain_db;
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut db)
                                                        .range(-60.0..=12.0)
                                                        .speed(0.1)
                                                        .suffix(" dB"),
                                                )
                                                .on_hover_text(tr!(
                                                "Ganancia de este envío (independiente del fader)"
                                            ))
                                                .changed()
                                            {
                                                s.gain_db = db;
                                                params.push((
                                                    ParamChange::SendGain {
                                                        from: *sid,
                                                        to: *bid,
                                                        db,
                                                    },
                                                    s.clone(),
                                                ));
                                            }
                                        }
                                        r.context_menu(|ui| {
                                            let mut changed = false;
                                            changed |= ui
                                                .checkbox(&mut s.pre_fader, "Pre-fader")
                                                .on_hover_text(tr!(
                                                "Tomar la señal antes del fader/mute de la fuente"
                                            ))
                                                .changed();
                                            changed |= ui.checkbox(&mut s.mono, "Mono").changed();
                                            changed |= ui
                                                .add(
                                                    egui::Slider::new(&mut s.pan, -1.0..=1.0)
                                                        .text("Balance"),
                                                )
                                                .changed();
                                            changed |= ui
                                                .add(
                                                    egui::Slider::new(&mut s.delay_ms, 0.0..=500.0)
                                                        .text(tr!("Retardo (ms)")),
                                                )
                                                .changed();
                                            if changed {
                                                params.push((
                                                    ParamChange::SendPan {
                                                        from: *sid,
                                                        to: *bid,
                                                        pan: s.pan,
                                                    },
                                                    s.clone(),
                                                ));
                                                structural = true;
                                            }
                                        });
                                    }
                                });
                            }
                            ui.end_row();
                        }
                    });
            });
        });

    for (c, s) in params {
        if let Some(dst) = app.graph_mut().send_mut(s.from, s.to) {
            *dst = s;
        }
        app.param(c);
    }
    if structural {
        app.structural();
    }
    for (from, to, on) in toggles {
        toggle_route(app, from, to, on);
    }
}
