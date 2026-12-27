use audioflow_engine::{Direction, ParamChange, StreamReport};
use audioflow_i18n::{tr, trf};
use audioflow_routing::{Bus, BusRole, Input, InputRole, InputSource, NodeId};
use egui::{Color32, RichText, Ui};

use super::{endpoint_combo, stream_chip};
use crate::app::{AudioFlowApp, Page};
use crate::theme::{palette, rgb};
use crate::widgets::{db_label, fader_meter, MeterView};

const STRIP_W: f32 = 118.0;
const FADER_H: f32 = 210.0;

#[derive(Clone)]
struct BusBrief {
    id: NodeId,
    short: String,
    name: String,
    color: Color32,
}

enum StripAction {
    Duplicate,
    Delete,
    Filters,
    Rename,
}

#[derive(Default)]
struct StripOut {
    params: Vec<ParamChange>,
    structural: bool,
    action: Option<StripAction>,
    sends: Vec<(NodeId, bool)>,
    reset_clip: bool,
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    ui.horizontal(|ui| {
        super::heading(ui, tr!("Mezclador"), tr!("Entradas a la izquierda, buses de salida a la derecha. Los botones de letra envían la entrada a cada bus."));
    });
    ui.horizontal(|ui| {
        if ui.button(tr!("+ Entrada")).clicked() {
            let r = app.graph_mut().add_input(Input {
                name: tr!("Nueva entrada").into(),
                ..Input::default()
            });
            match r {
                Ok(_) => app.structural(),
                Err(e) => app.toast(e.to_string(), true),
            }
        }
        if ui.button("+ Bus").clicked() {
            let n = app.graph().buses.len() + 1;
            let r = app.graph_mut().add_bus(Bus {
                name: format!("Bus {n}"),
                short: format!("{n}"),
                role: BusRole::Aux,
                ..Bus::default()
            });
            match r {
                Ok(_) => app.structural(),
                Err(e) => app.toast(e.to_string(), true),
            }
        }
        ui.checkbox(&mut app.show_hidden, tr!("Mostrar ocultos"));
        if ui
            .toggle_value(&mut app.cfg.ui.pin_mixer, tr!("📌 Fijar arriba"))
            .on_hover_text(tr!(
                "Deja el mezclador fijo en la parte de arriba mientras usas las demás páginas."
            ))
            .changed()
        {
            app.mark_dirty();
        }
    });
    ui.add_space(6.0);

    let buses: Vec<BusBrief> = app
        .graph()
        .buses
        .iter()
        .filter(|b| !b.hidden || app.show_hidden)
        .map(|b| BusBrief {
            id: b.id,
            short: if b.short.is_empty() {
                b.name.chars().take(1).collect()
            } else {
                b.short.clone()
            },
            name: b.name.clone(),
            color: rgb(b.color),
        })
        .collect();

    egui::ScrollArea::both().show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let n_inputs = app.graph().inputs.len();
            let mut drag_move: Option<(usize, usize)> = None;
            for i in 0..n_inputs {
                let mut inp = app.graph().inputs[i].clone();
                if inp.hidden && !app.show_hidden {
                    continue;
                }
                let stream = app.with_engine(|e| e.input_stream(inp.id)).flatten();
                let meter = app.meters.get(&inp.id).copied().unwrap_or_default();
                let sends: Vec<bool> = buses
                    .iter()
                    .map(|b| app.graph().is_routed(inp.id, b.id))
                    .collect();
                let out = super::card(ui, pal.card, |ui| {
                    ui.set_width(STRIP_W);
                    input_strip(
                        app,
                        ui,
                        &mut inp,
                        &buses,
                        &sends,
                        stream.as_ref(),
                        &meter,
                        i,
                        n_inputs,
                        &mut drag_move,
                    )
                });
                let id = inp.id;
                app.graph_mut().inputs[i] = inp;
                apply_strip_out(app, id, out);
            }
            if let Some((from, to)) = drag_move {
                app.graph_mut().move_input(from, to);
                app.mark_dirty();
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(12.0);

            let n_buses = app.graph().buses.len();
            for i in 0..n_buses {
                let mut bus = app.graph().buses[i].clone();
                if bus.hidden && !app.show_hidden {
                    continue;
                }
                let stream = app.with_engine(|e| e.output_stream(bus.id)).flatten();
                let fallback = app
                    .with_engine(|e| e.bus_output(bus.id).map(|r| r.using_fallback))
                    .flatten()
                    .unwrap_or(false);
                let meter = app.meters.get(&bus.id).copied().unwrap_or_default();
                let out = super::card(ui, pal.card, |ui| {
                    ui.set_width(STRIP_W + 30.0);
                    bus_strip(app, ui, &mut bus, stream.as_ref(), fallback, &meter)
                });
                let id = bus.id;
                app.graph_mut().buses[i] = bus;
                apply_strip_out(app, id, out);
            }
        });
    });
    let _ = pal;
}

/// About the sources that copy the sound of an application.
fn app_hint() -> &'static str {
    tr!(
        "Captura por aplicación: AudioFlow recibe una copia del audio de la app (y sus procesos hijos), sin cables. La app sigue sonando también por su propia salida, así que puedes oírla dos veces. Alternativa limpia: en Windows → Configuración → Sonido → Mezclador de volumen, pon la salida de la app en un cable (p. ej. «CABLE-A Input») y usa aquí «CABLE-A Output». Requiere Windows 10 2004 o posterior."
    )
}

fn apply_strip_out(app: &mut AudioFlowApp, id: NodeId, out: StripOut) {
    for p in out.params {
        app.param(p);
    }
    if out.reset_clip {
        app.reset_clip(id);
    }
    if out.structural {
        app.structural();
    }
    for (bus, on) in out.sends {
        super::routing::toggle_route(app, id, bus, on);
    }
    match out.action {
        Some(StripAction::Duplicate) => match app.graph_mut().duplicate_input(id) {
            Ok(_) => app.structural(),
            Err(e) => app.toast(e.to_string(), true),
        },
        Some(StripAction::Delete) => match app.graph_mut().remove_node(id) {
            Ok(()) => app.structural(),
            Err(e) => app.toast(e.to_string(), true),
        },
        Some(StripAction::Filters) => {
            app.selected_node = Some(id);
            app.page = Page::Filters;
        }
        Some(StripAction::Rename) => {
            let name = app.graph().node_name(id).to_string();
            app.rename = Some((id, name));
        }
        None => {}
    }
}

/// Lays out `add` and pads it to the tallest block with the same `key` drawn in
/// the previous frame, so every strip of the mixer has the same height and its
/// rows line up whatever the source/device names are.
fn equal_height<R>(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let id = egui::Id::unique(("mixer_equal_height", key));
    let frame = ui.ctx().cumulative_frame_nr();
    // (frame, tallest this frame, tallest last frame)
    let (f, cur, prev) = ui
        .ctx()
        .data(|d| d.get_temp::<(u64, f32, f32)>(id))
        .unwrap_or((frame, 0.0, 0.0));
    let (cur, prev) = if f == frame { (cur, prev) } else { (0.0, cur) };
    let r = ui.scope(add);
    let h = r.response.rect.height();
    if h < prev {
        ui.add_space(prev - h);
    }
    if h > prev {
        ui.ctx().request_repaint();
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(id, (frame, cur.max(h), prev)));
    r.inner
}

/// Row with a fixed minimum height (status chips may be absent).
fn fixed_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(ui.spacing().interact_size.y);
        add(ui);
    });
}

/// Small role line under the name (blank when it just repeats the name, but
/// always present so rows stay aligned across strips).
fn role_line(ui: &mut Ui, role: &str, name: &str) {
    let text = if role.eq_ignore_ascii_case(name.trim()) {
        " "
    } else {
        role
    };
    ui.add(egui::Label::new(RichText::new(text).small().weak()).truncate());
}

fn name_header(
    app: &mut AudioFlowApp,
    ui: &mut Ui,
    id: NodeId,
    name: &mut String,
    color: Color32,
    icon: &str,
) -> bool {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2, color);
    let mut changed = false;
    if let Some((rid, buf)) = app.rename.as_mut().filter(|(rid, _)| *rid == id) {
        let _ = rid;
        let r = ui.text_edit_singleline(buf);
        if r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if !buf.trim().is_empty() {
                *name = buf.trim().to_string();
                changed = true;
            }
            app.rename = None;
        } else {
            r.request_focus();
        }
    } else {
        let r = ui.add(
            egui::Label::new(RichText::new(format!("{icon} {name}")).strong())
                .truncate()
                .sense(egui::Sense::click()),
        );
        if r.double_clicked() {
            app.rename = Some((id, name.clone()));
        }
        r.on_hover_text(tr!("Doble clic para renombrar"));
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn input_strip(
    app: &mut AudioFlowApp,
    ui: &mut Ui,
    inp: &mut Input,
    buses: &[BusBrief],
    sends: &[bool],
    stream: Option<&StreamReport>,
    meter: &MeterView,
    index: usize,
    count: usize,
    drag_move: &mut Option<(usize, usize)>,
) -> StripOut {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut out = StripOut::default();
    ui.vertical(|ui| {
        let apps = app.sessions.audio_apps().to_vec();
        let mut wants_apps = false;
        let mut new_source = None;
        equal_height(ui, "header", |ui| {
            if name_header(app, ui, inp.id, &mut inp.name, rgb(inp.color), crate::widgets::safe_icon(&inp.icon.clone())) {
                app.mark_dirty();
            }
            role_line(ui, inp.role.label(), &inp.name);
            // Source picker.
            let missing = inp.source.endpoint().is_some_and(|r| {
                r.id != audioflow_soundboard::SOUNDBOARD_ENDPOINT
                    && r.id != audioflow_soundboard::PLAYER_ENDPOINT
                    && super::present_endpoint(app, r).is_none()
            });
            let (src_text, src_full) = match &inp.source {
                InputSource::None => (tr!("Sin fuente").to_string(), tr!("Sin fuente").to_string()),
                InputSource::Capture { endpoint } => {
                    let t = super::present_endpoint(app, endpoint).map(|e| app.cfg.devices.alias_or(&e.id, &e.name).to_string()).unwrap_or(format!("⚠ {}", endpoint.name));
                    (t.clone(), trf!("Captura: {t}"))
                }
                InputSource::Loopback { endpoint } => {
                    let t = super::present_endpoint(app, endpoint).map(|e| e.name.clone()).unwrap_or(format!("⚠ {}", endpoint.name));
                    (format!("⟲ {t}"), trf!("Lo que suena en «{t}» (loopback)"))
                }
                InputSource::Application { process_name, label } => (
                    format!("🖥 {label}"),
                    trf!("Aplicación: {label} ({process_name}). Es una copia: la app sigue sonando también por su propia salida."),
                ),
                InputSource::TestTone { freq_hz, .. } => (trf!("Tono {freq_hz:.0} Hz"), trf!("Tono de prueba {freq_hz:.0} Hz")),
            };
            ui.add_enabled_ui(!inp.locked, |ui| {
                egui::ComboBox::from_id_salt(("src", inp.id)).width(STRIP_W - 8.0).truncate().selected_text(if missing { RichText::new(src_text).color(pal.danger) } else { RichText::new(src_text) }).show_ui(ui, |ui| {
                    wants_apps = true;
                    if ui.selectable_label(matches!(inp.source, InputSource::None), tr!("Sin fuente")).clicked() {
                        new_source = Some(InputSource::None);
                    }
                    ui.label(RichText::new(tr!("Entradas / cables (captura)")).weak().small());
                    for e in app.active_endpoints(Direction::Capture) {
                        let sel = matches!(&inp.source, InputSource::Capture { endpoint } if endpoint.id == e.id);
                        if ui.selectable_label(sel, app.endpoint_label(&e)).clicked() {
                            new_source = Some(InputSource::Capture { endpoint: super::endpoint_ref(&e) });
                        }
                    }
                    ui.label(RichText::new(tr!("Lo que suena en… (loopback)")).weak().small());
                    for e in app.active_endpoints(Direction::Render) {
                        let sel = matches!(&inp.source, InputSource::Loopback { endpoint } if endpoint.id == e.id);
                        if ui.selectable_label(sel, format!("⟲ {}", app.endpoint_label(&e))).clicked() {
                            new_source = Some(InputSource::Loopback { endpoint: super::endpoint_ref(&e) });
                        }
                    }
                    if !app.backend.is_simulated() {
                        ui.label(RichText::new(tr!("Aplicaciones (copia del audio de la app)")).weak().small())
                            .on_hover_text(app_hint());
                        let current = inp.source.application().map(str::to_string);
                        if let Some(cur) = current.as_deref().filter(|c| !apps.iter().any(|a| a.exe.eq_ignore_ascii_case(c))) {
                            // Selected app not running right now: keep it visible.
                            let _ = ui.selectable_label(true, trf!("🖥 {cur} (cerrada)"));
                        }
                        if apps.is_empty() {
                            ui.label(RichText::new(tr!("Ninguna aplicación con audio abierta")).weak().small());
                        }
                        for a in &apps {
                            let sel = current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&a.exe));
                            let text = if a.active { format!("🖥 {}  ●", a.label) } else { format!("🖥 {}", a.label) };
                            let r = ui.selectable_label(sel, text).on_hover_text(format!(
                                "{}{}\n\n{}",
                                a.exe,
                                if a.active { tr!(" · sonando ahora") } else { "" },
 app_hint()
                            ));
                            if r.clicked() {
                                new_source = Some(InputSource::Application { process_name: a.exe.clone(), label: a.label.clone() });
                            }
                        }
                    }
                    ui.separator();
                    if ui.selectable_label(matches!(inp.source, InputSource::TestTone { .. }), tr!("Tono de prueba 440 Hz (-20 dB)")).clicked() {
                        new_source = Some(InputSource::TestTone { freq_hz: 440.0, level_db: -20.0 });
                    }
                }).response.on_hover_text(if missing { format!("{src_full}

{}", super::missing_hint()) } else { src_full });
            });
            fixed_row(ui, |ui| {
                stream_chip(app, ui, stream);
                if matches!(inp.source, InputSource::Application { .. }) {
                    ui.label(RichText::new("ℹ").weak()).on_hover_text(app_hint());
                }
                if meter.gain_reduction_db > 0.5 {
                    ui.label(RichText::new(format!("GR {:.0}", meter.gain_reduction_db)).small().color(pal.warn));
                }
            });
        });
        if wants_apps {
            app.sessions.refresh_audio_apps(app.backend.is_simulated());
        }
        if let Some(s) = new_source {
            if let InputSource::Application { label, .. } = &s {
                if !matches!(inp.source, InputSource::Application { .. }) {
                    app.toast(trf!("«{label}» se copia a este canal; sigue sonando también por su salida. Para no oírla dos veces, en Windows → Mezclador de volumen pon su salida en un cable."), false);
                }
            }
            inp.source = s;
            out.structural = true;
        }

        ui.horizontal(|ui| {
            ui.add_space((STRIP_W - 46.0) / 2.0 - 8.0);
            let r = fader_meter(ui, ("fader", inp.id), &mut inp.fader_db, meter, FADER_H, inp.locked, rgb(inp.color));
            if r.changed {
                out.params.push(ParamChange::InputFader(inp.id, inp.fader_db));
            }
            out.reset_clip = r.reset_clip;
        });
        ui.vertical_centered(|ui| {
            let mut db = inp.fader_db;
            let r = ui.add_enabled(!inp.locked, egui::DragValue::new(&mut db).range(audioflow_dsp::MIN_DB..=12.0).speed(0.1).custom_formatter(|v, _| db_label(v as f32)));
            if r.changed() {
                inp.fader_db = db;
                out.params.push(ParamChange::InputFader(inp.id, db));
            }
        });

        ui.horizontal(|ui| {
            let mute = egui::Button::new(RichText::new("M").strong()).fill(if inp.mute { pal.danger } else { pal.card_hi }).min_size(egui::vec2(40.0, 24.0));
            if ui.add(mute).on_hover_text(tr!("Silenciar el canal")).clicked() {
                inp.mute = !inp.mute;
                out.params.push(ParamChange::InputMute(inp.id, inp.mute));
            }
            let solo = egui::Button::new(RichText::new("S").strong()).fill(if inp.solo { pal.warn } else { pal.card_hi }).min_size(egui::vec2(40.0, 24.0));
            if ui.add(solo).on_hover_text(tr!("Solo (solo afecta a los buses de monitorización)")).clicked() {
                inp.solo = !inp.solo;
                out.params.push(ParamChange::InputSolo(inp.id, inp.solo));
            }
        });
        equal_height(ui, "mid", |ui| {
        let mut pan = inp.pan;
        if ui
            .add_enabled(!inp.locked, egui::Slider::new(&mut pan, -1.0..=1.0).show_value(false).text("Bal"))
            .on_hover_text(tr!("Balance (doble clic: centro)"))
            .changed()
        {
            inp.pan = if pan.abs() < 0.03 { 0.0 } else { pan };
            out.params.push(ParamChange::InputPan(inp.id, inp.pan));
        }

        ui.label(RichText::new(tr!("Envíos")).weak().small());
        ui.horizontal_wrapped(|ui| {
            for (b, on) in buses.iter().zip(sends) {
                let btn = egui::Button::new(RichText::new(&b.short).strong().color(if *on { Color32::WHITE } else { pal.text_dim }))
                    .fill(if *on { b.color } else { pal.card_hi })
                    .min_size(egui::vec2(26.0, 24.0));
                if ui.add(btn).on_hover_text(trf!("Enviar a «{}»", b.name)).clicked() {
                    out.sends.push((b.id, !on));
                }
            }
        });
        });

        ui.horizontal(|ui| {
            ui.menu_button("⋯", |ui| {
                let mut role = inp.role;
                egui::ComboBox::from_id_salt(("role", inp.id)).selected_text(role.label()).show_ui(ui, |ui| {
                    for r in InputRole::ALL {
                        ui.selectable_value(&mut role, r, r.label());
                    }
                });
                if role != inp.role {
                    inp.role = role;
                    out.structural = true;
                }
                if ui.checkbox(&mut inp.mono, "Mono").changed() {
                    out.params.push(ParamChange::InputMono(inp.id, inp.mono));
                }
                if ui.checkbox(&mut inp.invert_polarity, tr!("Invertir polaridad")).changed() {
                    out.params.push(ParamChange::InputInvert(inp.id, inp.invert_polarity));
                }
                if ui.checkbox(&mut inp.locked, tr!("Bloquear cambios")).changed() {
                    out.structural = true;
                }
                if ui.checkbox(&mut inp.hidden, tr!("Ocultar")).changed() {
                    out.structural = true;
                }
                let mut c = rgb(inp.color);
                ui.horizontal(|ui| {
                    ui.label("Color");
                    if ui.color_edit_button_srgba(&mut c).changed() {
                        inp.color = [c.r(), c.g(), c.b()];
                        out.structural = true;
                    }
                });
                ui.separator();
                if ui.button(tr!("🔧 Filtros…")).clicked() {
                    out.action = Some(StripAction::Filters);
                    ui.close();
                }
                if ui.button(tr!("✏ Renombrar")).clicked() {
                    out.action = Some(StripAction::Rename);
                    ui.close();
                }
                if ui.button(tr!("↺ Restablecer")).clicked() {
                    inp.fader_db = 0.0;
                    inp.pan = 0.0;
                    inp.mute = false;
                    out.params.push(ParamChange::InputFader(inp.id, 0.0));
                    out.params.push(ParamChange::InputPan(inp.id, 0.0));
                    out.params.push(ParamChange::InputMute(inp.id, false));
                    ui.close();
                }
                if ui.button(tr!("📋 Duplicar")).clicked() {
                    out.action = Some(StripAction::Duplicate);
                    ui.close();
                }
                if ui.add_enabled(!inp.locked, egui::Button::new(RichText::new(tr!("🗑 Eliminar")).color(pal.danger))).clicked() {
                    out.action = Some(StripAction::Delete);
                    ui.close();
                }
            });
            if index > 0 && ui.small_button("◀").on_hover_text(tr!("Mover a la izquierda")).clicked() {
                *drag_move = Some((index, index - 1));
            }
            if index + 1 < count && ui.small_button("▶").on_hover_text(tr!("Mover a la derecha")).clicked() {
                *drag_move = Some((index, index + 1));
            }
            if !inp.filters.is_empty() {
                ui.label(RichText::new(format!("🔧{}", inp.filters.iter().filter(|f| f.enabled).count())).small()).on_hover_text(tr!("Filtros activos"));
            }
        });
    });
    out
}

fn bus_strip(
    app: &mut AudioFlowApp,
    ui: &mut Ui,
    bus: &mut Bus,
    stream: Option<&StreamReport>,
    using_fallback: bool,
    meter: &MeterView,
) -> StripOut {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut out = StripOut::default();
    ui.vertical(|ui| {
        let icon = format!("[{}]", bus.short);
        let w = STRIP_W + 22.0;
        equal_height(ui, "header", |ui| {
            if name_header(app, ui, bus.id, &mut bus.name, rgb(bus.color), &icon) {
                app.mark_dirty();
            }
            role_line(ui, bus.role.label(), &bus.name);
            if let Some(sel) = endpoint_combo(
                app,
                ui,
                ("out", bus.id),
                Direction::Render,
                bus.output.endpoint.as_ref(),
                w,
                tr!("Sin salida (solo mezcla)"),
            ) {
                if let (Some(new), BusRole::Monitor) = (&sel, bus.role) {
                    if app
                        .endpoint(&new.id)
                        .is_some_and(|e| e.kind == audioflow_engine::DeviceKind::Virtual)
                    {
                        app.toast(
                            tr!("Aviso: has elegido un dispositivo virtual como salida de monitorización."),
                            false,
                        );
                    }
                }
                bus.output.endpoint = sel;
                out.structural = true;
            }
            fixed_row(ui, |ui| {
                if bus.output.endpoint.is_some() {
                    stream_chip(app, ui, stream);
                }
                if using_fallback {
                    crate::widgets::chip(ui, tr!("respaldo"), pal.warn);
                }
                if bus.role == BusRole::VirtualMic && meter.has_signal() && !bus.mute {
                    crate::widgets::chip(ui, tr!("● EN EMISIÓN"), pal.danger);
                }
            });
            if app.cfg.ui.advanced_mode {
                ui.label(RichText::new(tr!("Respaldo si se desconecta:")).small().weak());
                if let Some(sel) = endpoint_combo(
                    app,
                    ui,
                    ("fb", bus.id),
                    Direction::Render,
                    bus.output.fallback.as_ref(),
                    w,
                    tr!("Ninguno"),
                ) {
                    bus.output.fallback = sel;
                    out.structural = true;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add_space((w - 46.0) / 2.0 - 8.0);
            let r = fader_meter(
                ui,
                ("bfader", bus.id),
                &mut bus.fader_db,
                meter,
                FADER_H,
                bus.locked,
                rgb(bus.color),
            );
            if r.changed {
                out.params.push(ParamChange::BusFader(bus.id, bus.fader_db));
            }
            out.reset_clip = r.reset_clip;
        });
        ui.vertical_centered(|ui| {
            let mut db = bus.fader_db;
            if ui
                .add_enabled(
                    !bus.locked,
                    egui::DragValue::new(&mut db)
                        .range(audioflow_dsp::MIN_DB..=12.0)
                        .speed(0.1)
                        .custom_formatter(|v, _| db_label(v as f32)),
                )
                .changed()
            {
                bus.fader_db = db;
                out.params.push(ParamChange::BusFader(bus.id, db));
            }
        });
        ui.horizontal(|ui| {
            let mute = egui::Button::new(RichText::new("M").strong())
                .fill(if bus.mute { pal.danger } else { pal.card_hi })
                .min_size(egui::vec2(40.0, 24.0));
            if ui.add(mute).clicked() {
                bus.mute = !bus.mute;
                out.params.push(ParamChange::BusMute(bus.id, bus.mute));
            }
            let mut lim = bus.safety_limiter.is_some();
            if ui
                .toggle_value(&mut lim, "Lim")
                .on_hover_text(tr!("Limitador de seguridad (-0,3 dBFS) al final del bus"))
                .changed()
            {
                bus.safety_limiter = lim.then(audioflow_dsp::dynamics::LimiterParams::default);
                out.structural = true;
            }
        });
        equal_height(ui, "mid", |_| {});
        ui.menu_button("⋯", |ui| {
            let mut role = bus.role;
            egui::ComboBox::from_id_salt(("brole", bus.id))
                .selected_text(role.label())
                .show_ui(ui, |ui| {
                    for r in BusRole::ALL {
                        ui.selectable_value(&mut role, r, r.label());
                    }
                });
            if role != bus.role {
                bus.role = role;
                out.structural = true;
            }
            ui.horizontal(|ui| {
                ui.label(tr!("Letra"));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut bus.short)
                            .desired_width(30.0)
                            .char_limit(2),
                    )
                    .changed()
                {
                    out.structural = true;
                }
            });
            if ui
                .checkbox(&mut bus.output.enabled, tr!("Salida activada"))
                .changed()
            {
                out.structural = true;
            }
            if ui.checkbox(&mut bus.locked, tr!("Bloquear cambios")).changed() {
                out.structural = true;
            }
            if ui.checkbox(&mut bus.hidden, tr!("Ocultar")).changed() {
                out.structural = true;
            }
            let mut c = rgb(bus.color);
            ui.horizontal(|ui| {
                ui.label("Color");
                if ui.color_edit_button_srgba(&mut c).changed() {
                    bus.color = [c.r(), c.g(), c.b()];
                    out.structural = true;
                }
            });
            ui.separator();
            if ui.button(tr!("🔧 Filtros…")).clicked() {
                out.action = Some(StripAction::Filters);
                ui.close();
            }
            if ui.button(tr!("✏ Renombrar")).clicked() {
                out.action = Some(StripAction::Rename);
                ui.close();
            }
            if ui
                .add_enabled(
                    !bus.locked,
                    egui::Button::new(RichText::new(tr!("🗑 Eliminar")).color(pal.danger)),
                )
                .clicked()
            {
                out.action = Some(StripAction::Delete);
                ui.close();
            }
        });
    });
    out
}
