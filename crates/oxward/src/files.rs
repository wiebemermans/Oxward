//! Writing the files the user would miss.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Writes a file so a crash part way never leaves half of it: the text goes to
/// a temporary file in the same folder, which then replaces the real one in one
/// step. Creates the folder if needed.
pub fn replace(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).context("could not create the folder")?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text).context("could not write the file")?;
    std::fs::rename(&temp, path).map_err(|e| {
        // Best effort: a stray temporary file is harmless.
        let _ = std::fs::remove_file(&temp);
        anyhow::Error::new(e).context("could not replace the file")
    })
}

/// Without the byte order mark that Notepad may save, which TOML doesn't allow.
pub fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}
