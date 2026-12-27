use audioflow_i18n::tr;
use std::time::{Duration, Instant};

use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::palette;

#[cfg(windows)]
use audioflow_windows::sessions::{list_sessions, set_session, AppSession};

#[derive(Default)]
pub struct SessionsState {
    #[cfg(windows)]
    list: Vec<AppSession>,
    last: Option<Instant>,
    error: Option<String>,
    apps: Vec<AudioApp>,
    apps_last: Option<Instant>,
}

/// Applications the simulated backend plays.
pub const SIMULATED: [&str; 4] = ["Discord.exe", "Spotify.exe", "Browser.exe", "Game.exe"];

/// A running application with an audio session, one per executable: what the
/// mixer offers as a per-application source.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioApp {
    /// Executable file name, e.g. "Discord.exe".
    pub exe: String,
    pub label: String,
    /// Currently playing (some session active).
    pub active: bool,
}

impl SessionsState {
    /// Cached list of audio applications (refresh with [`Self::refresh_audio_apps`]).
    pub fn audio_apps(&self) -> &[AudioApp] {
        &self.apps
    }

    /// Re-reads the Windows audio sessions if the cache is older than ~2 s.
    /// In simulation, the made-up ones: what is really open is nobody's business.
    pub fn refresh_audio_apps(&mut self, simulated: bool) {
        if self
            .apps_last
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.apps_last = Some(Instant::now());
        if simulated {
            self.apps = SIMULATED
                .iter()
                .map(|exe| AudioApp {
                    label: exe.trim_end_matches(".exe").into(),
                    exe: (*exe).into(),
                    active: true,
                })
                .collect();
            return;
        }
        #[cfg(windows)]
        if let Ok(list) = list_sessions() {
            let me = std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let mut apps: Vec<AudioApp> = Vec::new();
            for s in list {
                if s.is_system_sounds || s.exe.is_empty() || s.exe.eq_ignore_ascii_case(&me) {
                    continue;
                }
                match apps.iter_mut().find(|a| a.exe.eq_ignore_ascii_case(&s.exe)) {
                    Some(a) => a.active |= s.active,
                    None => apps.push(AudioApp {
                        label: s.label(),
                        exe: s.exe,
                        active: s.active,
                    }),
                }
            }
            apps.sort_by_key(|a| (!a.active, a.label.to_lowercase()));
            self.apps = apps;
        }
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    super::heading(
        ui,
        tr!("Aplicaciones"),
        tr!("Volumen de cada aplicación en Windows. Esto ajusta el volumen original de la app. Para procesar o enrutar su audio, elige la app como fuente de un canal del mezclador (sección «Aplicaciones») o envíala a un cable virtual."),
    );
    super::card(ui, pal.card, |ui| {
        ui.label(RichText::new(tr!("Cómo enrutar una aplicación a AudioFlow")).strong());
        ui.label(tr!("Rápido: en el mezclador, fuente de un canal → «Aplicaciones» → elige la app (Discord, Spotify, el navegador, un juego…). AudioFlow copia su audio; la app sigue sonando también por su salida, así que para no oírla dos veces usa el método limpio:"));
        ui.label(tr!("1. Windows: Configuración → Sistema → Sonido → Mezclador de volumen → elige la app y pon su salida en un cable (p. ej. «CABLE-A Input»)."));
        ui.label(tr!("2. AudioFlow: en el mezclador, pon como fuente de un canal el otro extremo («CABLE-A Output»)."));
        ui.label(tr!("3. Decide con los botones de envío quién la escucha: tú, el micrófono virtual, el streaming…"));
    });
    ui.add_space(8.0);

    if app.backend.is_simulated() {
        ui.colored_label(pal.warn, tr!("No disponible en modo simulado."));
        return;
    }
    #[cfg(windows)]
    {
        let st = &mut app.sessions;
        if st
            .last
            .is_none_or(|t| t.elapsed() > Duration::from_millis(1500))
        {
            st.last = Some(Instant::now());
            match list_sessions() {
                Ok(mut l) => {
                    l.retain(|s| !s.exe.is_empty() || s.is_system_sounds);
                    l.sort_by_key(|s| (!s.active, s.label().to_lowercase()));
                    st.list = l;
                    st.error = None;
                }
                Err(e) => st.error = Some(e.to_string()),
            }
        }
        if let Some(e) = &st.error {
            ui.colored_label(pal.danger, e);
        }
        let mut action: Option<(String, Option<f32>, Option<bool>)> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new("sessions")
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for h in [
                            tr!("Aplicación"),
                            tr!("Estado"),
                            tr!("Volumen"),
                            "",
                            tr!("Dispositivo"),
                        ] {
                            ui.label(RichText::new(h).weak());
                        }
                        ui.end_row();
                        for s in st.list.iter() {
                            ui.label(RichText::new(s.label()).strong())
                                .on_hover_text(format!("{}\nPID {}", s.exe_path, s.pid));
                            if s.active {
                                crate::widgets::chip(ui, tr!("sonando"), pal.ok);
                            } else {
                                crate::widgets::chip(ui, tr!("inactiva"), pal.text_dim);
                            }
                            let mut v = s.volume * 100.0;
                            if ui
                                .add(
                                    egui::Slider::new(&mut v, 0.0..=100.0)
                                        .suffix(" %")
                                        .integer(),
                                )
                                .changed()
                            {
                                action = Some((s.key.clone(), Some(v / 100.0), None));
                            }
                            let mut muted = s.muted;
                            if ui
                                .toggle_value(&mut muted, if s.muted { "🔇" } else { "🔊" })
                                .clicked()
                            {
                                action = Some((s.key.clone(), None, Some(muted)));
                            }
                            ui.label(RichText::new(&s.endpoint_name).small().weak());
                            ui.end_row();
                        }
                    });
            });
        if let Some((key, vol, mute)) = action {
            match set_session(&key, vol, mute) {
                Ok(true) => {
                    if let Some(s) = st.list.iter_mut().find(|s| s.key == key) {
                        if let Some(v) = vol {
                            s.volume = v;
                        }
                        if let Some(m) = mute {
                            s.muted = m;
                        }
                    }
                }
                Ok(false) => st.last = None,
                Err(e) => st.error = Some(e.to_string()),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (Duration::ZERO, Instant::now());
        ui.label(tr!("Solo disponible en Windows."));
    }
}
