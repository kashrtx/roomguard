//! Shared console typography, surfaces and semantic colors.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, Rounding, Stroke, TextStyle, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x17, 0x19, 0x19);
pub const PANEL: Color32 = Color32::from_rgb(0x1E, 0x21, 0x20);
pub const CARD: Color32 = Color32::from_rgb(0x27, 0x2B, 0x29);
pub const CARD_HI: Color32 = Color32::from_rgb(0x32, 0x38, 0x35);
pub const LINE: Color32 = Color32::from_rgb(0x3B, 0x44, 0x40);
pub const TEXT: Color32 = Color32::from_rgb(0xF3, 0xF0, 0xE8);
pub const MUTED: Color32 = Color32::from_rgb(0xB9, 0xC0, 0xBA);
pub const FAINT: Color32 = Color32::from_rgb(0x9E, 0xA8, 0xA0);
pub const GREEN: Color32 = Color32::from_rgb(0xA6, 0xD6, 0xB2);
pub const RED: Color32 = Color32::from_rgb(0xF5, 0x91, 0x85);
pub const AMBER: Color32 = Color32::from_rgb(0xF0, 0xC1, 0x76);
pub const SELECTED: Color32 = Color32::from_rgb(0x36, 0x49, 0x3E);
pub const BLUE: Color32 = Color32::from_rgb(0xA2, 0xC8, 0xF1);

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("inter".to_owned(), FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.otf")));
    fonts
        .font_data
        .insert("inter-semi".to_owned(), FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.otf")));
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".to_owned());
    let mut semi = vec!["inter-semi".to_owned(), "inter".to_owned()];
    if let Some(fallback) = fonts.families.get(&FontFamily::Proportional) {
        semi.extend(fallback.iter().skip(1).cloned());
    }
    fonts.families.insert(FontFamily::Name("semi".into()), semi);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    let mut v = Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = CARD_HI;
    v.window_rounding = Rounding::same(12.0);
    v.window_stroke = Stroke::new(1.0f32, LINE);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = BLUE;
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.0f32, GREEN);
    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.weak_bg_fill = CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0f32, TEXT);
    v.widgets.noninteractive.rounding = Rounding::same(6.0);
    for (w, fill) in [
        (&mut v.widgets.inactive, Color32::from_rgb(0x2C, 0x32, 0x2F)),
        (&mut v.widgets.hovered, Color32::from_rgb(0x39, 0x42, 0x3D)),
        (&mut v.widgets.active, Color32::from_rgb(0x46, 0x53, 0x4A)),
        (&mut v.widgets.open, Color32::from_rgb(0x39, 0x42, 0x3D)),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0f32, LINE);
        w.fg_stroke = Stroke::new(1.0f32, TEXT);
        w.rounding = Rounding::same(6.0);
    }
    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = egui::Margin::same(14.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    style.spacing.interact_size.y = 29.0;
    style.spacing.slider_width = 180.0;
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(TextStyle::Heading, FontId::new(19.0, FontFamily::Name("semi".into())));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
    ctx.set_style(style);
}

/// Font sizes are rounded to the nearest half point. The keypads scale their
/// lettering with the window, and every distinct size gets its own entry in
/// the font cache that's never freed, so unrounded sizes slowly grow memory
/// each time the window is resized. Half a point is invisible on screen.
fn snap_size(size: f32) -> f32 {
    ((size * 2.0).round() / 2.0).max(1.0)
}

pub fn semi(size: f32) -> FontId {
    FontId::new(snap_size(size), FontFamily::Name("semi".into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(snap_size(size))
}

pub fn heading(text: &str) -> egui::RichText {
    egui::RichText::new(text).font(semi(15.0)).color(TEXT)
}

pub fn muted(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(MUTED).size(13.0)
}

/// A rounded card behind a block of controls.
pub fn card() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .rounding(Rounding::same(12.0))
        .stroke(Stroke::new(1.0f32, LINE))
        .inner_margin(egui::Margin::same(12.0))
}
