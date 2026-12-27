//! Screenshots of every page without showing the window nor using the mouse
//! (debug builds only):
//!
//! ```text
//! AUDIOFLOW_SHOTS=out audioflow --simulated --data-dir target/demo
//! ```
//!
//! Options: `AUDIOFLOW_SHOT_SIZE=1280x800`, `AUDIOFLOW_SHOT_SCALE=1.5`,
//! `AUDIOFLOW_SHOT_THEME=light`, `AUDIOFLOW_SHOT_LANG=en` and `AUDIOFLOW_SHOT_ONLY=editor`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use egui::ViewportCommand;

use crate::app::{AudioFlowApp, Page};

/// Leaves the app in the state to capture.
pub type Setup = fn(&mut AudioFlowApp);
type Scene = (String, Box<dyn Fn(&mut AudioFlowApp)>);

pub struct Tour {
    dir: PathBuf,
    scenes: std::vec::IntoIter<Scene>,
    now: Option<Scene>,
    frames: u32,
    saved: Arc<AtomicBool>,
    /// Pixels of the picture.
    size: [f32; 2],
    /// Scale of the texts, like the one of Windows.
    scale: f32,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Requested size of the window.
pub fn size() -> Option<[f32; 2]> {
    var("AUDIOFLOW_SHOTS")?;
    let v = var("AUDIOFLOW_SHOT_SIZE").unwrap_or("1280x800".into());
    let (w, h) = v.split_once('x')?;
    Some([w.parse().ok()?, h.parse().ok()?])
}

/// Language of the captures.
pub fn language() -> audioflow_config::Language {
    match var("AUDIOFLOW_SHOT_LANG").as_deref() {
        Some("en") => audioflow_config::Language::English,
        _ => audioflow_config::Language::Spanish,
    }
}

impl Tour {
    pub fn from_env(app: &mut AudioFlowApp) -> Option<Self> {
        let dir = PathBuf::from(var("AUDIOFLOW_SHOTS")?);
        std::fs::create_dir_all(&dir).ok()?;
        if var("AUDIOFLOW_SHOT_THEME").is_some_and(|t| t == "light") {
            app.cfg.ui.theme = audioflow_config::ThemeMode::Light;
        }
        app.cfg.ui.language = language();
        crate::use_language(app.cfg.ui.language);
        // Said on every page by the panel on the left.
        app.load_note = None;
        let mut scenes: Vec<Scene> = Vec::new();
        for &(page, _, _) in Page::ALL {
            let name = format!("{page:?}").to_lowercase();
            scenes.push((name, Box::new(move |app| app.page = page)));
        }
        for (name, f) in crate::pages::recordings::scenes() {
            scenes.push((format!("recordings-{name}"), Box::new(f)));
        }
        for (name, f) in crate::pages::welcome::scenes() {
            scenes.push((format!("welcome-{name}"), Box::new(f)));
        }
        for (name, f) in crate::pages::profiles::scenes() {
            scenes.push((format!("profiles-{name}"), Box::new(f)));
        }
        for (name, f) in crate::pages::editor::scenes() {
            scenes.push((format!("editor-{name}"), Box::new(f)));
        }
        if let Some(only) = var("AUDIOFLOW_SHOT_ONLY") {
            scenes.retain(|s| s.0.contains(&only));
        }
        Some(Self {
            dir,
            scenes: scenes.into_iter(),
            now: None,
            frames: 0,
            saved: Default::default(),
            size: size()?,
            scale: var("AUDIOFLOW_SHOT_SCALE")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1.0),
        })
    }

    /// Called from `App::logic`: prepares a scene, lets it settle, shoots.
    pub fn step(&mut self, app: &mut AudioFlowApp, ctx: &egui::Context) {
        const SETTLE: u32 = 25;
        // Neither the size nor the scale depend on the monitor of whoever runs it.
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        ctx.set_zoom_factor(self.scale / native);
        let points = egui::Vec2::from(self.size) / ctx.pixels_per_point();
        ctx.request_repaint_after(std::time::Duration::from_millis(15));
        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        // A window still being created has no pixels to read.
        let now = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size());
        let fits = now.is_some_and(|s| (s - points).length() < 2.0);
        if !fits && now.is_some_and(|s| s.x > 1.0) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(points));
        }
        let ready = fits && !crate::pages::editor::drawing(app);
        self.frames += u32::from(ready);
        if self.now.is_none() {
            let Some(s) = self.scenes.next() else {
                app.quit(ctx);
                return;
            };
            app.welcome = None;
            app.profiles = Default::default();
            (s.1)(app);
            self.now = Some(s);
            self.frames = 0;
            self.saved.store(false, Ordering::Relaxed);
        }
        if self.frames == SETTLE {
            let name = self.now.as_ref().map(|s| s.0.clone()).unwrap_or_default();
            let (path, saved) = (self.dir.join(format!("{name}.bmp")), self.saved.clone());
            let done = move |img: Arc<egui::ColorImage>| {
                if let Err(e) = write_bmp(&path, &img) {
                    eprintln!("{}: {e}", path.display());
                }
                saved.store(true, Ordering::Relaxed);
            };
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
                done,
            )));
        }
        if self.frames > SETTLE && self.saved.load(Ordering::Relaxed) {
            self.now = None;
        }
    }
}

/// Uncompressed 32-bit BMP, which every viewer opens.
fn write_bmp(path: &Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = [img.width(), img.height()];
    let bytes = (w * h * 4) as u32;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"BM")?;
    for v in [54 + bytes, 0, 54, 40, w as u32] {
        f.write_all(&v.to_le_bytes())?;
    }
    // Negative height: rows from top to bottom.
    f.write_all(&(-(h as i32)).to_le_bytes())?;
    f.write_all(&[1, 0, 32, 0])?;
    for v in [0, bytes, 2_835, 2_835, 0, 0] {
        f.write_all(&u32::to_le_bytes(v))?;
    }
    for p in img.pixels() {
        f.write_all(&[p.b(), p.g(), p.r(), 255])?;
    }
    f.flush()
}
