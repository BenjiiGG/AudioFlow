use audioflow_config::ManualPair;
use audioflow_engine::{DeviceKind, Direction, EndpointInfo, EndpointState};
use audioflow_i18n::{tr, trf};
use audioflow_routing::{Bus, BusRole, Input, InputSource, NodeId, Output};
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;
use crate::widgets::{chip, mini_meter};

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(
        ui,
        tr!("Dispositivos"),
        tr!("Todos los endpoints de Windows (físicos y virtuales). Los alias son internos de AudioFlow: no cambian el nombre en Windows."),
    );
    ui.horizontal(|ui| {
        if ui.button(tr!("⟳ Actualizar")).clicked() {
            app.with_engine(|e| e.refresh_endpoints());
        }
        ui.checkbox(
            &mut app.show_inactive_devices,
            tr!("Mostrar desconectados / deshabilitados"),
        );
        if !app.test_nodes.is_empty() && ui.button(tr!("⏹ Detener pruebas")).clicked() {
            stop_tests(app);
        }
    });

    let pairs = app
        .with_engine(|e| e.cable_pairs().to_vec())
        .unwrap_or_default();
    misconfig(app, ui, &pairs);
    super::cables::show(app, ui);
    ui.add_space(6.0);

    let eps: Vec<EndpointInfo> = app
        .endpoints
        .iter()
        .filter(|e| app.show_inactive_devices || e.is_active())
        .filter(|e| !e.name.is_empty())
        .cloned()
        .collect();
    egui::ScrollArea::both()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (dir, title) in [
                (Direction::Render, tr!("Salidas (reproducción)")),
                (Direction::Capture, tr!("Entradas (captura)")),
            ] {
                ui.add_space(6.0);
                ui.label(RichText::new(title).size(17.0).strong());
                super::card(ui, pal.card, |ui| {
                    egui::Grid::new(("devgrid", dir == Direction::Render))
                        .striped(true)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            for h in [
                                "",
                                tr!("Nombre"),
                                "Alias",
                                tr!("Tipo"),
                                tr!("Formato"),
                                tr!("Pareja"),
                                tr!("Nivel"),
                                tr!("Usar"),
                                "",
                            ] {
                                ui.label(RichText::new(h).weak());
                            }
                            ui.end_row();
                            for e in eps.iter().filter(|e| e.direction == dir) {
                                row(app, ui, e, &pairs);
                                ui.end_row();
                            }
                        });
                });
            }
            ui.add_space(10.0);
            manual_pairing(app, ui);
        });
}

fn row(
    app: &mut AudioFlowApp,
    ui: &mut Ui,
    e: &EndpointInfo,
    pairs: &[audioflow_routing::CablePair],
) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    match e.state {
        EndpointState::Active => chip(ui, tr!("activo"), pal.ok),
        EndpointState::Disabled => chip(ui, tr!("deshabilitado"), pal.text_dim),
        EndpointState::Unplugged => chip(ui, tr!("desconectado"), pal.warn),
        EndpointState::NotPresent => chip(ui, tr!("no presente"), pal.text_dim),
    }
    ui.vertical(|ui| {
        ui.set_width(220.0);
        let mut t = e.description.clone();
        if e.is_default {
            t.push_str("  ★");
        }
        ui.label(RichText::new(t).strong())
            .on_hover_text(format!("{}\nID: {}", e.name, e.id));
        ui.label(RichText::new(&e.interface_name).small().weak());
    });
    let mut alias = app
        .cfg
        .devices
        .meta
        .get(&e.id)
        .and_then(|m| m.alias.clone())
        .unwrap_or_default();
    if ui
        .add_sized(
            [110.0, ui.spacing().interact_size.y],
            egui::TextEdit::singleline(&mut alias).hint_text("alias…"),
        )
        .changed()
    {
        let m = app.cfg.devices.meta.entry(e.id.clone()).or_default();
        m.alias = (!alias.trim().is_empty()).then(|| alias.trim().to_string());
        m.last_name = e.name.clone();
        app.mark_dirty();
    }
    ui.horizontal(|ui| {
        match e.kind {
            DeviceKind::Virtual => chip(ui, "virtual", pal.accent),
            DeviceKind::Physical => chip(ui, tr!("físico"), pal.text_dim),
            DeviceKind::Internal => chip(ui, tr!("interno"), pal.ok),
        }
        if let Some(v) = &e.vendor {
            ui.label(RichText::new(v).small().weak());
        }
    });
    ui.label(
        e.mix_format
            .map(|f| format!("{} Hz · {} ch · {:?}", f.sample_rate, f.channels, f.format))
            .unwrap_or_else(|| "—".into()),
    );
    let partner = pairs.iter().find_map(|p| {
        if p.render_id == e.id {
            Some(p.capture_id.as_str())
        } else if p.capture_id == e.id {
            Some(p.render_id.as_str())
        } else {
            None
        }
    });
    ui.label(
        partner
            .and_then(|id| app.endpoint(id))
            .map(|p| format!("↔ {}", p.description))
            .unwrap_or_else(|| "—".into()),
    );
    // Level: from any running stream on this endpoint.
    let peak = app
        .with_engine(|eng| {
            eng.stream_reports()
                .into_iter()
                .find(|r| r.key.endpoint_id == e.id)
                .map(|r| r.stats.peak())
        })
        .flatten();
    match peak {
        Some(p) => mini_meter(ui, p),
        None => {
            ui.label(RichText::new(tr!("sin abrir")).small().weak());
        }
    }
    let mut enabled = !app.cfg.devices.is_disabled(&e.id);
    if ui
        .checkbox(&mut enabled, "")
        .on_hover_text(tr!("Permitir que AudioFlow use este dispositivo"))
        .changed()
    {
        let m = app.cfg.devices.meta.entry(e.id.clone()).or_default();
        m.disabled = !enabled;
        m.last_name = e.name.clone();
        app.devices_changed = true;
        app.mark_dirty();
    }
    ui.horizontal(|ui| {
        if !e.is_active() || app.cfg.devices.is_disabled(&e.id) {
            return;
        }
        match e.direction {
            Direction::Render => {
                if ui
                    .small_button(tr!("🔊 Tono"))
                    .on_hover_text(tr!(
                        "Envía un tono de 440 Hz a -20 dBFS a este dispositivo (temporal)"
                    ))
                    .clicked()
                {
                    test_output(app, e);
                }
            }
            Direction::Capture => {
                if ui
                    .small_button(tr!("🎤 Probar"))
                    .on_hover_text(tr!(
                        "Abre la entrada y muestra su nivel (sin enviarla a ningún sitio)"
                    ))
                    .clicked()
                {
                    test_input(app, e);
                }
            }
        }
    });
}

fn test_output(app: &mut AudioFlowApp, e: &EndpointInfo) {
    let g = app.graph_mut();
    let tone = g.add_input(Input {
        name: trf!("Prueba → {}", e.description),
        icon: "🔬".into(),
        source: InputSource::TestTone {
            freq_hz: 440.0,
            level_db: -20.0,
        },
        ..Input::default()
    });
    let bus = g.add_bus(Bus {
        name: trf!("Prueba {}", e.description),
        short: "🔬".into(),
        role: BusRole::Aux,
        output: Output {
            endpoint: Some(super::endpoint_ref(e)),
            ..Output::default()
        },
        ..Bus::default()
    });
    if let (Ok(t), Ok(b)) = (tone, bus) {
        let _ = app.graph_mut().connect(t, b);
        app.test_nodes.extend([t, b]);
        app.structural();
        app.toast(
            trf!(
                "Tono de prueba enviándose a «{}». Pulsa «Detener pruebas» para pararlo.",
                e.description
            ),
            false,
        );
    }
}

fn test_input(app: &mut AudioFlowApp, e: &EndpointInfo) {
    let r = app.graph_mut().add_input(Input {
        name: trf!("Prueba ← {}", e.description),
        icon: "🔬".into(),
        source: InputSource::Capture {
            endpoint: super::endpoint_ref(e),
        },
        ..Input::default()
    });
    if let Ok(id) = r {
        app.test_nodes.push(id);
        app.structural();
        app.toast(
            trf!(
                "Escuchando el nivel de «{}» (aparece como canal de prueba en el mezclador).",
                e.description
            ),
            false,
        );
    }
}

pub fn stop_tests(app: &mut AudioFlowApp) {
    let ids: Vec<NodeId> = std::mem::take(&mut app.test_nodes);
    for id in ids {
        let _ = app.graph_mut().remove_node(id);
    }
    app.structural();
}

fn misconfig(app: &AudioFlowApp, ui: &mut Ui, pairs: &[audioflow_routing::CablePair]) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut warnings = Vec::new();
    for p in pairs {
        let (Some(r), Some(c)) = (app.endpoint(&p.render_id), app.endpoint(&p.capture_id)) else {
            continue;
        };
        if let (Some(fr), Some(fc)) = (r.mix_format, c.mix_format) {
            if fr.sample_rate != fc.sample_rate {
                warnings.push(trf!(
                    "«{}» ({} Hz) y «{}» ({} Hz) tienen frecuencias distintas: el cable convierte internamente y entrega el audio a ráfagas (más latencia y riesgo de cortes). Pon ambos extremos a 48000 Hz en Panel de sonido → Propiedades → Opciones avanzadas.",
                    r.description, fr.sample_rate, c.description, fc.sample_rate
                ));
            }
        }
    }
    for i in &app.graph().inputs {
        if let Some(ep) = i.source.endpoint() {
            if app.endpoint(&ep.id).is_none_or(|e| !e.is_active()) {
                warnings.push(trf!(
                    "El canal «{}» usa «{}», que no está disponible ahora.",
                    i.name,
                    ep.name
                ));
            }
        }
    }
    for b in &app.graph().buses {
        if let Some(ep) = &b.output.endpoint {
            if app.endpoint(&ep.id).is_none_or(|e| !e.is_active()) {
                warnings.push(trf!(
                    "El bus «{}» envía a «{}», que no está disponible ahora.",
                    b.name,
                    ep.name
                ));
            }
        }
    }
    if warnings.is_empty() {
        return;
    }
    super::card(ui, pal.card, |ui| {
        ui.label(
            RichText::new(tr!("Configuraciones a revisar"))
                .strong()
                .color(pal.warn),
        );
        for w in warnings {
            ui.label(format!("• {w}"));
        }
    });
}

fn manual_pairing(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.label(RichText::new(tr!("Emparejar cables manualmente")).strong());
        ui.label(RichText::new(tr!("Para dispositivos que AudioFlow no empareja solo (p. ej. Voicemeeter VAIO/AUX). Se usa para detectar bucles de realimentación.")).weak());
        let renders = app.active_endpoints(Direction::Render);
        let captures = app.active_endpoints(Direction::Capture);
        ui.horizontal(|ui| {
            let name = |id: &Option<String>| {
                id.as_ref()
                    .and_then(|i| app.endpoint(i))
                    .map(|e| e.description.clone())
                    .unwrap_or_else(|| tr!("Elegir…").into())
            };
            let rtext = name(&app.pair_pick.0);
            let ctext = name(&app.pair_pick.1);
            let mut pick = app.pair_pick.clone();
            egui::ComboBox::from_id_salt("pair-r")
                .width(220.0)
                .selected_text(rtext)
                .show_ui(ui, |ui| {
                    for e in &renders {
                        if ui
                            .selectable_label(
                                pick.0.as_deref() == Some(&e.id),
                                app.endpoint_label(e),
                            )
                            .clicked()
                        {
                            pick.0 = Some(e.id.clone());
                        }
                    }
                });
            ui.label("→");
            egui::ComboBox::from_id_salt("pair-c")
                .width(220.0)
                .selected_text(ctext)
                .show_ui(ui, |ui| {
                    for e in &captures {
                        if ui
                            .selectable_label(
                                pick.1.as_deref() == Some(&e.id),
                                app.endpoint_label(e),
                            )
                            .clicked()
                        {
                            pick.1 = Some(e.id.clone());
                        }
                    }
                });
            app.pair_pick = pick;
            if let (Some(r), Some(c)) = app.pair_pick.clone() {
                if ui.button(tr!("Emparejar")).clicked() {
                    app.cfg.devices.manual_pairs.push(ManualPair {
                        render_id: r,
                        capture_id: c,
                    });
                    app.pair_pick = (None, None);
                    app.devices_changed = true;
                    app.mark_dirty();
                }
            }
        });
        let mut remove = None;
        for (i, p) in app.cfg.devices.manual_pairs.iter().enumerate() {
            let n = |id: &str| {
                app.endpoint(id)
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| id.to_string())
            };
            ui.horizontal(|ui| {
                ui.label(format!("{}  →  {}", n(&p.render_id), n(&p.capture_id)));
                if ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            app.cfg.devices.manual_pairs.remove(i);
            app.devices_changed = true;
            app.mark_dirty();
        }
    });
}
