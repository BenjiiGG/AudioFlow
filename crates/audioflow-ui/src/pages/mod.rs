pub mod apps;
pub mod cables;
pub mod devices;
pub mod diagnostics;
pub mod editor;
pub mod filters;
pub mod home;
pub mod mixer;
pub mod online;
pub mod player;
pub mod profiles;
pub mod quick;
pub mod rec_rules;
pub mod recordings;
pub mod routing;
pub mod settings;
pub mod soundboard;
pub mod voices;
pub mod welcome;

use audioflow_engine::{Direction, EndpointInfo, StreamKind, StreamReport, StreamState};
use audioflow_i18n::tr;
use audioflow_routing::EndpointRef;
use egui::{Color32, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;
use crate::widgets::chip;

pub fn heading(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(egui::RichText::new(title).size(24.0).strong());
    if !subtitle.is_empty() {
        ui.label(egui::RichText::new(subtitle).weak());
    }
    ui.add_space(8.0);
}

pub fn card<R>(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(10)
        .inner_margin(12)
        .show(ui, add)
        .inner
}

/// Dialog in front of everything. Returns the content and whether to close it
/// (Esc or a click outside).
pub fn modal<R>(ui: &Ui, id: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let frame = egui::Frame::popup(ui.style()).inner_margin(18);
    let m = egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            add(ui)
        });
    let close = m.should_close();
    (m.inner, close)
}

/// The button that moves things forward.
pub fn main_button(text: &str, accent: Color32) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).strong().color(Color32::WHITE)).fill(accent)
}

pub fn endpoint_ref(e: &EndpointInfo) -> EndpointRef {
    EndpointRef {
        id: e.id.clone(),
        name: e.name.clone(),
    }
}

pub fn missing_hint() -> &'static str {
    tr!("No se encuentra este dispositivo (desconectado, desactivado o renombrado). Tu configuración se conserva: vuelve a funcionar en cuanto aparezca, o elige otro.")
}

/// The endpoint a saved reference points to, if it is present and active now
/// (by ID, or by name when Windows re-created it with a new ID).
pub fn present_endpoint<'a>(app: &'a AudioFlowApp, r: &EndpointRef) -> Option<&'a EndpointInfo> {
    app.endpoint(&r.id).filter(|e| e.is_active()).or_else(|| {
        app.endpoints
            .iter()
            .find(|e| e.name == r.name && e.is_active())
    })
}

/// Combo to choose an endpoint of `dir`. Returns `Some(new)` on change
/// (`Some(None)` = cleared).
pub fn endpoint_combo(
    app: &AudioFlowApp,
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    dir: Direction,
    current: Option<&EndpointRef>,
    width: f32,
    none_label: &str,
) -> Option<Option<EndpointRef>> {
    let list = app.active_endpoints(dir);
    let danger = palette(app.cfg.ui.theme, app.cfg.ui.accent).danger;
    let (cur_text, missing) = match current {
        None => (none_label.to_string(), false),
        Some(r) => match present_endpoint(app, r) {
            Some(e) => (app.cfg.devices.alias_or(&e.id, &e.name).to_string(), false),
            None => (format!("⚠ {}", r.name), true),
        },
    };
    let shown = if missing {
        egui::RichText::new(cur_text.clone()).color(danger)
    } else {
        egui::RichText::new(cur_text.clone())
    };
    let hover = if missing {
        format!("{cur_text}\n\n{}", missing_hint())
    } else {
        cur_text.clone()
    };
    let mut out = None;
    egui::ComboBox::from_id_salt(id_salt)
        .width(width)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), none_label).clicked() {
                out = Some(None);
            }
            for e in &list {
                let sel = current.is_some_and(|c| c.id == e.id);
                let mut label = app.endpoint_label(e);
                match e.kind {
                    audioflow_engine::DeviceKind::Virtual => label = format!("🔗 {label}"),
                    audioflow_engine::DeviceKind::Internal => label = format!("✨ {label}"),
                    audioflow_engine::DeviceKind::Physical => {}
                }
                if e.is_default {
                    label.push_str(tr!("  (predeterminado)"));
                }
                if ui.selectable_label(sel, label).clicked() {
                    out = Some(Some(endpoint_ref(e)));
                }
            }
        })
        .response
        .on_hover_text(hover);
    out
}

pub fn stream_chip(app: &AudioFlowApp, ui: &mut Ui, r: Option<&StreamReport>) {
    let p = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    match r.map(|r| &r.state) {
        None => chip(ui, tr!("sin dispositivo"), p.text_dim),
        Some(StreamState::Running) => chip(ui, tr!("activo"), p.ok),
        Some(StreamState::Starting) => chip(ui, tr!("iniciando"), p.warn),
        Some(StreamState::Waiting) => match r.map(|r| &r.key.kind) {
            Some(StreamKind::Application) => chip(ui, tr!("app cerrada"), p.warn),
            _ => {
                chip(ui, tr!("no encontrado"), p.danger);
                ui.label(egui::RichText::new("ℹ").weak())
                    .on_hover_text(missing_hint());
            }
        },
        Some(StreamState::Failed(e)) => {
            chip(ui, "error", p.danger);
            ui.label("ℹ").on_hover_text(e.as_str());
        }
    }
}

pub fn color_swatch(ui: &mut Ui, c: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, c);
}
