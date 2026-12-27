use audioflow_i18n::{tr, trf};
use std::sync::atomic::Ordering;

use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;
use audioflow_engine::StreamKind;

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(ui, tr!("Diagnóstico"), tr!("Métricas medidas en tiempo real. Las latencias son estimaciones a partir de los valores negociados con cada dispositivo."));

    let mut report = None;
    ui.horizontal(|ui| {
        let copy = ui.button(tr!("Copiar informe")).on_hover_text(tr!(
            "Para pedir ayuda. No lleva nombres de dispositivos, aplicaciones, perfiles ni carpetas."
        ));
        if copy.clicked() {
            let text = app.report();
            ui.ctx().copy_text(text);
            app.toast(tr!("Informe copiado"), false);
        }
        ui.toggle_value(&mut app.show_report, tr!("Ver el informe"));
        if app.show_report {
            report = Some(app.report());
        }
    });
    if let Some(mut text) = report {
        super::card(ui, pal.card, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .code_editor()
                    .interactive(false)
                    .desired_width(f32::INFINITY),
            );
        });
    }
    ui.add_space(8.0);

    let data = app.with_engine(|e| {
        let s = e.stats();
        let block_ms = e.settings().block_frames as f32 / e.settings().sample_rate as f32 * 1000.0;
        let reports: Vec<_> = e
            .stream_reports()
            .into_iter()
            .map(|r| {
                let lat = e.estimated_latency_ms(&r);
                (r, lat)
            })
            .collect();
        (
            s.running.load(Ordering::Relaxed),
            s.blocks.load(Ordering::Relaxed),
            s.load_permille.load(Ordering::Relaxed),
            s.max_load_permille.load(Ordering::Relaxed),
            s.late_resyncs.load(Ordering::Relaxed),
            s.leaked_garbage.load(Ordering::Relaxed),
            s.rejected_params.load(Ordering::Relaxed),
            block_ms,
            reports,
            e.log()
                .map(|l| (l.at.elapsed().as_secs(), l.message.clone()))
                .collect::<Vec<_>>(),
        )
    });
    let Some((running, blocks, load, max_load, resyncs, leaked, rejected, block_ms, reports, log)) =
        data
    else {
        ui.colored_label(pal.danger, tr!("Motor no iniciado."));
        return;
    };
    super::card(ui, pal.card, |ui| {
        egui::Grid::new("engstats")
            .spacing([24.0, 4.0])
            .show(ui, |ui| {
                ui.label(tr!("Motor"));
                ui.label(if running {
                    tr!("en marcha")
                } else {
                    tr!("detenido")
                });
                ui.label(tr!("Bloques procesados"));
                ui.label(blocks.to_string());
                ui.end_row();
                ui.label(tr!("Carga del hilo de audio"));
                ui.label(trf!(
                    "{:.1}% (máx {:.1}%)",
                    load as f32 / 10.0,
                    max_load as f32 / 10.0
                ));
                ui.label(tr!("Bloque interno"));
                ui.label(trf!(
                    "{} muestras = {block_ms:.2} ms @ {} Hz",
                    app.cfg.engine.block_frames,
                    app.cfg.engine.sample_rate
                ));
                ui.end_row();
                ui.label(tr!("Resincronizaciones"));
                ui.label(resyncs.to_string()).on_hover_text(tr!(
                    "Veces que el hilo de audio se retrasó demasiado (suspensión, carga extrema)"
                ));
                ui.label(tr!("Fuentes / buses / envíos"));
                ui.label(format!(
                    "{} / {} / {}",
                    app.graph().inputs.len(),
                    app.graph().buses.len(),
                    app.graph().sends.len()
                ));
                ui.end_row();
                ui.label(tr!("Memoria no liberada en RT"));
                ui.label(leaked.to_string());
                ui.label(tr!("Parámetros rechazados"));
                ui.label(rejected.to_string());
                ui.end_row();
            });
    });
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr!("Flujos de dispositivo"))
            .size(17.0)
            .strong(),
    );
    super::card(ui, pal.card, |ui| {
        egui::Grid::new("streams")
            .striped(true)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                for h in [
                    tr!("Dispositivo"),
                    tr!("Tipo"),
                    tr!("Estado"),
                    tr!("Formato"),
                    tr!("Periodo"),
                    tr!("Buffer objetivo/actual"),
                    tr!("Deriva"),
                    "Underruns",
                    "Overruns",
                    tr!("Latencia est."),
                ] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                for (r, lat) in &reports {
                    let st = &r.stats;
                    ui.label(&r.name);
                    ui.label(match r.key.kind {
                        StreamKind::Capture => tr!("Entrada"),
                        StreamKind::Loopback => "Loopback",
                        StreamKind::Application => tr!("Aplicación"),
                        StreamKind::Render => tr!("Salida"),
                    });
                    super::stream_chip(app, ui, Some(r));
                    ui.label(
                        r.info
                            .map(|i| format!("{} Hz {} ch", i.sample_rate, i.channels))
                            .unwrap_or_default(),
                    );
                    ui.label(
                        r.info
                            .map(|i| format!("{} fr", i.period_frames))
                            .unwrap_or_default(),
                    );
                    ui.label(format!(
                        "{} / {} fr",
                        st.target_frames.load(Ordering::Relaxed),
                        st.fill_frames.load(Ordering::Relaxed)
                    ));
                    ui.label(format!(
                        "{:+} ppm",
                        st.correction_ppm.load(Ordering::Relaxed)
                    ));
                    let u = st.underruns.load(Ordering::Relaxed);
                    ui.colored_label(if u > 0 { pal.warn } else { pal.text_dim }, u.to_string());
                    let o = st.overruns.load(Ordering::Relaxed);
                    ui.colored_label(if o > 0 { pal.warn } else { pal.text_dim }, o.to_string());
                    ui.label(lat.map(|l| format!("{l:.1} ms")).unwrap_or_default());
                    ui.end_row();
                }
            });
    });
    ui.add_space(8.0);
    ui.label(RichText::new(tr!("Registro reciente")).size(17.0).strong());
    super::card(ui, pal.card, |ui| {
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for (ago, msg) in &log {
                    ui.label(
                        RichText::new(trf!("hace {ago:>4} s  {msg}"))
                            .monospace()
                            .small(),
                    );
                }
            });
    });
}
