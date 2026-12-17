//! What the user can change in the settings screen. Plain data: the app
//! shell reads and writes the file (`settings.toml`).

use serde::{Deserialize, Serialize};

/// Keys missing from the file take their default and keys this version
/// doesn't know are ignored, so the file survives updates in both
/// directions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub always_on_top: bool,
    pub theme: Theme,
    /// Start in the tray instead of showing the window. Only saved for now;
    /// the tray comes with the next step.
    pub start_minimized: bool,
    /// Bring the window up when champ select starts. Only saved for now, like
    /// `start_minimized`.
    pub show_on_champ_select: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            always_on_top: false,
            theme: Theme::default(),
            start_minimized: false,
            show_on_champ_select: true,
        }
    }
}

/// Written to the file in lowercase: `theme = "dark"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// Whatever Windows is set to.
    System,
}
