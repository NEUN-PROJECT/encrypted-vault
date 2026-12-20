//! Tema gelap hijau-zamrud NEUN Vault + pengaturan font ikon.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0e, 0x0c);
pub const PANEL: Color32 = Color32::from_rgb(0x0d, 0x10, 0x0e);
pub const SURFACE: Color32 = Color32::from_rgb(0x12, 0x17, 0x14);
pub const SURFACE_HI: Color32 = Color32::from_rgb(0x19, 0x20, 0x1c);
pub const BORDER: Color32 = Color32::from_rgb(0x22, 0x2a, 0x25);
pub const ACCENT: Color32 = Color32::from_rgb(0x10, 0xb9, 0x81);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x34, 0xd3, 0x99);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0x0f, 0x3a, 0x2b);
pub const ACCENT_SEL: Color32 = Color32::from_rgb(0x12, 0x2e, 0x24);
pub const TEXT: Color32 = Color32::from_rgb(0xe5, 0xe7, 0xeb);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9c, 0xa3, 0xaf);
pub const TEXT_MUTE: Color32 = Color32::from_rgb(0x6b, 0x72, 0x80);
pub const DANGER: Color32 = Color32::from_rgb(0xef, 0x44, 0x44);
pub const WARN: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);
pub const FOLDER: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);

pub fn rounding(r: u8) -> CornerRadius {
    CornerRadius::same(r)
}

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = SURFACE;
    v.extreme_bg_color = BG;
    v.faint_bg_color = SURFACE;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = rounding(12);
    v.menu_corner_radius = rounding(8);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    w.inactive.bg_fill = SURFACE_HI;
    w.inactive.weak_bg_fill = SURFACE_HI;
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.bg_fill = Color32::from_rgb(0x20, 0x2a, 0x25);
    w.hovered.weak_bg_fill = Color32::from_rgb(0x20, 0x2a, 0x25);
    w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x2f, 0x3d, 0x35));
    w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    w.active.bg_fill = ACCENT_DIM;
    w.active.weak_bg_fill = ACCENT_DIM;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    w.open.bg_fill = ACCENT_DIM;
    for s in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = rounding(8);
    }
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.scroll.bar_width = 8.0;
        s.text_styles.insert(TextStyle::Heading, FontId::new(22.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(14.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Small, FontId::new(11.5, FontFamily::Proportional));
    });
}
