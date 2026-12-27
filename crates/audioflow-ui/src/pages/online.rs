//! «Explorar MyInstants» view of the soundboard: search sounds online, listen to
//! them privately, launch them once, or add them to the soundboard for good.
//!
//! Network access happens only here and only on a user action (opening the view,
//! searching, changing page, or using a sound); each request runs on its own
//! thread so the interface never waits for it.

use audioflow_i18n::{lookup, tr, trf};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use audioflow_config::SoundDef;
use audioflow_soundboard::online::{self, OnlineSound, Query, CATEGORIES};
use audioflow_soundboard::{decode, OUT_RATE, SOUNDBOARD_ENDPOINT};
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::theme::{palette, rgb};

/// Sound id for one-off launches (never saved).
const LAUNCH_ID: u32 = u32::MAX - 2;
const PREVIEW_MAX_SECS: f64 = 60.0;
const CARD_W: f32 = 250.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Preview,
    Launch,
    Add,
}

enum Msg {
    List(u64, Result<Vec<OnlineSound>, String>),
    /// Mono samples for the private preview.
    Preview(OnlineSound, Result<Vec<f32>, String>),
    Launch(OnlineSound, Result<PathBuf, String>),
    Add(OnlineSound, Result<PathBuf, String>),
}

pub struct OnlineState {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    text: String,
    query: Query,
    page: u32,
    results: Vec<OnlineSound>,
    error: Option<String>,
    loading: bool,
    /// Tag of the latest listing request; older answers are dropped.
    request: u64,
    opened: bool,
    /// Media paths with a download in progress.
    busy: HashSet<String>,
    previewing: Option<String>,
}

impl Default for OnlineState {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            text: String::new(),
            query: Query::default(),
            page: 1,
            results: Vec::new(),
            error: None,
            loading: false,
            request: 0,
            opened: false,
            busy: HashSet::new(),
            previewing: None,
        }
    }
}

/// Folder with the sounds downloaded for good.
pub fn downloads_dir(app: &AudioFlowApp) -> PathBuf {
    super::voices::sounds_dir(app).join(crate::folders::ONLINE[0])
}

fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("AudioFlow-online")
}

/// Site colours can be near white; darken them so white text stays legible.
fn readable(c: [u8; 3]) -> [u8; 3] {
    let lum = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    let k = (125.0 / lum.max(1.0)).min(1.0);
    c.map(|v| (v as f32 * k) as u8)
}

fn load(app: &mut AudioFlowApp, query: Query, page: u32) {
    let st = &mut app.online;
    st.request += 1;
    st.loading = true;
    st.error = None;
    st.query = query.clone();
    st.page = page;
    let (tx, id) = (st.tx.clone(), st.request);
    std::thread::spawn(move || {
        let r = online::list(&query, page).map_err(|e| e.to_string());
        let _ = tx.send(Msg::List(id, r));
    });
}

/// Keeps a permanent copy in `dir`, reusing the one already heard if possible.
fn save_copy(s: &OnlineSound, dir: &Path) -> Result<PathBuf, String> {
    let (cached, dest) = (cache_dir().join(s.file_name()), dir.join(s.file_name()));
    if cached.exists() && !dest.exists() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::copy(&cached, &dest).map_err(|e| e.to_string())?;
        return Ok(dest);
    }
    online::download(s, dir).map_err(|e| e.to_string())
}

fn mono_preview(s: &OnlineSound) -> Result<Vec<f32>, String> {
    let path = online::download(s, &cache_dir()).map_err(|e| e.to_string())?;
    let pcm = decode::decode_all(&path, PREVIEW_MAX_SECS)
        .map_err(|e| e.to_string())?
        .ok_or(tr!("dura más de un minuto: añádelo para escucharlo"))?;
    Ok(pcm.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect())
}

fn start(app: &mut AudioFlowApp, s: OnlineSound, what: Use) {
    let dir = downloads_dir(app);
    let tx = app.online.tx.clone();
    app.online.busy.insert(s.media.clone());
    std::thread::spawn(move || {
        let msg = match what {
            Use::Preview => {
                let r = mono_preview(&s);
                Msg::Preview(s, r)
            }
            Use::Launch => {
                let r = online::download(&s, &cache_dir()).map_err(|e| e.to_string());
                Msg::Launch(s, r)
            }
            Use::Add => {
                let r = save_copy(&s, &dir);
                Msg::Add(s, r)
            }
        };
        let _ = tx.send(msg);
    });
}

fn poll(app: &mut AudioFlowApp) {
    while let Ok(msg) = app.online.rx.try_recv() {
        match msg {
            Msg::List(id, r) => {
                let st = &mut app.online;
                if id != st.request {
                    continue;
                }
                st.loading = false;
                match r {
                    Ok(l) => st.results = l,
                    Err(e) => {
                        st.results.clear();
                        st.error = Some(e);
                    }
                }
            }
            Msg::Preview(s, r) => {
                app.online.busy.remove(&s.media);
                match r {
                    Ok(samples) => {
                        crate::preview::play(app, samples, OUT_RATE);
                        app.online.previewing = Some(s.media);
                    }
                    Err(e) => app.toast(trf!("«{}»: {e}", s.name), true),
                }
            }
            Msg::Launch(s, r) => {
                app.online.busy.remove(&s.media);
                let played = r.and_then(|path| {
                    let def = SoundDef {
                        id: LAUNCH_ID,
                        name: s.name.clone(),
                        path,
                        ..SoundDef::default()
                    };
                    app.sources.play_sound(&def).map_err(|e| e.to_string())
                });
                if let Err(e) = played {
                    app.toast(trf!("«{}»: {e}", s.name), true);
                }
            }
            Msg::Add(s, r) => {
                app.online.busy.remove(&s.media);
                match r {
                    Ok(path) if app.cfg.soundboard.sounds.iter().any(|x| x.path == path) => {}
                    Ok(path) => {
                        app.cfg.soundboard.add(SoundDef {
                            name: s.name.clone(),
                            path,
                            category: "MyInstants".into(),
                            color: readable(s.color),
                            ..SoundDef::default()
                        });
                        app.mark_dirty();
                        app.toast(trf!("«{}» añadido al soundboard", s.name), false);
                    }
                    Err(e) => app.toast(trf!("«{}»: {e}", s.name), true),
                }
            }
        }
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    poll(app);
    let mut go: Option<(Query, u32)> = None;
    if !app.online.opened {
        app.online.opened = true;
        go = Some((Query::Popular, 1));
    }

    ui.horizontal_wrapped(|ui| {
        let st = &mut app.online;
        let r = ui.add(
            egui::TextEdit::singleline(&mut st.text)
                .hint_text(tr!("🔍 Buscar en MyInstants…"))
                .desired_width(240.0)
                .char_limit(100),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button(tr!("Buscar")).clicked() || enter) && !st.text.trim().is_empty() {
            go = Some((Query::Search(st.text.trim().to_string()), 1));
        }
        ui.separator();
        if ui
            .selectable_label(st.query == Query::Popular, tr!("Populares en España"))
            .clicked()
        {
            go = Some((Query::Popular, 1));
        }
        if ui
            .selectable_label(st.query == Query::Recent, tr!("Recientes"))
            .clicked()
        {
            go = Some((Query::Recent, 1));
        }
        let current = match &st.query {
            Query::Category(c) => CATEGORIES
                .iter()
                .find(|(s, _)| s == c)
                .map(|(_, l)| lookup(l)),
            _ => None,
        };
        egui::ComboBox::from_id_salt("online-cat")
            .selected_text(current.unwrap_or(tr!("Categorías")))
            .height(400.0)
            .show_ui(ui, |ui| {
                for (slug, label) in CATEGORIES {
                    let label = lookup(label);
                    if ui.selectable_label(current == Some(label), label).clicked() {
                        go = Some((Query::Category(slug.to_string()), 1));
                    }
                }
            });
        let stop = egui::Button::new(
            RichText::new(tr!("⏹ Detener"))
                .strong()
                .color(egui::Color32::WHITE),
        )
        .fill(pal.danger);
        if ui.add(stop).clicked() {
            app.preview.stop();
            app.sources.stop_all_sounds();
        }
        ui.hyperlink_to("myinstants.com", "https://www.myinstants.com");
    });
    ui.label(
        RichText::new(
            tr!("🎧 lo oyes solo tú · 📢 suena por el canal Soundboard (te oyen los demás) · «Añadir» lo guarda en tu soundboard. Los sonidos los suben los usuarios de MyInstants."),
        )
        .weak()
        .small(),
    );
    let routed = app.uses_endpoint(SOUNDBOARD_ENDPOINT);

    ui.horizontal(|ui| {
        let st = &app.online;
        if ui
            .add_enabled(
                st.page > 1 && !st.loading,
                egui::Button::new(tr!("◀ Anterior")),
            )
            .clicked()
        {
            go = Some((st.query.clone(), st.page - 1));
        }
        ui.label(trf!("Página {}", st.page));
        if ui
            .add_enabled(
                !st.results.is_empty() && !st.loading,
                egui::Button::new(tr!("Siguiente ▶")),
            )
            .clicked()
        {
            go = Some((st.query.clone(), st.page + 1));
        }
        if st.loading {
            ui.spinner();
            ui.label(tr!("Cargando…"));
        }
    });
    ui.add_space(6.0);

    if let Some(e) = app.online.error.clone() {
        ui.colored_label(pal.danger, e);
        if ui.button(tr!("Reintentar")).clicked() {
            go = Some((app.online.query.clone(), app.online.page));
        }
    } else if app.online.results.is_empty() && !app.online.loading && go.is_none() {
        ui.label(RichText::new(tr!("No hay más sonidos para esta búsqueda.")).weak());
    }

    let dir = downloads_dir(app);
    let added: HashSet<PathBuf> = app
        .cfg
        .soundboard
        .sounds
        .iter()
        .filter(|s| s.path.starts_with(&dir))
        .map(|s| s.path.clone())
        .collect();
    let mut action: Option<(OnlineSound, Use)> = None;
    let mut stop_preview = false;
    // A new scroll area per page, so each one starts at the top.
    egui::ScrollArea::vertical()
        .id_salt(("online", app.online.request))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for s in &app.online.results {
                    let busy = app.online.busy.contains(&s.media);
                    let listening = app.preview.is_playing()
                        && app.online.previewing.as_deref() == Some(&s.media);
                    let have = added.contains(&dir.join(s.file_name()));
                    ui.allocate_ui(egui::vec2(CARD_W, 74.0), |ui| {
                        super::card(ui, pal.card, |ui| {
                            ui.set_width(CARD_W - 24.0);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    super::color_swatch(ui, rgb(s.color));
                                    ui.add(
                                        egui::Label::new(RichText::new(&s.name).strong())
                                            .truncate(),
                                    )
                                    .on_hover_text(&s.name);
                                });
                                ui.horizontal(|ui| {
                                    let label = if listening { "⏹" } else { "🎧" };
                                    if ui
                                        .add_enabled(!busy, egui::Button::new(label))
                                        .on_hover_text(tr!("Escuchar solo yo"))
                                        .clicked()
                                    {
                                        if listening {
                                            stop_preview = true;
                                        } else {
                                            action = Some((s.clone(), Use::Preview));
                                        }
                                    }
                                    if ui
                                        .add_enabled(!busy && routed, egui::Button::new("📢"))
                                        .on_hover_text(tr!("Lanzar por el canal Soundboard"))
                                        .on_disabled_hover_text(tr!(
                                            "Ningún canal del mezclador usa el soundboard"
                                        ))
                                        .clicked()
                                    {
                                        action = Some((s.clone(), Use::Launch));
                                    }
                                    if have {
                                        ui.colored_label(pal.ok, tr!("✔ Añadido"));
                                    } else if ui
                                        .add_enabled(!busy, egui::Button::new(tr!("+ Añadir")))
                                        .clicked()
                                    {
                                        action = Some((s.clone(), Use::Add));
                                    }
                                    if busy {
                                        ui.spinner();
                                    }
                                });
                            });
                        });
                    });
                }
            });
        });

    if stop_preview {
        app.preview.stop();
    }
    if let Some((s, what)) = action {
        start(app, s, what);
    }
    if let Some((q, p)) = go {
        load(app, q, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole flow on the real app object with simulated devices and the real
    /// site: `cargo test -p audioflow-ui --lib -- --ignored`.
    #[test]
    #[ignore = "necesita Internet"]
    fn live_search_listen_launch_add_and_remove() {
        use audioflow_routing::{BusRole, EndpointRef};
        use std::time::{Duration, Instant};

        let ctx = egui::Context::default();
        let (mut app, sim) = crate::app::tests::simulated();
        let probe = sim.headphones_probe();
        app.assign_internal_sources();
        for b in app.graph_mut().buses.iter_mut() {
            if b.role == BusRole::Monitor {
                b.output.endpoint = Some(EndpointRef {
                    id: "sim-headphones".into(),
                    name: "sim".into(),
                });
                break;
            }
        }
        app.start_engine();
        let frame = |app: &mut AudioFlowApp| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
            out.textures_delta.clear();
        };
        let wait = |app: &mut AudioFlowApp, what: &str, ok: &dyn Fn(&AudioFlowApp) -> bool| {
            let t = Instant::now();
            loop {
                frame(app);
                if let Some(e) = app.toast.as_ref().filter(|t| t.error) {
                    panic!("{what}: {}", e.text);
                }
                if ok(app) {
                    return;
                }
                assert!(t.elapsed() < Duration::from_secs(20), "timeout: {what}");
                std::thread::sleep(Duration::from_millis(30));
            }
        };

        wait(&mut app, "popular", &|a| !a.online.results.is_empty());
        let popular = app.online.results.clone();
        load(&mut app, Query::Search("bruh".into()), 1);
        wait(&mut app, "search", &|a| {
            !a.online.loading && a.online.results != popular
        });
        let s = app.online.results[0].clone();
        assert!(s.name.to_lowercase().contains("bruh"), "{}", s.name);

        app.endpoints = app.with_engine(|e| e.endpoints().to_vec()).expect("engine");
        std::thread::sleep(Duration::from_millis(500));
        let _ = probe.take_peak();
        start(&mut app, s.clone(), Use::Launch);
        wait(&mut app, "launch", &|_| probe.take_peak() > 0.02);
        app.sources.stop_all_sounds();

        start(&mut app, s.clone(), Use::Preview);
        wait(&mut app, "preview", &|a| {
            a.preview.is_playing() && a.online.previewing.as_deref() == Some(&s.media)
        });
        app.preview.stop();

        let file = downloads_dir(&app).join(s.file_name());
        let _ = std::fs::remove_file(&file);
        start(&mut app, s.clone(), Use::Add);
        wait(&mut app, "add", &|a| !a.cfg.soundboard.sounds.is_empty());
        let def = app.cfg.soundboard.sounds[0].clone();
        assert_eq!((&def.name, &def.path), (&s.name, &file));
        assert!(file.exists());
        super::super::soundboard::remove_sound(&mut app, def.id);
        assert!(!file.exists() && app.cfg.soundboard.sounds.is_empty());
    }

    #[test]
    fn light_colours_are_darkened_and_dark_ones_kept() {
        assert_eq!(readable([20, 40, 60]), [20, 40, 60]);
        let c = readable([255, 255, 255]);
        assert!(c.iter().all(|v| *v < 130), "{c:?}");
    }
}
