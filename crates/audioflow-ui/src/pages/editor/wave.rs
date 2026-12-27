//! Waveforms: overview, time ruler, tracks, selection, zoom and scrolling.

use audioflow_i18n::tr;
use std::ops::Range;

use audioflow_editor::Peak;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Mesh, Rect, Sense, Stroke, Ui};

use super::{clock, Cmd, Project};
use crate::theme::Palette;

const HEAD_W: f32 = 150.0;
const OVER_H: f32 = 34.0;
const RULER_H: f32 = 24.0;
const MIN_TRACK_H: f32 = 84.0;
/// Closest zoom: 32 points per sample.
const MIN_FPP: f64 = 1.0 / 32.0;
/// Below this many frames per column the file is read; above, its peaks.
const FROM_FILE: f64 = 128.0;

/// Part of the timeline on screen.
#[derive(Debug, Clone, Copy)]
pub struct View {
    /// First frame.
    pub start: f64,
    /// Frames per point.
    pub fpp: f64,
    /// Show everything, also when the length or the window change.
    pub fit: bool,
    /// Vertical zoom.
    pub gain: f32,
    width: f64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            start: 0.0,
            fpp: 1.0,
            fit: true,
            gain: 1.0,
            width: 800.0,
        }
    }
}

impl View {
    fn resize(&mut self, width: f32, len: u64) {
        self.width = f64::from(width.max(1.0));
        if self.fit {
            self.start = 0.0;
            self.fpp = len as f64 / self.width;
        }
        self.clamp(len);
    }

    fn clamp(&mut self, len: u64) {
        let most = (len as f64 / self.width).max(MIN_FPP);
        self.fpp = self.fpp.clamp(MIN_FPP, most);
        let end = (len as f64 - self.width * self.fpp).max(0.0);
        self.start = self.start.clamp(0.0, end);
    }

    /// Multiplies the frames per point, keeping still the frame under `x` (the
    /// middle if None).
    pub fn zoom_at(&mut self, factor: f64, x: Option<f32>, len: u64) {
        let x = x.map_or(self.width / 2.0, f64::from);
        let under = self.start + x * self.fpp;
        self.fit = false;
        self.fpp *= factor;
        let most = (len as f64 / self.width).max(MIN_FPP);
        self.fit = self.fpp >= most;
        self.fpp = self.fpp.clamp(MIN_FPP, most);
        self.start = under - x * self.fpp;
        self.clamp(len);
    }

    /// Fills the window with a range, leaving some air.
    pub fn show(&mut self, r: Range<u64>, len: u64) {
        let n = (r.end - r.start).max(1) as f64;
        self.fit = false;
        self.fpp = n * 1.1 / self.width;
        self.start = r.start as f64 - n * 0.05;
        self.clamp(len);
    }

    /// Scrolls so a frame can be seen.
    pub fn reveal(&mut self, f: u64, len: u64) {
        let (f, span) = (f as f64, self.width * self.fpp);
        if f < self.start || f > self.start + span {
            self.start = f - span * 0.1;
            self.clamp(len);
        }
    }

    fn scroll(&mut self, points: f32, len: u64) {
        self.start += f64::from(points) * self.fpp;
        self.clamp(len);
    }

    fn x(&self, f: u64, left: f32) -> f32 {
        left + ((f as f64 - self.start) / self.fpp) as f32
    }

    fn frame(&self, x: f32, left: f32, len: u64) -> u64 {
        let f = self.start + f64::from(x - left) * self.fpp;
        (f.round().max(0.0) as u64).min(len)
    }
}

/// What a track looks like with a view.
#[derive(Debug, Clone)]
enum Shape {
    /// One entry per point.
    Peaks(Vec<Peak>),
    /// Every sample, when there are few.
    Samples { first: u64, stereo: Vec<f32> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    version: u64,
    start: f64,
    fpp: f64,
    width: usize,
    analysed: u64,
}

/// Shapes already computed, valid while nothing they depend on changes.
#[derive(Debug, Default)]
pub struct Cache {
    key: Option<Key>,
    tracks: Vec<Shape>,
    over_key: Option<(u64, usize, u64)>,
    over: Vec<Peak>,
}

fn refresh(p: &mut Project, width: usize, analysed: u64) {
    let v = p.view;
    let key = Key {
        version: p.ed.version(),
        start: v.start,
        fpp: v.fpp,
        width,
        analysed,
    };
    let doc = p.ed.doc().clone();
    if p.cache.key != Some(key) {
        p.cache.tracks = if v.fpp >= FROM_FILE {
            let edges: Vec<u64> = (0..=width)
                .map(|i| ((v.start + i as f64 * v.fpp) as u64).min(doc.len()))
                .collect();
            let shape = |t: &audioflow_editor::Track| Shape::Peaks(t.peaks(&edges));
            doc.tracks.iter().map(shape).collect()
        } else {
            let first = (v.start as u64).saturating_sub(1);
            let n = ((width as f64 * v.fpp) as u64 + 4).min(doc.len() - first) as usize;
            let m = p.mixer();
            let read = |t: usize| {
                let mut buf = vec![0.0; n * 2];
                // An unreadable file draws as silence; playing it says why.
                let _ = m.add_track(t, first, &mut buf);
                buf
            };
            let all: Vec<Vec<f32>> = (0..doc.tracks.len()).map(read).collect();
            all.into_iter()
                .map(|stereo| {
                    if v.fpp <= 1.5 {
                        Shape::Samples { first, stereo }
                    } else {
                        Shape::Peaks(columns(&stereo, first, &v, width))
                    }
                })
                .collect()
        };
        p.cache.key = Some(key);
    }
    let over = (key.version, width, analysed);
    if p.cache.over_key != Some(over) {
        let n = width as u64;
        let edges: Vec<u64> = (0..=n).map(|i| i * doc.len() / n.max(1)).collect();
        let mut sum = vec![Peak::default(); width];
        for t in doc.tracks.iter().filter(|t| !t.muted) {
            for (a, b) in sum.iter_mut().zip(t.peaks(&edges)) {
                a.merge(&b);
            }
        }
        p.cache.over = sum;
        p.cache.over_key = Some(over);
    }
}

/// Peaks of each point from the samples. Each one starts at the last sample of
/// the previous so the drawing has no gaps.
fn columns(stereo: &[f32], first: u64, v: &View, width: usize) -> Vec<Peak> {
    let n = stereo.len() / 2;
    let at = |i: usize| ((v.start + i as f64 * v.fpp) as u64).saturating_sub(first) as usize;
    (0..width)
        .map(|i| {
            let (a, b) = (at(i).saturating_sub(1).min(n), at(i + 1).min(n));
            let mut p: Option<Peak> = None;
            for f in stereo[a * 2..b.max(a) * 2].chunks_exact(2) {
                let f = [f[0], f[1]];
                p.get_or_insert(Peak { min: f, max: f }).add(f);
            }
            p.unwrap_or_default()
        })
        .collect()
}

fn track_color(i: usize) -> Color32 {
    const C: [Color32; 6] = [
        Color32::from_rgb(92, 169, 255),
        Color32::from_rgb(110, 205, 140),
        Color32::from_rgb(240, 175, 90),
        Color32::from_rgb(200, 140, 245),
        Color32::from_rgb(245, 130, 150),
        Color32::from_rgb(95, 205, 215),
    ];
    C[i % C.len()]
}

pub fn show(p: &mut Project, ui: &mut Ui, pal: &Palette, now: Option<u64>, cmds: &mut Vec<Cmd>) {
    let len = p.ed.doc().len();
    if len == 0 {
        ui.add_space(20.0);
        ui.label(tr!("No queda audio. Usa «Deshacer» para recuperarlo."));
        return;
    }
    let full = ui.available_rect_before_wrap();
    let wave_x = full.left() + HEAD_W;
    // Room for the vertical scroll bar.
    let width = (full.width() - HEAD_W - 10.0).max(80.0).floor();
    p.view.resize(width, len);
    let analysed = p.ed.doc().analysis().0;

    let top = full.top();
    let over = Rect::from_min_size(pos2(wave_x, top), vec2(width, OVER_H));
    let ruler = Rect::from_min_size(pos2(wave_x, over.bottom() + 4.0), vec2(width, RULER_H));
    let tracks_top = ruler.bottom();
    let waves = Rect::from_min_max(
        pos2(wave_x, tracks_top),
        pos2(wave_x + width, full.bottom().max(tracks_top + MIN_TRACK_H)),
    );
    wheel(p, ui, over.union(waves), len);
    if let Some(n) = now {
        // Follow what sounds, unless the view is being dragged.
        if !ui.input(|i| i.pointer.any_down()) {
            p.view.reveal(n, len);
        }
    }
    refresh(p, width as usize, analysed);
    draw_overview(p, ui, pal, over, now, len);
    draw_ruler(p, ui, pal, ruler, len);
    pointer(p, ui, ruler, ui.scope_id().with("ruler"), len, cmds);

    let area = Rect::from_min_max(pos2(full.left(), tracks_top), full.max);
    let area = area.with_max_y(area.bottom().max(tracks_top + MIN_TRACK_H));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let n = p.ed.doc().tracks.len();
            let h = (area.height() / n as f32 - 2.0).clamp(MIN_TRACK_H, 260.0);
            let (rect, _) =
                ui.allocate_exact_size(vec2(HEAD_W + width, (h + 2.0) * n as f32), Sense::hover());
            let all = Rect::from_min_max(pos2(wave_x, rect.top()), rect.right_bottom());
            for i in 0..n {
                let y = rect.top() + (h + 2.0) * i as f32;
                let head = Rect::from_min_size(pos2(rect.left(), y), vec2(HEAD_W - 6.0, h));
                track_head(p, ui, pal, i, head);
                draw_track(
                    p,
                    ui,
                    pal,
                    i,
                    Rect::from_min_size(pos2(wave_x, y), vec2(width, h)),
                );
            }
            overlays(p, ui, pal, all, now);
            pointer(p, ui, all, ui.scope_id().with("waves"), len, cmds);
        });
    ui.allocate_rect(full, Sense::hover());
}

/// Wheel: zoom under the pointer. Shift or a horizontal wheel: scroll. Alt:
/// height of the wave.
fn wheel(p: &mut Project, ui: &Ui, area: Rect, len: u64) {
    let Some(at) = ui.ctx().pointer_hover_pos().filter(|h| area.contains(*h)) else {
        return;
    };
    if !ui.rect_contains_pointer(area) {
        // A menu or a window is on top.
        return;
    }
    let (d, pinch, alt) = ui.input_mut(|i| {
        let d = std::mem::take(&mut i.smooth_scroll_delta);
        (d, i.zoom_delta(), i.modifiers.alt)
    });
    if pinch != 1.0 {
        let x = at.x - area.left();
        p.view.zoom_at(f64::from(1.0 / pinch), Some(x), len);
    } else if alt && d != egui::Vec2::ZERO {
        let g = p.view.gain * ((d.x + d.y) * 0.005).exp();
        p.view.gain = g.clamp(1.0, 64.0);
    } else {
        if d.y != 0.0 {
            let f = f64::from(-d.y * 0.006).exp();
            p.view.zoom_at(f, Some(at.x - area.left()), len);
        }
        if d.x != 0.0 {
            p.view.fit = false;
            p.view.scroll(-d.x, len);
        }
    }
}

/// Selecting with the mouse, over the ruler or the tracks.
fn pointer(p: &mut Project, ui: &mut Ui, rect: Rect, id: egui::Id, len: u64, cmds: &mut Vec<Cmd>) {
    let r = ui.interact(rect, id, Sense::click_and_drag());
    let left = rect.left();
    let sel = p.sel();
    // Distance in points to each end of the selection.
    let edge = |x: f32| {
        if sel.is_empty() {
            return None;
        }
        let (a, b) = (p.view.x(sel.start, left), p.view.x(sel.end, left));
        let (da, db) = ((x - a).abs(), (x - b).abs());
        match da.min(db) < 7.0 {
            true if da < db => Some((sel.end, sel.start)),
            true => Some((sel.start, sel.end)),
            false => None,
        }
    };
    if let Some(h) = r.hover_pos() {
        let icon = if edge(h.x).is_some() {
            CursorIcon::ResizeHorizontal
        } else {
            CursorIcon::Text
        };
        ui.ctx().set_cursor_icon(icon);
    }
    let shift = ui.input(|i| i.modifiers.shift);
    if r.drag_started_by(egui::PointerButton::Primary) {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            let f = p.view.frame(o.x, left, len);
            match edge(o.x) {
                Some((fixed, moving)) => (p.anchor, p.head) = (fixed, moving),
                None if shift => p.head = f,
                None => (p.anchor, p.head) = (f, f),
            }
        }
    }
    if r.dragged_by(egui::PointerButton::Primary) {
        if let Some(at) = r.interact_pointer_pos() {
            // Beyond the edges, the view follows.
            let over = (at.x - rect.right()).max(0.0) + (at.x - left).min(0.0);
            if over != 0.0 {
                p.view.scroll(over * 0.25, len);
            }
            let x = at.x.clamp(left, rect.right());
            p.head = p.view.frame(x, left, len);
        }
    }
    if r.drag_stopped_by(egui::PointerButton::Primary) {
        p.snap_selection();
    }
    if r.dragged_by(egui::PointerButton::Middle) {
        p.view.fit = false;
        p.view.scroll(-r.drag_delta().x, len);
    }
    if let Some(at) = r.interact_pointer_pos() {
        let f = p.view.frame(at.x, left, len);
        if r.double_clicked() {
            let piece = p.ed.doc().pieces().into_iter().find(|r| r.contains(&f));
            cmds.push(Cmd::Select(piece.unwrap_or(0..len)));
        } else if r.clicked() {
            p.head = p.snapped(f);
            if !shift {
                p.anchor = p.head;
            }
        } else if r.secondary_clicked() && !sel.contains(&f) {
            (p.anchor, p.head) = (f, f);
        }
    }
    let has = !p.sel().is_empty();
    r.context_menu(|ui| {
        ui.set_min_width(190.0);
        let items = [
            (true, tr!("Escuchar"), Cmd::Play),
            (has, tr!("Cortar"), Cmd::Cut),
            (has, tr!("Copiar"), Cmd::Copy),
            (true, tr!("Pegar"), Cmd::Paste),
            (has, tr!("Borrar"), Cmd::Delete),
            (has, tr!("Conservar solo esto"), Cmd::Keep),
            (has, tr!("Silenciar"), Cmd::Silence),
            (true, tr!("Dividir aquí"), Cmd::Split),
            (true, tr!("Poner marcador"), Cmd::Marker),
            (true, tr!("Seleccionar todo"), Cmd::SelectAll),
        ];
        for (on, text, c) in items {
            if ui.add_enabled(on, egui::Button::new(text)).clicked() {
                cmds.push(c);
                ui.close();
            }
        }
    });
}

fn track_head(p: &mut Project, ui: &mut Ui, pal: &Palette, i: usize, rect: Rect) {
    let doc = p.ed.doc().clone();
    let t = &doc.tracks[i];
    ui.painter().rect_filled(rect, 6, pal.card);
    let bar = Rect::from_min_size(rect.min, vec2(4.0, rect.height()));
    ui.painter().rect_filled(bar, 2, track_color(i));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 6.0))));
    ui.add(egui::Label::new(egui::RichText::new(&t.name).strong()).truncate())
        .on_hover_text(&t.name);
    let several = doc.tracks.len() > 1;
    if several {
        let mut muted = t.muted;
        if ui
            .checkbox(&mut muted, tr!("Silenciada"))
            .on_hover_text(tr!(
                "No se oye ni se exporta. No es una edición: puedes cambiarlo cuando quieras."
            ))
            .changed()
        {
            p.ed.set_muted(i, muted);
        }
        if let Some(c) = p.chosen.get_mut(i) {
            ui.checkbox(c, tr!("Editar")).on_hover_text(
                tr!("Ganancia, fundidos, silenciar, invertir y tono solo afectan a las pistas marcadas. Cortar y pegar afectan siempre a todas."),
            );
        }
    }
}

fn draw_track(p: &Project, ui: &Ui, pal: &Palette, i: usize, rect: Rect) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 4, ui.visuals().extreme_bg_color);
    let doc = p.ed.doc();
    let t = &doc.tracks[i];
    let mut color = track_color(i);
    if t.muted {
        color = pal.text_dim.gamma_multiply(0.5);
    } else if !p.chosen.get(i).copied().unwrap_or(true) {
        color = color.gamma_multiply(0.6);
    }
    let lanes = if t.stereo() && rect.height() > 60.0 {
        2
    } else {
        1
    };
    let h = rect.height() / lanes as f32;
    for lane in 0..lanes {
        let r = Rect::from_min_size(
            pos2(rect.left(), rect.top() + h * lane as f32),
            vec2(rect.width(), h),
        );
        let mid = r.center().y;
        painter.hline(
            r.x_range(),
            mid,
            Stroke::new(1.0, pal.text_dim.gamma_multiply(0.3)),
        );
        let scale = (h * 0.5 - 2.0) * p.view.gain;
        let y = |v: f32| (mid - v * scale).clamp(r.top(), r.bottom());
        match p.cache.tracks.get(i) {
            Some(Shape::Peaks(v)) => {
                let mut mesh = Mesh::default();
                for (x, k) in v.iter().enumerate() {
                    let (lo, hi) = if lanes == 2 {
                        (k.min[lane], k.max[lane])
                    } else {
                        (k.min[0].min(k.min[1]), k.max[0].max(k.max[1]))
                    };
                    let x = r.left() + x as f32;
                    let (a, b) = (y(hi), y(lo));
                    let b = b.max(a + 1.0);
                    mesh.add_colored_rect(Rect::from_min_max(pos2(x, a), pos2(x + 1.0, b)), color);
                    if hi.max(-lo) >= 0.999 {
                        // It clips: say so where it happens.
                        let mark = Rect::from_min_size(pos2(x, r.top()), vec2(1.5, 4.0));
                        mesh.add_colored_rect(mark, pal.danger);
                    }
                }
                painter.add(mesh);
            }
            Some(Shape::Samples { first, stereo }) => {
                let points: Vec<_> = stereo
                    .chunks_exact(2)
                    .enumerate()
                    .map(|(n, f)| {
                        let v = if lanes == 2 { f[lane] } else { f[0] };
                        pos2(p.view.x(first + n as u64, r.left()), y(v))
                    })
                    .collect();
                if p.view.fpp < 0.2 {
                    for q in &points {
                        painter.circle_filled(*q, 2.0, color);
                    }
                }
                painter.line(points, Stroke::new(1.3, color));
            }
            None => {}
        }
    }
}

/// Selection, silences, divisions, markers, cursor and playing position.
fn overlays(p: &Project, ui: &Ui, pal: &Palette, rect: Rect, now: Option<u64>) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let x = |f: u64| p.view.x(f, rect.left());
    let band = |r: &Range<u64>, c: Color32| {
        let r = Rect::from_x_y_ranges(x(r.start)..=x(r.end).max(x(r.start) + 1.0), rect.y_range());
        painter.rect_filled(r, 0, c);
    };
    if let (Some(super::tools::Tool::Silences(_)), Some((_, _, _, v))) = (&p.tool, &p.silences) {
        for r in v {
            band(r, pal.danger.gamma_multiply(0.28));
        }
    }
    let line = |f: u64, c: Color32, w: f32| {
        painter.vline(x(f), rect.y_range(), Stroke::new(w, c));
    };
    let strong = ui.visuals().strong_text_color();
    for c in &p.ed.doc().cuts {
        line(*c, strong.gamma_multiply(0.7), 2.0);
    }
    for m in &p.ed.doc().marks {
        line(m.frame, pal.warn.gamma_multiply(0.7), 1.0);
    }
    let sel = p.sel();
    if sel.is_empty() {
        line(p.head, strong, 1.0);
    } else {
        band(&sel, pal.accent.gamma_multiply(0.25));
        line(sel.start, pal.accent, 1.5);
        line(sel.end, pal.accent, 1.5);
    }
    if let Some(n) = now {
        line(n, pal.ok, 2.0);
    }
}

fn draw_overview(
    p: &mut Project,
    ui: &mut Ui,
    pal: &Palette,
    rect: Rect,
    now: Option<u64>,
    len: u64,
) {
    let r = ui
        .interact(
            rect,
            ui.scope_id().with("overview"),
            Sense::click_and_drag(),
        )
        .on_hover_text(tr!("Todo el audio. Haz clic o arrastra para moverte."));
    let per = len as f64 / f64::from(rect.width());
    if let Some(at) = r.interact_pointer_pos() {
        let f = f64::from(at.x - rect.left()) * per;
        p.view.fit = false;
        p.view.start = f - p.view.width * p.view.fpp / 2.0;
        p.view.clamp(len);
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 4, ui.visuals().extreme_bg_color);
    let mut mesh = Mesh::default();
    let mid = rect.center().y;
    for (i, k) in p.cache.over.iter().enumerate() {
        let h = (k.abs().min(1.0) * rect.height() * 0.5).max(0.5);
        let x = rect.left() + i as f32;
        let c = Rect::from_min_max(pos2(x, mid - h), pos2(x + 1.0, mid + h));
        mesh.add_colored_rect(c, pal.text_dim);
    }
    painter.add(mesh);
    let x = |f: f64| rect.left() + (f / per) as f32;
    let sel = p.sel();
    if !sel.is_empty() {
        let r = Rect::from_x_y_ranges(x(sel.start as f64)..=x(sel.end as f64), rect.y_range());
        painter.rect_filled(r, 0, pal.accent.gamma_multiply(0.35));
    }
    let v = p.view;
    let seen = x(v.start)..=x(v.start + v.width * v.fpp);
    painter.rect_stroke(
        Rect::from_x_y_ranges(seen, rect.y_range()),
        3,
        Stroke::new(1.5, pal.accent),
        egui::StrokeKind::Inside,
    );
    if let Some(n) = now {
        painter.vline(x(n as f64), rect.y_range(), Stroke::new(1.5, pal.ok));
    }
}

/// Seconds between labels so they do not overlap.
fn tick(seconds_per_point: f64) -> f64 {
    const STEPS: [f64; 25] = [
        0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0,
        60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 14_400.0, 36_000.0,
    ];
    let want = seconds_per_point * 80.0;
    STEPS.into_iter().find(|s| *s >= want).unwrap_or(86_400.0)
}

fn draw_ruler(p: &Project, ui: &Ui, pal: &Palette, rect: Rect, len: u64) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0, pal.card);
    let rate = f64::from(p.ed.doc().rate.max(1));
    let v = p.view;
    let step = tick(v.fpp / rate);
    let mut n = (v.start / rate / step).floor().max(0.0) as u64;
    loop {
        let t = n as f64 * step;
        let f = (t * rate) as u64;
        let x = v.x(f, rect.left());
        if x > rect.right() || f > len {
            break;
        }
        painter.vline(
            x,
            rect.bottom() - 6.0..=rect.bottom(),
            Stroke::new(1.0, pal.text_dim),
        );
        let mut text = clock(t);
        if step >= 1.0 {
            text.truncate(text.len() - 4);
        }
        painter.text(
            pos2(x + 3.0, rect.top() + 2.0),
            Align2::LEFT_TOP,
            text,
            FontId::proportional(10.0),
            pal.text_dim,
        );
        n += 1;
    }
    for m in &p.ed.doc().marks {
        let x = v.x(m.frame, rect.left());
        painter.vline(x, rect.y_range(), Stroke::new(1.5, pal.warn));
        painter.text(
            pos2(x + 3.0, rect.bottom()),
            Align2::LEFT_BOTTOM,
            &m.name,
            FontId::proportional(10.0),
            pal.warn,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_still_what_is_under_the_pointer() {
        let len = 48_000 * 3_600 * 3;
        let mut v = View::default();
        v.resize(1_000.0, len);
        assert!((v.fpp * 1_000.0 - len as f64).abs() < 1.0);
        for f in [0.5, 0.5, 0.1, 0.01, 0.5, 2.0] {
            let before = v.start + 730.0 * v.fpp;
            v.zoom_at(f, Some(730.0), len);
            assert!((v.start + 730.0 * v.fpp - before).abs() < 1.0);
        }
        assert!(!v.fit);
        for _ in 0..60 {
            v.zoom_at(0.5, Some(10.0), len);
        }
        assert_eq!(v.fpp, MIN_FPP);
        for _ in 0..60 {
            v.zoom_at(2.0, Some(10.0), len);
        }
        assert!(v.fit && v.start == 0.0);
        v.show(48_000..96_000, len);
        assert_eq!(v.frame(v.x(48_000, 5.0), 5.0, len), 48_000);
        assert!(v.x(48_000, 0.0) > 0.0 && v.x(96_000, 0.0) < 1_000.0);
        v.reveal(len, len);
        assert!(v.x(len, 0.0) <= 1_001.0);
        // Labels never overlap, at any zoom.
        for e in -7..3 {
            let s = 10f64.powi(e);
            assert!(tick(s) / s >= 80.0 || s >= 100.0, "{s}");
        }
    }

    #[test]
    fn columns_join_without_gaps() {
        let v = View {
            start: 100.0,
            fpp: 2.5,
            fit: false,
            ..View::default()
        };
        let wave: Vec<f32> = (0..600)
            .flat_map(|i| [(i as f32 * 0.7).sin(), 0.5])
            .collect();
        let c = columns(&wave, 99, &v, 200);
        assert_eq!(c.len(), 200);
        for w in c.windows(2) {
            assert!(w[1].min[0] <= w[0].max[0] && w[0].min[0] <= w[1].max[0]);
            assert_eq!((w[0].min[1], w[0].max[1]), (0.5, 0.5), "no false zeros");
        }
    }
}
