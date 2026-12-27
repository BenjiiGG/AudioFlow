//! «Voces» section of the soundboard: text to speech, recording your own voice
//! as a sound, and a live voice changer on the microphone channel.

use audioflow_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use audioflow_config::SoundDef;
use audioflow_dsp::voice::{voice_presets, VoiceChanger, VoiceParams};
use audioflow_dsp::{FilterKind, FilterSpec};
use audioflow_engine::backend::{CaptureSink, StreamHandle, StreamInfo, StreamRequest};
use audioflow_engine::{Direction, ParamChange};
use audioflow_routing::{InputRole, InputSource};
use egui::{RichText, Ui};

use crate::app::AudioFlowApp;
use crate::folders::{self, named};
use crate::theme::palette;

const MAX_RECORD_SECONDS: usize = 60;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Tts,
    Record,
    Changer,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceEntry {
    pub id: String,
    pub name: String,
    pub language: String,
}

enum TtsJob {
    Voices(Result<Vec<VoiceEntry>, String>),
    Wav {
        save: bool,
        result: Result<Vec<u8>, String>,
    },
}

/// The microphone, which a helper thread opens: a driver may take seconds.
enum Mic {
    Opening(Receiver<Result<Box<dyn StreamHandle>, String>>),
    Open(Box<dyn StreamHandle>),
}

struct Recording {
    mic: Mic,
    samples: Arc<Mutex<Vec<f32>>>,
    format: Arc<Mutex<(u32, u16)>>,
    peak: Arc<AtomicU32>,
    started: Instant,
}

#[derive(Default)]
pub struct VoicesState {
    pub open: bool,
    tab: Tab,
    voices: Vec<VoiceEntry>,
    voices_requested: bool,
    voice: Option<String>,
    text: String,
    rate: f64,
    job: Option<Receiver<TtsJob>>,
    busy: bool,
    preview_counter: u32,
    last_preview: Option<PathBuf>,
    // Recording.
    rec_endpoint: Option<String>,
    recording: Option<Recording>,
    /// Last take: mono samples and rate.
    take: Option<(Vec<f32>, u32)>,
    take_name: String,
    take_effect: Option<usize>,
    // Voice changer custom values.
    custom: Option<VoiceParams>,
}

/// Folder where generated sounds (TTS, recordings) are stored, next to the config.
pub(crate) fn sounds_dir(app: &AudioFlowApp) -> PathBuf {
    if let Some(d) = &app.data_dir {
        return named(d, folders::SOUNDS);
    }
    app.store
        .as_ref()
        .and_then(|s| s.dir().parent().map(|p| named(p, folders::SOUNDS)))
        .unwrap_or_else(|| named(&std::env::temp_dir().join("AudioFlow"), folders::SOUNDS))
}

pub(crate) fn file_safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        tr!("voz").into()
    } else {
        s
    }
}

pub(crate) fn unique_path(dir: &Path, stem: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.wav"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).wav"));
        n += 1;
    }
    p
}

/// 16-bit PCM mono WAV.
fn wav_bytes(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
    }
    v
}

/// Applies a voice preset offline to a mono take.
fn apply_voice(samples: &[f32], rate: u32, p: VoiceParams) -> Vec<f32> {
    let mut vc = VoiceChanger::new(p, rate);
    let mut st: Vec<f32> = samples.iter().flat_map(|s| [*s, *s]).collect();
    vc.process(&mut st);
    st.chunks_exact(2).map(|f| f[0]).collect()
}

pub(crate) fn add_sound(app: &mut AudioFlowApp, path: PathBuf, name: String, category: &str) {
    match app.sources.preload(&path) {
        Ok(()) => {
            app.cfg.soundboard.add(SoundDef {
                name: name.clone(),
                path,
                category: category.into(),
                color: [120, 90, 200],
                ..SoundDef::default()
            });
            app.mark_dirty();
            app.toast(trf!("«{name}» añadido al soundboard"), false);
        }
        Err(e) => app.toast(trf!("No se pudo añadir «{name}»: {e}"), true),
    }
}

struct RecSink {
    samples: Arc<Mutex<Vec<f32>>>,
    format: Arc<Mutex<(u32, u16)>>,
    peak: Arc<AtomicU32>,
    max: usize,
}

impl CaptureSink for RecSink {
    fn on_start(&mut self, info: &StreamInfo) {
        if let Ok(mut f) = self.format.lock() {
            *f = (info.sample_rate, info.channels);
        }
        self.max = MAX_RECORD_SECONDS * info.sample_rate as usize * info.channels.max(1) as usize;
        if let Ok(mut s) = self.samples.lock() {
            s.reserve(self.max);
        }
    }
    fn on_frames(&mut self, data: &[f32]) {
        let p = data.iter().fold(0f32, |m, s| m.max(s.abs()));
        self.peak.fetch_max(p.to_bits(), Ordering::Relaxed);
        // Not the engine thread: a short lock on a pre-reserved buffer is fine.
        if let Ok(mut s) = self.samples.try_lock() {
            let room = self.max.saturating_sub(s.len());
            s.extend_from_slice(&data[..data.len().min(room)]);
        }
    }
}

pub fn show(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    poll_jobs(app);
    super::card(ui, pal.card, |ui| {
        ui.vertical(|ui| {
            let header =
                egui::CollapsingHeader::new(RichText::new(tr!("🎤 Voces")).strong().size(16.0))
                    .id_salt("voices-section")
                    .default_open(app.voices.open)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let t = &mut app.voices.tab;
                            ui.selectable_value(t, Tab::Tts, tr!("💬 Texto a voz"));
                            ui.selectable_value(t, Tab::Record, tr!("⏺ Grabar mi voz"));
                            ui.selectable_value(t, Tab::Changer, tr!("🎭 Cambiador de voz"));
                        });
                        ui.separator();
                        match app.voices.tab {
                            Tab::Tts => tts_ui(app, ui),
                            Tab::Record => record_ui(app, ui),
                            Tab::Changer => changer_ui(app, ui),
                        }
                    });
            app.voices.open = header.fully_open();
        });
    });
    if app.voices.busy || app.voices.recording.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn poll_jobs(app: &mut AudioFlowApp) {
    let Some(rx) = &app.voices.job else { return };
    let Ok(job) = rx.try_recv() else { return };
    app.voices.job = None;
    app.voices.busy = false;
    match job {
        TtsJob::Voices(Ok(v)) => {
            if app.voices.voice.is_none() {
                app.voices.voice = v.first().map(|v| v.id.clone());
            }
            app.voices.voices = v;
        }
        TtsJob::Voices(Err(e)) => {
            app.toast(trf!("No se pudieron leer las voces de Windows: {e}"), true)
        }
        TtsJob::Wav { result: Err(e), .. } => app.toast(trf!("Texto a voz: {e}"), true),
        TtsJob::Wav {
            save,
            result: Ok(wav),
        } => {
            let dir = sounds_dir(app);
            let sub = if save {
                named(&dir, folders::SPEECH)
            } else {
                std::env::temp_dir().join("AudioFlow-tts")
            };
            if let Err(e) = std::fs::create_dir_all(&sub) {
                app.toast(trf!("No se pudo crear {}: {e}", sub.display()), true);
                return;
            }
            let name = file_safe(&app.voices.text);
            let path = if save {
                unique_path(&sub, &name)
            } else {
                app.voices.preview_counter += 1;
                sub.join(format!("vista-previa-{}.wav", app.voices.preview_counter))
            };
            if let Err(e) = std::fs::write(&path, &wav) {
                app.toast(trf!("No se pudo guardar {}: {e}", path.display()), true);
                return;
            }
            if save {
                add_sound(app, path, name, tr!("Texto a voz"));
            } else {
                if let Some(old) = app.voices.last_preview.replace(path.clone()) {
                    let _ = std::fs::remove_file(old);
                }
                let def = SoundDef {
                    id: u32::MAX - 1,
                    name: tr!("Texto a voz").into(),
                    path,
                    ..SoundDef::default()
                };
                if let Err(e) = app.sources.play_sound(&def) {
                    app.toast(trf!("No se pudo reproducir: {e}"), true);
                }
            }
        }
    }
}

#[cfg(windows)]
fn start_voices_job(app: &mut AudioFlowApp) {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = audioflow_windows::tts::voices()
            .map(|v| {
                v.into_iter()
                    .map(|v| VoiceEntry {
                        id: v.id,
                        name: v.name,
                        language: v.language,
                    })
                    .collect()
            })
            .map_err(|e| e.message().to_string());
        let _ = tx.send(TtsJob::Voices(r));
    });
    app.voices.job = Some(rx);
    app.voices.busy = true;
}

#[cfg(windows)]
fn start_tts_job(app: &mut AudioFlowApp, save: bool) {
    let (tx, rx) = channel();
    let (text, voice, rate) = (
        app.voices.text.clone(),
        app.voices.voice.clone(),
        app.voices.rate,
    );
    std::thread::spawn(move || {
        let result = audioflow_windows::tts::synthesize_wav(&text, voice.as_deref(), rate)
            .map_err(|e| e.message().to_string());
        let _ = tx.send(TtsJob::Wav { save, result });
    });
    app.voices.job = Some(rx);
    app.voices.busy = true;
}

#[cfg(not(windows))]
fn start_voices_job(app: &mut AudioFlowApp) {
    app.voices.voices_requested = true;
}

#[cfg(not(windows))]
fn start_tts_job(app: &mut AudioFlowApp, _save: bool) {
    app.toast(tr!("Texto a voz solo disponible en Windows"), true);
}

/// Appends the clipboard text to the TTS field.
fn paste_into_text(app: &mut AudioFlowApp) {
    #[cfg(windows)]
    match audioflow_windows::clipboard::get_text() {
        Some(t) if !t.is_empty() => {
            if !app.voices.text.is_empty() && !app.voices.text.ends_with(['\n', ' ']) {
                app.voices.text.push(' ');
            }
            app.voices.text.push_str(t.trim_end_matches(['\r', '\n']));
        }
        _ => app.toast(tr!("El portapapeles no tiene texto."), false),
    }
    #[cfg(not(windows))]
    let _ = app;
}

fn tts_ui(app: &mut AudioFlowApp, ui: &mut Ui) {
    if app.voices.rate == 0.0 {
        app.voices.rate = 1.0;
    }
    if !app.voices.voices_requested && app.voices.job.is_none() {
        app.voices.voices_requested = true;
        start_voices_job(app);
    }
    ui.label(RichText::new(tr!("Escribe un texto y AudioFlow lo dice con una voz de Windows por el canal del soundboard (lo oyes tú y, si lo envías, el micrófono virtual).")).weak());
    ui.horizontal(|ui| {
        ui.label(tr!("Voz"));
        let st = &mut app.voices;
        let cur = st
            .voices
            .iter()
            .find(|v| Some(&v.id) == st.voice.as_ref())
            .map(|v| format!("{} ({})", v.name, v.language))
            .unwrap_or_else(|| {
                if st.voices.is_empty() {
                    tr!("Cargando voces…").into()
                } else {
                    tr!("Predeterminada").into()
                }
            });
        egui::ComboBox::from_id_salt("tts-voice")
            .width(240.0)
            .selected_text(cur)
            .show_ui(ui, |ui| {
                for v in &st.voices {
                    ui.selectable_value(
                        &mut st.voice,
                        Some(v.id.clone()),
                        format!("{} ({})", v.name, v.language),
                    );
                }
            });
        ui.label(tr!("Velocidad"));
        ui.add(
            egui::Slider::new(&mut st.rate, 0.5..=2.0)
                .fixed_decimals(1)
                .suffix("×"),
        );
    });
    ui.add(
        egui::TextEdit::multiline(&mut app.voices.text)
            .hint_text(tr!("Escribe o pega aquí lo que quieres que diga… (Ctrl+V)"))
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    ui.horizontal(|ui| {
        if ui
            .button(tr!("📋 Pegar"))
            .on_hover_text(tr!("Pega el texto copiado del portapapeles."))
            .clicked()
        {
            paste_into_text(app);
        }
        if !app.voices.text.is_empty() && ui.button(tr!("✕ Borrar")).clicked() {
            app.voices.text.clear();
        }
    });
    let can = !app.voices.text.trim().is_empty() && !app.voices.busy;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can, egui::Button::new(tr!("▶ Decir ahora")))
            .clicked()
        {
            start_tts_job(app, false);
        }
        if ui
            .add_enabled(can, egui::Button::new(tr!("+ Guardar como sonido")))
            .clicked()
        {
            start_tts_job(app, true);
        }
        if app.voices.busy {
            ui.spinner();
        }
    });
    ui.label(
        RichText::new(tr!(
            "Más voces: Configuración de Windows → Hora e idioma → Voz → Agregar voces."
        ))
        .weak()
        .small(),
    );
}

fn mic_endpoint(app: &AudioFlowApp) -> Option<String> {
    app.graph()
        .inputs
        .iter()
        .find(|i| i.role == InputRole::Microphone)
        .and_then(|i| match &i.source {
            InputSource::Capture { endpoint } => Some(endpoint.id.clone()),
            _ => None,
        })
}

fn record_ui(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    ui.label(RichText::new(trf!("Graba un clip con tu micrófono (máx. {MAX_RECORD_SECONDS} s) y guárdalo como sonido del soundboard.")).weak());
    if app.voices.rec_endpoint.is_none() {
        app.voices.rec_endpoint = mic_endpoint(app);
    }
    let mics = app.active_endpoints(Direction::Capture);
    ui.horizontal(|ui| {
        ui.label(tr!("Micrófono"));
        let cur = app
            .voices
            .rec_endpoint
            .as_ref()
            .and_then(|id| mics.iter().find(|e| &e.id == id))
            .map(|e| app.endpoint_label(e))
            .unwrap_or_else(|| tr!("Elegir…").into());
        let recording = app.voices.recording.is_some();
        ui.add_enabled_ui(!recording, |ui| {
            egui::ComboBox::from_id_salt("rec-mic")
                .width(280.0)
                .truncate()
                .selected_text(cur)
                .show_ui(ui, |ui| {
                    for e in &mics {
                        let label = app.endpoint_label(e);
                        ui.selectable_value(
                            &mut app.voices.rec_endpoint,
                            Some(e.id.clone()),
                            label,
                        );
                    }
                });
        });
    });

    if let Some(rec) = &app.voices.recording {
        let secs = rec.started.elapsed().as_secs_f32();
        let peak = f32::from_bits(rec.peak.swap(0, Ordering::Relaxed));
        let open = matches!(rec.mic, Mic::Open(_));
        ui.horizontal(|ui| {
            if open {
                ui.colored_label(pal.danger, trf!("● Grabando {secs:.1} s"));
                ui.add(egui::ProgressBar::new(peak.min(1.0)).desired_width(160.0));
            } else {
                ui.spinner();
                ui.label(tr!("Abriendo el micrófono…"));
            }
            if ui.button(tr!("■ Detener")).clicked() {
                stop_recording(app);
            }
        });
        return;
    }

    ui.horizontal(|ui| {
        let can = app.voices.rec_endpoint.is_some();
        if ui
            .add_enabled(
                can,
                egui::Button::new(RichText::new(tr!("⏺ Grabar")).color(pal.danger)),
            )
            .clicked()
        {
            start_recording(app);
        }
    });

    if app.voices.take.is_some() {
        ui.separator();
        let (len, rate) = app
            .voices
            .take
            .as_ref()
            .map(|(s, r)| (s.len(), *r))
            .unwrap_or((0, 1));
        ui.label(trf!("Toma de {:.1} s", len as f32 / rate as f32));
        ui.horizontal(|ui| {
            ui.label(tr!("Nombre"));
            ui.add(egui::TextEdit::singleline(&mut app.voices.take_name).desired_width(200.0));
            ui.label(tr!("Efecto"));
            let presets = voice_presets();
            let cur = app
                .voices
                .take_effect
                .map(|i| presets[i].0)
                .unwrap_or(tr!("Ninguno"));
            egui::ComboBox::from_id_salt("take-fx")
                .selected_text(cur)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.voices.take_effect, None, tr!("Ninguno"));
                    for (i, (n, _)) in presets.iter().enumerate() {
                        ui.selectable_value(&mut app.voices.take_effect, Some(i), *n);
                    }
                });
        });
        ui.horizontal(|ui| {
            if ui
                .button(tr!("▶ Escuchar"))
                .on_hover_text(tr!("Solo en tus auriculares: no lo oye nadie más."))
                .clicked()
            {
                save_take(app, false);
            }
            if ui.button(tr!("+ Guardar en el soundboard")).clicked() {
                save_take(app, true);
            }
            if ui.button(tr!("🗑 Descartar")).clicked() {
                app.voices.take = None;
            }
        });
    }
}

fn start_recording(app: &mut AudioFlowApp) {
    let Some(id) = app.voices.rec_endpoint.clone() else {
        return;
    };
    let samples = Arc::new(Mutex::new(Vec::new()));
    let format = Arc::new(Mutex::new((48_000u32, 1u16)));
    let peak = Arc::new(AtomicU32::new(0));
    let sink = RecSink {
        samples: samples.clone(),
        format: format.clone(),
        peak: peak.clone(),
        max: 0,
    };
    let (tx, rx) = channel();
    let backend = app.backend.clone();
    let open = move || {
        let r = backend.open_capture(&id, StreamRequest::default(), Box::new(sink));
        // If nobody waits any more, the microphone closes here.
        let _ = tx.send(r.map_err(|e| e.to_string()));
    };
    if let Err(e) = std::thread::Builder::new()
        .name("audioflow-voice-mic".into())
        .spawn(open)
    {
        app.toast(trf!("No se pudo abrir el micrófono: {e}"), true);
        return;
    }
    app.voices.take = None;
    app.voices.recording = Some(Recording {
        mic: Mic::Opening(rx),
        samples,
        format,
        peak,
        started: Instant::now(),
    });
}

/// Runs even with another page or no window on the screen: the microphone never
/// stays open for longer than a clip.
pub fn background(app: &mut AudioFlowApp) {
    let Some(rec) = &mut app.voices.recording else {
        return;
    };
    match &rec.mic {
        Mic::Opening(rx) => match rx.try_recv() {
            Ok(Ok(handle)) => {
                rec.mic = Mic::Open(handle);
                rec.started = Instant::now();
            }
            Ok(Err(e)) => {
                app.voices.recording = None;
                app.toast(trf!("No se pudo abrir el micrófono: {e}"), true);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => app.voices.recording = None,
        },
        Mic::Open(_) => {
            if rec.started.elapsed().as_secs() >= MAX_RECORD_SECONDS as u64 {
                stop_recording(app);
            }
        }
    }
}

fn stop_recording(app: &mut AudioFlowApp) {
    let Some(rec) = app.voices.recording.take() else {
        return;
    };
    let (rate, ch) = rec.format.lock().map(|f| *f).unwrap_or((48_000, 1));
    let Mic::Open(handle) = rec.mic else {
        return;
    };
    let data = rec.samples.lock().map(|s| s.clone()).unwrap_or_default();
    // Closing may also take its time.
    std::thread::spawn(move || drop(handle));
    let ch = ch.max(1) as usize;
    let mono: Vec<f32> = data
        .chunks_exact(ch)
        .map(|f| f.iter().sum::<f32>() / ch as f32)
        .collect();
    if mono.len() < rate as usize / 10 {
        app.toast(tr!("Grabación demasiado corta"), true);
        return;
    }
    app.voices.take_name = trf!("Mi voz {}", app.cfg.soundboard.sounds.len() + 1);
    app.voices.take = Some((mono, rate));
}

fn save_take(app: &mut AudioFlowApp, keep: bool) {
    let Some((samples, rate)) = app.voices.take.clone() else {
        return;
    };
    let samples = match app.voices.take_effect {
        Some(i) => apply_voice(&samples, rate, voice_presets()[i].1),
        None => samples,
    };
    if !keep {
        // Private preview: only in your headphones, never to the call/stream.
        crate::preview::play(app, samples, rate);
        return;
    }
    let dir = named(&sounds_dir(app), folders::MY_VOICE);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        app.toast(trf!("No se pudo crear {}: {e}", dir.display()), true);
        return;
    }
    let name = if app.voices.take_name.trim().is_empty() {
        tr!("Mi voz").to_string()
    } else {
        app.voices.take_name.trim().to_string()
    };
    let path = unique_path(&dir, &file_safe(&name));
    if let Err(e) = std::fs::write(&path, wav_bytes(&samples, rate)) {
        app.toast(trf!("No se pudo guardar {}: {e}", path.display()), true);
        return;
    }
    add_sound(app, path, name, tr!("Mi voz"));
    app.voices.take = None;
}

/// Index of the voice-changer filter on the microphone channel, if any.
fn changer_slot(
    app: &AudioFlowApp,
) -> Option<(audioflow_routing::NodeId, Option<(usize, FilterSpec)>)> {
    let mic = app
        .graph()
        .inputs
        .iter()
        .find(|i| i.role == InputRole::Microphone)?;
    let slot = mic
        .filters
        .iter()
        .enumerate()
        .find(|(_, f)| matches!(f.kind, FilterKind::VoiceChanger(_)))
        .map(|(i, f)| (i, *f));
    Some((mic.id, slot))
}

fn set_changer(app: &mut AudioFlowApp, params: Option<VoiceParams>) {
    let Some((node, slot)) = changer_slot(app) else {
        return;
    };
    match (slot, params) {
        (Some((index, mut spec)), p) => {
            spec.enabled = p.is_some();
            if let Some(p) = p {
                spec.kind = FilterKind::VoiceChanger(p);
            }
            if let Some(input) = app.graph_mut().input_mut(node) {
                input.filters[index] = spec;
            }
            app.param(ParamChange::Filter { node, index, spec });
        }
        (None, Some(p)) => {
            if let Some(input) = app.graph_mut().input_mut(node) {
                input
                    .filters
                    .push(FilterSpec::new(FilterKind::VoiceChanger(p)));
            }
            app.structural();
        }
        (None, None) => {}
    }
}

fn changer_ui(app: &mut AudioFlowApp, ui: &mut Ui) {
    let pal = palette(app.cfg.ui.theme, app.cfg.ui.accent);
    let Some((_, slot)) = changer_slot(app) else {
        ui.colored_label(
            pal.warn,
            tr!("Falta un canal con rol «Micrófono» en el mezclador."),
        );
        return;
    };
    let current = slot.and_then(|(_, s)| match s.kind {
        FilterKind::VoiceChanger(p) if s.enabled => Some(p),
        _ => None,
    });
    ui.label(RichText::new(tr!("Cambia tu voz en directo en el canal «Micrófono» (lo que reciben Discord, OBS… por el micrófono virtual). Añade unos 40 ms de retardo.")).weak());
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(current.is_none(), tr!("Desactivado"))
            .clicked()
        {
            set_changer(app, None);
        }
        for (name, p) in voice_presets() {
            let sel = current.is_some_and(|c| c == p);
            if ui.selectable_label(sel, name).clicked() {
                app.voices.custom = Some(p);
                set_changer(app, Some(p));
            }
        }
    });
    if let Some(mut p) = current.or(app.voices.custom) {
        ui.add_space(4.0);
        let mut changed = false;
        changed |= ui
            .add(
                egui::Slider::new(&mut p.pitch_semitones, -12.0..=12.0)
                    .text(tr!("Tono (semitonos)"))
                    .fixed_decimals(1),
            )
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut p.robot_hz, 0.0..=150.0)
                    .text(tr!("Robot (Hz, 0 = no)"))
                    .fixed_decimals(0),
            )
            .changed();
        let mut mix = p.mix * 100.0;
        if ui
            .add(
                egui::Slider::new(&mut mix, 0.0..=100.0)
                    .text(tr!("Mezcla"))
                    .suffix(" %")
                    .fixed_decimals(0),
            )
            .changed()
        {
            p.mix = mix / 100.0;
            changed = true;
        }
        if changed {
            app.voices.custom = Some(p);
            set_changer(app, Some(p));
        }
    }
    ui.label(RichText::new(tr!("También puedes añadirlo a cualquier canal desde Filtros → «+ Añadir filtro» → Cambiador de voz.")).weak().small());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_consistent() {
        let w = wav_bytes(&[0.0, 0.5, -0.5], 48_000);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes([w[4], w[5], w[6], w[7]]) as usize,
            w.len() - 8
        );
        assert_eq!(u32::from_le_bytes([w[40], w[41], w[42], w[43]]), 6);
    }

    #[test]
    fn a_clip_is_recorded_without_waiting_for_the_microphone() {
        let (mut app, _sim) = crate::app::tests::simulated();
        app.voices.rec_endpoint = Some("sim-mic".into());
        start_recording(&mut app);
        let opening = |a: &AudioFlowApp| {
            let r = a.voices.recording.as_ref();
            r.is_some_and(|r| matches!(r.mic, Mic::Opening(_)))
        };
        assert!(opening(&app));
        let t = Instant::now();
        while opening(&app) && t.elapsed().as_secs() < 5 {
            background(&mut app);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
        stop_recording(&mut app);
        let (samples, rate) = app.voices.take.clone().expect("a take");
        assert!(samples.len() > rate as usize / 5, "{}", samples.len());

        // A microphone that is not there leaves nothing half open.
        app.voices.rec_endpoint = Some("no-such-mic".into());
        start_recording(&mut app);
        let t = Instant::now();
        while app.voices.recording.is_some() && t.elapsed().as_secs() < 5 {
            background(&mut app);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.voices.recording.is_none());
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(file_safe("hola: ¿qué?"), "hola_ _qué_");
        assert_eq!(file_safe("  "), "voz");
    }
}
