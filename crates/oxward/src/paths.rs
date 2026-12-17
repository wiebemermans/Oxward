//! Where Oxward keeps its own files.

use std::ffi::OsString;
use std::path::PathBuf;

/// `%LOCALAPPDATA%\Oxward`; `None` when Windows doesn't say where.
pub fn data_dir() -> Option<PathBuf> {
    data_dir_in(std::env::var_os("LOCALAPPDATA"))
}

fn data_dir_in(local_app_data: Option<OsString>) -> Option<PathBuf> {
    local_app_data
        .filter(|base| !base.is_empty())
        .map(|base| PathBuf::from(base).join("Oxward"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lives_in_a_folder_of_its_own_under_local_app_data() {
        assert_eq!(
            data_dir_in(Some("base".into())),
            Some(PathBuf::from("base").join("Oxward"))
        );
        assert_eq!(data_dir_in(Some(OsString::new())), None);
        assert_eq!(data_dir_in(None), None);
    }
}
