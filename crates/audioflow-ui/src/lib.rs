//! AudioFlow desktop UI.
//!
//! The UI never touches audio buffers: it edits the configuration model, sends
//! parameter changes / graph snapshots to the [`Engine`], and reads lock-free
//! meters. A supervisor thread keeps ticking the engine (device recovery, garbage
//! collection) even while the window is minimized.

mod app;
mod folders;
mod hotkeys;
mod pages;
mod preview;
mod report;
mod theme;
#[cfg(debug_assertions)]
mod tour;
mod tray;
mod widgets;

use audioflow_i18n::{tr, trf, Lang};
use std::path::PathBuf;
use std::sync::Arc;

use audioflow_engine::DeviceBackend;

pub use app::AudioFlowApp;

pub struct LaunchOptions {
    /// Use the hardware-free simulated backend (clearly flagged in the UI).
    pub simulated: bool,
    pub start_minimized: bool,
    /// Keep configuration, sounds, recordings and window state here instead of
    /// in the user's folders.
    pub data_dir: Option<PathBuf>,
}

/// Shows the texts in the language chosen in the settings.
pub(crate) fn use_language(l: audioflow_config::Language) {
    use audioflow_config::Language;
    audioflow_i18n::set(match l {
        Language::Spanish => Lang::Spanish,
        Language::English => Lang::English,
        // The same everywhere the tests run.
        Language::Auto if cfg!(test) => Lang::Spanish,
        #[cfg(windows)]
        Language::Auto => Lang::from_tag(&audioflow_windows::language::ui()),
        #[cfg(not(windows))]
        Language::Auto => Lang::English,
    });
}

fn window() -> egui::ViewportBuilder {
    let w = egui::ViewportBuilder::default();
    #[cfg(debug_assertions)]
    if let Some(size) = tour::size() {
        return w
            .with_inner_size(size)
            .with_visible(false)
            .with_active(false);
    }
    w.with_inner_size([1280.0, 800.0])
}

/// Closes the AudioFlow that is running, if any, letting it save. `false` if it
/// is still there after `seconds`.
#[cfg(windows)]
pub fn quit_running(simulated: bool, seconds: u64) -> bool {
    audioflow_windows::instance::quit_running(simulated, std::time::Duration::from_secs(seconds))
}

pub fn run(opts: LaunchOptions) -> Result<(), String> {
    use_language(audioflow_config::Language::Auto);
    #[cfg(debug_assertions)]
    if tour::size().is_some() {
        use_language(tour::language());
    }
    // Only one AudioFlow at a time: a second launch just brings the running one
    // to the front (it would otherwise open the devices twice and overwrite the
    // other's saved configuration).
    #[cfg(windows)]
    let instance = match audioflow_windows::instance::acquire(opts.simulated) {
        Ok(audioflow_windows::instance::Acquire::First(g)) => Some(Arc::new(g)),
        Ok(audioflow_windows::instance::Acquire::AlreadyRunning) => {
            tracing::info!(
                "{}",
                tr!("AudioFlow ya está abierto: se muestra la ventana existente")
            );
            return Ok(());
        }
        Err(e) => {
            tracing::warn!("{}", trf!("no se pudo comprobar la instancia única: {e}"));
            None
        }
    };
    let hw: Arc<dyn DeviceBackend> = if opts.simulated {
        Arc::new(audioflow_engine::sim::SimulatedBackend::new().with_apps(&pages::apps::SIMULATED))
    } else {
        #[cfg(windows)]
        {
            Arc::new(audioflow_windows::WasapiBackend::new())
        }
        #[cfg(not(windows))]
        {
            return Err(tr!("AudioFlow requiere Windows (o --simulated)").into());
        }
    };
    let sources = audioflow_soundboard::AudioSources::new();
    let backend: Arc<dyn DeviceBackend> = Arc::new(audioflow_soundboard::WithInternalSources::new(
        hw,
        sources.clone(),
    ));
    // Trying things in simulation must not move the real window.
    let window_state = match &opts.data_dir {
        Some(d) => Some(d.join("ventana.ron")),
        None if opts.simulated => Some(std::env::temp_dir().join("AudioFlow simulado.ron")),
        None => None,
    };
    let native = eframe::NativeOptions {
        persistence_path: window_state,
        viewport: window()
            .with_title("AudioFlow")
            .with_min_inner_size([900.0, 560.0])
            .with_icon({
                let (rgba, width, height) = tray::icon_rgba([94, 129, 255], false);
                egui::IconData {
                    rgba,
                    width,
                    height,
                }
            }),
        // The tour asks for a size: a remembered one would win.
        persist_window: std::env::var_os("AUDIOFLOW_SHOTS").is_none(),
        ..Default::default()
    };
    eframe::run_native(
        "AudioFlow",
        native,
        Box::new(move |cc| {
            let app = AudioFlowApp::new(cc, backend, sources, &opts);
            #[cfg(windows)]
            if let Some(g) = instance {
                app.watch_requests(&cc.egui_ctx, g);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
