use audioflow_dsp::chain::eq_response_db;
use audioflow_dsp::{EqBandKind, FilterKind, FilterSpec};
use audioflow_engine::ParamChange;
use audioflow_i18n::{tr, trf};
use audioflow_routing::NodeId;
use egui::{pos2, Color32, RichText, Stroke, Ui};

use crate::app::AudioFlowApp;
use crate::theme::{palette, rgb};

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(
        ui,
        tr!("Filtros"),
        tr!("Cadena de efectos en tiempo real por canal o bus. Los parámetros se aplican sin cortes."),
    );

    let nodes: Vec<(NodeId, String, Color32, usize)> = app
        .graph()
        .inputs
        .iter()
        .map(|i| {
            (
                i.id,
                format!("{} {}", crate::widgets::safe_icon(&i.icon), i.name),
                rgb(i.color),
                i.filters.len(),
            )
        })
        .chain(app.graph().buses.iter().map(|b| {
            (
                b.id,
                format!("[{}] {}", b.short, b.name),
                rgb(b.color),
                b.filters.len(),
            )
        }))
        .collect();
    if app.selected_node.is_none_or(|id| !app.graph().contains(id)) {
        app.selected_node = nodes.first().map(|n| n.0);
    }

    ui.horizontal_top(|ui| {
        super::card(ui, pal.card, |ui| {
            ui.set_width(220.0);
            // The card inherits the horizontal layout of the page row: lay the
            // channel list out vertically, one full-width row per node.
            ui.vertical(|ui| {
                let n_inputs = app.graph().inputs.len();
                for (i, (id, name, c, n)) in nodes.iter().enumerate() {
                    if i == 0 || i == n_inputs {
                        let title = if i == 0 { tr!("Entradas") } else { "Buses" };
                        if i > 0 {
                            ui.add_space(6.0);
                        }
                        ui.label(RichText::new(title).small().weak());
                    }
                    ui.horizontal(|ui| {
                        super::color_swatch(ui, *c);
                        let selected = app.selected_node == Some(*id);
                        // Name on the left, filter count (if any) on the right.
                        let count = if *n > 0 {
                            format!("{n}")
                        } else {
                            String::new()
                        };
                        let r = ui
                            .add(
                                egui::Button::selectable(selected, name.as_str())
                                    .truncate()
                                    .right_text(RichText::new(count).weak())
                                    .min_size(egui::vec2(
                                        ui.available_width(),
                                        ui.spacing().interact_size.y,
                                    )),
                            )
                            .on_hover_text(name.as_str());
                        if r.clicked() {
                            app.selected_node = Some(*id);
                        }
                    });
                }
            });
        });
        let Some(node) = app.selected_node else {
            return;
        };
        ui.vertical(|ui| chain_editor(app, ui, node));
    });
}

fn filters_of(app: &mut AudioFlowApp, node: NodeId) -> Option<&mut Vec<FilterSpec>> {
    let g = app.graph_mut();
    if g.input(node).is_some() {
        g.input_mut(node).map(|i| &mut i.filters)
    } else {
        g.bus_mut(node).map(|b| &mut b.filters)
    }
}

fn chain_editor(app: &mut AudioFlowApp, ui: &mut Ui, node: NodeId) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let sr = app.cfg.engine.sample_rate as f32;
    let mut specs = filters_of(app, node).cloned().unwrap_or_default();
    let mut structural = false;
    let mut params: Vec<(usize, FilterSpec)> = Vec::new();

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(app.graph().node_name(node))
                .size(18.0)
                .strong(),
        );
        ui.menu_button(tr!("+ Añadir filtro"), |ui| {
            for t in FilterKind::templates() {
                if ui.button(t.label()).clicked() {
                    specs.push(FilterSpec::new(t));
                    structural = true;
                    ui.close();
                }
            }
        });
        ui.menu_button(tr!("🎤 Presets de micrófono"), |ui| {
            ui.label(
                egui::RichText::new(tr!(
                    "Sustituye los filtros de este canal (luego puedes editarlos)."
                ))
                .weak()
                .small(),
            );
            for (name, chain) in audioflow_dsp::chain::mic_presets() {
                if ui.button(name).clicked() {
                    specs = chain;
                    structural = true;
                    ui.close();
                }
            }
            if ui.button(tr!("Sin filtros")).clicked() {
                specs.clear();
                structural = true;
                ui.close();
            }
        });
        if let Some(gr) = app.meters.get(&node).map(|m| m.gain_reduction_db) {
            if gr > 0.1 {
                ui.colored_label(pal.warn, trf!("Reducción de ganancia: {gr:.1} dB"));
            }
        }
    });
    if specs.is_empty() {
        ui.label(RichText::new(tr!("Sin filtros. Añade uno con el botón de arriba.")).weak());
    }

    let mut remove = None;
    let mut swap = None;
    let n = specs.len();
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, spec) in specs.iter_mut().enumerate() {
                super::card(ui, pal.card, |ui| {
                    ui.set_min_width(ui.available_width().min(560.0));
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut spec.enabled, RichText::new(spec.kind.label()).strong())
                            .changed()
                        {
                            params.push((idx, *spec));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("✕")
                                .on_hover_text(tr!("Eliminar"))
                                .clicked()
                            {
                                remove = Some(idx);
                            }
                            if idx + 1 < n && ui.small_button("▼").clicked() {
                                swap = Some((idx, idx + 1));
                            }
                            if idx > 0 && ui.small_button("▲").clicked() {
                                swap = Some((idx, idx - 1));
                            }
                        });
                    });
                    if params_ui(ui, &mut spec.kind, sr, pal.accent) {
                        params.push((idx, *spec));
                    }
                });
                ui.add_space(6.0);
            }
        });
    if let Some(i) = remove {
        specs.remove(i);
        structural = true;
    }
    if let Some((a, b)) = swap {
        specs.swap(a, b);
        structural = true;
    }

    if let Some(dst) = filters_of(app, node) {
        *dst = specs;
    }
    if structural {
        app.structural();
    } else {
        for (index, spec) in params {
            app.param(ParamChange::Filter { node, index, spec });
        }
    }
}

fn slider(
    ui: &mut Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    text: &str,
    log: bool,
) -> bool {
    ui.add(egui::Slider::new(v, range).text(text).logarithmic(log))
        .changed()
}

/// Draws parameter controls; returns true if anything changed.
fn params_ui(ui: &mut Ui, kind: &mut FilterKind, sr: f32, accent: Color32) -> bool {
    let mut c = false;
    match kind {
        FilterKind::Gain { db } => c |= slider(ui, db, -24.0..=24.0, "dB", false),
        FilterKind::HighPass { freq, q } | FilterKind::LowPass { freq, q } => {
            c |= slider(ui, freq, 20.0..=20_000.0, "Hz", true);
            c |= slider(ui, q, 0.3..=4.0, "Q", false);
        }
        FilterKind::NoiseGate(p) => {
            c |= slider(
                ui,
                &mut p.threshold_db,
                -90.0..=0.0,
                tr!("Umbral dB"),
                false,
            );
            c |= slider(ui, &mut p.range_db, 0.0..=90.0, tr!("Atenuación dB"), false);
            c |= slider(ui, &mut p.attack_ms, 0.1..=50.0, tr!("Ataque ms"), true);
            c |= slider(ui, &mut p.hold_ms, 0.0..=500.0, "Hold ms", false);
            c |= slider(
                ui,
                &mut p.release_ms,
                5.0..=2000.0,
                tr!("Liberación ms"),
                true,
            );
        }
        FilterKind::Compressor(p) => {
            c |= slider(
                ui,
                &mut p.threshold_db,
                -60.0..=0.0,
                tr!("Umbral dB"),
                false,
            );
            c |= slider(ui, &mut p.ratio, 1.0..=20.0, "Ratio", true);
            c |= slider(ui, &mut p.knee_db, 0.0..=24.0, tr!("Rodilla dB"), false);
            c |= slider(ui, &mut p.attack_ms, 0.1..=200.0, tr!("Ataque ms"), true);
            c |= slider(
                ui,
                &mut p.release_ms,
                5.0..=2000.0,
                tr!("Liberación ms"),
                true,
            );
            c |= slider(
                ui,
                &mut p.makeup_db,
                -12.0..=24.0,
                tr!("Ganancia compensación dB"),
                false,
            );
        }
        FilterKind::DeEsser(p) => {
            c |= slider(ui, &mut p.freq, 2000.0..=12_000.0, "Hz", true);
            c |= slider(
                ui,
                &mut p.threshold_db,
                -30.0..=0.0,
                tr!("Umbral dB"),
                false,
            );
            c |= slider(ui, &mut p.range_db, 0.0..=18.0, tr!("Atenuación dB"), false);
        }
        FilterKind::Limiter(p) => {
            c |= slider(ui, &mut p.ceiling_db, -24.0..=0.0, tr!("Techo dB"), false);
            c |= slider(
                ui,
                &mut p.release_ms,
                1.0..=1000.0,
                tr!("Liberación ms"),
                true,
            );
        }
        FilterKind::NoiseSuppression { amount } => {
            let mut pct = *amount * 100.0;
            if ui
                .add(
                    egui::Slider::new(&mut pct, 0.0..=100.0)
                        .suffix(" %")
                        .text(tr!("Intensidad")),
                )
                .changed()
            {
                *amount = pct / 100.0;
                c = true;
            }
            if (sr - 48_000.0).abs() > 1.0 {
                ui.colored_label(
                    egui::Color32::from_rgb(242, 180, 65),
                    tr!("Solo funciona con el motor a 48000 Hz (Ajustes): ahora está desactivada."),
                );
            } else {
                ui.label(egui::RichText::new(tr!("Añade 10 ms de latencia. Si Discord también suprime ruido, desactívalo allí.")).weak().small());
            }
        }
        FilterKind::VoiceChanger(p) => {
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in audioflow_dsp::voice::voice_presets() {
                    if ui.selectable_label(*p == preset, name).clicked() {
                        *p = preset;
                        c = true;
                    }
                }
            });
            c |= slider(
                ui,
                &mut p.pitch_semitones,
                -12.0..=12.0,
                tr!("Tono (semitonos)"),
                false,
            );
            c |= slider(
                ui,
                &mut p.robot_hz,
                0.0..=150.0,
                tr!("Robot Hz (0 = no)"),
                false,
            );
            let mut mix = p.mix * 100.0;
            if slider(ui, &mut mix, 0.0..=100.0, tr!("Mezcla %"), false) {
                p.mix = mix / 100.0;
                c = true;
            }
            ui.label(
                egui::RichText::new(tr!("Añade unos 40 ms de retardo."))
                    .weak()
                    .small(),
            );
        }
        FilterKind::ParametricEq { bands } => {
            c |= eq_curve(ui, bands, sr, accent);
            egui::Grid::new(ui.scope_id().with("eqgrid"))
                .striped(true)
                .show(ui, |ui| {
                    ui.label("On");
                    ui.label(tr!("Tipo"));
                    ui.label(tr!("Frecuencia"));
                    ui.label(tr!("Ganancia"));
                    ui.label("Q");
                    ui.end_row();
                    for (i, b) in bands.iter_mut().enumerate() {
                        c |= ui.checkbox(&mut b.enabled, "").changed();
                        let before = b.kind;
                        egui::ComboBox::from_id_salt(ui.scope_id().with(("bk", i)))
                            .width(110.0)
                            .selected_text(kind_label(b.kind))
                            .show_ui(ui, |ui| {
                                for k in EqBandKind::ALL {
                                    ui.selectable_value(&mut b.kind, k, kind_label(k));
                                }
                            });
                        c |= before != b.kind;
                        c |= ui
                            .add(
                                egui::DragValue::new(&mut b.freq)
                                    .range(20.0..=20_000.0)
                                    .speed(5.0)
                                    .suffix(" Hz"),
                            )
                            .changed();
                        c |= ui
                            .add_enabled(
                                b.kind.uses_gain(),
                                egui::DragValue::new(&mut b.gain_db)
                                    .range(-24.0..=24.0)
                                    .speed(0.1)
                                    .suffix(" dB"),
                            )
                            .changed();
                        c |= ui
                            .add(egui::DragValue::new(&mut b.q).range(0.1..=20.0).speed(0.01))
                            .changed();
                        ui.end_row();
                    }
                });
        }
    }
    c
}

fn kind_label(k: EqBandKind) -> &'static str {
    match k {
        EqBandKind::Peaking => tr!("Campana"),
        EqBandKind::LowShelf => "Low shelf",
        EqBandKind::HighShelf => "High shelf",
        EqBandKind::LowPass => tr!("Paso bajo"),
        EqBandKind::HighPass => tr!("Paso alto"),
        EqBandKind::BandPass => tr!("Paso banda"),
        EqBandKind::Notch => "Notch",
    }
}

/// Frequency response plot with draggable band handles (x: frequency, y: gain).
fn eq_curve(ui: &mut Ui, bands: &mut [audioflow_dsp::EqBand], sr: f32, accent: Color32) -> bool {
    let mut changed = false;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(640.0), 160.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6, ui.visuals().extreme_bg_color);
    let (fmin, fmax, dbr) = (20f32.ln(), 20_000f32.ln(), 18.0f32);
    let x_of = |f: f32| rect.left() + (f.max(20.0).ln() - fmin) / (fmax - fmin) * rect.width();
    let f_of = |x: f32| ((x - rect.left()) / rect.width() * (fmax - fmin) + fmin).exp();
    let y_of = |db: f32| rect.center().y - db.clamp(-dbr, dbr) / dbr * (rect.height() / 2.0 - 6.0);
    let db_of = |y: f32| (rect.center().y - y) / (rect.height() / 2.0 - 6.0) * dbr;
    let grid = Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(0.3));
    for f in [100.0, 1000.0, 10_000.0] {
        painter.vline(x_of(f), rect.y_range(), grid);
    }
    painter.hline(rect.x_range(), rect.center().y, grid);
    let pts: Vec<egui::Pos2> = (0..=200)
        .map(|i| {
            let x = rect.left() + i as f32 / 200.0 * rect.width();
            pos2(x, y_of(eq_response_db(bands, sr, f_of(x))))
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.0, accent)));
    for (i, b) in bands.iter_mut().enumerate().filter(|(_, b)| b.enabled) {
        let y = if b.kind.uses_gain() {
            y_of(b.gain_db)
        } else {
            rect.center().y
        };
        let p = pos2(x_of(b.freq), y);
        let r = ui.interact(
            egui::Rect::from_center_size(p, egui::vec2(14.0, 14.0)),
            ui.scope_id().with(("eqh", i)),
            egui::Sense::drag(),
        );
        painter.circle_filled(
            p,
            if r.hovered() || r.dragged() { 7.0 } else { 5.0 },
            accent,
        );
        if r.dragged() {
            if let Some(pp) = r.interact_pointer_pos() {
                b.freq = f_of(pp.x).clamp(20.0, 20_000.0);
                if b.kind.uses_gain() {
                    b.gain_db = db_of(pp.y).clamp(-dbr, dbr);
                }
                changed = true;
            }
        }
    }
    changed
}
