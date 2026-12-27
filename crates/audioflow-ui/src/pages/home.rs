use audioflow_i18n::{tr, trf};
use std::sync::atomic::Ordering;

use audioflow_engine::{DeviceKind, Direction, StreamState};
use audioflow_routing::{BusRole, InputRole, InputSource};
use egui::{RichText, Ui};

use super::endpoint_combo;
use crate::app::{AudioFlowApp, Page};
use crate::theme::palette;

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(
        ui,
        tr!("Inicio"),
        tr!("Estado del motor y configuración rápida del micrófono virtual."),
    );

    let (backend, running, load, reports, pairs, emergency) = app
        .with_engine(|e| {
            (
                e.backend().name(),
                e.stats().running.load(Ordering::Relaxed),
                e.stats().load_permille.load(Ordering::Relaxed),
                e.stream_reports(),
                e.cable_pairs().to_vec(),
                e.emergency(),
            )
        })
        .unwrap_or(("—", false, 0, Vec::new(), Vec::new(), false));

    let n = if ui.available_width() > 860.0 { 4 } else { 2 };
    let stats = |ui: &mut Ui, i: usize| match i {
        0 => super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Motor")).weak());
            ui.label(
                RichText::new(if running {
                    tr!("● En marcha")
                } else {
                    tr!("○ Detenido")
                })
                .size(18.0)
                .color(if running { pal.ok } else { pal.danger }),
            );
            ui.label(format!("Backend: {backend}"));
            ui.label(trf!(
                "{} Hz · bloque {} · carga {:.1}%",
                app.cfg.engine.sample_rate,
                app.cfg.engine.block_frames,
                load as f32 / 10.0
            ));
        }),
        1 => super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            let ok = reports
                .iter()
                .filter(|r| r.state == StreamState::Running)
                .count();
            let bad = reports.len() - ok;
            ui.label(RichText::new(tr!("Dispositivos en uso")).weak());
            ui.label(RichText::new(trf!("{ok} activos")).size(18.0).color(pal.ok));
            if bad > 0 {
                ui.colored_label(pal.warn, trf!("{bad} desconectados o con error"));
            }
        }),
        2 => super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Cables virtuales detectados")).weak());
            ui.label(RichText::new(format!("{}", pairs.len())).size(18.0));
            let virt = app
                .endpoints
                .iter()
                .filter(|e| e.kind == DeviceKind::Virtual && e.is_active())
                .count();
            ui.label(trf!("{virt} endpoints virtuales activos"));
        }),
        _ => super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Envíos virtuales")).weak());
            if emergency {
                ui.label(
                    RichText::new(tr!("⏹ CORTADOS (pánico)"))
                        .size(18.0)
                        .color(pal.danger),
                );
            } else {
                let live = app
                    .graph()
                    .buses
                    .iter()
                    .filter(|b| b.role == BusRole::VirtualMic)
                    .any(|b| app.meters.get(&b.id).is_some_and(|m| m.has_signal()) && !b.mute);
                ui.label(
                    RichText::new(if live {
                        tr!("● Emitiendo")
                    } else {
                        tr!("○ En silencio")
                    })
                    .size(18.0)
                    .color(if live { pal.danger } else { pal.text_dim }),
                );
            }
        }),
    };
    for row in 0..4 / n {
        ui.columns(n, |cols| {
            for (i, ui) in cols.iter_mut().enumerate() {
                stats(ui, row * n + i);
            }
        });
    }
    ui.add_space(10.0);

    wizard(app, ui, &pairs);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(tr!("Abrir el mezclador →")).clicked() {
            app.page = Page::Mixer;
        }
        if ui
            .button(tr!("Abrir el asistente inicial"))
            .on_hover_text(tr!(
                "Crea un perfil nuevo paso a paso. El actual no cambia."
            ))
            .clicked()
        {
            super::welcome::open(app);
        }
    });
}

/// Guided virtual-microphone setup working with any existing virtual cable.
fn wizard(app: &mut AudioFlowApp, ui: &mut Ui, pairs: &[audioflow_routing::CablePair]) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.label(
            RichText::new(tr!("Asistente: micrófono virtual"))
                .size(18.0)
                .strong(),
        );
        ui.label(RichText::new(tr!("Envía tu voz (y lo que quieras: música, soundboard…) a un cable virtual que Discord, OBS o Zoom verán como micrófono.")).weak());
        ui.add_space(6.0);

        // Step 1: cable presence.
        if pairs.is_empty() {
            ui.colored_label(
                pal.warn,
                tr!("1. No se ha detectado ningún cable virtual emparejado."),
            );
            ui.label(tr!("En «Dispositivos → Cables virtuales» tienes los que existen y cómo instalarlos. AudioFlow no instala ninguno sin que tú lo pidas."));
            return;
        }
        ui.colored_label(
            pal.ok,
            trf!("1. ✔ {} cable(s) virtual(es) disponibles.", pairs.len()),
        );

        let mic_idx = app
            .graph()
            .inputs
            .iter()
            .position(|i| i.role == InputRole::Microphone);
        let vmic_idx = app
            .graph()
            .buses
            .iter()
            .position(|b| b.role == BusRole::VirtualMic);
        let (Some(mic_idx), Some(vmic_idx)) = (mic_idx, vmic_idx) else {
            ui.colored_label(pal.warn, tr!("Falta un canal con rol «Micrófono» o un bus con rol «Micrófono virtual». Créalos en el mezclador."));
            return;
        };

        // Step 2: physical mic.
        ui.horizontal(|ui| {
            ui.label(tr!("2. Tu micrófono físico:"));
            let cur = match &app.graph().inputs[mic_idx].source {
                InputSource::Capture { endpoint } => Some(endpoint.clone()),
                _ => None,
            };
            if let Some(sel) = endpoint_combo(
                app,
                ui,
                "wiz-mic",
                Direction::Capture,
                cur.as_ref(),
                320.0,
                tr!("Elegir…"),
            ) {
                app.graph_mut().inputs[mic_idx].source = match sel {
                    Some(endpoint) => InputSource::Capture { endpoint },
                    None => InputSource::None,
                };
                app.structural();
            }
        });

        // Step 3: cable render end.
        ui.horizontal(|ui| {
            ui.label(tr!("3. Cable que hará de micrófono:"));
            let cur = app.graph().buses[vmic_idx].output.endpoint.clone();
            let render_ends: Vec<_> = pairs
                .iter()
                .filter_map(|p| app.endpoint(&p.render_id).cloned())
                .filter(|e| e.is_active())
                .collect();
            let cur_name = cur
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| tr!("Elegir…").into());
            egui::ComboBox::from_id_salt("wiz-cable")
                .width(320.0)
                .selected_text(cur_name)
                .show_ui(ui, |ui| {
                    for e in &render_ends {
                        if ui
                            .selectable_label(
                                cur.as_ref().is_some_and(|c| c.id == e.id),
                                app.endpoint_label(e),
                            )
                            .clicked()
                        {
                            app.graph_mut().buses[vmic_idx].output.endpoint =
                                Some(super::endpoint_ref(e));
                            app.structural();
                        }
                    }
                });
        });

        // Step 4: tell the user what to pick in Discord.
        let cable = app.graph().buses[vmic_idx].output.endpoint.clone();
        if let Some(c) = cable {
            if let Some(p) = pairs.iter().find(|p| p.render_id == c.id) {
                let cap = app
                    .endpoint(&p.capture_id)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                ui.label(
                    RichText::new(trf!(
                        "4. En Discord / OBS / Zoom elige como micrófono:  «{cap}»"
                    ))
                    .strong()
                    .color(pal.accent),
                );
                ui.label(RichText::new(tr!("Discord: Ajustes → Voz y vídeo → Dispositivo de entrada. Desactiva allí la supresión de ruido si ya la aplicas aquí.")).weak());
            }
            // Step 5: signal check.
            let bus_id = app.graph().buses[vmic_idx].id;
            let mic_id = app.graph().inputs[mic_idx].id;
            let mic_ok = app.meters.get(&mic_id).is_some_and(|m| m.has_signal());
            let bus_ok = app.meters.get(&bus_id).is_some_and(|m| m.has_signal());
            let routed = app.graph().is_routed(mic_id, bus_id);
            ui.horizontal(|ui| {
                ui.label(tr!("5. Comprobación:"));
                crate::widgets::chip(
                    ui,
                    if mic_ok {
                        tr!("micrófono con señal")
                    } else {
                        tr!("micrófono sin señal")
                    },
                    if mic_ok { pal.ok } else { pal.warn },
                );
                crate::widgets::chip(
                    ui,
                    if routed {
                        tr!("voz enviada al cable")
                    } else {
                        tr!("voz NO enviada")
                    },
                    if routed { pal.ok } else { pal.danger },
                );
                crate::widgets::chip(
                    ui,
                    if bus_ok {
                        tr!("llega señal al cable")
                    } else {
                        tr!("sin señal en el cable")
                    },
                    if bus_ok { pal.ok } else { pal.warn },
                );
            });
            if !routed
                && ui
                    .button(tr!("Enviar mi micrófono al micrófono virtual"))
                    .clicked()
            {
                super::routing::toggle_route(app, mic_id, bus_id, true);
            }
            ui.label(RichText::new(tr!("6. La configuración se guarda automáticamente.")).weak());
        }
    });
}
