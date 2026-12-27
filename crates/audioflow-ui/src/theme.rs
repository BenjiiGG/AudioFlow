//! Visual identity: neutral dark/light palettes with a configurable accent.

use audioflow_config::ThemeMode;
use egui::{Color32, CornerRadius, Stroke, Visuals};

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub card_hi: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub ok: Color32,
}

pub fn palette(mode: ThemeMode, accent: [u8; 3]) -> Palette {
    match mode {
        ThemeMode::Dark => Palette {
            bg: Color32::from_rgb(17, 18, 22),
            panel: Color32::from_rgb(23, 25, 30),
            card: Color32::from_rgb(30, 33, 40),
            card_hi: Color32::from_rgb(40, 44, 53),
            text: Color32::from_rgb(212, 216, 226),
            text_dim: Color32::from_rgb(152, 158, 172),
            accent: rgb(accent),
            danger: Color32::from_rgb(235, 87, 87),
            warn: Color32::from_rgb(242, 180, 65),
            ok: Color32::from_rgb(80, 200, 120),
        },
        ThemeMode::Light => Palette {
            bg: Color32::from_rgb(244, 245, 248),
            panel: Color32::from_rgb(233, 235, 240),
            card: Color32::from_rgb(255, 255, 255),
            card_hi: Color32::from_rgb(217, 222, 232),
            text: Color32::from_rgb(44, 48, 58),
            text_dim: Color32::from_rgb(90, 96, 110),
            accent: rgb(accent),
            danger: Color32::from_rgb(210, 60, 60),
            warn: Color32::from_rgb(158, 94, 0),
            ok: Color32::from_rgb(22, 126, 66),
        },
    }
}

/// Adds Windows symbol/emoji fonts as fallbacks so icons (🎤, ⚙, ◉…) render.
/// Fonts are read from the system at runtime and never redistributed.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| "C:\\Windows".into())
        .join("Fonts");
    for (name, file) in [
        ("segoe-symbol", "seguisym.ttf"),
        ("segoe-emoji", "seguiemj.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(
                name.to_owned(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push(name.to_owned());
            }
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, mode: ThemeMode, accent: [u8; 3]) {
    let p = palette(mode, accent);
    let mut v = match mode {
        ThemeMode::Dark => Visuals::dark(),
        ThemeMode::Light => Visuals::light(),
    };
    v.panel_fill = p.panel;
    v.window_fill = p.card;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.card;
    v.selection.bg_fill = p.accent.gamma_multiply(0.6);
    // Also the text on a selected tab: it has to stand out from the accent.
    v.selection.stroke = Stroke::new(
        1.0,
        match mode {
            ThemeMode::Dark => Color32::WHITE,
            ThemeMode::Light => Color32::from_rgb(18, 20, 28),
        },
    );
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.widgets.inactive.fg_stroke.color = p.text;
    v.weak_text_color = Some(p.text_dim);
    v.hyperlink_color = p.accent;
    let r = CornerRadius::same(6);
    v.window_corner_radius = CornerRadius::same(10);
    v.widgets.noninteractive.corner_radius = r;
    v.widgets.inactive.corner_radius = r;
    v.widgets.hovered.corner_radius = r;
    v.widgets.active.corner_radius = r;
    v.widgets.open.corner_radius = r;
    v.widgets.inactive.weak_bg_fill = p.card_hi;
    v.widgets.inactive.bg_fill = p.card_hi;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        // Scroll bars always show a little, so hidden content is noticed.
        s.spacing.scroll.dormant_handle_opacity = 0.35;
        s.text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
    });
}
