//! Colours and text sizes, for the dark and the light theme.

use eframe::egui::{self, Color32, FontFamily, FontId, TextStyle, ThemePreference, Ui};

use crate::settings::Theme;

/// The colours the screens use, one set per theme. Text colours are dark
/// enough on the light theme (and light enough on the dark one) to stay
/// readable; a test checks that.
pub struct Colors {
    pub accent: Color32,
    pub win: Color32,
    pub loss: Color32,
    /// Made-up data, and warnings.
    pub demo: Color32,
    pub offline: Color32,
    /// A tier Oxward has no colour for.
    pub unknown_tier: Color32,
}

const DARK: Colors = Colors {
    accent: Color32::from_rgb(0x5a, 0xb4, 0xd6),
    win: Color32::from_rgb(0x4c, 0xb7, 0x82),
    loss: Color32::from_rgb(0xe0, 0x5d, 0x5d),
    demo: Color32::from_rgb(0xe8, 0xa3, 0x3d),
    offline: Color32::from_rgb(0x80, 0x80, 0x80),
    unknown_tier: Color32::from_rgb(0x99, 0x99, 0x99),
};

const LIGHT: Colors = Colors {
    accent: Color32::from_rgb(0x1c, 0x7a, 0x9e),
    win: Color32::from_rgb(0x1a, 0x7f, 0x4f),
    loss: Color32::from_rgb(0xc0, 0x39, 0x2b),
    demo: Color32::from_rgb(0xa1, 0x5c, 0x00),
    offline: Color32::from_rgb(0x6e, 0x6e, 0x6e),
    unknown_tier: Color32::from_rgb(0x66, 0x66, 0x66),
};

/// The colours for the theme `ui` is drawn in.
pub fn colors(ui: &Ui) -> &'static Colors {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// Sets up the text sizes and spacing for both themes, then picks the theme.
/// Call once, when the window is created.
pub fn apply(ctx: &egui::Context, theme: Theme) {
    ctx.all_styles_mut(|style| {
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
    });
    for (theme, colors) in [(egui::Theme::Dark, &DARK), (egui::Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            style.visuals.selection.bg_fill = colors.accent.gamma_multiply(0.5);
            style.visuals.hyperlink_color = colors.accent;
        });
    }
    set_theme(ctx, theme);
}

/// Switches the theme; takes effect on the next frame.
pub fn set_theme(ctx: &egui::Context, theme: Theme) {
    ctx.set_theme(match theme {
        Theme::Dark => ThemePreference::Dark,
        Theme::Light => ThemePreference::Light,
        Theme::System => ThemePreference::System,
    });
}

/// A colour per tier, roughly that of the tier's emblem.
pub fn tier(ui: &Ui, tier: &str) -> Color32 {
    let dark = ui.visuals().dark_mode;
    let (on_dark, on_light) = tier_colors(tier).unwrap_or((DARK.unknown_tier, LIGHT.unknown_tier));
    if dark { on_dark } else { on_light }
}

/// The colour on the dark theme and on the light theme.
fn tier_colors(tier: &str) -> Option<(Color32, Color32)> {
    let rgb = Color32::from_rgb;
    Some(match tier {
        "IRON" => (rgb(0x8c, 0x85, 0x82), rgb(0x6b, 0x63, 0x60)),
        "BRONZE" => (rgb(0xb0, 0x7d, 0x5e), rgb(0x8a, 0x5a, 0x3a)),
        "SILVER" => (rgb(0xa9, 0xb4, 0xbe), rgb(0x5f, 0x6e, 0x7b)),
        "GOLD" => (rgb(0xdb, 0xae, 0x52), rgb(0x8f, 0x6a, 0x12)),
        "PLATINUM" => (rgb(0x4f, 0xb5, 0xae), rgb(0x1f, 0x7f, 0x79)),
        "EMERALD" => (rgb(0x3d, 0xb8, 0x6f), rgb(0x1a, 0x7f, 0x45)),
        "DIAMOND" => (rgb(0x72, 0x8c, 0xe8), rgb(0x3f, 0x5b, 0xc4)),
        "MASTER" => (rgb(0xb4, 0x6b, 0xdb), rgb(0x8a, 0x3f, 0xb5)),
        "GRANDMASTER" => (rgb(0xe0, 0x5d, 0x5d), rgb(0xc0, 0x39, 0x2b)),
        "CHALLENGER" => (rgb(0x8f, 0xd3, 0xf0), rgb(0x1a, 0x76, 0xa0)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use eframe::egui::Visuals;

    use super::*;

    const TIERS: [&str; 10] = [
        "IRON",
        "BRONZE",
        "SILVER",
        "GOLD",
        "PLATINUM",
        "EMERALD",
        "DIAMOND",
        "MASTER",
        "GRANDMASTER",
        "CHALLENGER",
    ];

    /// WCAG relative luminance.
    fn luminance(color: Color32) -> f32 {
        let linear = |channel: u8| {
            let c = f32::from(channel) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_colors_stay_readable_on_both_themes() {
        for dark in [true, false] {
            let (name, colors, background) = if dark {
                ("dark", &DARK, Visuals::dark().panel_fill)
            } else {
                ("light", &LIGHT, Visuals::light().panel_fill)
            };
            let mut text = vec![
                ("accent", colors.accent),
                ("win", colors.win),
                ("loss", colors.loss),
                ("demo", colors.demo),
                ("unknown tier", colors.unknown_tier),
            ];
            for tier in TIERS {
                let (on_dark, on_light) = tier_colors(tier).unwrap();
                text.push((tier, if dark { on_dark } else { on_light }));
            }
            for (what, color) in text {
                // 4.5 is the usual minimum for small text.
                let ratio = contrast(color, background);
                assert!(ratio >= 4.5, "{what} on the {name} theme: {ratio:.2}");
            }
            // The status dot is a shape, not text.
            assert!(contrast(colors.offline, background) >= 3.0, "{name} dot");
        }
    }
}
