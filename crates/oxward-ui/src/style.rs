//! Colours and text sizes.

use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle, Visuals};

pub const ACCENT: Color32 = Color32::from_rgb(0x5a, 0xb4, 0xd6);
pub const WIN: Color32 = Color32::from_rgb(0x4c, 0xb7, 0x82);
pub const LOSS: Color32 = Color32::from_rgb(0xe0, 0x5d, 0x5d);
/// Made-up data, and warnings.
pub const DEMO: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d);
pub const CONNECTED: Color32 = WIN;
pub const OFFLINE: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);

pub fn apply(ctx: &egui::Context) {
    ctx.set_visuals(Visuals::dark());
    ctx.global_style_mut(|style| {
        style.text_styles = [
            (
                TextStyle::Small,
                FontId::new(11.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(14.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Heading,
                FontId::new(19.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(13.0, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(6.0, 3.0);
        style.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.5);
        style.visuals.hyperlink_color = ACCENT;
    });
}

/// A colour per tier, roughly that of the tier's emblem.
pub fn tier(tier: &str) -> Color32 {
    match tier {
        "IRON" => Color32::from_rgb(0x8c, 0x85, 0x82),
        "BRONZE" => Color32::from_rgb(0xb0, 0x7d, 0x5e),
        "SILVER" => Color32::from_rgb(0xa9, 0xb4, 0xbe),
        "GOLD" => Color32::from_rgb(0xdb, 0xae, 0x52),
        "PLATINUM" => Color32::from_rgb(0x4f, 0xb5, 0xae),
        "EMERALD" => Color32::from_rgb(0x3d, 0xb8, 0x6f),
        "DIAMOND" => Color32::from_rgb(0x72, 0x8c, 0xe8),
        "MASTER" => Color32::from_rgb(0xb4, 0x6b, 0xdb),
        "GRANDMASTER" => Color32::from_rgb(0xe0, 0x5d, 0x5d),
        "CHALLENGER" => Color32::from_rgb(0x8f, 0xd3, 0xf0),
        _ => Color32::GRAY,
    }
}
