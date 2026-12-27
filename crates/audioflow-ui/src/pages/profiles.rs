//! Profiles: create from a template, duplicate, share and import.

use audioflow_config::share::{self, Imported, WantedKind, SHARE_EXTENSION};
use audioflow_config::{Profile, Template};
use audioflow_engine::Direction;
use audioflow_i18n::{tr, trf};
use audioflow_routing::InputSource;
use egui::{RichText, Ui};

use super::endpoint_combo;
use crate::app::AudioFlowApp;
use crate::theme::palette;

#[derive(Default)]
pub struct ProfilesState {
    name: String,
    delete: Option<usize>,
    /// Profile being shared, and whether its applications are named.
    sharing: Option<(usize, bool)>,
    import: Option<Imported>,
}

/// `name`, or `name 2`, `name 3`… if it is taken.
pub fn free_name(list: &[Profile], name: &str) -> String {
    let taken = |n: &str| list.iter().any(|p| p.name == n);
    if !taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|i| format!("{name} {i}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.label(RichText::new(tr!("Perfiles")).size(17.0).strong());
        ui.label(
            RichText::new(tr!(
                "Cada perfil guarda canales, buses, rutas, filtros y dispositivos asignados."
            ))
            .weak(),
        );
        let (mut activate, mut duplicate, mut remove) = (None, None, None);
        let n = app.cfg.profiles.len();
        let mut renamed = false;
        for (i, p) in app.cfg.profiles.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let active = i == app.cfg.active_profile;
                if ui
                    .radio(active, "")
                    .on_hover_text(tr!("Usar este perfil"))
                    .clicked()
                    && !active
                {
                    activate = Some(i);
                }
                renamed |= ui
                    .add(egui::TextEdit::singleline(&mut p.name).desired_width(200.0))
                    .changed();
                if app.profiles.delete == Some(i) {
                    ui.colored_label(pal.danger, tr!("¿Eliminar este perfil?"));
                    if ui
                        .button(RichText::new(tr!("Eliminar")).color(pal.danger))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    if ui.button(tr!("Cancelar")).clicked() {
                        app.profiles.delete = None;
                    }
                    return;
                }
                if ui.button(tr!("Duplicar")).clicked() {
                    duplicate = Some(i);
                }
                if ui
                    .button(tr!("Compartir…"))
                    .on_hover_text(tr!(
                        "Guarda una copia sin tus dispositivos ni nada personal"
                    ))
                    .clicked()
                {
                    app.profiles.sharing = Some((i, true));
                }
                if n > 1 && !active && ui.button(tr!("Eliminar…")).clicked() {
                    app.profiles.delete = Some(i);
                }
            });
        }
        ui.add_space(4.0);
        let mut new = None;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.profiles.name)
                    .hint_text(tr!("Nombre del nuevo perfil"))
                    .desired_width(200.0),
            );
            ui.menu_button(tr!("+ Nuevo perfil ⏷"), |ui| {
                for t in Template::ALL {
                    let text = format!("{}  {}", t.icon(), t.label());
                    if ui.button(text).on_hover_text(t.about()).clicked() {
                        new = Some(t);
                        ui.close();
                    }
                }
            });
            if ui.button(tr!("Importar perfil…")).clicked() {
                pick(app);
            }
            if ui.button(tr!("Abrir el asistente")).clicked() {
                super::welcome::open(app);
            }
        });
        if let Some(t) = new {
            let mut p = t.profile();
            let name = std::mem::take(&mut app.profiles.name);
            if !name.trim().is_empty() {
                p.name = name.trim().to_owned();
            }
            p.name = free_name(&app.cfg.profiles, &p.name);
            app.cfg.profiles.push(p);
            app.assign_internal_sources();
        }
        if let Some(i) = duplicate {
            let mut p = app.cfg.profiles[i].clone();
            p.name = free_name(&app.cfg.profiles, &p.name);
            app.cfg.profiles.push(p);
        }
        if let Some(i) = remove {
            app.profiles.delete = None;
            app.cfg.profiles.remove(i);
            if app.cfg.active_profile > i {
                app.cfg.active_profile -= 1;
            }
        }
        if renamed || new.is_some() || duplicate.is_some() || remove.is_some() {
            app.mark_dirty();
        }
        if let Some(i) = activate {
            use_profile(app, i);
        }
    });
    share_dialog(app, ui);
    import_dialog(app, ui);
}

fn use_profile(app: &mut AudioFlowApp, i: usize) {
    super::devices::stop_tests(app);
    app.cfg.active_profile = i;
    app.structural();
}

fn share_dialog(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some((i, mut apps)) = app.profiles.sharing else {
        return;
    };
    let Some(p) = app.cfg.profiles.get(i).cloned() else {
        app.profiles.sharing = None;
        return;
    };
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let (mut save, mut close) = (false, false);
    let ((), esc) = super::modal(ui, "share-profile", 460.0, |ui| {
        ui.label(
            RichText::new(trf!("Compartir «{}»", p.name))
                .size(17.0)
                .strong(),
        );
        ui.label(tr!("Se guardará:"));
        let names = |l: Vec<&str>| l.join(", ");
        ui.label(trf!(
            "• Canales: {}",
            names(p.graph.inputs.iter().map(|i| i.name.as_str()).collect())
        ));
        ui.label(trf!(
            "• Destinos: {}",
            names(p.graph.buses.iter().map(|b| b.name.as_str()).collect())
        ));
        ui.label(tr!("• Rutas, volúmenes y filtros"));
        let used: Vec<&str> = p
            .graph
            .inputs
            .iter()
            .filter_map(|i| i.source.application())
            .collect();
        if !used.is_empty() {
            ui.checkbox(&mut apps, trf!("Aplicaciones: {}", names(used)));
        }
        ui.label(
            RichText::new(tr!("No se incluyen tus dispositivos, carpetas, sonidos, grabaciones ni atajos. Revisa los nombres de los canales: se guardan tal cual."))
                .weak(),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            close = ui.button(tr!("Cancelar")).clicked();
            save = ui
                .add(super::main_button(tr!("Guardar archivo…"), pal.accent))
                .clicked();
        });
    });
    app.profiles.sharing = (!close && !esc).then_some((i, apps));
    if save {
        let to = rfd::FileDialog::new()
            .set_title(tr!("Guardar el perfil para compartirlo"))
            .add_filter("AudioFlow", &[SHARE_EXTENSION])
            .set_file_name(format!(
                "{}.{SHARE_EXTENSION}",
                audioflow_recording::file_safe(&p.name)
            ))
            .save_file();
        let Some(to) = to else { return };
        app.profiles.sharing = None;
        match std::fs::write(&to, share::to_bytes(&share::shareable(&p, apps))) {
            Ok(()) => app.toast(tr!("Perfil guardado."), false),
            Err(e) => app.toast(trf!("No se pudo guardar: {e}"), true),
        }
    }
}

fn pick(app: &mut AudioFlowApp) {
    let from = rfd::FileDialog::new()
        .set_title(tr!("Importar un perfil"))
        .add_filter("AudioFlow", &[SHARE_EXTENSION])
        .pick_file();
    let Some(from) = from else { return };
    match std::fs::read(from) {
        Ok(bytes) => match share::from_bytes(&bytes) {
            Ok(p) => app.profiles.import = Some(p),
            Err(e) => app.toast(trf!("No se pudo importar: {e}"), true),
        },
        Err(e) => app.toast(trf!("No se pudo leer el archivo: {e}"), true),
    }
}

fn import_dialog(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some(mut im) = app.profiles.import.take() else {
        return;
    };
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let (mut add, mut activate, mut close) = (false, false, false);
    let ((), esc) = super::modal(ui, "import-profile", 520.0, |ui| {
        ui.label(RichText::new(tr!("Importar perfil")).size(17.0).strong());
        ui.add(egui::TextEdit::singleline(&mut im.profile.name).desired_width(300.0));
        let g = &mut im.profile.graph;
        ui.label(trf!(
            "{} canales, {} destinos, {} rutas.",
            g.inputs.len(),
            g.buses.len(),
            g.sends.len()
        ));
        let used: Vec<&str> = g
            .inputs
            .iter()
            .filter_map(|i| i.source.application())
            .collect();
        if !used.is_empty() {
            ui.colored_label(pal.warn, trf!("Copiará el sonido de: {}", used.join(", ")));
        }
        if !im.devices.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(tr!("Elige tus dispositivos")).strong());
            ui.label(
                RichText::new(tr!("Los que dejes sin elegir no sonarán ni captarán nada.")).weak(),
            );
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("import-devices")
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for w in &im.devices {
                                device(app, ui, g, w);
                                ui.end_row();
                            }
                        });
                });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            close = ui.button(tr!("Cancelar")).clicked();
            add = ui
                .button(tr!("Añadir"))
                .on_hover_text(tr!("Queda en la lista; el perfil en uso no cambia"))
                .clicked();
            activate = ui
                .add(super::main_button(tr!("Añadir y usar"), pal.accent))
                .clicked();
        });
    });
    if add || activate {
        let mut p = im.profile;
        p.name = free_name(&app.cfg.profiles, &p.name);
        app.cfg.profiles.push(p);
        app.assign_internal_sources();
        app.mark_dirty();
        if activate {
            use_profile(app, app.cfg.profiles.len() - 1);
        }
    } else if !close && !esc {
        app.profiles.import = Some(im);
    }
}

/// One place of the imported profile that needs a device of this computer.
fn device(app: &AudioFlowApp, ui: &mut Ui, g: &mut audioflow_routing::Graph, w: &share::Wanted) {
    let name = g.node_name(w.node).to_owned();
    ui.label(match w.kind {
        WantedKind::Capture => trf!("{name} (entrada)"),
        WantedKind::Loopback => trf!("{name} (lo que suena en…)"),
        WantedKind::Output => trf!("{name} (salida)"),
    });
    let dir = match w.kind {
        WantedKind::Capture => Direction::Capture,
        _ => Direction::Render,
    };
    let current = match w.kind {
        WantedKind::Output => g.bus(w.node).and_then(|b| b.output.endpoint.clone()),
        _ => g.input(w.node).and_then(|i| i.source.endpoint().cloned()),
    };
    let salt = ("import-device", w.node, dir == Direction::Capture);
    let new = endpoint_combo(
        app,
        ui,
        salt,
        dir,
        current.as_ref(),
        300.0,
        tr!("Sin elegir"),
    );
    let Some(new) = new else { return };
    match w.kind {
        WantedKind::Output => {
            if let Some(b) = g.bus_mut(w.node) {
                b.output.endpoint = new;
            }
        }
        kind => {
            if let Some(i) = g.input_mut(w.node) {
                i.source = match new {
                    None => InputSource::None,
                    Some(endpoint) if kind == WantedKind::Capture => {
                        InputSource::Capture { endpoint }
                    }
                    Some(endpoint) => InputSource::Loopback { endpoint },
                };
            }
        }
    }
}

/// States worth a screenshot.
#[cfg(debug_assertions)]
pub fn scenes() -> Vec<(&'static str, crate::tour::Setup)> {
    vec![
        ("share", |app| {
            app.page = crate::app::Page::Settings;
            app.profiles.sharing = Some((0, true));
        }),
        ("import", |app| {
            app.page = crate::app::Page::Settings;
            app.profiles.sharing = None;
            let mut p = Template::Podcast.profile();
            let endpoint = |name: &str| audioflow_routing::EndpointRef {
                id: name.into(),
                name: name.into(),
            };
            p.graph.inputs[0].source = InputSource::Capture {
                endpoint: endpoint("m"),
            };
            p.graph.buses[0].output.endpoint = Some(endpoint("a"));
            app.profiles.import = Some(share::shareable(&p, true));
        }),
    ]
}
