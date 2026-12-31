//! Reads and writes `settings.toml`, the file behind the settings screen.

use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};
use oxward_ui::settings::Settings;
use tracing::warn;

use crate::files;

pub const FILE_NAME: &str = "settings.toml";

const HEADER: &str = "\
# Oxward's settings. Oxward writes this file whenever you change a setting in
# its window, so edit it while Oxward is closed.

";

/// The saved settings. A missing file is the normal first run and gives the
/// defaults silently. A file that can't be read or understood gives the
/// defaults too, with a warning, and is left alone: it is only replaced when
/// the user changes a setting, so a typo isn't lost to a restart.
///
/// The warning names the file, not what is in it or why it failed.
pub fn load(path: &Path) -> Settings {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Settings::default(),
        Err(_) => {
            warn!(path = %path.display(), "could not read the settings file; using the defaults");
            return Settings::default();
        }
    };
    toml::from_str(files::without_bom(&text)).unwrap_or_else(|_| {
        warn!(path = %path.display(), "the settings file isn't valid; using the defaults");
        Settings::default()
    })
}

/// Writes the settings, in one step.
pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    let text = toml::to_string(settings).context("could not write the settings")?;
    files::replace(path, &format!("{HEADER}{text}")).context("could not save the settings")
}

#[cfg(test)]
mod tests {
    use oxward_ui::settings::Theme;

    use super::*;

    fn in_temp_dir() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        (dir, path)
    }

    #[test]
    fn saved_settings_come_back() {
        let (_dir, path) = in_temp_dir();
        let settings = Settings {
            always_on_top: true,
            theme: Theme::Light,
            start_minimized: true,
            show_on_champ_select: false,
        };
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), settings);
        // Saving again replaces the file.
        let other = Settings {
            theme: Theme::System,
            ..settings
        };
        save(&path, &other).unwrap();
        assert_eq!(load(&path), other);
    }

    #[test]
    fn the_file_is_readable_toml_with_a_lowercase_theme() {
        let (_dir, path) = in_temp_dir();
        save(&path, &Settings::default()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with('#'), "{text}");
        assert!(text.contains("theme = \"dark\""), "{text}");
        assert!(text.contains("always_on_top = false"), "{text}");
        assert!(text.contains("show_on_champ_select = true"), "{text}");
    }

    #[test]
    fn saving_creates_the_folder_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Oxward").join(FILE_NAME);
        save(&path, &Settings::default()).unwrap();
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE_NAME]);
    }

    #[test]
    fn no_file_means_the_defaults() {
        let (_dir, path) = in_temp_dir();
        assert_eq!(load(&path), Settings::default());
        assert!(!path.exists(), "loading doesn't create the file");
    }

    #[test]
    fn missing_keys_take_their_default() {
        let (_dir, path) = in_temp_dir();
        std::fs::write(&path, "theme = \"light\"\n").unwrap();
        assert_eq!(
            load(&path),
            Settings {
                theme: Theme::Light,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let (_dir, path) = in_temp_dir();
        std::fs::write(
            &path,
            "always_on_top = true\nfrom_a_newer_version = 3\n\n[tray]\nicon = \"x\"\n",
        )
        .unwrap();
        assert_eq!(
            load(&path),
            Settings {
                always_on_top: true,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn a_byte_order_mark_is_fine() {
        let (_dir, path) = in_temp_dir();
        std::fs::write(&path, "\u{feff}always_on_top = true\n").unwrap();
        assert!(load(&path).always_on_top);
    }

    #[test]
    fn a_broken_file_gives_the_defaults_and_stays_as_it_was() {
        for broken in [
            "always_on_top = \n",
            "this is not toml",
            "always_on_top = \"yes\"\n",
            // A value this version doesn't know counts as broken too.
            "theme = \"purple\"\n",
        ] {
            let (_dir, path) = in_temp_dir();
            std::fs::write(&path, broken).unwrap();
            assert_eq!(load(&path), Settings::default(), "{broken}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }
    }

    #[test]
    fn a_file_that_cant_be_read_gives_the_defaults() {
        // A folder where the file should be.
        let (_dir, path) = in_temp_dir();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(load(&path), Settings::default());
    }
}
