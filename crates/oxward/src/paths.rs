//! Where Oxward keeps its own files.

use std::ffi::OsString;
use std::path::PathBuf;

/// `%LOCALAPPDATA%\Oxward`, for what can be rebuilt (logs, the champion
/// names); `None` when Windows doesn't say where.
pub fn data_dir() -> Option<PathBuf> {
    folder_in(std::env::var_os("LOCALAPPDATA"))
}

/// `%APPDATA%\Oxward`, for what the user would miss on another PC: the
/// settings and the window's position. `None` when Windows doesn't say where.
pub fn config_dir() -> Option<PathBuf> {
    folder_in(std::env::var_os("APPDATA"))
}

fn folder_in(app_data: Option<OsString>) -> Option<PathBuf> {
    app_data
        .filter(|base| !base.is_empty())
        .map(|base| PathBuf::from(base).join("Oxward"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lives_in_a_folder_of_its_own_under_the_app_data_folder() {
        assert_eq!(
            folder_in(Some("base".into())),
            Some(PathBuf::from("base").join("Oxward"))
        );
        assert_eq!(folder_in(Some(OsString::new())), None);
        assert_eq!(folder_in(None), None);
    }
}
