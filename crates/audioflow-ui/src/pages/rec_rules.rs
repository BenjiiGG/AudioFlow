//! Automatic recording rules: resolving them against the current profile,
//! explaining them in plain words, and their editor.

use audioflow_config::{
    channel_for_app, channel_for_role, ChannelRef, Condition, Detection, Logic, RecordingRule,
    TrackSelection, MAX_PRE_S, MAX_SESSION_MIN,
};
use audioflow_engine::EndpointInfo;
use audioflow_i18n::{tr, trf};
use audioflow_recording::{PlanRule, RuleState};
use audioflow_routing::{EndpointRef, Graph, Input, InputRole, InputSource, NodeId};
use egui::{RichText, Ui};

use super::recordings::{bus_channels, format_editor, size, Consent};
use crate::app::AudioFlowApp;
use crate::theme::palette;
use crate::widgets::chip;

/// Applications offered as a starting point: (name, executable).
const KNOWN_APPS: [(&str, &str); 4] = [
    ("Discord", "Discord.exe"),
    ("Microsoft Teams", "ms-teams.exe"),
    ("Zoom", "Zoom.exe"),
    ("OBS Studio", "obs64.exe"),
];

#[derive(Default)]
pub struct RulesUi {
    open: Option<u32>,
    confirm_delete: Option<u32>,
}

/// Channels of a selection that exist, and the names of the ones that do not.
pub fn resolve(sel: &TrackSelection, g: &Graph, bus: &[u32]) -> (Vec<u32>, Vec<String>) {
    match sel {
        TrackSelection::RecordBus => (bus.to_vec(), Vec::new()),
        TrackSelection::Channels(list) => {
            let (mut keys, mut missing) = (Vec::new(), Vec::new());
            for c in list {
                match c.resolve(g) {
                    Some(i) if !keys.contains(&i.id.0) => keys.push(i.id.0),
                    Some(_) => {}
                    None => missing.push(c.name.clone()),
                }
            }
            (keys, missing)
        }
    }
}

pub fn plan_rule(r: &RecordingRule, g: &Graph, bus: &[u32], eps: &[EndpointInfo]) -> PlanRule {
    let mut missing = Vec::new();
    let mut channels = Vec::new();
    let mut devices = Vec::new();
    for c in &r.conditions {
        let mut channel = None;
        let mut device = false;
        match c {
            Condition::Audio { channel: ch, .. } | Condition::Voice { channel: ch, .. } => {
                match ch.resolve(g) {
                    Some(i) => channel = Some(i.id.0),
                    None => missing.push(ch.name.clone()),
                }
            }
            Condition::Device { endpoint } => {
                device = eps
                    .iter()
                    .any(|e| e.is_active() && (e.id == endpoint.id || e.name == endpoint.name));
            }
            Condition::AppRunning { .. } => {}
        }
        channels.push(channel);
        devices.push(device);
    }
    let (tracks, lost) = resolve(&r.tracks, g, bus);
    if tracks.is_empty() {
        missing.extend(lost);
        if missing.is_empty() {
            missing.push(tr!("ningún canal que grabar").into());
        }
    }
    PlanRule {
        rule: r.clone(),
        channels,
        devices,
        tracks,
        missing,
    }
}

fn duration(s: f32) -> String {
    if s >= 60.0 {
        let m = s / 60.0;
        if (m - m.round()).abs() < 0.01 {
            format!("{m:.0} min")
        } else {
            format!("{m:.1} min")
        }
    } else if (s - s.round()).abs() < 0.01 {
        format!("{s:.0} s")
    } else {
        format!("{s:.1} s")
    }
}

/// The rule in one sentence.
pub fn describe(r: &RecordingRule) -> String {
    let conds: Vec<String> = r
        .conditions
        .iter()
        .map(|c| match c {
            Condition::AppRunning { exe } => {
                trf!("{} está abierto", exe.trim_end_matches(".exe"))
            }
            Condition::Audio { channel, detect } => trf!(
                "suena «{}» más de {}",
                channel.name,
                duration(detect.min_active_s)
            ),
            Condition::Voice { channel, detect } => trf!(
                "alguien habla en «{}» más de {}",
                channel.name,
                duration(detect.min_active_s)
            ),
            Condition::Device { endpoint } => trf!("«{}» está conectado", endpoint.name),
        })
        .collect();
    if conds.is_empty() {
        return tr!("Elige cuándo debe empezar.").into();
    }
    let join = match r.logic {
        Logic::All => tr!(" y "),
        Logic::Any => tr!(" o "),
    };
    let what = match &r.tracks {
        TrackSelection::RecordBus => tr!("los canales con el botón R").to_string(),
        TrackSelection::Channels(v) => v
            .iter()
            .map(|c| trf!("«{}»", c.name))
            .collect::<Vec<_>>()
            .join(tr!(" y ")),
    };
    let how = match (r.format.separate, r.format.mixed) {
        (true, false) => tr!("en pistas separadas"),
        (false, true) => tr!("en una sola mezcla"),
        _ => tr!("en pistas separadas y mezclados"),
    };
    let mut s = trf!("Si {}, graba {what} {how}", conds.join(join));
    if r.pre_s > 0.0 {
        s += &trf!(", con los {} anteriores", duration(r.pre_s));
    }
    let listens = r
        .conditions
        .iter()
        .any(|c| matches!(c, Condition::Audio { .. } | Condition::Voice { .. }));
    s += &if listens {
        trf!(". Termina tras {} de silencio", duration(r.silence_s))
    } else {
        tr!(". Termina cuando deja de cumplirse").to_string()
    };
    if r.post_s > 0.0 {
        s += &trf!(", más {} de margen", duration(r.post_s));
    }
    s + "."
}

fn state_chip(app: &AudioFlowApp, ui: &mut Ui, s: RuleState) {
    let p = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    match s {
        RuleState::Off => chip(ui, tr!("apagada"), p.text_dim),
        RuleState::Suspended => chip(ui, tr!("suspendida"), p.warn),
        RuleState::Incomplete => chip(ui, tr!("falta un canal"), p.danger),
        RuleState::Waiting => chip(ui, tr!("esperando"), p.ok),
        RuleState::Detecting(v) => chip(ui, &trf!("detectando {:.0} %", v * 100.0), p.warn),
        RuleState::Recording => chip(ui, tr!("grabando"), p.danger),
        RuleState::Paused => chip(ui, tr!("en pausa por silencio"), p.warn),
        RuleState::Ending => chip(ui, tr!("terminando"), p.warn),
        RuleState::Stopped => chip(ui, tr!("detenida por ti"), p.warn),
        RuleState::NoSpace => chip(ui, tr!("sin espacio"), p.danger),
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(tr!("Empieza a grabar solo cuando tú digas"))
                .size(17.0)
                .strong(),
        );
        ui.label(tr!("Cada regla dice qué escuchar para empezar y qué canales guardar. Lo que se guarda no hace que empiece ni que siga: solo cuenta lo que pongas en «Cuándo»."));
        ui.horizontal_wrapped(|ui| {
            new_rule_menu(app, ui);
        });
    });
    if app.cfg.recording.rules.is_empty() {
        ui.add_space(8.0);
        ui.label(
            RichText::new(tr!("No hay reglas: AudioFlow no graba nada por su cuenta.")).weak(),
        );
    }
    for id in app
        .cfg
        .recording
        .rules
        .iter()
        .map(|r| r.id)
        .collect::<Vec<_>>()
    {
        ui.add_space(8.0);
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            rule_card(app, ui, id);
        });
    }
}

fn add(app: &mut AudioFlowApp, r: RecordingRule) {
    // New rules start disabled: nothing records until the user says so.
    let id = app.cfg.recording.add_rule(RecordingRule {
        enabled: false,
        ..r
    });
    app.recording.rules.open = Some(id);
    app.recording.touch();
    app.mark_dirty();
}

/// The channel for an application, creating one that goes nowhere if needed.
fn app_channel(app: &mut AudioFlowApp, name: &str, exe: &str) -> Option<ChannelRef> {
    if let Some(c) = channel_for_app(app.graph(), exe) {
        return Some(c);
    }
    let input = Input {
        name: name.into(),
        role: InputRole::Chat,
        icon: "💬".into(),
        source: InputSource::Application {
            process_name: exe.into(),
            label: name.into(),
        },
        ..Input::default()
    };
    match app.graph_mut().add_input(input) {
        Ok(id) => {
            app.structural();
            app.toast(
                trf!("Se ha creado el canal «{name}», que no se envía a ningún sitio: solo sirve para grabar."),
                false,
            );
            app.graph().input(id).map(ChannelRef::of)
        }
        Err(e) => {
            app.toast(e.to_string(), true);
            None
        }
    }
}

fn conversation(app: &mut AudioFlowApp, channel: ChannelRef) {
    match channel_for_role(app.graph(), InputRole::Microphone) {
        Some(mic) => add(app, RecordingRule::conversation(channel, mic)),
        None => app.toast(tr!("Este perfil no tiene ningún canal de micrófono."), true),
    }
}

fn new_rule_menu(app: &mut AudioFlowApp, ui: &mut Ui) {
    ui.menu_button(tr!("+ Conversación de una aplicación"), |ui| {
        ui.label(
            RichText::new(tr!("Graba la aplicación y tu micrófono cuando suena"))
                .weak()
                .small(),
        );
        let channels: Vec<ChannelRef> = app.graph().inputs.iter().map(ChannelRef::of).collect();
        for (name, exe) in KNOWN_APPS {
            if ui.button(name).clicked() {
                if let Some(c) = app_channel(app, name, exe) {
                    conversation(app, c);
                }
                ui.close();
            }
        }
        ui.separator();
        ui.menu_button(tr!("Otra aplicación con sonido"), |ui| {
            app.sessions.refresh_audio_apps(app.backend.is_simulated());
            let apps = app.sessions.audio_apps().to_vec();
            if apps.is_empty() {
                ui.label(RichText::new(tr!("Ninguna está usando el sonido ahora.")).weak());
            }
            for a in apps {
                if ui.button(&a.label).clicked() {
                    if let Some(c) = app_channel(app, &a.label, &a.exe) {
                        conversation(app, c);
                    }
                    ui.close();
                }
            }
        });
        ui.menu_button(tr!("Un canal del mezclador"), |ui| {
            for c in channels {
                if ui.button(&c.name).clicked() {
                    conversation(app, c);
                    ui.close();
                }
            }
        });
    });
    if ui
        .button(tr!("+ Mientras una aplicación esté abierta"))
        .clicked()
    {
        add(
            app,
            RecordingRule {
                name: tr!("Mientras esté abierta").into(),
                conditions: vec![Condition::AppRunning {
                    exe: "Discord.exe".into(),
                }],
                ..RecordingRule::default()
            },
        );
    }
    if ui.button(tr!("+ Cuando yo hable")).clicked() {
        match channel_for_role(app.graph(), InputRole::Microphone) {
            Some(mic) => add(
                app,
                RecordingRule {
                    name: tr!("Notas de voz").into(),
                    conditions: vec![Condition::Voice {
                        channel: mic.clone(),
                        detect: Detection {
                            min_active_s: 1.0,
                            ..Detection::default()
                        },
                    }],
                    tracks: TrackSelection::Channels(vec![mic]),
                    pre_s: 3.0,
                    silence_s: 30.0,
                    ..RecordingRule::default()
                },
            ),
            None => app.toast(tr!("Este perfil no tiene ningún canal de micrófono."), true),
        }
    }
    if ui.button(tr!("+ Regla vacía")).clicked() {
        add(
            app,
            RecordingRule {
                name: tr!("Regla nueva").into(),
                ..RecordingRule::default()
            },
        );
    }
}

fn rule_card(app: &mut AudioFlowApp, ui: &mut Ui, id: u32) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some(pos) = app.cfg.recording.rules.iter().position(|r| r.id == id) else {
        return;
    };
    let mut r = app.cfg.recording.rules[pos].clone();
    let before = r.clone();
    let st = app
        .recording
        .status
        .rules
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .unwrap_or_default();
    let open = app.recording.rules.open == Some(id);
    let mut duplicate = false;
    let mut delete = false;
    ui.horizontal(|ui| {
        let mut on = r.enabled;
        if ui
            .checkbox(&mut on, "")
            .on_hover_text(tr!("Activar o desactivar esta regla"))
            .changed()
        {
            if on && !app.cfg.recording.notice_accepted {
                app.recording.consent = Some(Consent::Rule(id));
            } else {
                r.enabled = on;
            }
        }
        if open {
            ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(260.0));
        } else {
            ui.label(RichText::new(&r.name).size(15.0).strong());
        }
        state_chip(app, ui, st.state);
        if st.state == RuleState::Stopped
            && ui
                .small_button(tr!("Volver a permitir"))
                .on_hover_text(tr!("La detuviste: espera a que acabe la actividad actual. Púlsalo para que pueda empezar ya."))
                .clicked()
        {
            app.recording.rearm(id);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("⋯", |ui| {
                if ui.button(tr!("Duplicar")).clicked() {
                    duplicate = true;
                    ui.close();
                }
                if ui.button(tr!("Borrar…")).clicked() {
                    app.recording.rules.confirm_delete = Some(id);
                    ui.close();
                }
            });
            if ui.button(if open { tr!("Cerrar") } else { tr!("Editar") }).clicked() {
                app.recording.rules.open = (!open).then_some(id);
            }
        });
    });
    ui.label(describe(&r));
    let bus: Vec<u32> = bus_channels(app).iter().map(|i| i.0).collect();
    let plan = plan_rule(&r, app.graph(), &bus, &app.endpoints);
    let lost = resolve(&r.tracks, app.graph(), &bus).1;
    if !plan.missing.is_empty() && !r.conditions.is_empty() {
        ui.colored_label(
            pal.danger,
            trf!(
                "No puede funcionar en este perfil: falta {}.",
                plan.missing.join(", ")
            ),
        );
    } else if !lost.is_empty() {
        ui.colored_label(
            pal.warn,
            trf!("No se grabará {}: no está en este perfil.", lost.join(", ")),
        );
    }
    if app.recording.rules.confirm_delete == Some(id) {
        ui.horizontal(|ui| {
            ui.colored_label(
                pal.danger,
                tr!("¿Borrar esta regla? Sus grabaciones se conservan."),
            );
            if ui.button(tr!("Sí, borrar")).clicked() {
                delete = true;
            }
            if ui.button(tr!("Cancelar")).clicked() {
                app.recording.rules.confirm_delete = None;
            }
        });
    }
    if open {
        ui.separator();
        editor(app, ui, &mut r, st.level_db);
    }
    r.sanitize();
    if delete {
        app.cfg.recording.rules.remove(pos);
        app.recording.rules.confirm_delete = None;
    } else {
        app.cfg.recording.rules[pos] = r.clone();
        if duplicate {
            r.name = trf!("{} (copia)", r.name);
            add(app, r.clone());
        }
    }
    if delete || r != before {
        app.recording.touch();
        app.mark_dirty();
    }
}

fn secs(ui: &mut Ui, label: &str, v: &mut f32, max: f32, help: &str) {
    ui.label(label);
    ui.add(
        egui::Slider::new(v, 0.0..=max)
            .logarithmic(true)
            .smallest_positive(0.5)
            .custom_formatter(|v, _| {
                if v <= 0.0 {
                    "no".into()
                } else {
                    duration(v as f32)
                }
            }),
    )
    .on_hover_text(help);
    ui.end_row();
}

fn channel_combo(app: &AudioFlowApp, ui: &mut Ui, salt: usize, c: &mut ChannelRef) {
    let found = c.resolve(app.graph()).map(ChannelRef::of);
    let text = match &found {
        Some(f) => f.name.clone(),
        None => format!("⚠ {}", c.name),
    };
    egui::ComboBox::from_id_salt(("rule-channel", salt))
        .selected_text(text)
        .show_ui(ui, |ui| {
            for i in &app.graph().inputs {
                let me = ChannelRef::of(i);
                if ui
                    .selectable_label(found.as_ref() == Some(&me), &i.name)
                    .clicked()
                {
                    *c = me;
                }
            }
        });
    // Follow renames.
    if let Some(f) = found.filter(|f| f.id == c.id) {
        *c = f;
    }
}

fn level_bar(app: &AudioFlowApp, ui: &mut Ui, db: f32, d: &Detection) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(260.0, 12.0), egui::Sense::hover());
    let x = |v: f32| rect.left() + ((v + 80.0) / 80.0).clamp(0.0, 1.0) * rect.width();
    let p = ui.painter();
    p.rect_filled(rect, 3, pal.card_hi);
    let mut fill = rect;
    fill.set_right(x(db));
    let col = if db >= d.threshold_db {
        pal.ok
    } else {
        pal.text_dim
    };
    p.rect_filled(fill, 3, col);
    for (v, w) in [(d.threshold_db, 2.0), (d.exit_db, 1.0)] {
        p.vline(x(v), rect.y_range(), egui::Stroke::new(w, pal.warn));
    }
    r.on_hover_text(trf!(
        "Nivel ahora: {db:.0} dBFS. La línea gruesa es el nivel para empezar; la fina, el del silencio."
    ));
}

fn detection(
    app: &AudioFlowApp,
    ui: &mut Ui,
    salt: usize,
    d: &mut Detection,
    voice: bool,
    db: f32,
) {
    egui::Grid::new(("rule-detect", salt))
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            ui.label(tr!("Nivel ahora"));
            level_bar(app, ui, db, d);
            ui.end_row();
            ui.label(tr!("Suena a partir de"));
            ui.add(
                egui::Slider::new(&mut d.threshold_db, -80.0..=0.0)
                    .suffix(" dBFS")
                    .fixed_decimals(0),
            )
            .on_hover_text(tr!("Súbelo si empieza con ruidos de fondo; bájalo si no detecta voces flojas."));
            ui.end_row();
            secs(ui, tr!("Durante más de"), &mut d.min_active_s, 30.0, tr!("Un sonido más corto, como una notificación, no empieza la grabación."));
            ui.label(tr!("Sensibilidad"));
            ui.add(egui::Slider::new(&mut d.sensitivity, 0.0..=1.0).show_value(false))
                .on_hover_text(if voice {
                    tr!("Baja: tiene que estar muy claro que es una voz. Alta: basta con que lo parezca.")
                } else {
                    tr!("Baja: tiene que sonar de seguido. Alta: admite pausas entre palabras.")
                });
            ui.end_row();
            ui.label(tr!("Es silencio por debajo de"));
            let max = d.threshold_db;
            ui.add(
                egui::Slider::new(&mut d.exit_db, -90.0..=max)
                    .suffix(" dBFS")
                    .fixed_decimals(0),
            );
            ui.end_row();
        });
}

fn condition(app: &mut AudioFlowApp, ui: &mut Ui, i: usize, c: &mut Condition, db: f32) {
    match c {
        Condition::AppRunning { exe } => {
            ui.horizontal(|ui| {
                ui.label(tr!("Está abierto el programa"));
                ui.add(
                    egui::TextEdit::singleline(exe)
                        .hint_text(tr!("Programa.exe"))
                        .desired_width(160.0),
                );
                ui.menu_button(tr!("Elegir"), |ui| {
                    app.sessions.refresh_audio_apps(app.backend.is_simulated());
                    let mut list: Vec<(String, String)> = KNOWN_APPS
                        .iter()
                        .map(|(n, e)| (n.to_string(), e.to_string()))
                        .collect();
                    for a in app.sessions.audio_apps() {
                        if !list.iter().any(|(_, e)| e.eq_ignore_ascii_case(&a.exe)) {
                            list.push((a.label.clone(), a.exe.clone()));
                        }
                    }
                    for (n, e) in list {
                        if ui.button(n).clicked() {
                            *exe = e;
                            ui.close();
                        }
                    }
                });
            });
            ui.label(RichText::new(tr!("Cuenta que esté abierto, aunque nadie hable: seguirá grabando hasta que lo cierres.")).weak().small());
        }
        Condition::Audio { channel, detect } => {
            ui.horizontal(|ui| {
                ui.label(tr!("Suena el canal"));
                channel_combo(app, ui, i, channel);
            });
            ui.label(RichText::new(tr!("Cualquier sonido cuenta: una notificación larga también, y una llamada en la que nadie habla no se nota. Discord no ofrece a otros programas saber si estás en un canal de voz.")).weak().small());
            detection(app, ui, i, detect, false, db);
        }
        Condition::Voice { channel, detect } => {
            ui.horizontal(|ui| {
                ui.label(tr!("Se oye una voz en el canal"));
                channel_combo(app, ui, i, channel);
            });
            ui.label(RichText::new(tr!("Distingue voces de otros sonidos en este equipo. Una voz en un vídeo o un juego también cuenta.")).weak().small());
            detection(app, ui, i, detect, true, db);
        }
        Condition::Device { endpoint } => {
            ui.horizontal(|ui| {
                ui.label(tr!("Está conectado"));
                egui::ComboBox::from_id_salt(("rule-device", i))
                    .width(260.0)
                    .truncate()
                    .selected_text(if endpoint.name.is_empty() {
                        tr!("Elige un dispositivo")
                    } else {
                        endpoint.name.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for e in app.endpoints.iter().filter(|e| e.is_active()) {
                            if ui.selectable_label(e.id == endpoint.id, &e.name).clicked() {
                                *endpoint = super::endpoint_ref(e);
                            }
                        }
                    });
            });
        }
    }
}

fn editor(app: &mut AudioFlowApp, ui: &mut Ui, r: &mut RecordingRule, db: f32) {
    ui.label(RichText::new(tr!("Cuándo")).strong());
    if r.conditions.len() > 1 {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut r.logic, Logic::All, tr!("Se cumple todo"));
            ui.selectable_value(&mut r.logic, Logic::Any, tr!("Se cumple algo"));
        });
    }
    let mut remove = None;
    for (i, c) in r.conditions.iter_mut().enumerate() {
        ui.push_id(("cond", i), |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| condition(app, ui, i, c, db));
                    if ui
                        .small_button("✕")
                        .on_hover_text(tr!("Quitar condición"))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
        });
    }
    if let Some(i) = remove {
        r.conditions.remove(i);
    }
    ui.menu_button(tr!("+ Añadir condición"), |ui| {
        let first = app
            .graph()
            .inputs
            .first()
            .map(ChannelRef::of)
            .unwrap_or_default();
        let detect = Detection::default();
        for (label, c) in [
            (
                tr!("Suena un canal"),
                Condition::Audio {
                    channel: first.clone(),
                    detect,
                },
            ),
            (
                tr!("Se oye una voz en un canal"),
                Condition::Voice {
                    channel: first.clone(),
                    detect,
                },
            ),
            (
                tr!("Un programa está abierto"),
                Condition::AppRunning { exe: String::new() },
            ),
            (
                tr!("Un dispositivo está conectado"),
                Condition::Device {
                    endpoint: EndpointRef {
                        id: String::new(),
                        name: String::new(),
                    },
                },
            ),
        ] {
            if ui.button(label).clicked() {
                r.conditions.push(c);
                ui.close();
            }
        }
    });
    ui.add_space(6.0);
    ui.label(RichText::new(tr!("Qué se guarda")).strong());
    tracks_editor(app, ui, r.id, &mut r.tracks);
    format_editor(ui, &mut r.format);
    ui.add_space(6.0);
    ui.label(RichText::new(tr!("Principio y final")).strong());
    let id = r.id;
    egui::Grid::new(("rule-times", id))
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            secs(ui, tr!("Incluir lo anterior"), &mut r.pre_s, MAX_PRE_S, tr!("Segundos que se añaden de antes de que empezara la actividad. Mientras la regla está activa, ese audio se guarda en la memoria del equipo."));
            secs(ui, tr!("Terminar tras un silencio de"), &mut r.silence_s, 3600.0, tr!("Solo cuenta el silencio de los canales de «Cuándo»."));
            secs(ui, tr!("Dejar fuera los silencios de más de"), &mut r.pause_after_s, 600.0, tr!("Pone la grabación en pausa mientras tanto y la reanuda en la misma sesión, con un marcador en la unión."));
            secs(ui, tr!("Seguir grabando después"), &mut r.post_s, 600.0, tr!("Margen que se añade cuando la regla deja de cumplirse."));
            secs(ui, tr!("Descartar si dura menos de"), &mut r.min_session_s, 600.0, tr!("Borra las grabaciones que empezaron sin querer. No cuentan los segundos anteriores."));
            ui.label(tr!("Dividir cada"));
            ui.add(
                egui::Slider::new(&mut r.max_session_min, 1.0..=MAX_SESSION_MIN)
                    .logarithmic(true)
                    .custom_formatter(|v, _| duration(v as f32 * 60.0)),
            )
            .on_hover_text(tr!("Las sesiones largas continúan en otra sin perder ni un instante."));
            ui.end_row();
        });
    let bus: Vec<u32> = bus_channels(app).iter().map(|i| i.0).collect();
    let n = resolve(&r.tracks, app.graph(), &bus).0.len();
    if r.pre_s > 0.0 && n > 0 {
        let bytes = f64::from(r.pre_s) * f64::from(app.cfg.engine.sample_rate) * 4.0 * n as f64;
        ui.label(
            RichText::new(trf!(
                "Mientras esté activa, mantiene en memoria los últimos {} de {n} canales ({}).",
                duration(r.pre_s),
                size(bytes as u64)
            ))
            .weak()
            .small(),
        );
    }
}

/// «Canales con el botón R» or an explicit list.
pub fn tracks_editor(
    app: &AudioFlowApp,
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    sel: &mut TrackSelection,
) {
    let bus = bus_channels(app);
    ui.push_id(salt, |ui| {
        let mut all = *sel == TrackSelection::RecordBus;
        if ui
            .checkbox(&mut all, tr!("Los canales con el botón R del mezclador"))
            .changed()
        {
            *sel = if all {
                TrackSelection::RecordBus
            } else {
                let g = app.graph();
                TrackSelection::Channels(
                    bus.iter()
                        .filter_map(|id: &NodeId| g.input(*id).map(ChannelRef::of))
                        .collect(),
                )
            };
        }
        let TrackSelection::Channels(list) = sel else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            for i in &app.graph().inputs {
                let me = ChannelRef::of(i);
                let pos = list
                    .iter()
                    .position(|c| c.resolve(app.graph()).is_some_and(|x| x.id == i.id));
                let mut on = pos.is_some();
                if ui.checkbox(&mut on, &i.name).changed() {
                    match pos {
                        Some(p) => {
                            list.remove(p);
                        }
                        None => list.push(me),
                    }
                }
            }
            let g = app.graph();
            list.retain(|c| {
                if c.resolve(g).is_some() {
                    return true;
                }
                let mut on = true;
                ui.checkbox(&mut on, trf!("⚠ {} (no está en este perfil)", c.name));
                on
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use audioflow_config::TrackFormat;

    #[test]
    fn rules_are_resolved_and_explained() {
        let g = Graph::default_layout();
        let chat = channel_for_role(&g, InputRole::Chat).expect("chat");
        let mic = channel_for_role(&g, InputRole::Microphone).expect("mic");
        let r = RecordingRule::conversation(chat.clone(), mic.clone());
        assert_eq!(
            describe(&r),
            "Si suena «Chat de voz» más de 2 s, graba «Chat de voz» y «Micrófono» en pistas separadas, con los 10 s anteriores. Termina tras 5 min de silencio."
        );
        let p = plan_rule(&r, &g, &[], &[]);
        assert_eq!(p.channels, [Some(chat.id)]);
        assert_eq!(p.tracks, [chat.id, mic.id]);
        assert!(p.missing.is_empty());

        // Another profile: found by name, or reported by name.
        let mut other = Graph::default();
        let _ = other.add_input(Input::default());
        let id = other
            .add_input(Input {
                name: "Micrófono".into(),
                ..Input::default()
            })
            .expect("mic");
        let p = plan_rule(&r, &other, &[], &[]);
        assert_eq!(p.missing, ["Chat de voz"]);
        assert_eq!(p.tracks, [id.0]);

        // Nothing in R and a device that is not there.
        let r = RecordingRule {
            conditions: vec![Condition::Device {
                endpoint: EndpointRef {
                    id: "x".into(),
                    name: "Interfaz".into(),
                },
            }],
            format: TrackFormat {
                separate: false,
                mixed: true,
                stereo: true,
            },
            ..RecordingRule::default()
        };
        let p = plan_rule(&r, &g, &[], &[]);
        assert!(p.devices == [false] && !p.missing.is_empty());
        assert_eq!(
            describe(&r),
            "Si «Interfaz» está conectado, graba los canales con el botón R en una sola mezcla. Termina cuando deja de cumplirse."
        );
    }
}
