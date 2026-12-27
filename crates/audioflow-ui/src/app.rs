use audioflow_i18n::{tr, trf};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use audioflow_config::{AppConfig, ConfigStore, LoadSource};
use audioflow_engine::{DeviceBackend, Direction, EndpointInfo, Engine, ParamChange};
use audioflow_routing::{Graph, NodeId};

use crate::widgets::MeterView;
use crate::{pages, theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Mixer,
    Routing,
    Filters,
    Soundboard,
    Player,
    Devices,
    Apps,
    Recordings,
    Editor,
    Diagnostics,
    Settings,
}

/// Start page. Debug builds honour `AUDIOFLOW_PAGE=mixer` (etc.) so the UI can
/// be checked or captured without clicking through it.
fn initial_page(last: &str) -> Page {
    #[cfg(debug_assertions)]
    if let Ok(want) = std::env::var("AUDIOFLOW_PAGE") {
        if let Some(p) = Page::from_name(&want) {
            return p;
        }
    }
    Page::from_name(last).unwrap_or(Page::Home)
}

impl Page {
    /// Spanish label ("Mezclador") or English variant name ("Mixer").
    pub fn from_name(want: &str) -> Option<Page> {
        Page::ALL
            .iter()
            .find(|(p, _, label)| {
                label.eq_ignore_ascii_case(want) || format!("{p:?}").eq_ignore_ascii_case(want)
            })
            .map(|(p, _, _)| *p)
    }

    pub const ALL: &[(Page, &'static str, &'static str)] = &[
        (Page::Home, "🏠", "Inicio"),
        (Page::Mixer, "☰", "Mezclador"),
        (Page::Routing, "🔀", "Routing"),
        (Page::Filters, "🔧", "Filtros"),
        (Page::Soundboard, "🔊", "Soundboard"),
        (Page::Player, "🎵", "Reproductor"),
        (Page::Devices, "🔌", "Dispositivos"),
        (Page::Apps, "🖥", "Aplicaciones"),
        (Page::Recordings, "⏺", "Grabaciones"),
        (Page::Editor, "✂", "Editor"),
        (Page::Diagnostics, "📈", "Diagnóstico"),
        (Page::Settings, "⚙", "Ajustes"),
    ];
}

pub type SharedEngine = Arc<Mutex<Option<Engine>>>;

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

pub struct AudioFlowApp {
    pub backend: Arc<dyn DeviceBackend>,
    pub sources: Arc<audioflow_soundboard::AudioSources>,
    pub sb_search: String,
    pub sb_category: Option<String>,
    pub sb_favorites_only: bool,
    /// Whether the `sonidos` folder has been scanned into the soundboard this run.
    pub sb_synced: bool,
    /// Clicking a sound assigns its key instead of playing it.
    pub sb_assign: bool,
    pub sb_view: pages::soundboard::View,
    pub online: pages::online::OnlineState,
    pub engine: SharedEngine,
    pub engine_error: Option<String>,
    pub cfg: AppConfig,
    pub store: Option<ConfigStore>,
    pub load_note: Option<String>,
    dirty: bool,
    last_change: Instant,
    pub page: Page,
    pub meters: HashMap<NodeId, MeterView>,
    /// Endpoint snapshot taken once per frame.
    pub endpoints: Vec<EndpointInfo>,
    pub pending_params: Vec<ParamChange>,
    pub needs_rebuild: bool,
    pub devices_changed: bool,
    pub toast: Option<Toast>,
    /// Temporary nodes created by device tests; never saved.
    pub test_nodes: Vec<NodeId>,
    pub selected_node: Option<NodeId>,
    pub rename: Option<(NodeId, String)>,
    pub show_hidden: bool,
    /// Diagnostic report on the screen.
    pub show_report: bool,
    pub show_inactive_devices: bool,
    pub pair_pick: (Option<String>, Option<String>),
    pub profiles: pages::profiles::ProfilesState,
    /// First-run assistant, while it is open.
    pub welcome: Option<pages::welcome::Welcome>,
    pub confirm_reset: bool,
    pub sessions: pages::apps::SessionsState,
    pub voices: pages::voices::VoicesState,
    pub cables: pages::cables::CablesState,
    pub recording: pages::recordings::RecordingState,
    pub editor: pages::editor::EditorState,
    pub preview: crate::preview::Preview,
    /// Set by the single-instance watcher when another launch asks to show us.
    show_request: Arc<std::sync::atomic::AtomicBool>,
    /// The installer wants to replace the program.
    quit_request: Arc<std::sync::atomic::AtomicBool>,
    pub restart_requested: bool,
    /// Everything is kept here (portable copy).
    pub data_dir: Option<std::path::PathBuf>,
    supervisor_stop: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
    applied_theme: Option<(audioflow_config::ThemeMode, [u8; 3])>,
    minimize_pending: bool,
    pub tray: Option<crate::tray::Tray>,
    pub hotkeys: Option<crate::hotkeys::Hotkeys>,
    pub tray_error: Option<String>,
    /// Which binding is waiting for a key press in the hotkeys editor.
    pub capture_hotkey: Option<crate::hotkeys::Target>,
    quitting: bool,
    hidden: bool,
    hwnd: Option<isize>,
    /// Quick-mixer (compact, always-on-top) layout active.
    pub compact: bool,
    layout_pending: Option<bool>,
    #[cfg(debug_assertions)]
    tour: Option<crate::tour::Tour>,
    /// Cached "start with Windows" state (None = not read yet).
    pub autostart: Option<bool>,
}

fn spawn_supervisor(engine: SharedEngine, stop: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("audioflow-supervisor".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Ok(mut g) = engine.lock() {
                    if let Some(e) = g.as_mut() {
                        e.tick();
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .ok()
}

impl AudioFlowApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        backend: Arc<dyn DeviceBackend>,
        sources: Arc<audioflow_soundboard::AudioSources>,
        opts: &crate::LaunchOptions,
    ) -> Self {
        // The names of a new configuration are written in it.
        crate::use_language(audioflow_config::Language::Auto);
        let location = match &opts.data_dir {
            Some(d) => Ok(ConfigStore::in_data_dir(d)),
            None => ConfigStore::default_location(),
        };
        let mut first_run = false;
        let (cfg, store, load_note) = match location {
            Ok(store) => match store.load() {
                Ok((cfg, src)) => {
                    first_run = src == LoadSource::Defaults;
                    let note = match src {
                        LoadSource::Backup => Some(tr!("La configuración principal estaba dañada: se ha restaurado la copia de seguridad.").into()),
                        _ => None,
                    };
                    (cfg, Some(store), note)
                }
                Err(e) => (
                    AppConfig::default(),
                    None,
                    Some(trf!(
                        "{e}. Se usan valores por defecto y NO se guardará para no sobrescribir."
                    )),
                ),
            },
            Err(e) => (AppConfig::default(), None, Some(e.to_string())),
        };
        // The hardware-free test mode reads the real configuration but never
        // writes it, so trying something in simulation cannot spoil it.
        let (store, load_note) = if backend.is_simulated() {
            (
                None,
                Some(tr!("Modo simulado: los cambios no se guardan.").to_string()),
            )
        } else {
            (store, load_note)
        };
        crate::use_language(cfg.ui.language);
        let engine: SharedEngine = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let page = initial_page(&cfg.ui.last_page);
        let mut app = Self {
            page,
            backend,
            sources,
            sb_search: String::new(),
            sb_category: None,
            sb_favorites_only: false,
            sb_synced: false,
            sb_assign: false,
            sb_view: Default::default(),
            online: Default::default(),
            engine: engine.clone(),
            engine_error: None,
            cfg,
            store,
            load_note,
            dirty: false,
            last_change: Instant::now(),
            meters: HashMap::new(),
            endpoints: Vec::new(),
            pending_params: Vec::new(),
            needs_rebuild: false,
            devices_changed: false,
            toast: None,
            test_nodes: Vec::new(),
            selected_node: None,
            rename: None,
            show_hidden: false,
            show_report: false,
            show_inactive_devices: false,
            pair_pick: (None, None),
            profiles: Default::default(),
            welcome: None,
            confirm_reset: false,
            sessions: Default::default(),
            voices: Default::default(),
            cables: Default::default(),
            recording: Default::default(),
            editor: Default::default(),
            preview: Default::default(),
            show_request: Default::default(),
            quit_request: Default::default(),
            restart_requested: false,
            supervisor_stop: stop.clone(),
            supervisor: spawn_supervisor(engine, stop),
            applied_theme: None,
            minimize_pending: opts.start_minimized,
            data_dir: opts.data_dir.clone(),
            tray: None,
            hotkeys: None,
            tray_error: None,
            capture_hotkey: None,
            quitting: false,
            hidden: false,
            compact: false,
            layout_pending: None,
            #[cfg(debug_assertions)]
            tour: None,
            autostart: None,
            hwnd: {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                cc.window_handle().ok().and_then(|h| match h.as_raw() {
                    RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                    _ => None,
                })
            },
        };
        if first_run && !app.cfg.ui.setup_completed && !opts.start_minimized {
            pages::welcome::open(&mut app);
        }
        app.find_moved_sounds();
        app.assign_internal_sources();
        app.sync_sources();
        app.start_engine();
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, app.cfg.ui.theme, app.cfg.ui.accent);
        #[cfg(debug_assertions)]
        {
            app.tour = crate::tour::Tour::from_env(&mut app);
            if app.tour.is_some() {
                return app;
            }
        }
        if !cfg!(test) {
            // Not in tests: they would act on the desktop of whoever runs them.
            app.connect_desktop(&cc.egui_ctx);
            if !app.backend.is_simulated() {
                audioflow_editor::clean_temp_files();
            }
        }
        app
    }

    /// The configuration keeps complete paths: after moving a portable copy they
    /// are corrected, so that the sounds keep their names, keys and volumes.
    fn find_moved_sounds(&mut self) {
        let dir = pages::voices::sounds_dir(self);
        let board = &mut self.cfg.soundboard;
        let mut found = false;
        for p in board
            .sounds
            .iter_mut()
            .map(|s| &mut s.path)
            .chain(&mut board.ignored)
        {
            if let Some(now) = crate::folders::moved(p, &dir) {
                *p = now;
                found = true;
            }
        }
        if found {
            self.mark_dirty();
        }
    }

    /// Tray icon and global hotkeys.
    fn connect_desktop(&mut self, ctx: &egui::Context) {
        let app = self;
        let names: Vec<String> = app.cfg.profiles.iter().map(|p| p.name.clone()).collect();
        match crate::tray::Tray::new(ctx, app.cfg.ui.accent, &names, app.cfg.active_profile) {
            Ok(t) => app.tray = Some(t),
            Err(e) => app.tray_error = Some(trf!("bandeja del sistema no disponible: {e}")),
        }
        match crate::hotkeys::Hotkeys::new(ctx) {
            Ok(mut h) => {
                h.apply(&app.cfg);
                app.hotkeys = Some(h);
            }
            Err(e) => app.tray_error = Some(trf!("atajos globales no disponibles: {e}")),
        }
    }

    pub fn start_engine(&mut self) {
        let graph = self.cfg.graph().clone();
        let mut slot = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        // Stops playing at once; its devices are released in the background so a
        // slow driver cannot freeze the window.
        if let Some(old) = slot.take() {
            old.shutdown();
        }
        match Engine::start(
            self.backend.clone(),
            self.cfg.engine.clone(),
            self.cfg.devices.clone(),
            graph,
        ) {
            Ok(e) => {
                *slot = Some(e);
                self.engine_error = None;
            }
            Err(e) => self.engine_error = Some(e.to_string()),
        }
    }

    /// Gives every channel with the Soundboard role and no source the internal
    /// soundboard endpoint (all profiles). Done at startup only.
    pub(crate) fn assign_internal_sources(&mut self) {
        use audioflow_routing::{EndpointRef, InputRole, InputSource};
        let mut changed = false;
        for p in self.cfg.profiles.iter_mut() {
            for i in p.graph.inputs.iter_mut() {
                if i.role == InputRole::Soundboard && i.source == InputSource::None {
                    i.source = InputSource::Capture {
                        endpoint: EndpointRef {
                            id: audioflow_soundboard::SOUNDBOARD_ENDPOINT.into(),
                            name: "AudioFlow Soundboard".into(),
                        },
                    };
                    changed = true;
                }
            }
        }
        if changed {
            self.mark_dirty();
        }
    }

    /// Pushes soundboard / player settings from the config into the live sources.
    pub fn sync_sources(&self) {
        let sb = &self.cfg.soundboard;
        self.sources
            .set_soundboard_master(sb.master_db, sb.max_voices);
        let pl = &self.cfg.player;
        self.sources.with_player(|p| {
            p.playlist = pl.playlist.clone();
            p.shuffle = pl.shuffle;
            p.repeat = pl.repeat;
            p.fade_ms = pl.fade_ms;
            p.mixer.master_db = pl.volume_db;
        });
    }

    /// Whether any channel of the active profile uses the given internal endpoint.
    pub fn uses_endpoint(&self, id: &str) -> bool {
        self.graph()
            .inputs
            .iter()
            .any(|i| i.source.endpoint().is_some_and(|e| e.id == id))
    }

    pub fn with_engine<R>(&self, f: impl FnOnce(&mut Engine) -> R) -> Option<R> {
        let mut g = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        g.as_mut().map(f)
    }

    /// Diagnostic report without anything personal.
    pub fn report(&self) -> String {
        let g = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        crate::report::text(g.as_ref(), self.backend.is_simulated(), &self.cfg)
    }

    pub fn graph(&self) -> &Graph {
        self.cfg.graph()
    }

    pub fn graph_mut(&mut self) -> &mut Graph {
        self.cfg.graph_mut()
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.last_change = Instant::now();
    }

    /// Queue a real-time parameter change (model already updated by the caller).
    pub fn param(&mut self, c: ParamChange) {
        self.pending_params.push(c);
        self.mark_dirty();
    }

    pub fn structural(&mut self) {
        self.needs_rebuild = true;
        self.mark_dirty();
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    pub fn endpoint(&self, id: &str) -> Option<&EndpointInfo> {
        self.endpoints.iter().find(|e| e.id == id)
    }

    pub fn endpoint_label(&self, e: &EndpointInfo) -> String {
        let base = self.cfg.devices.alias_or(&e.id, &e.name);
        if base == e.name {
            base.to_string()
        } else {
            format!("{base} — {}", e.name)
        }
    }

    pub fn active_endpoints(&self, dir: Direction) -> Vec<EndpointInfo> {
        self.endpoints
            .iter()
            .filter(|e| e.direction == dir && e.is_active() && !self.cfg.devices.is_disabled(&e.id))
            .cloned()
            .collect()
    }

    fn flush(&mut self) {
        let params = std::mem::take(&mut self.pending_params);
        let rebuild = std::mem::take(&mut self.needs_rebuild);
        let devices = std::mem::take(&mut self.devices_changed).then(|| self.cfg.devices.clone());
        let graph = rebuild.then(|| self.cfg.graph().clone());
        if params.is_empty() && graph.is_none() && devices.is_none() {
            return;
        }
        let res = self.with_engine(|e| -> Result<(), String> {
            if let Some(d) = devices {
                e.set_device_settings(d).map_err(|x| x.to_string())?;
            }
            if let Some(g) = graph {
                e.apply_graph(g).map_err(|x| x.to_string())?;
            } else {
                for p in params {
                    e.set_param(p).map_err(|x| x.to_string())?;
                }
            }
            Ok(())
        });
        if let Some(Err(e)) = res {
            self.toast(e, true);
        }
    }

    fn save_if_due(&mut self, force: bool) {
        if !self.dirty || (!force && self.last_change.elapsed() < Duration::from_millis(800)) {
            return;
        }
        let Some(store) = &self.store else { return };
        let mut cfg = self.cfg.clone();
        // Never persist temporary test nodes.
        for id in &self.test_nodes {
            let _ = cfg.graph_mut().remove_node(*id);
        }
        match store.save(&cfg) {
            Ok(()) => self.dirty = false,
            Err(e) => {
                self.dirty = false;
                self.toast(trf!("No se pudo guardar la configuración: {e}"), true);
            }
        }
    }

    fn poll_engine_state(&mut self) {
        let ids: Vec<NodeId> = self
            .graph()
            .inputs
            .iter()
            .map(|i| i.id)
            .chain(self.graph().buses.iter().map(|b| b.id))
            .collect();
        let mut readings = Vec::with_capacity(ids.len());
        let endpoints = self.with_engine(|e| {
            for id in &ids {
                if let Some(m) = e.meter(*id) {
                    readings.push((*id, m.take()));
                }
            }
            e.endpoints().to_vec()
        });
        if let Some(eps) = endpoints {
            self.endpoints = eps;
        }
        for (id, r) in readings {
            self.meters.entry(id).or_default().update(r);
        }
        self.meters.retain(|id, _| ids.contains(id));
    }

    pub fn reset_clip(&self, id: NodeId) {
        self.with_engine(|e| {
            if let Some(m) = e.meter(id) {
                m.reset_clip();
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let pal = theme::palette(self.cfg.ui.theme, self.cfg.ui.accent);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("◉ AudioFlow")
                    .size(20.0)
                    .strong()
                    .color(pal.accent),
            );
        });
        ui.add_space(14.0);
        // Takes its place first: the pages scroll in what is left.
        egui::Panel::bottom("nav-status").frame(egui::Frame::new()).show_separator_line(false).show(ui, |ui| ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(10.0);
            if let Some(s) = self.recording.summary() {
                let r = ui.add(
                    egui::Button::new(
                        egui::RichText::new(format!("● {}", s.to_uppercase()))
                            .strong()
                            .color(pal.danger),
                    )
                    .frame(false),
                );
                if r.on_hover_text(tr!("Ver las grabaciones")).clicked() {
                    self.page = Page::Recordings;
                }
            }
            if self.cfg.recording.replay.enabled {
                ui.label(egui::RichText::new(tr!("◌ Replay Buffer activo")).small().color(pal.warn))
                    .on_hover_text(tr!("Los últimos segundos de los canales elegidos están en memoria."));
            }
            let emergency = self.with_engine(|e| e.emergency()).unwrap_or(false);
            let (txt, fill) = if emergency {
                (tr!("▶ Reactivar envíos virtuales"), pal.warn)
            } else {
                (tr!("⏹ PÁNICO: cortar envíos virtuales"), pal.danger)
            };
            let b = egui::Button::new(egui::RichText::new(txt).strong().color(egui::Color32::WHITE)).fill(fill).min_size(egui::vec2(ui.available_width(), 36.0));
            if ui
                .add(b)
                .on_hover_text(tr!("Silencia al instante todo lo que sale hacia micrófonos/cables virtuales (Discord, OBS…). No afecta a tus auriculares."))
                .clicked()
            {
                self.with_engine(|e| e.set_emergency(!emergency));
            }
            if self.backend.is_simulated() {
                ui.label(egui::RichText::new(tr!("MODO SIMULADO — sin audio real")).strong().color(pal.warn));
            }
        }));
        let gap = ui.spacing().item_spacing.y;
        let row = ui.available_height() / Page::ALL.len() as f32 - gap;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for &(page, icon, label) in Page::ALL {
                let label = audioflow_i18n::lookup(label);
                let selected = self.page == page;
                let text = egui::RichText::new(format!("{icon}  {label}")).size(15.0);
                let btn = egui::Button::new(text)
                    .fill(if selected {
                        pal.accent.gamma_multiply(0.25)
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .min_size(egui::vec2(ui.available_width(), row.clamp(24.0, 34.0)));
                if ui.add(btn).clicked() {
                    self.page = page;
                }
            }
        });
    }
}

/// Tray, hotkeys and window visibility.
impl AudioFlowApp {
    /// Closes the program even if it is set to stay in the tray.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        if self.compact {
            self.compact = false;
            self.layout_pending = Some(false);
        }
        self.reveal(ctx);
    }

    /// Opens the compact quick mixer near the tray, always on top.
    pub fn open_quick(&mut self, ctx: &egui::Context) {
        if !self.compact {
            self.compact = true;
            self.layout_pending = Some(true);
        }
        self.reveal(ctx);
    }

    fn reveal(&mut self, ctx: &egui::Context) {
        // eframe ignores its own "show" command while the window is hidden, so
        // restore it through Win32 and keep egui's view in sync afterwards.
        #[cfg(windows)]
        if let Some(h) = self.hwnd {
            audioflow_windows::window::show_and_focus(h);
        }
        self.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn mic_ids(&self) -> Vec<NodeId> {
        self.graph()
            .inputs
            .iter()
            .filter(|i| i.role == audioflow_routing::InputRole::Microphone)
            .map(|i| i.id)
            .collect()
    }

    /// True when every microphone-role channel is muted.
    pub fn mic_muted(&self) -> bool {
        let ids = self.mic_ids();
        !ids.is_empty()
            && ids
                .iter()
                .all(|id| self.graph().input(*id).is_some_and(|i| i.mute))
    }

    pub fn set_mic_muted(&mut self, muted: bool) {
        for id in self.mic_ids() {
            if let Some(i) = self.graph_mut().input_mut(id) {
                i.mute = muted;
            }
            self.param(ParamChange::InputMute(id, muted));
        }
    }

    fn switch_profile(&mut self, i: usize) {
        if i < self.cfg.profiles.len() && i != self.cfg.active_profile {
            pages::devices::stop_tests(self);
            self.cfg.active_profile = i;
            self.structural();
            self.toast(trf!("Perfil: {}", self.cfg.profiles[i].name), false);
        }
    }

    fn toggle_panic(&mut self) {
        let on = !self.with_engine(|e| e.emergency()).unwrap_or(false);
        self.with_engine(|e| e.set_emergency(on));
    }

    fn run_action(
        &mut self,
        ctx: &egui::Context,
        a: audioflow_config::HotkeyAction,
        pressed: bool,
    ) {
        use audioflow_config::HotkeyAction as H;
        match (a, pressed) {
            (H::PushToTalk, p) => self.set_mic_muted(!p),
            (H::PushToMute, p) => self.set_mic_muted(p),
            (_, false) => {}
            (H::ToggleMicMute, true) => {
                let m = !self.mic_muted();
                self.set_mic_muted(m);
            }
            (H::Panic, true) => self.toggle_panic(),
            (H::StopSoundboard, true) => self.sources.stop_all_sounds(),
            (H::ShowWindow, true) => self.show_window(ctx),
            (H::PlayerPlayPause, true) => self.sources.with_player(|p| p.toggle_pause()),
            (H::PlayerNext, true) => self.sources.with_player(|p| p.next()),
            (H::QuickMixer, true) => self.open_quick(ctx),
            (H::ToggleSoundKeys, true) => self.set_sound_keys(!self.cfg.soundboard.hotkeys_enabled),
            (H::RecordStart, true) => pages::recordings::start(self),
            (H::RecordPause, true) => pages::recordings::toggle_pause(self),
            (H::RecordStop, true) => pages::recordings::stop(self),
            (H::RecordMarker, true) => pages::recordings::marker(self),
            (H::SaveReplay, true) => pages::recordings::save_replay(self),
            (H::SuspendRules, true) => {
                let on = !self.cfg.recording.rules_suspended;
                pages::recordings::set_suspended(self, on);
            }
            (H::NextProfile, true) => {
                let n = self.cfg.profiles.len();
                self.switch_profile((self.cfg.active_profile + 1) % n.max(1));
            }
        }
    }

    /// Watches the single-instance events on a helper thread (the window may be
    /// hidden in the tray, where nothing else wakes the event loop).
    #[cfg(windows)]
    pub fn watch_requests(
        &self,
        ctx: &egui::Context,
        guard: Arc<audioflow_windows::instance::InstanceGuard>,
    ) {
        use audioflow_windows::instance::Request;
        let (show, quit) = (self.show_request.clone(), self.quit_request.clone());
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("audioflow-instance".into())
            .spawn(move || loop {
                let flag = match guard.wait_request(1_000) {
                    Some(Request::Show) => &show,
                    Some(Request::Quit) => &quit,
                    None => continue,
                };
                flag.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            });
    }

    /// Starts waiting for the key to give to `target`.
    pub fn start_capture(&mut self, target: crate::hotkeys::Target) {
        #[cfg(windows)]
        audioflow_windows::keys::flush();
        self.capture_hotkey = Some(target);
    }

    pub fn assign_hotkey(&mut self, target: crate::hotkeys::Target, keys: &str) {
        if let Some(old) = crate::hotkeys::assign(&mut self.cfg, target, keys) {
            let k = crate::hotkeys::pretty(keys);
            self.toast(trf!("{k} estaba en «{old}» y se ha cambiado"), false);
        }
        self.mark_dirty();
    }

    pub fn set_sound_keys(&mut self, on: bool) {
        self.cfg.soundboard.hotkeys_enabled = on;
        self.mark_dirty();
        let t = if on {
            tr!("Teclas de sonidos activadas")
        } else {
            tr!("Teclas de sonidos desactivadas")
        };
        self.toast(t, false);
    }

    /// Handles tray / hotkey events. Runs from `App::logic`, i.e. also while the
    /// window is hidden in the tray.
    fn background(&mut self, ctx: &egui::Context) {
        if self.quit_request.swap(false, Ordering::Relaxed) {
            self.quit(ctx);
        }
        if self.show_request.swap(false, Ordering::Relaxed) {
            self.show_window(ctx);
        }
        pages::voices::background(self);
        pages::recordings::background(self);
        pages::editor::background(self);
        if let Some(e) = self.preview.tick() {
            self.toast(trf!("No se pudo reproducir la vista previa: {e}"), true);
        }
        if self.hidden || self.recording.is_recording() {
            // Keep following devices and channels for the recorder while nothing
            // else wakes the event loop.
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if let Some(h) = self.hotkeys.as_mut() {
            if self.hidden {
                self.capture_hotkey = None;
            }
            // Do not fire bindings while the user is recording a new one, nor
            // with the key that was just recorded (wait until it is released).
            if self.capture_hotkey.is_some() {
                h.suspend();
            } else if h.is_suspended() && key_held() {
                ctx.request_repaint_after(Duration::from_millis(50));
            } else {
                h.apply(&self.cfg);
            }
        }
        let hits = self.hotkeys.as_ref().map(|h| h.poll()).unwrap_or_default();
        for hit in hits {
            match hit.target {
                crate::hotkeys::Target::Action(a) => self.run_action(ctx, a, hit.pressed),
                crate::hotkeys::Target::Sound(id) if hit.pressed => {
                    if let Some(s) = self
                        .cfg
                        .soundboard
                        .sounds
                        .iter()
                        .find(|s| s.id == id)
                        .cloned()
                    {
                        if let Err(e) = self.sources.play_sound(&s) {
                            self.toast(trf!("No se pudo reproducir «{}»: {e}", s.name), true);
                        }
                    }
                }
                crate::hotkeys::Target::Sound(_) => {}
            }
        }
        let actions = self.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
        for a in actions {
            use crate::tray::TrayAction as T;
            match a {
                T::Show => self.show_window(ctx),
                T::ToggleMicMute => {
                    let m = !self.mic_muted();
                    self.set_mic_muted(m);
                }
                T::TogglePanic => self.toggle_panic(),
                T::StopSounds => self.sources.stop_all_sounds(),
                T::QuickMixer => self.open_quick(ctx),
                T::Profile(i) => self.switch_profile(i),
                T::Record => {
                    if self.recording.is_recording() {
                        pages::recordings::stop(self);
                    } else {
                        pages::recordings::start(self);
                    }
                }
                T::SaveReplay => pages::recordings::save_replay(self),
                T::SuspendRules => {
                    let on = !self.cfg.recording.rules_suspended;
                    pages::recordings::set_suspended(self, on);
                }
                T::Quit if self.editor.has_unsaved() => {
                    self.show_window(ctx);
                    pages::editor::confirm_quit(self);
                }
                T::Quit => {
                    // A hidden window still has to process the close request.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    self.quit(ctx);
                }
            }
        }
        let state = crate::tray::TrayState {
            mic_muted: self.mic_muted(),
            panic: self.with_engine(|e| e.emergency()).unwrap_or(false),
            recording: self.recording.summary(),
            replay: self.cfg.recording.replay.enabled,
            rules: self.cfg.recording.rules.iter().any(|r| r.enabled),
            rules_suspended: self.cfg.recording.rules_suspended,
        };
        let names: Vec<String> = self.cfg.profiles.iter().map(|p| p.name.clone()).collect();
        let active = self.cfg.active_profile;
        if let Some(t) = self.tray.as_mut() {
            t.sync(&state, &names, active);
        }
        if self.hidden {
            // `ui` does not run while hidden: apply changes and save here.
            self.flush();
            self.save_if_due(false);
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

impl eframe::App for AudioFlowApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        if let Some(mut t) = self.tour.take() {
            t.step(self, ctx);
            self.tour = Some(t);
        }
        self.background(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Remember the page across restarts (saved with the rest of the config).
        let page = format!("{:?}", self.page);
        if self.cfg.ui.last_page != page {
            self.cfg.ui.last_page = page;
            self.mark_dirty();
        }
        if std::mem::take(&mut self.minimize_pending)
            || (self.cfg.ui.start_minimized && ctx.cumulative_pass_nr() == 0)
        {
            if self.tray.is_some() {
                self.hide_to_tray(&ctx);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }
        crate::use_language(self.cfg.ui.language);
        let want_theme = (self.cfg.ui.theme, self.cfg.ui.accent);
        if self.applied_theme != Some(want_theme) {
            theme::apply(&ctx, want_theme.0, want_theme.1);
            self.applied_theme = Some(want_theme);
        }

        // Closing with "run in background" keeps the engine alive: minimize instead.
        if ctx.input(|i| i.viewport().close_requested())
            && self.cfg.ui.run_in_background
            && !self.quitting
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.tray.is_some() {
                self.hide_to_tray(&ctx);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        } else if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.editor.has_unsaved()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.show_window(&ctx);
            pages::editor::confirm_quit(self);
        }

        if let Some(compact) = self.layout_pending.take() {
            use egui::ViewportCommand as V;
            if compact {
                let size = egui::vec2(380.0, 600.0);
                ctx.send_viewport_cmd(V::MinInnerSize(egui::vec2(320.0, 360.0)));
                ctx.send_viewport_cmd(V::InnerSize(size));
                ctx.send_viewport_cmd(V::WindowLevel(egui::WindowLevel::AlwaysOnTop));
                if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
                    ctx.send_viewport_cmd(V::OuterPosition(egui::pos2(
                        (m.x - size.x - 16.0).max(0.0),
                        (m.y - size.y - 72.0).max(0.0),
                    )));
                }
            } else {
                ctx.send_viewport_cmd(V::WindowLevel(egui::WindowLevel::Normal));
                ctx.send_viewport_cmd(V::MinInnerSize(egui::vec2(900.0, 560.0)));
                ctx.send_viewport_cmd(V::InnerSize(egui::vec2(1280.0, 800.0)));
            }
        }

        self.poll_engine_state();

        let pal = theme::palette(self.cfg.ui.theme, self.cfg.ui.accent);
        if self.compact {
            let mut act = None;
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(pal.panel).inner_margin(10))
                .show(ui, |ui| act = pages::quick::show(self, ui));
            match act {
                Some(pages::quick::QuickAction::OpenFull) => self.show_window(&ctx),
                Some(pages::quick::QuickAction::Hide) => self.hide_to_tray(&ctx),
                None => {}
            }
        } else {
            if self.welcome.is_some() {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(pal.panel).inner_margin(24))
                    .show(ui, |ui| pages::welcome::show(self, ui));
            } else {
                egui::Panel::left("nav")
                    .exact_size(210.0)
                    .frame(egui::Frame::new().fill(pal.bg).inner_margin(8))
                    .show(ui, |ui| self.sidebar(ui));

                if self.cfg.ui.pin_mixer && self.page != Page::Mixer {
                    egui::Panel::top("pinned-mixer")
                        .resizable(true)
                        .default_size(380.0)
                        .min_size(120.0)
                        .frame(egui::Frame::new().fill(pal.panel).inner_margin(12))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("pinned-mixer-scroll")
                                .show(ui, |ui| pages::mixer::show(self, ui));
                        });
                }

                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(pal.panel).inner_margin(16))
                    .show(ui, |ui| {
                        if let Some(note) = self.load_note.clone() {
                            ui.horizontal(|ui| {
                                ui.colored_label(pal.warn, format!("⚠ {note}"));
                                if ui.small_button(tr!("Entendido")).clicked() {
                                    self.load_note = None;
                                }
                            });
                        }
                        if let Some(err) = &self.engine_error {
                            ui.colored_label(
                                pal.danger,
                                trf!("El motor de audio no se pudo iniciar: {err}"),
                            );
                        }
                        // Re-scan the sonidos folder each time the Soundboard page is
                        // entered, so clips dropped into it show up without a restart.
                        if self.page != Page::Soundboard {
                            self.sb_synced = false;
                            self.sb_assign = false;
                        }
                        // Leaving the page where a key was being assigned cancels it.
                        let sound =
                            matches!(self.capture_hotkey, Some(crate::hotkeys::Target::Sound(_)));
                        let here = match self.page {
                            Page::Soundboard | Page::Editor => sound,
                            Page::Settings => !sound,
                            _ => false,
                        };
                        if !here {
                            self.capture_hotkey = None;
                        }
                        if self.page != Page::Editor {
                            pages::editor::leave(self);
                        }
                        match self.page {
                            Page::Home => {
                                egui::ScrollArea::vertical()
                                    .show(ui, |ui| pages::home::show(self, ui));
                            }
                            Page::Mixer => pages::mixer::show(self, ui),
                            Page::Routing => pages::routing::show(self, ui),
                            Page::Filters => pages::filters::show(self, ui),
                            Page::Soundboard => pages::soundboard::show(self, ui),
                            Page::Player => pages::player::show(self, ui),
                            Page::Devices => pages::devices::show(self, ui),
                            Page::Apps => pages::apps::show(self, ui),
                            Page::Recordings => pages::recordings::show(self, ui),
                            Page::Editor => pages::editor::show(self, ui),
                            Page::Diagnostics => {
                                egui::ScrollArea::both()
                                    .show(ui, |ui| pages::diagnostics::show(self, ui));
                            }
                            Page::Settings => pages::settings::show(self, ui),
                        }
                    });
            }
        }

        if let Some(t) = &self.toast {
            if t.at.elapsed() > Duration::from_secs(6) {
                self.toast = None;
            } else {
                let color = if t.error { pal.danger } else { pal.ok };
                let text = t.text.clone();
                egui::Area::new(egui::Id::unique("toast"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0])
                    .show(&ctx, |ui| {
                        egui::Frame::new()
                            .fill(pal.card)
                            .stroke(egui::Stroke::new(1.0, color))
                            .corner_radius(8)
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.colored_label(color, text);
                            });
                    });
            }
        }

        self.flush();
        if std::mem::take(&mut self.restart_requested) {
            self.start_engine();
        }
        self.save_if_due(false);
        // ~30 fps for the meters while in use; ~8 fps when the window is in the
        // background, to keep GPU/driver work low.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        ctx.request_repaint_after(Duration::from_millis(if focused { 33 } else { 125 }));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_if_due(true);
        // Finish the recording files before the engine goes away.
        self.recording = Default::default();
        self.preview.stop();
        self.supervisor_stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.supervisor.take() {
            let _ = t.join();
        }
        // Release the devices before the process exits, without letting a hung
        // driver keep it alive.
        let engine = self.engine.lock().ok().and_then(|mut g| g.take());
        if let Some(e) = engine {
            let _ = e.shutdown().recv_timeout(Duration::from_secs(3));
        }
    }
}

/// Whether a numeric pad / macro key is still down.
fn key_held() -> bool {
    #[cfg(windows)]
    return audioflow_windows::keys::any_down();
    #[cfg(not(windows))]
    false
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use audioflow_config::{ChannelRef, Condition, RecordingRule};
    use audioflow_engine::sim::SimulatedBackend;
    use audioflow_routing::{EndpointRef, InputRole, InputSource};
    use audioflow_soundboard::{AudioSources, WithInternalSources};

    pub fn simulated() -> (AudioFlowApp, Arc<SimulatedBackend>) {
        let sources = AudioSources::new();
        let sim = Arc::new(SimulatedBackend::new());
        let backend = Arc::new(WithInternalSources::new(sim.clone(), sources.clone()));
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        // Tests never look at the configuration of whoever runs them.
        let opts = crate::LaunchOptions {
            simulated: true,
            start_minimized: false,
            data_dir: Some(std::env::temp_dir().join("audioflow-ui-tests")),
        };
        let mut app = AudioFlowApp::new(&cc, backend, sources, &opts);
        assert!(app.store.is_none(), "simulated mode must never save");
        app.welcome = None;
        app.cfg = Default::default();
        app.structural();
        (app, sim)
    }

    /// The whole chain with the window hidden: application → mixer channel →
    /// rule → separate files.
    #[test]
    fn a_rule_records_an_application_while_the_window_is_hidden() {
        let (mut app, sim) = simulated();
        sim.set_app_running("simapp.exe", false);
        let find = |app: &mut AudioFlowApp, role, source| {
            let g = app.graph_mut();
            let i = g.inputs.iter_mut().find(|i| i.role == role);
            let i = i.expect("default channel");
            i.source = source;
            ChannelRef::of(i)
        };
        let chat = find(
            &mut app,
            InputRole::Chat,
            InputSource::Application {
                process_name: "simapp.exe".into(),
                label: "Sim".into(),
            },
        );
        let mic = find(
            &mut app,
            InputRole::Microphone,
            InputSource::Capture {
                endpoint: EndpointRef {
                    id: "sim-mic".into(),
                    name: "sim".into(),
                },
            },
        );
        let mut rule = RecordingRule::conversation(chat, mic);
        rule.name = format!("Prueba {}", std::process::id());
        rule.enabled = true;
        rule.pre_s = 1.0;
        rule.silence_s = 1.0;
        if let Condition::Audio { detect, .. } = &mut rule.conditions[0] {
            detect.min_active_s = 0.5;
        }
        app.cfg.recording.add_rule(rule);
        app.hidden = true;
        let ctx = egui::Context::default();
        let run = |app: &mut AudioFlowApp, secs: f32, until: &dyn Fn(&AudioFlowApp) -> bool| {
            let t = Instant::now();
            while t.elapsed().as_secs_f32() < secs {
                app.background(&ctx);
                if until(app) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        // The microphone sounds all the time and the application is closed.
        assert!(!run(&mut app, 2.0, &|a| a.recording.is_recording()));
        assert!(app.mic_muted() || !app.recording.status.memory.is_empty());
        sim.set_app_running("simapp.exe", true);
        assert!(run(&mut app, 15.0, &|a| a.recording.is_recording()));
        let dir = app.recording.status.sessions[0].dir.clone();
        run(&mut app, 1.0, &|_| false);
        sim.set_app_running("simapp.exe", false);
        assert!(run(&mut app, 10.0, &|a| !a.recording.is_recording()));
        let s = audioflow_recording::SessionInfo::open(&dir).expect("session");
        assert!(s.manifest.finished);
        assert_eq!(s.manifest.tracks.len(), 2, "one file per channel");
        for t in &s.manifest.tracks {
            let mut r = audioflow_recording::WavReader::open(&dir.join(&t.file)).expect("wav");
            let v = r.read(0, r.frames as usize).expect("read");
            let peak = v.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.05, "{} has audio", t.name);
        }
        audioflow_recording::delete_session(&dir).expect("clean up");
    }
}
