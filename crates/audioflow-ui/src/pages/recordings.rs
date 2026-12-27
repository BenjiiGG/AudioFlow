//! «Grabaciones»: sessions recorded by hand or by the automatic rules, the
//! replay buffer and their settings. Recording itself happens in the
//! `audioflow-recording` hub thread; [`background`] keeps it informed.

use audioflow_i18n::{tr, trf};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use audioflow_config::{TrackFormat, MAX_REPLAY_S};
use audioflow_engine::DeviceBackend;
use audioflow_recording::{
    list_sessions, mix_range, Cmd, Env, Event, Hub, Plan, PlanReplay, SessionInfo, SessionKind,
    Status, TrackSource,
};
use audioflow_routing::{BusRole, NodeId};
use egui::{RichText, Ui};

use super::rec_rules;
use crate::app::{AudioFlowApp, Page};
use crate::folders::{named, PORTABLE_SESSIONS, SESSIONS};
use crate::theme::palette;
use crate::widgets::two_lines;

const CHECK_EVERY: Duration = Duration::from_millis(500);
const RELIST_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Sessions,
    Rules,
    Replay,
    Settings,
}

/// What waits for the user to read the notice about automatic recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Rule(u32),
    Replay,
}

#[derive(Default)]
pub struct RecordingState {
    hub: Option<Hub>,
    /// Last plan sent to the recorder.
    plan: Option<Plan>,
    checked: Option<Instant>,
    pub status: Status,
    pub tab: Tab,
    pub consent: Option<Consent>,
    pub rules: rec_rules::RulesUi,
    sessions: Vec<SessionInfo>,
    sessions_at: Option<Instant>,
    selected: Option<PathBuf>,
    name: String,
    confirm_delete: bool,
}

impl RecordingState {
    pub fn is_recording(&self) -> bool {
        self.status.recording()
    }

    /// Short state for the window and the tray.
    pub fn summary(&self) -> Option<&'static str> {
        if self.status.all_paused() {
            Some(tr!("grabación en pausa"))
        } else if self.status.recording() {
            Some(tr!("grabando"))
        } else {
            None
        }
    }

    fn send(&self, c: Cmd) {
        if let Some(h) = &self.hub {
            h.send(c);
        }
    }

    pub fn rearm(&self, rule: u32) {
        self.send(Cmd::Rearm(rule));
    }

    /// Makes the next background pass send the settings to the recorder.
    pub fn touch(&mut self) {
        self.checked = None;
    }
}

struct AppEnv(Arc<dyn DeviceBackend>);

impl Env for AppEnv {
    fn app_running(&mut self, exe: &str) -> bool {
        self.0.app_running(exe)
    }

    fn free_bytes(&mut self, path: &Path) -> Option<u64> {
        #[cfg(windows)]
        return audioflow_windows::folders::free_bytes(path);
        #[cfg(not(windows))]
        {
            let _ = path;
            None
        }
    }

    fn label(&mut self) -> String {
        #[cfg(windows)]
        return audioflow_windows::time::local_label();
        #[cfg(not(windows))]
        {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            format!("{}", now.map(|d| d.as_secs()).unwrap_or(0))
        }
    }
}

fn default_root() -> PathBuf {
    let profile = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    // Up to 0.1 it always was here, even if the user had moved Music.
    let old = profile.join("Music");
    #[cfg(windows)]
    if !named(&old, SESSIONS).is_dir() {
        if let Some(m) = audioflow_windows::folders::music() {
            return named(&m, SESSIONS);
        }
    }
    named(&old, SESSIONS)
}

/// Folder of the sessions. The simulated mode never touches the real one.
pub fn root(app: &AudioFlowApp) -> PathBuf {
    let chosen = &app.cfg.recording.folder;
    if let Some(d) = app
        .data_dir
        .as_ref()
        .filter(|_| chosen.as_os_str().is_empty() || app.backend.is_simulated())
    {
        return named(d, PORTABLE_SESSIONS);
    }
    if app.backend.is_simulated() {
        return named(&std::env::temp_dir().join("AudioFlow simulado"), SESSIONS);
    }
    if chosen.as_os_str().is_empty() {
        default_root()
    } else {
        chosen.clone()
    }
}

/// Channels sent to the recording bus (button R), in mixer order.
pub fn bus_channels(app: &AudioFlowApp) -> Vec<NodeId> {
    let g = app.graph();
    g.inputs
        .iter()
        .filter(|i| {
            g.reachable_buses(i.id)
                .iter()
                .any(|b| g.bus(*b).is_some_and(|b| b.role == BusRole::Record))
        })
        .map(|i| i.id)
        .collect()
}

/// Resolves the settings against the current profile and engine.
fn build_plan(app: &AudioFlowApp) -> Option<Plan> {
    let r = &app.cfg.recording;
    let bus: Vec<u32> = bus_channels(app).iter().map(|i| i.0).collect();
    let g = app.graph();
    let replay = r.replay.enabled.then(|| PlanReplay {
        tracks: rec_rules::resolve(&r.replay.tracks, g, &bus).0,
        seconds: r.replay.seconds,
        format: r.replay.format,
    });
    let mut plan = Plan {
        suspended: r.rules_suspended,
        manual_format: r.format,
        root: root(app),
        max_bytes: gib(r.max_gb),
        min_free: gib(r.min_free_gb),
        in_use: app
            .editor
            .session()
            .map(Path::to_path_buf)
            .into_iter()
            .collect(),
        replay: replay.filter(|p| !p.tracks.is_empty()),
        ..Plan::default()
    };
    let taps = app.with_engine(|e| {
        plan.epoch = e.epoch();
        plan.sample_rate = e.settings().sample_rate;
        plan.rules = r
            .rules
            .iter()
            .map(|rule| rec_rules::plan_rule(rule, g, &bus, e.endpoints()))
            .collect();
        let mut extra: BTreeSet<NodeId> = BTreeSet::new();
        for p in plan.rules.iter().filter(|p| p.rule.enabled) {
            extra.extend(p.tracks.iter().map(|k| NodeId(*k)));
            extra.extend(p.channels.iter().flatten().map(|k| NodeId(*k)));
        }
        if let Some(p) = &plan.replay {
            extra.extend(p.tracks.iter().map(|k| NodeId(*k)));
        }
        if let Err(e) = e.set_extra_taps(extra) {
            tracing::warn!("{}", trf!("grabación: {e}"));
        }
        e.record_taps()
    })?;
    plan.sources = g
        .inputs
        .iter()
        .filter_map(|i| {
            let (_, tap) = taps.iter().find(|(id, _)| *id == i.id)?;
            Some(TrackSource {
                key: i.id.0,
                name: i.name.clone(),
                tap: tap.clone(),
            })
        })
        .collect();
    plan.manual_tracks = bus;
    Some(plan)
}

fn gib(v: f32) -> u64 {
    (f64::from(v) * 1024.0 * 1024.0 * 1024.0) as u64
}

/// Sends the current settings to the recorder if anything changed.
fn refresh(app: &mut AudioFlowApp) {
    app.recording.checked = Some(Instant::now());
    let Some(plan) = build_plan(app) else { return };
    if app.recording.hub.is_none() {
        match Hub::new(Box::new(AppEnv(app.backend.clone()))) {
            Ok(h) => app.recording.hub = Some(h),
            Err(e) => {
                app.toast(trf!("La grabación no está disponible: {e}"), true);
                return;
            }
        }
    }
    if app.recording.plan.as_ref() != Some(&plan) {
        app.recording.send(Cmd::Plan(Box::new(plan.clone())));
        app.recording.plan = Some(plan);
    }
}

pub fn start(app: &mut AudioFlowApp) {
    if bus_channels(app).is_empty() {
        app.toast(
            tr!("No hay canales que grabar: activa el botón R de los canales en el mezclador."),
            true,
        );
        return;
    }
    refresh(app);
    app.recording.send(Cmd::Start);
}

pub fn stop(app: &mut AudioFlowApp) {
    app.recording.send(Cmd::Stop);
}

pub fn toggle_pause(app: &mut AudioFlowApp) {
    app.recording.send(Cmd::TogglePause);
}

pub fn marker(app: &mut AudioFlowApp) {
    if app.recording.is_recording() {
        app.recording.send(Cmd::Marker(tr!("Marcador").into()));
        app.toast(tr!("Marcador añadido"), false);
    }
}

pub fn save_replay(app: &mut AudioFlowApp) {
    if app.cfg.recording.replay.enabled {
        app.recording.send(Cmd::SaveReplay);
    } else {
        app.toast(
            tr!("El Replay Buffer está apagado: actívalo en Grabaciones."),
            true,
        );
    }
}

pub fn set_suspended(app: &mut AudioFlowApp, on: bool) {
    app.cfg.recording.rules_suspended = on;
    app.recording.touch();
    app.mark_dirty();
    app.toast(
        if on {
            tr!("Grabaciones automáticas suspendidas")
        } else {
            tr!("Grabaciones automáticas reanudadas")
        },
        false,
    );
}

/// Runs from `App::logic` (also with the window hidden in the tray).
pub fn background(app: &mut AudioFlowApp) {
    if app
        .recording
        .checked
        .is_none_or(|t| t.elapsed() >= CHECK_EVERY)
    {
        refresh(app);
    }
    let Some(h) = &app.recording.hub else { return };
    app.recording.status = h.status();
    for e in h.events() {
        app.recording.sessions_at = None;
        match e {
            Event::Started { label, rule } => {
                tracing::info!("{}", trf!("grabación iniciada: {label}"));
                let what = if rule.is_some() {
                    tr!("Grabación automática")
                } else {
                    tr!("Grabando")
                };
                app.toast(format!("● {what}: {label}"), false);
            }
            Event::Finished { label, seconds, .. } => {
                tracing::info!("{}", trf!("grabación terminada: {label} ({seconds:.0} s)"));
                app.toast(trf!("Grabación guardada: {label}"), false);
            }
            Event::Discarded { label } => tracing::info!("{}", trf!("grabación descartada por corta: {label}")),
            Event::ReplaySaved { dir, seconds } => {
                app.toast(trf!("Repetición guardada ({})", hms(seconds)), false);
                app.recording.selected = Some(dir);
            }
            Event::LowSpace => app.toast(
                tr!("Queda poco espacio en el disco: se ha dejado de grabar. Lo grabado hasta ahora está guardado."),
                true,
            ),
            Event::Pruned(n) => {
                app.toast(
                    trf!("Se han borrado {n} grabaciones antiguas para no pasar del espacio máximo."),
                    false,
                );
            }
            Event::Error(e) => {
                tracing::error!("{}", trf!("grabación: {e}"));
                app.toast(trf!("Grabación: {e}"), true);
            }
        }
    }
}

pub fn hms(s: f64) -> String {
    let s = s.max(0.0);
    let (h, m, sec) = ((s / 3600.0) as u64, ((s % 3600.0) / 60.0) as u64, s % 60.0);
    if h > 0 {
        format!("{h}:{m:02}:{sec:04.1}")
    } else {
        format!("{m}:{sec:04.1}")
    }
}

pub fn size(bytes: u64) -> String {
    let g = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    super::heading(
        ui,
        tr!("Grabaciones"),
        tr!("Cada canal en su propia pista. Graba cuando quieras, automáticamente, o guarda lo que acaba de pasar."),
    );
    relist(app);
    status_card(app, ui);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        for (t, label) in [
            (Tab::Sessions, tr!("Sesiones")),
            (Tab::Rules, tr!("Grabación automática")),
            (Tab::Replay, "Replay Buffer"),
            (Tab::Settings, tr!("Ajustes")),
        ] {
            ui.selectable_value(&mut app.recording.tab, t, RichText::new(label).size(15.0));
        }
    });
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt("rec-page")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.recording.tab {
            Tab::Sessions => sessions(app, ui),
            Tab::Rules => rec_rules::show(app, ui),
            Tab::Replay => replay(app, ui),
            Tab::Settings => settings(app, ui),
        });
    consent(app, ui);
}

fn status_card(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let st = app.recording.status.clone();
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            let manual = st.sessions.iter().any(|s| s.kind == SessionKind::Manual);
            if !manual
                && ui
                    .button(RichText::new(tr!("⏺ Grabar ahora")).color(pal.danger))
                    .on_hover_text(tr!("Graba los canales con el botón R activo en el mezclador."))
                    .clicked()
            {
                start(app);
            }
            if st.recording() {
                let paused = st.all_paused();
                if ui
                    .button(if paused { tr!("▶ Reanudar") } else { tr!("⏸ Pausar") })
                    .clicked()
                {
                    toggle_pause(app);
                }
                if ui
                    .button(tr!("⚑ Marcador"))
                    .on_hover_text(tr!("Señala este momento para encontrarlo después en el editor."))
                    .clicked()
                {
                    marker(app);
                }
                if ui
                    .button(tr!("⏹ Detener"))
                    .on_hover_text(tr!("Termina ahora mismo todas las grabaciones. Las reglas no vuelven a empezar con la misma actividad."))
                    .clicked()
                {
                    stop(app);
                }
            } else {
                ui.label(RichText::new(tr!("No se está grabando.")).weak());
            }
            let r = &app.cfg.recording;
            let active = r.rules.iter().filter(|r| r.enabled).count();
            if active > 0 {
                ui.separator();
                let suspended = r.rules_suspended;
                ui.label(if suspended {
                    RichText::new(tr!("Automáticas: suspendidas")).color(pal.warn)
                } else {
                    RichText::new(trf!("Automáticas: {active} activas")).weak()
                });
                if ui
                    .small_button(if suspended { tr!("Reanudar") } else { tr!("Suspender todas") })
                    .clicked()
                {
                    set_suspended(app, !suspended);
                }
            }
            if app.cfg.recording.replay.enabled {
                ui.separator();
                ui.label(
                    RichText::new(trf!("Replay Buffer: {:.0} s en memoria", st.replay_seconds))
                        .weak(),
                );
                if ui.small_button(tr!("Guardar")).clicked() {
                    save_replay(app);
                }
                if ui
                    .small_button(tr!("Vaciar"))
                    .on_hover_text(tr!("Olvida ahora mismo todo el audio que hay en memoria."))
                    .clicked()
                {
                    app.recording.send(Cmd::ClearMemory);
                }
            }
        });
        for s in &st.sessions {
            ui.horizontal(|ui| {
                let (text, col) = if s.kind == SessionKind::Replay {
                    (tr!("Guardando"), pal.text_dim)
                } else if s.paused {
                    (tr!("⏸ EN PAUSA"), pal.warn)
                } else {
                    (tr!("● GRABANDO"), pal.danger)
                };
                ui.label(
                    RichText::new(format!("{text}  {}", hms(s.seconds)))
                        .strong()
                        .color(col),
                );
                ui.label(&s.label);
                ui.label(RichText::new(s.tracks.join(", ")).weak());
                if st.sessions.len() > 1
                    && ui
                        .small_button("⏹")
                        .on_hover_text(tr!("Detener solo esta"))
                        .clicked()
                {
                    app.recording.send(Cmd::StopSession(s.id));
                }
            });
        }
        if st.low_space {
            ui.colored_label(pal.danger, trf!("Quedan menos de {:.1} GB libres en el disco de las grabaciones: libera espacio o elige otra carpeta.", app.cfg.recording.min_free_gb));
        }
        let names: Vec<String> = bus_channels(app)
            .iter()
            .filter_map(|id| app.graph().input(*id).map(|i| i.name.clone()))
            .collect();
        if names.is_empty() {
            ui.colored_label(pal.warn, tr!("Para grabar a mano, activa antes el botón R de algún canal en el mezclador (por ejemplo Chat de voz y Micrófono)."));
        } else {
            ui.label(
                RichText::new(trf!("«Grabar ahora» guarda: {}.", names.join(", ")))
                    .weak()
                    .small(),
            );
        }
        ui.label(RichText::new(tr!("Avisa a los demás de que grabas: en muchos países hace falta su permiso. Todo se guarda solo en este equipo.")).weak().small());
    });
}

fn kind_label(k: SessionKind) -> &'static str {
    match k {
        SessionKind::Manual => tr!("A mano"),
        SessionKind::Rule => tr!("Automática"),
        SessionKind::Replay => tr!("Repetición"),
    }
}

fn sessions(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    if app.recording.sessions.is_empty() {
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Todavía no hay grabaciones")).strong());
            ui.label(tr!("Pulsa «Grabar ahora», crea una regla en «Grabación automática» o activa el Replay Buffer para guardar lo que acaba de pasar."));
        });
        return;
    }
    ui.horizontal_top(|ui| {
        super::card(ui, pal.card, |ui| {
            ui.set_width(290.0);
            ui.vertical(|ui| {
                let total: u64 = app.recording.sessions.iter().map(|s| s.bytes).sum();
                ui.label(
                    RichText::new(trf!(
                        "{} sesiones · {} de {:.0} GB",
                        app.recording.sessions.len(),
                        size(total),
                        app.cfg.recording.max_gb
                    ))
                    .weak()
                    .small(),
                );
                for s in app.recording.sessions.clone() {
                    let live = is_live(app, &s.dir);
                    let sel = app.recording.selected.as_ref() == Some(&s.dir);
                    let title = format!(
                        "{}{}{}",
                        if live { "● " } else { "" },
                        if s.manifest.keep { "★ " } else { "" },
                        s.manifest.label
                    );
                    let about = format!(
                        "{} · {} · {}",
                        kind_label(s.manifest.kind),
                        hms(s.manifest.seconds()),
                        size(s.bytes)
                    );
                    let r = two_lines(ui, sel, &title, &about);
                    if r.clicked() {
                        select(app, &s);
                    }
                    if r.double_clicked() {
                        super::editor::open_session(app, &s);
                    }
                }
            });
        });
        ui.vertical(|ui| detail(app, ui));
    });
}

fn is_live(app: &AudioFlowApp, dir: &Path) -> bool {
    app.recording.status.sessions.iter().any(|s| s.dir == dir)
}

fn select(app: &mut AudioFlowApp, s: &SessionInfo) {
    let st = &mut app.recording;
    st.selected = Some(s.dir.clone());
    st.name = s.manifest.label.clone();
    st.confirm_delete = false;
}

/// Streams a session's tracks mixed together.
struct SessionFeed {
    session: SessionInfo,
    pos: u64,
}

impl crate::preview::Feed for SessionFeed {
    fn rate(&self) -> u32 {
        self.session.manifest.sample_rate
    }
    fn read(&mut self, _: usize, out: &mut Vec<f32>) {
        let end = (self.pos + u64::from(self.rate())).min(self.session.manifest.frames());
        let all = vec![true; self.session.manifest.tracks.len()];
        out.extend(mix_range(&self.session, &all, self.pos, end));
        self.pos = end;
    }
}

fn detail(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let found = app
        .recording
        .selected
        .as_ref()
        .and_then(|d| app.recording.sessions.iter().find(|s| s.dir == *d))
        .cloned();
    let Some(mut s) = found else {
        ui.label(
            RichText::new(tr!(
                "Elige una sesión para escucharla, editarla o guardar un trozo en el soundboard."
            ))
            .weak(),
        );
        return;
    };
    let live = is_live(app, &s.dir);
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            if live {
                ui.label(RichText::new(&s.manifest.label).size(16.0).strong());
                ui.label(RichText::new(tr!("Se está grabando ahora. Puedes abrir en el editor lo que ya está guardado.")).weak());
            } else {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut app.recording.name)
                        .desired_width(360.0)
                        .font(egui::TextStyle::Heading),
                );
                let name = app.recording.name.trim().to_string();
                if r.lost_focus() && !name.is_empty() && name != s.manifest.label {
                    changed(app, s.update(|m| m.label = name));
                }
            }
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new(tr!("✂ Abrir en el editor")).strong())
                    .on_hover_text(tr!("Recorta, mejora, exporta o guarda un trozo en el soundboard. La grabación original no se modifica."))
                    .clicked()
                {
                    super::editor::open_session(app, &s);
                }
                if app.preview.is_playing() {
                    if ui.button(tr!("⏹ Parar")).clicked() {
                        app.preview.stop();
                    }
                    ui.label(RichText::new(hms(f64::from(app.preview.position_s()))).weak());
                } else if ui
                    .button(tr!("▶ Escuchar"))
                    .on_hover_text(tr!("Solo en tus auriculares."))
                    .clicked()
                {
                    let feed = SessionFeed { session: s.clone(), pos: 0 };
                    crate::preview::play_feed(app, Box::new(feed), None);
                }
                if ui.button(tr!("Mostrar archivos")).clicked() {
                    open_folder(&s.dir);
                }
            });
            ui.add_space(6.0);
            ui.label(format!(
                "{} · {} · {} · {} Hz",
                kind_label(s.manifest.kind),
                hms(s.manifest.seconds()),
                size(s.bytes),
                s.manifest.sample_rate
            ));
            ui.label(RichText::new(tr!("Pistas")).strong());
            for t in &s.manifest.tracks {
                let rate = f64::from(s.manifest.sample_rate.max(1));
                let mut text = format!("• {} — {}", t.name, hms(t.frames as f64 / rate));
                if t.offset_frames > 0 {
                    text += &trf!(" (desde {})", hms(t.offset_frames as f64 / rate));
                }
                ui.label(text);
            }
            if !s.manifest.markers.is_empty() {
                ui.label(RichText::new(tr!("Marcadores")).strong());
                for m in &s.manifest.markers {
                    let at = m.frame as f64 / f64::from(s.manifest.sample_rate.max(1));
                    ui.label(format!("⚑ {} — {}", hms(at), m.name));
                }
            }
            if live {
                return;
            }
            ui.add_space(6.0);
            let mut keep = s.manifest.keep;
            if ui
                .checkbox(&mut keep, tr!("Conservar siempre"))
                .on_hover_text(tr!("No se borrará al llegar al espacio máximo."))
                .changed()
            {
                changed(app, s.update(|m| m.keep = keep));
            }
            ui.horizontal(|ui| {
                if !app.recording.confirm_delete {
                    if ui.button(tr!("🗑 Borrar sesión…")).clicked() {
                        app.recording.confirm_delete = true;
                    }
                    return;
                }
                ui.colored_label(pal.danger, trf!("¿Borrar «{}» ({}) para siempre?", s.manifest.label, size(s.bytes)));
                if app.editor.uses(&s.dir) {
                    ui.label(tr!("Está abierta en el editor: ciérrala antes."));
                } else if ui.button(RichText::new(tr!("Sí, borrar")).color(pal.danger)).clicked() {
                    app.preview.stop();
                    if let Err(e) = audioflow_recording::delete_session(&s.dir) {
                        app.toast(trf!("No se pudo borrar: {e}"), true);
                    }
                    app.recording.confirm_delete = false;
                    app.recording.selected = None;
                    app.recording.sessions_at = None;
                }
                if ui.button(tr!("Cancelar")).clicked() {
                    app.recording.confirm_delete = false;
                }
            });
        });
    });
}

fn changed(app: &mut AudioFlowApp, r: std::io::Result<()>) {
    if let Err(e) = r {
        app.toast(trf!("No se pudo guardar el cambio: {e}"), true);
    }
    app.recording.sessions_at = None;
}

/// States worth a screenshot.
#[cfg(debug_assertions)]
pub fn scenes() -> Vec<(&'static str, crate::tour::Setup)> {
    fn first(app: &mut AudioFlowApp) {
        app.page = crate::app::Page::Recordings;
        app.recording.tab = Tab::Sessions;
        if let Some(s) = recent(app).first().cloned() {
            select(app, &s);
        }
    }
    fn rules(app: &mut AudioFlowApp) {
        app.page = crate::app::Page::Recordings;
        app.recording.tab = Tab::Rules;
    }
    fn replay(app: &mut AudioFlowApp) {
        app.page = crate::app::Page::Recordings;
        app.recording.tab = Tab::Replay;
    }
    fn settings(app: &mut AudioFlowApp) {
        app.page = crate::app::Page::Recordings;
        app.recording.tab = Tab::Settings;
    }
    vec![
        ("session", first),
        ("rules", rules),
        ("replay", replay),
        ("settings", settings),
    ]
}

/// Looks at the folder again from time to time.
fn relist(app: &mut AudioFlowApp) {
    let at = app.recording.sessions_at;
    if at.is_none_or(|t| t.elapsed() > RELIST_EVERY) {
        app.recording.sessions = list_sessions(&root(app));
        app.recording.sessions_at = Some(Instant::now());
    }
}

/// Recorded sessions, newest first.
pub fn recent(app: &mut AudioFlowApp) -> &[SessionInfo] {
    relist(app);
    &app.recording.sessions
}

pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
}

/// Checkboxes for how tracks are written. Returns whether something changed.
pub fn format_editor(ui: &mut Ui, f: &mut TrackFormat) -> bool {
    let before = *f;
    ui.horizontal(|ui| {
        ui.checkbox(&mut f.separate, tr!("Una pista por canal"));
        ui.checkbox(&mut f.mixed, tr!("Mezcla de todo"));
        ui.checkbox(&mut f.stereo, tr!("Estéreo"))
            .on_hover_text(tr!("Ocupa el doble que en mono."));
    });
    if !f.separate && !f.mixed {
        // One of them has to stay: switch to the other.
        f.separate = !before.separate;
        f.mixed = !before.mixed;
    }
    *f != before
}

fn replay(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut r = app.cfg.recording.replay.clone();
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(tr!("Guarda lo que acaba de pasar"))
                .size(17.0)
                .strong(),
        );
        ui.label(tr!("Mientras está activo, AudioFlow recuerda los últimos segundos de los canales que elijas. Solo están en la memoria del equipo: lo más antiguo se va borrando y nada llega al disco hasta que pulses «Guardar»."));
        ui.add_space(4.0);
        let mut on = r.enabled;
        if ui
            .checkbox(&mut on, tr!("Activar el Replay Buffer"))
            .changed()
        {
            if on && !app.cfg.recording.notice_accepted {
                app.recording.consent = Some(Consent::Replay);
            } else {
                r.enabled = on;
            }
        }
        ui.horizontal(|ui| {
            ui.label(tr!("Recordar"));
            ui.add(
                egui::Slider::new(&mut r.seconds, 5.0..=MAX_REPLAY_S)
                    .logarithmic(true)
                    .fixed_decimals(0)
                    .custom_formatter(|v, _| hms(v)),
            );
        });
        ui.label(tr!("Canales"));
        rec_rules::tracks_editor(app, ui, "replay", &mut r.tracks);
        format_editor(ui, &mut r.format);
        let bus: Vec<u32> = bus_channels(app).iter().map(|i| i.0).collect();
        let n = rec_rules::resolve(&r.tracks, app.graph(), &bus).0.len();
        let rate = u64::from(app.cfg.engine.sample_rate);
        let bytes = (f64::from(r.seconds) * (rate * 4 * n as u64) as f64) as u64;
        let files = n as u64 * u64::from(r.format.separate) + u64::from(r.format.mixed);
        let disk = (f64::from(r.seconds)
            * (rate * files * if r.format.stereo { 4 } else { 2 }) as f64)
            as u64;
        if n == 0 {
            ui.colored_label(pal.warn, tr!("Elige al menos un canal."));
        } else {
            ui.label(
                RichText::new(trf!(
                    "Memoria: unos {}. Cada repetición guardada ocupa unos {}.",
                    size(bytes),
                    size(disk)
                ))
                .weak(),
            );
        }
        shortcut(app, ui, audioflow_config::HotkeyAction::SaveReplay);
    });
    if r != app.cfg.recording.replay {
        app.cfg.recording.replay = r;
        app.recording.touch();
        app.mark_dirty();
    }
    let st = &app.recording.status;
    if !st.memory.is_empty() {
        ui.add_space(8.0);
        super::card(ui, pal.card, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr!("Audio en memoria ahora")).strong());
            for (name, s) in &st.memory {
                ui.label(format!("• {name}: {s:.0} s"));
            }
            ui.label(RichText::new(trf!("{} reservados, compartidos con los segundos previos de las reglas automáticas.", size(st.memory_bytes as u64))).weak());
        });
    }
}

/// Shows the current key of an action and lets the user change it.
fn shortcut(app: &mut AudioFlowApp, ui: &mut Ui, a: audioflow_config::HotkeyAction) {
    ui.horizontal(|ui| {
        ui.label(trf!("Atajo — {}:", a.label()));
        let cur = app.cfg.hotkeys.get(a);
        ui.label(if cur.is_empty() {
            RichText::new(tr!("sin asignar")).weak()
        } else {
            RichText::new(crate::hotkeys::pretty(cur)).strong()
        });
        if ui.small_button(tr!("Cambiar en Ajustes")).clicked() {
            app.page = Page::Settings;
        }
    });
}

fn settings(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let mut r = app.cfg.recording.clone();
    super::card(ui, pal.card, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tr!("Carpeta")).strong());
        let folder = root(app);
        ui.horizontal(|ui| {
            ui.label(folder.display().to_string());
            if ui.button(tr!("Abrir")).clicked() {
                open_folder(&folder);
            }
            if ui
                .add_enabled(
                    !app.backend.is_simulated(),
                    egui::Button::new(tr!("Cambiar…")),
                )
                .on_hover_text(tr!("Las grabaciones que ya tienes se quedan donde están."))
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new().set_directory(&folder).pick_folder() {
                    r.folder = p;
                }
            }
            if !r.folder.as_os_str().is_empty() && ui.button(tr!("Usar la de siempre")).clicked() {
                r.folder = PathBuf::new();
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new(tr!("Espacio")).strong());
        ui.horizontal(|ui| {
            ui.label(tr!("Espacio máximo para las grabaciones"));
            ui.add(
                egui::Slider::new(&mut r.max_gb, 1.0..=500.0)
                    .suffix(" GB")
                    .logarithmic(true)
                    .fixed_decimals(0),
            )
            .on_hover_text(tr!("Al superarlo se borran las sesiones más antiguas, salvo las marcadas como «Conservar siempre». Los sonidos del soundboard no se tocan."));
        });
        ui.horizontal(|ui| {
            ui.label(tr!("Dejar de grabar si quedan libres menos de"));
            ui.add(
                egui::Slider::new(&mut r.min_free_gb, 0.5..=100.0)
                    .suffix(" GB")
                    .logarithmic(true)
                    .fixed_decimals(1),
            );
        });
        ui.label(
            RichText::new(tr!(
                "Una hora ocupa unos 345 MB por pista (690 MB en estéreo) a 48 kHz."
            ))
            .weak()
            .small(),
        );
        ui.add_space(6.0);
        ui.label(RichText::new(tr!("Grabaciones a mano")).strong());
        format_editor(ui, &mut r.format);
        ui.add_space(6.0);
        ui.label(RichText::new(tr!("Atajos")).strong());
        use audioflow_config::HotkeyAction as H;
        for a in [
            H::RecordStart,
            H::RecordPause,
            H::RecordStop,
            H::RecordMarker,
            H::SuspendRules,
        ] {
            shortcut(app, ui, a);
        }
    });
    if r != app.cfg.recording {
        app.cfg.recording = r;
        app.recording.touch();
        app.recording.sessions_at = None;
        app.mark_dirty();
    }
}

/// Explains what automatic recording does before it is used for the first time.
fn consent(app: &mut AudioFlowApp, ui: &mut Ui) {
    let Some(what) = app.recording.consent else {
        return;
    };
    let mut answer = None;
    egui::Modal::new(egui::Id::unique("rec-consent")).show(ui.ctx(), |ui| {
        ui.set_max_width(520.0);
        ui.label(RichText::new(tr!("Antes de activarlo")).size(18.0).strong());
        ui.add_space(4.0);
        for t in [
            tr!("AudioFlow escuchará los canales que elijas, aunque la ventana esté cerrada en la bandeja, y verás en la ventana y en el icono cuándo está grabando."),
            tr!("Para incluir los segundos anteriores guarda un poco de audio en la memoria del equipo. Se va borrando solo y no llega al disco si no se graba."),
            tr!("Todo se queda en este equipo: nada se envía a Internet."),
            tr!("Grabar una conversación puede requerir el permiso de los demás participantes. Pídelo antes: es tu responsabilidad."),
            tr!("Puedes detenerlo o suspenderlo en cualquier momento desde aquí, la bandeja o un atajo."),
        ] {
            ui.label(format!("• {t}"));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(RichText::new(tr!("Entendido, activar")).strong()).clicked() {
                answer = Some(true);
            }
            if ui.button(tr!("Cancelar")).clicked() {
                answer = Some(false);
            }
        });
    });
    let Some(yes) = answer else { return };
    app.recording.consent = None;
    if yes {
        let r = &mut app.cfg.recording;
        r.notice_accepted = true;
        match what {
            Consent::Replay => r.replay.enabled = true,
            Consent::Rule(id) => {
                if let Some(rule) = r.rules.iter_mut().find(|r| r.id == id) {
                    rule.enabled = true;
                }
            }
        }
        app.recording.touch();
        app.mark_dirty();
    }
}
