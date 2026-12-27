//! Custom widgets: combined fader + stereo meter, small status chips.

use audioflow_i18n::tr;
use std::time::Instant;

use audioflow_dsp::{db_to_fader, fader_to_db, gain_to_db, MeterReading};
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui};

/// Display-side meter ballistics (decay + peak hold), per node.
#[derive(Debug, Clone, Copy)]
pub struct MeterView {
    level_db: [f32; 2],
    rms_db: [f32; 2],
    hold_db: [f32; 2],
    hold_at: [Instant; 2],
    pub clipped: bool,
    pub gain_reduction_db: f32,
    last: Instant,
}

impl Default for MeterView {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            level_db: [-90.0; 2],
            rms_db: [-90.0; 2],
            hold_db: [-90.0; 2],
            hold_at: [now; 2],
            clipped: false,
            gain_reduction_db: 0.0,
            last: now,
        }
    }
}

impl MeterView {
    pub fn update(&mut self, r: MeterReading) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.5);
        self.last = now;
        for c in 0..2 {
            let p = gain_to_db(r.peak[c]).max(-90.0);
            let decayed = self.level_db[c] - 24.0 * dt; // 24 dB/s fall
            self.level_db[c] = p.max(decayed);
            self.rms_db[c] = gain_to_db(r.rms[c]).max(-90.0);
            if p >= self.hold_db[c] || now.duration_since(self.hold_at[c]).as_secs_f32() > 1.5 {
                self.hold_db[c] = p.max(self.level_db[c]);
                self.hold_at[c] = now;
            }
        }
        self.clipped = r.clipped;
        self.gain_reduction_db = r.gain_reduction_db;
    }

    pub fn peak_db(&self) -> f32 {
        self.level_db[0].max(self.level_db[1])
    }

    pub fn has_signal(&self) -> bool {
        self.peak_db() > -70.0
    }
}

const METER_MIN_DB: f32 = -60.0;
const METER_MAX_DB: f32 = 6.0;

fn meter_frac(db: f32) -> f32 {
    ((db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0)
}

fn level_color(db: f32) -> Color32 {
    if db > -0.5 {
        Color32::from_rgb(235, 87, 87)
    } else if db > -12.0 {
        Color32::from_rgb(242, 190, 70)
    } else {
        Color32::from_rgb(80, 200, 120)
    }
}

pub struct FaderResponse {
    pub changed: bool,
    pub reset_clip: bool,
}

/// Vertical fader with an integrated stereo meter. Edits `db` in place.
/// Drag: move. Double click: 0 dB. Wheel: ±0.5 dB. Click on clip LED: reset.
pub fn fader_meter(
    ui: &mut Ui,
    id_salt: impl egui::AsIdSalt,
    db: &mut f32,
    meter: &MeterView,
    height: f32,
    locked: bool,
    accent: Color32,
) -> FaderResponse {
    let width = 46.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let id = ui.scope_id().with(id_salt);
    let track = Rect::from_min_max(
        pos2(rect.left() + 4.0, rect.top() + 14.0),
        pos2(rect.right() - 4.0, rect.bottom() - 4.0),
    );
    let resp = ui.interact(
        track,
        id,
        if locked {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        },
    );
    let painter = ui.painter_at(rect);
    let vis = ui.visuals();

    painter.rect_filled(track, 5, vis.extreme_bg_color);

    // Stereo meter bars.
    let bar_w = 6.0;
    let gap = 2.0;
    let cx = track.center().x;
    for c in 0..2 {
        let x0 = cx - bar_w - gap / 2.0 + c as f32 * (bar_w + gap);
        let full = Rect::from_min_max(
            pos2(x0, track.top() + 4.0),
            pos2(x0 + bar_w, track.bottom() - 4.0),
        );
        painter.rect_filled(full, 2, vis.faint_bg_color);
        let lvl = meter.level_db[c];
        let f = meter_frac(lvl);
        if f > 0.0 {
            let top = full.bottom() - f * full.height();
            painter.rect_filled(
                Rect::from_min_max(pos2(full.left(), top), full.right_bottom()),
                2,
                level_color(lvl),
            );
        }
        let rms = meter_frac(meter.rms_db[c]);
        if rms > 0.0 {
            let y = full.bottom() - rms * full.height();
            painter.hline(
                full.x_range(),
                y,
                Stroke::new(1.0, Color32::from_white_alpha(120)),
            );
        }
        let hold = meter_frac(meter.hold_db[c]);
        if hold > 0.0 {
            let y = full.bottom() - hold * full.height();
            painter.hline(
                full.x_range(),
                y,
                Stroke::new(2.0, level_color(meter.hold_db[c])),
            );
        }
    }

    // Scale ticks (meter scale).
    for t in [0.0f32, -6.0, -12.0, -24.0, -48.0] {
        let y = track.bottom() - 4.0 - meter_frac(t) * (track.height() - 8.0);
        painter.hline(
            track.left()..=track.left() + 3.0,
            y,
            Stroke::new(1.0, vis.weak_text_color()),
        );
    }

    // Clip LED.
    let led = Rect::from_center_size(pos2(rect.center().x, rect.top() + 6.0), vec2(16.0, 6.0));
    painter.rect_filled(
        led,
        2,
        if meter.clipped {
            Color32::from_rgb(235, 60, 60)
        } else {
            vis.faint_bg_color
        },
    );
    let led_resp = ui.interact(led.expand(3.0), id.with("clip"), Sense::click());

    // Fader handle (fader law, independent from meter scale).
    let pos = db_to_fader(*db);
    let hy = track.bottom() - 6.0 - pos * (track.height() - 12.0);
    let handle = Rect::from_center_size(pos2(cx, hy), vec2(track.width() + 2.0, 10.0));
    let handle_fill = if locked {
        vis.widgets.noninteractive.bg_fill
    } else {
        accent
    };
    painter.rect_filled(handle, 3, handle_fill);
    painter.rect_stroke(
        handle,
        3,
        Stroke::new(1.0, Color32::from_black_alpha(120)),
        StrokeKind::Inside,
    );
    painter.hline(handle.x_range(), hy, Stroke::new(1.0, Color32::WHITE));

    let mut changed = false;
    if !locked {
        if resp.double_clicked() {
            *db = 0.0;
            changed = true;
        } else if resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let f = ((track.bottom() - 6.0 - p.y) / (track.height() - 12.0)).clamp(0.0, 1.0);
                let v = fader_to_db(f);
                let v = if v.is_finite() {
                    (v * 10.0).round() / 10.0
                } else {
                    audioflow_dsp::MIN_DB
                };
                if v != *db {
                    *db = v;
                    changed = true;
                }
            }
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                *db = (*db + scroll.signum() * 0.5).clamp(audioflow_dsp::MIN_DB, 12.0);
                changed = true;
            }
        }
    }
    resp.on_hover_text(tr!(
        "Arrastrar: volumen · Doble clic: 0 dB · Rueda: ±0,5 dB"
    ));
    FaderResponse {
        changed,
        reset_clip: led_resp.clicked(),
    }
}

pub fn db_label(db: f32) -> String {
    if db <= audioflow_dsp::MIN_DB {
        "-∞ dB".into()
    } else {
        format!("{db:+.1} dB")
    }
}

/// Icon to draw for a user/config-provided channel icon. Some emoji (🎚, 🎛, 🧪,
/// 🪟…) are missing from egui's fonts and Segoe UI Emoji is a color font egui
/// cannot paint, so they would show as empty boxes: map them to drawable ones.
pub fn safe_icon(icon: &str) -> &str {
    match icon.trim_end_matches('\u{fe0f}') {
        "🎚" => "☰",
        "🎛" => "🔧",
        "🧪" => "🔬",
        "🪟" => "🖥",
        "🎙" => "🎤",
        _ => icon,
    }
}

/// Small colored status pill.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.0), color);
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(12.0, 4.0), Sense::hover());
    // With corners as high as half the chip, some scales draw a line across it.
    ui.painter()
        .rect_filled(rect, 6, color.gamma_multiply(0.18));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(11.0),
        color,
    );
}

/// Horizontal mini meter (for device lists).
pub fn mini_meter(ui: &mut Ui, peak: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(80.0, 8.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 3, ui.visuals().extreme_bg_color);
    let db = gain_to_db(peak);
    let f = meter_frac(db);
    if f > 0.0 {
        let r = Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height()));
        ui.painter().rect_filled(r, 3, level_color(db));
    }
}

/// A list entry with a title and a dimmer line below.
pub fn two_lines(ui: &mut Ui, selected: bool, title: &str, about: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            format!("{title}, {about}"),
        )
    });
    if ui.is_rect_visible(rect) {
        let v = ui.style().interact_selectable(&r, selected);
        if selected || r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, v.corner_radius, v.bg_fill);
        }
        let (main, dim) = if selected {
            (v.text_color(), v.text_color().gamma_multiply(0.8))
        } else {
            (
                ui.visuals().strong_text_color(),
                ui.visuals().weak_text_color(),
            )
        };
        for (text, size, color, y) in [(title, 13.5, main, 5.0), (about, 11.0, dim, 24.0)] {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                egui::FontId::proportional(size),
                color,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 16.0);
            let g = ui.painter().layout_job(job);
            ui.painter().galley(rect.min + egui::vec2(8.0, y), g, color);
        }
    }
    r.on_hover_text(title)
}
