use audioflow_config::{AppConfig, EngineSettings, ThemeMode};
use audioflow_i18n::{tr, trf};
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(ui, tr!("Ajustes"), "");
    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
        super::card(ui, pal.card, |ui| {
            ui.label(RichText::new(tr!("Motor de audio")).size(17.0).strong());
            let mut e = app.cfg.engine.clone();
            ui.horizontal(|ui| {
                ui.label(tr!("Frecuencia interna"));
                egui::ComboBox::from_id_salt("sr").selected_text(format!("{} Hz", e.sample_rate)).show_ui(ui, |ui| {
                    for sr in EngineSettings::SAMPLE_RATES {
                        ui.selectable_value(&mut e.sample_rate, sr, format!("{sr} Hz"));
                    }
                });
                ui.label(tr!("Bloque interno"));
                egui::ComboBox::from_id_salt("blk").selected_text(trf!("{} muestras", e.block_frames)).show_ui(ui, |ui| {
                    for b in EngineSettings::BLOCK_SIZES {
                        ui.selectable_value(&mut e.block_frames, b, trf!("{b} muestras ({:.1} ms)", b as f32 / e.sample_rate as f32 * 1000.0));
                    }
                });
            });
            ui.checkbox(&mut e.low_latency_devices, tr!("Pedir el periodo mínimo a cada dispositivo (IAudioClient3) cuando el controlador lo permita"));
            ui.horizontal(|ui| {
                ui.label(tr!("Margen inicial de buffer"));
                ui.add(egui::Slider::new(&mut e.buffer_margin_blocks, 1..=8).suffix(tr!(" bloques")));
            });
            ui.label(RichText::new(tr!("El tamaño de bloque interno no es el periodo de WASAPI: cada dispositivo negocia el suyo (ver Diagnóstico). Si un dispositivo entrega audio a ráfagas, su buffer crece solo hasta un máximo de ~85 ms.")).weak().small());
            if e != app.cfg.engine {
                app.cfg.engine = e;
                app.mark_dirty();
            }
            if ui.button(tr!("Aplicar y reiniciar motor")).clicked() {
                app.restart_requested = true;
            }
        });
        ui.add_space(8.0);
        super::card(ui, pal.card, |ui| {
            ui.label(RichText::new(tr!("Interfaz")).size(17.0).strong());
            let u = &mut app.cfg.ui;
            let before = u.clone();
            ui.horizontal(|ui| {
                ui.label(tr!("Tema"));
                ui.selectable_value(&mut u.theme, ThemeMode::Dark, tr!("Oscuro"));
                ui.selectable_value(&mut u.theme, ThemeMode::Light, tr!("Claro"));
            });
            ui.horizontal(|ui| {
                ui.label("Idioma · Language");
                super::welcome::language_picker(ui, &mut u.language);
            });
            ui.horizontal(|ui| {
                ui.label(tr!("Color de acento"));
                for c in [[94, 129, 255], [0, 190, 160], [255, 120, 80], [200, 100, 255], [240, 190, 60]] {
                    let b = egui::Button::new("   ").fill(crate::theme::rgb(c));
                    if ui.add(b).clicked() {
                        u.accent = c;
                    }
                }
            });
            ui.checkbox(&mut u.advanced_mode, tr!("Modo avanzado (submezclas, respaldo de salidas, más opciones)"));
            ui.checkbox(&mut u.run_in_background, tr!("Al cerrar la ventana, enviar AudioFlow a la bandeja del sistema (el audio sigue funcionando)"));
            ui.checkbox(&mut u.start_minimized, tr!("Iniciar oculto en la bandeja del sistema"));
            ui.label(RichText::new(tr!("Para salir del todo: clic derecho en el icono de la bandeja → «Salir completamente».")).weak().small());
            if *u != before {
                app.mark_dirty();
            }
            #[cfg(windows)]
            {
                let enabled = *app.autostart.get_or_insert_with(audioflow_windows::autostart::is_enabled);
                let mut want = enabled;
                if ui
                    .checkbox(&mut want, tr!("Iniciar AudioFlow con Windows (oculto en la bandeja)"))
                    .on_hover_text(tr!("Añade AudioFlow al inicio de tu usuario (HKCU\\…\\Run). No requiere administrador."))
                    .changed()
                {
                    match audioflow_windows::autostart::set_enabled(want) {
                        Ok(()) => app.autostart = Some(audioflow_windows::autostart::is_enabled()),
                        Err(e) => app.toast(e, true),
                    }
                }
            }
        });
        ui.add_space(8.0);
        hotkeys(app, ui);
        ui.add_space(8.0);
        super::profiles::show(app, ui);
        ui.add_space(8.0);
        super::card(ui, pal.card, |ui| {
            ui.label(RichText::new(tr!("Configuración")).size(17.0).strong());
            if let Some(s) = &app.store {
                ui.label(trf!("Guardada en: {}", s.main_path().display()));
                ui.label(RichText::new(tr!("Guardado atómico con copia de seguridad de la última versión válida (config.json.bak).")).weak().small());
            } else {
                ui.colored_label(pal.warn, tr!("La configuración no se está guardando (ver aviso al inicio)."));
            }
            if !app.confirm_reset {
                if ui.button(tr!("Restablecer configuración de fábrica…")).clicked() {
                    app.confirm_reset = true;
                }
            } else {
                ui.colored_label(pal.danger, tr!("Se perderán canales, rutas, alias y perfiles. La versión actual quedará en la copia de seguridad."));
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr!("Sí, restablecer")).color(pal.danger)).clicked() {
                        app.cfg = AppConfig::default();
                        app.test_nodes.clear();
                        app.confirm_reset = false;
                        app.mark_dirty();
                        app.restart_requested = true;
                    }
                    if ui.button(tr!("Cancelar")).clicked() {
                        app.confirm_reset = false;
                    }
                });
            }
        });
    });
}

/// Button that records a global hotkey. Returns Some(new) when changed
/// (empty string = cleared).
pub fn hotkey_editor(
    app: &mut AudioFlowApp,
    ui: &mut Ui,
    target: crate::hotkeys::Target,
    current: &str,
) -> Option<String> {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut out = None;
    ui.horizontal(|ui| {
        let capturing = app.capture_hotkey == Some(target);
        if capturing {
            ui.add(
                egui::Button::new(
                    RichText::new(tr!("Pulsa la combinación… (Esc cancela)")).color(pal.accent),
                )
                .selected(true),
            );
            match crate::hotkeys::capture(ui) {
                Some(crate::hotkeys::Capture::Cancelled) => app.capture_hotkey = None,
                Some(crate::hotkeys::Capture::Keys(s)) => {
                    out = Some(s);
                    app.capture_hotkey = None;
                }
                None => {}
            }
        } else {
            let text = if current.is_empty() {
                tr!("Sin asignar").to_string()
            } else {
                crate::hotkeys::pretty(current)
            };
            if ui
                .button(text)
                .on_hover_text(tr!(
                    "Clic y pulsa la tecla: teclado numérico, F1–F24, o Ctrl/Alt + otra tecla"
                ))
                .clicked()
            {
                app.start_capture(target);
            }
            if !current.is_empty()
                && ui
                    .small_button("✕")
                    .on_hover_text(tr!("Quitar atajo"))
                    .clicked()
            {
                out = Some(String::new());
            }
        }
        if let Some(err) = app
            .hotkeys
            .as_ref()
            .and_then(|h| h.errors.get(current.trim()))
        {
            ui.colored_label(pal.danger, format!("⚠ {err}"));
        }
    });
    out
}

fn hotkeys(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::card(ui, pal.card, |ui| {
        ui.label(
            RichText::new(tr!("Atajos de teclado globales"))
                .size(17.0)
                .strong(),
        );
        ui.label(RichText::new(tr!("Funcionan aunque AudioFlow esté en segundo plano o en la bandeja. Las teclas de los sonidos se asignan en el Soundboard («Asignar teclas»).")).weak());
        if app.hotkeys.is_none() {
            ui.colored_label(
                pal.warn,
                tr!("Los atajos globales no están disponibles en este sistema."),
            );
            return;
        }
        egui::Grid::new("hotkeys")
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                for a in audioflow_config::HotkeyAction::ALL {
                    ui.label(a.label());
                    let cur = app.cfg.hotkeys.get(a).to_string();
                    if let Some(new) =
                        hotkey_editor(app, ui, crate::hotkeys::Target::Action(a), &cur)
                    {
                        app.assign_hotkey(crate::hotkeys::Target::Action(a), &new);
                    }
                    ui.end_row();
                }
            });
    });
}
