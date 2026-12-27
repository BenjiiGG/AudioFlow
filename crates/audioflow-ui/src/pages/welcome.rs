//! First-run assistant: what the program does, what it will be used for, which
//! devices and who hears what. Nothing changes until the last step, it can be
//! skipped and opened again from Home or Settings.

use audioflow_config::{Language, Profile, Template};
use audioflow_engine::Direction;
use audioflow_i18n::{tr, trf};
use audioflow_routing::{BusRole, EndpointRef, Graph, InputRole, InputSource, NodeId};
use egui::{RichText, Ui};

use super::endpoint_combo;
use crate::app::{AudioFlowApp, Page};
use crate::theme::{palette, rgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    #[default]
    Hello,
    Use,
    Devices,
    Routes,
    Done,
}

const STEPS: [Step; 5] = [
    Step::Hello,
    Step::Use,
    Step::Devices,
    Step::Routes,
    Step::Done,
];

#[derive(Default)]
pub struct Welcome {
    step: Step,
    template: Template,
    /// The profile being prepared; not in use until the end.
    draft: Option<Profile>,
    /// End of a virtual cable other applications read as a microphone.
    cable: Option<EndpointRef>,
}

/// Programs offered even when they are not running.
const KNOWN: [(InputRole, &str, &str); 8] = [
    (InputRole::Chat, "Discord.exe", "Discord"),
    (InputRole::Chat, "ms-teams.exe", "Microsoft Teams"),
    (InputRole::Chat, "Zoom.exe", "Zoom"),
    (InputRole::Music, "Spotify.exe", "Spotify"),
    (InputRole::Browser, "chrome.exe", "Google Chrome"),
    (InputRole::Browser, "msedge.exe", "Microsoft Edge"),
    (InputRole::Browser, "firefox.exe", "Firefox"),
    (InputRole::Music, "vlc.exe", "VLC"),
];

pub fn open(app: &mut AudioFlowApp) {
    app.welcome = Some(Welcome::default());
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some(mut w) = app.welcome.take() else {
        return;
    };
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let at = STEPS.iter().position(|s| *s == w.step).unwrap_or(0);
    let mut go = None;
    let mut skip = false;
    let mut finish = false;
    egui::Panel::bottom("welcome-buttons")
        .frame(egui::Frame::new().fill(pal.panel).inner_margin(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if at > 0 && ui.button(tr!("← Atrás")).clicked() {
                    go = Some(at - 1);
                }
                let (text, last) = match w.step {
                    Step::Hello => (tr!("Empezar"), false),
                    Step::Done => (tr!("Crear mi perfil"), true),
                    _ => (tr!("Siguiente"), false),
                };
                let next = super::main_button(text, pal.accent);
                if ui.add(next).clicked() {
                    if last {
                        finish = true;
                    } else {
                        go = Some(at + 1);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    skip = ui
                        .button(tr!("Saltar"))
                        .on_hover_text(tr!("No se cambia nada. Puedes volver a abrir el asistente desde Inicio o Ajustes."))
                        .clicked();
                    ui.label(RichText::new(trf!("Paso {} de {}", at + 1, STEPS.len())).weak());
                });
            });
        });
    egui::ScrollArea::vertical()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_max_width(860.0);
            match w.step {
                Step::Hello => hello(app, ui),
                Step::Use => usage(app, ui, &mut w),
                Step::Devices => devices(app, ui, &mut w),
                Step::Routes => routes(app, ui, &mut w),
                Step::Done => done(app, ui, &w),
            }
        });
    if let Some(i) = go {
        w.step = STEPS[i];
        if w.draft.is_none() {
            w.draft = Some(prepare(w.template));
        }
    }
    if finish {
        apply(app, w);
    } else if skip {
        app.cfg.ui.setup_completed = true;
        app.mark_dirty();
    } else {
        app.welcome = Some(w);
    }
}

fn prepare(t: Template) -> Profile {
    t.profile()
}

fn hello(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(
        ui,
        tr!("Te damos la bienvenida a AudioFlow"),
        tr!("Un mezclador para el audio de Windows: junta tu micrófono, tus aplicaciones y tus sonidos, y decide a dónde va cada cosa."),
    );
    let mut l = app.cfg.ui.language;
    ui.horizontal(|ui| {
        ui.label("Idioma · Language");
        language_picker(ui, &mut l);
    });
    if l != app.cfg.ui.language {
        app.cfg.ui.language = l;
        app.mark_dirty();
    }
    ui.add_space(10.0);
    let cards = [
        ("🔊", tr!("Lo que oyes tú"), tr!("Los canales que envíes a tus auriculares o altavoces. Tu propio micrófono no se incluye: te oirías con eco.")),
        ("📢", tr!("Lo que oyen otras aplicaciones"), tr!("Solo lo que envíes al micrófono virtual, y solo si eliges un cable. Sin cable no sale nada.")),
        ("⏺", tr!("Lo que se graba"), tr!("Nada, hasta que pulses grabar o actives una regla. Todo se queda en este equipo.")),
    ];
    ui.columns(3, |cols| {
        for (ui, (icon, title, text)) in cols.iter_mut().zip(cards) {
            super::card(ui, pal.card, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(120.0);
                // Not `Ui::columns`' justified text.
                ui.vertical(|ui| {
                    ui.label(RichText::new(icon).size(22.0).color(pal.accent));
                    ui.label(RichText::new(title).size(15.0).strong());
                    ui.label(text);
                });
            });
        }
    });
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr!(
            "AudioFlow funciona sin cuenta y sin conexión. No envía datos de uso a nadie."
        ))
        .weak(),
    );
}

pub fn language_picker(ui: &mut Ui, l: &mut Language) {
    for (v, name) in [
        (Language::Auto, tr!("La de Windows")),
        (Language::Spanish, "Español"),
        (Language::English, "English"),
    ] {
        ui.selectable_value(l, v, name);
    }
}

fn usage(app: &mut AudioFlowApp, ui: &mut Ui, w: &mut Welcome) {
    super::heading(
        ui,
        tr!("¿Para qué lo vas a usar?"),
        tr!("Es solo un punto de partida: después puedes cambiarlo todo y tener varios perfiles."),
    );
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    for pair in Template::ALL.chunks(2) {
        ui.columns(2, |cols| {
            for (ui, t) in cols.iter_mut().zip(pair) {
                let sel = w.template == *t;
                let r = ui
                    .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                        let hover = ui.response().hovered() || ui.response().has_focus();
                        egui::Frame::new()
                            .fill(if hover { pal.card_hi } else { pal.card })
                            .stroke(egui::Stroke::new(
                                2.0,
                                if sel { pal.accent } else { pal.card },
                            ))
                            .corner_radius(10)
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let title = format!("{}  {}", t.icon(), t.label());
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(title).size(15.0).strong());
                                    ui.label(RichText::new(t.about()).weak());
                                });
                            });
                    })
                    .response;
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, t.label())
                });
                if r.clicked() && !sel {
                    w.template = *t;
                    w.draft = Some(prepare(*t));
                    w.cable = None;
                }
            }
        });
    }
}

fn devices(app: &mut AudioFlowApp, ui: &mut Ui, w: &mut Welcome) {
    super::heading(
        ui,
        tr!("Tus dispositivos"),
        tr!("Puedes dejar cualquiera sin elegir y hacerlo más tarde en el mezclador."),
    );
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some(p) = w.draft.as_mut() else { return };
    let g = &mut p.graph;
    if let Some(i) = g
        .inputs
        .iter_mut()
        .find(|i| i.role == InputRole::Microphone)
    {
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("🎤  Tu micrófono")).size(15.0).strong());
            let cur = i.source.endpoint().cloned();
            if let Some(new) = endpoint_combo(
                app,
                ui,
                "welcome-mic",
                Direction::Capture,
                cur.as_ref(),
                420.0,
                tr!("Más tarde"),
            ) {
                i.source = new.map_or(InputSource::None, |endpoint| InputSource::Capture {
                    endpoint,
                });
            }
        });
        ui.add_space(6.0);
    }
    if let Some(b) = g.buses.iter_mut().find(|b| b.role == BusRole::Monitor) {
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(tr!("🔊  Dónde quieres oírlo"))
                    .size(15.0)
                    .strong(),
            );
            if let Some(new) = endpoint_combo(
                app,
                ui,
                "welcome-out",
                Direction::Render,
                b.output.endpoint.as_ref(),
                420.0,
                tr!("Más tarde"),
            ) {
                b.output.endpoint = new;
            }
            ui.label(
                RichText::new(tr!(
                    "Mejor unos auriculares: con altavoces, tu micrófono recoge lo que suena."
                ))
                .weak(),
            );
        });
        ui.add_space(6.0);
    }
    if g.buses.iter().any(|b| b.role == BusRole::VirtualMic) {
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            cable(app, ui, &mut w.cable);
        });
        for b in &mut g.buses {
            if b.role == BusRole::VirtualMic {
                b.output.endpoint = w.cable.clone();
            }
        }
        ui.add_space(6.0);
    }
    apps(app, ui, g);
}

/// Which virtual cable carries the sound to other applications.
fn cable(app: &AudioFlowApp, ui: &mut Ui, chosen: &mut Option<EndpointRef>) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    ui.label(
        RichText::new(tr!("📢  Micrófono virtual (opcional)"))
            .size(15.0)
            .strong(),
    );
    ui.label(tr!("Para que Discord, OBS o Zoom reciban tu voz ya mezclada hace falta un «cable virtual»: un dispositivo que las aplicaciones ven como un micrófono."));
    let pairs = app
        .with_engine(|e| e.cable_pairs().to_vec())
        .unwrap_or_default();
    let ends: Vec<_> = pairs
        .iter()
        .filter_map(|p| Some((app.endpoint(&p.render_id)?, app.endpoint(&p.capture_id)?)))
        .filter(|(r, _)| r.is_active())
        .collect();
    if ends.is_empty() {
        ui.colored_label(pal.warn, tr!("No hay ningún cable virtual en este equipo."));
        ui.label(RichText::new(tr!("Al terminar, en «Dispositivos → Cables virtuales» verás cuáles hay y cómo instalarlos.")).weak());
        return;
    }
    let now = chosen
        .as_ref()
        .map_or(tr!("No enviar nada a otras aplicaciones").to_owned(), |c| {
            c.name.clone()
        });
    egui::ComboBox::from_id_salt("welcome-cable")
        .width(420.0)
        .truncate()
        .selected_text(now)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(chosen.is_none(), tr!("No enviar nada a otras aplicaciones"))
                .clicked()
            {
                *chosen = None;
            }
            for (r, _) in &ends {
                let sel = chosen.as_ref().is_some_and(|c| c.id == r.id);
                if ui.selectable_label(sel, app.endpoint_label(r)).clicked() {
                    *chosen = Some(super::endpoint_ref(r));
                }
            }
        });
    if let Some((_, c)) = chosen
        .as_ref()
        .and_then(|c| ends.iter().find(|(r, _)| r.id == c.id))
    {
        ui.label(
            RichText::new(trf!(
                "En la otra aplicación, elige como micrófono «{}».",
                c.name
            ))
            .color(pal.accent),
        );
    }
}

/// Applications to copy into a channel of their own.
fn apps(app: &mut AudioFlowApp, ui: &mut Ui, g: &mut Graph) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let roles = [InputRole::Chat, InputRole::Music, InputRole::Browser];
    if !g.inputs.iter().any(|i| roles.contains(&i.role)) {
        return;
    }
    app.sessions.refresh_audio_apps(app.backend.is_simulated());
    let running = app.sessions.audio_apps().to_vec();
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(tr!("🖥  Tus aplicaciones (opcional)"))
                .size(15.0)
                .strong(),
        );
        ui.label(tr!("AudioFlow copia su sonido a un canal, para grabarlo o enviarlo aparte. La aplicación sigue sonando como siempre."));
        egui::Grid::new("welcome-apps")
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for i in g.inputs.iter_mut().filter(|i| roles.contains(&i.role)) {
                    ui.label(&i.name);
                    let now = match &i.source {
                        InputSource::Application { label, .. } => label.clone(),
                        _ => tr!("Más tarde").to_owned(),
                    };
                    egui::ComboBox::from_id_salt(("welcome-app", i.id))
                        .width(300.0)
                        .selected_text(now)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(i.source == InputSource::None, tr!("Más tarde"))
                                .clicked()
                            {
                                i.source = InputSource::None;
                            }
                            let known = KNOWN
                                .iter()
                                .filter(|k| k.0 == i.role)
                                .map(|k| (k.1.to_owned(), k.2.to_owned()));
                            let others = running
                                .iter()
                                .filter(|a| !KNOWN.iter().any(|k| k.1.eq_ignore_ascii_case(&a.exe)))
                                .map(|a| (a.exe.clone(), a.label.clone()));
                            for (exe, label) in known.chain(others) {
                                let sel = i
                                    .source
                                    .application()
                                    .is_some_and(|a| a.eq_ignore_ascii_case(&exe));
                                if ui.selectable_label(sel, &label).clicked() {
                                    i.source = InputSource::Application {
                                        process_name: exe,
                                        label,
                                    };
                                }
                            }
                        });
                    ui.end_row();
                }
            });
    });
    // A copied application already sounds by itself: twice would be an echo.
    let monitors: Vec<NodeId> = with_role(g, BusRole::Monitor);
    let copied: Vec<(NodeId, bool)> = g
        .inputs
        .iter()
        .filter(|i| roles.contains(&i.role))
        .map(|i| (i.id, i.source.application().is_some()))
        .collect();
    for (id, copied) in copied {
        for m in &monitors {
            if copied {
                g.disconnect(id, *m);
            }
        }
    }
}

fn with_role(g: &Graph, role: BusRole) -> Vec<NodeId> {
    g.buses
        .iter()
        .filter(|b| b.role == role)
        .map(|b| b.id)
        .collect()
}

fn destination(role: BusRole) -> (&'static str, &'static str) {
    match role {
        BusRole::Monitor => (
            tr!("Lo oyes tú"),
            tr!("Sale por tus auriculares o altavoces."),
        ),
        BusRole::VirtualMic => (
            tr!("Lo oyen otras aplicaciones"),
            tr!("Sale por el micrófono virtual hacia Discord, Zoom…"),
        ),
        BusRole::Stream => (
            tr!("Va al directo"),
            tr!("Mezcla aparte para OBS. Necesita su propio cable, que se elige en el mezclador."),
        ),
        BusRole::Record => (
            tr!("Se graba"),
            tr!("Entra en las grabaciones que hagas a mano. Marcarlo no empieza a grabar."),
        ),
        BusRole::Aux => (tr!("Otro destino"), ""),
    }
}

/// Why a route may be a bad idea; it is still the user's choice.
fn caution(i: InputRole, to: BusRole) -> Option<&'static str> {
    match (i, to) {
        (InputRole::Microphone, BusRole::Monitor) => {
            Some(tr!("Te oirás a ti con un poco de retraso."))
        }
        (InputRole::Chat, BusRole::VirtualMic) => Some(tr!(
            "Las personas con las que hablas se oirían a sí mismas con eco."
        )),
        (InputRole::System | InputRole::Browser, BusRole::VirtualMic) => Some(tr!(
            "Otras personas oirían también avisos y pestañas del navegador."
        )),
        (InputRole::Chat, BusRole::Stream) => Some(tr!(
            "Pide permiso: la voz de otras personas saldría en el directo."
        )),
        (InputRole::Chat, BusRole::Record) => Some(tr!(
            "Avisa a los demás: en muchos países hace falta su permiso para grabar."
        )),
        _ => None,
    }
}

fn routes(app: &mut AudioFlowApp, ui: &mut Ui, w: &mut Welcome) {
    super::heading(
        ui,
        tr!("¿Quién oye qué?"),
        tr!("Marca a dónde va cada canal. Es lo mismo que los botones de letra del mezclador."),
    );
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some(p) = w.draft.as_mut() else { return };
    let g = &mut p.graph;
    let buses: Vec<_> = g
        .buses
        .iter()
        .map(|b| {
            (
                b.id,
                b.role,
                b.name.clone(),
                b.color,
                b.output.endpoint.is_some(),
            )
        })
        .collect();
    let inputs: Vec<_> = g
        .inputs
        .iter()
        .map(|i| {
            (
                i.id,
                i.role,
                format!("{}  {}", crate::widgets::safe_icon(&i.icon), i.name),
            )
        })
        .collect();
    let twice = buses.iter().filter(|b| b.1 == BusRole::Monitor).count() > 1;
    let mut notes: Vec<&'static str> = Vec::new();
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new("welcome-routes")
            .striped(true)
            .spacing([18.0, 8.0])
            .show(ui, |ui| {
                ui.label("");
                for (_, role, name, color, _) in &buses {
                    let (title, help) = destination(*role);
                    ui.vertical(|ui| {
                        ui.set_width(124.0);
                        ui.label(RichText::new(title).strong().color(rgb(*color)))
                            .on_hover_text(help);
                        if twice {
                            ui.label(RichText::new(name).small().weak());
                        }
                    });
                }
                ui.end_row();
                for (id, role, name) in &inputs {
                    ui.label(name);
                    for (bus, to, ..) in &buses {
                        let mut on = g.is_routed(*id, *bus);
                        let warn = caution(*role, *to);
                        let r = ui.checkbox(&mut on, if warn.is_some() { "⚠" } else { "" });
                        let r = match warn {
                            Some(t) => r.on_hover_text(t),
                            None => r,
                        };
                        if r.changed() {
                            if on {
                                let _ = g.connect(*id, *bus);
                            } else {
                                g.disconnect(*id, *bus);
                            }
                        }
                        if let Some(t) = warn.filter(|t| on && !notes.contains(t)) {
                            notes.push(t);
                        }
                    }
                    ui.end_row();
                }
            });
    });
    ui.add_space(6.0);
    for n in notes {
        ui.colored_label(pal.warn, format!("⚠ {n}"));
    }
    for (_, role, _, _, device) in &buses {
        if !device && matches!(role, BusRole::VirtualMic | BusRole::Stream) {
            let title = destination(*role).0;
            ui.label(
                RichText::new(trf!(
                    "«{title}» no tiene dispositivo todavía: por ahora no sale nada."
                ))
                .weak(),
            );
        }
    }
}

fn done(app: &mut AudioFlowApp, ui: &mut Ui, w: &Welcome) {
    super::heading(
        ui,
        tr!("Así quedará"),
        tr!("Se crea un perfil nuevo y se empieza a usar. Los que ya tengas no cambian."),
    );
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some(p) = &w.draft else { return };
    let g = &p.graph;
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(&p.name).size(17.0).strong());
        egui::Grid::new("welcome-summary")
            .spacing([18.0, 8.0])
            .show(ui, |ui| {
                for b in &g.buses {
                    let list: Vec<&str> = g
                        .inputs
                        .iter()
                        .filter(|i| g.is_routed(i.id, b.id))
                        .map(|i| i.name.as_str())
                        .collect();
                    ui.label(
                        RichText::new(destination(b.role).0)
                            .strong()
                            .color(rgb(b.color)),
                    );
                    ui.label(if list.is_empty() {
                        tr!("Nada").to_owned()
                    } else {
                        list.join(", ")
                    });
                    ui.label(
                        RichText::new(match (&b.output.endpoint, b.role) {
                            (_, BusRole::Record) => tr!("solo cuando grabes").to_owned(),
                            (Some(e), _) => e.name.clone(),
                            (None, _) => tr!("sin dispositivo").to_owned(),
                        })
                        .weak(),
                    );
                    ui.end_row();
                }
            });
    });
    ui.add_space(8.0);
    ui.label(tr!("Después puedes:"));
    for t in [
        tr!("• Mover los volúmenes y elegir más fuentes en «Mezclador»."),
        tr!("• Limpiar tu voz en «Filtros»."),
        tr!("• Grabar o crear reglas de grabación en «Grabaciones»."),
        tr!("• Cortar todo lo que sale hacia otras aplicaciones con el botón rojo «PÁNICO»."),
    ] {
        ui.label(t);
    }
}

/// Whether the only profile is still the one AudioFlow starts with.
fn untouched(app: &AudioFlowApp) -> bool {
    let [p] = app.cfg.profiles.as_slice() else {
        return false;
    };
    let mut g = p.graph.clone();
    for i in &mut g.inputs {
        if i.role == InputRole::Soundboard {
            i.source = InputSource::None;
        }
    }
    g == Graph::default_layout()
}

fn apply(app: &mut AudioFlowApp, w: Welcome) {
    if let Some(mut p) = w.draft {
        if untouched(app) {
            app.cfg.profiles.clear();
        }
        p.name = super::profiles::free_name(&app.cfg.profiles, &p.name);
        app.cfg.profiles.push(p);
        app.cfg.active_profile = app.cfg.profiles.len() - 1;
        app.assign_internal_sources();
        app.structural();
        app.page = Page::Mixer;
    }
    app.cfg.ui.setup_completed = true;
    app.mark_dirty();
}

/// States worth a screenshot.
#[cfg(debug_assertions)]
pub fn scenes() -> Vec<(&'static str, crate::tour::Setup)> {
    fn at(app: &mut AudioFlowApp, step: Step) {
        let mut w = Welcome {
            step,
            template: Template::Streaming,
            draft: Some(prepare(Template::Streaming)),
            cable: None,
        };
        if let Some(g) = w.draft.as_mut().map(|p| &mut p.graph) {
            let first = |d| app.active_endpoints(d).first().map(super::endpoint_ref);
            if let Some(endpoint) = first(Direction::Capture) {
                g.inputs[0].source = InputSource::Capture { endpoint };
            }
            g.buses[0].output.endpoint = first(Direction::Render);
        }
        app.welcome = Some(w);
    }
    vec![
        ("1", |a| at(a, Step::Hello)),
        ("2", |a| at(a, Step::Use)),
        ("3", |a| at(a, Step::Devices)),
        ("4", |a| at(a, Step::Routes)),
        ("5", |a| at(a, Step::Done)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changes_until_the_end_and_then_only_adds_a_profile() {
        let (mut app, _) = crate::app::tests::simulated();
        let before = app.cfg.clone();
        let mut w = Welcome {
            template: Template::Voice,
            draft: Some(prepare(Template::Voice)),
            ..Welcome::default()
        };
        let g = &mut w.draft.as_mut().expect("draft").graph;
        let cable = EndpointRef {
            id: "cable".into(),
            name: "Cable".into(),
        };
        for b in &mut g.buses {
            if b.role == BusRole::VirtualMic {
                b.output.endpoint = Some(cable.clone());
            }
        }
        assert_eq!(app.cfg, before);

        apply(&mut app, w);
        // The factory profile was untouched, so it is replaced.
        assert_eq!(app.cfg.profiles.len(), 1);
        assert!(app.cfg.ui.setup_completed);
        let g = app.cfg.graph();
        let mic = g.inputs.iter().find(|i| i.role == InputRole::Microphone);
        let sent: Vec<_> = g
            .inputs
            .iter()
            .filter(|i| {
                with_role(g, BusRole::VirtualMic)
                    .iter()
                    .any(|b| g.is_routed(i.id, *b))
            })
            .collect();
        assert_eq!(sent, mic.into_iter().collect::<Vec<_>>());

        // A second time it is added next to the others, with another name.
        app.cfg.profiles[0].graph.inputs[0].fader_db = -3.0;
        apply(
            &mut app,
            Welcome {
                draft: Some(prepare(Template::Voice)),
                ..Welcome::default()
            },
        );
        assert_eq!(app.cfg.profiles.len(), 2);
        assert_ne!(app.cfg.profiles[0].name, app.cfg.profiles[1].name);
        assert_eq!(app.cfg.profiles[0].graph.inputs[0].fader_db, -3.0);
        assert_eq!(app.cfg.active_profile, 1);
    }
}
