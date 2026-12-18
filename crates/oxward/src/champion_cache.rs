//! Champion names saved on disk, so a replay shows names instead of `#103`
//! without League running. Written after every successful load from the
//! client; the names come from the client's own game data.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use oxward_lcu::champ_select::Champions;
use serde_json::{Value, json};
use tracing::info;

use crate::paths;

const FILE_NAME: &str = "champions.json";

/// The cache file in Oxward's data folder.
pub fn default_path() -> Option<PathBuf> {
    paths::data_dir().map(|dir| dir.join(FILE_NAME))
}

/// Writes the names as a JSON array of `{"id", "name"}`, sorted by id,
/// creating the folder if needed.
pub fn save(path: &Path, champions: &Champions) -> Result<()> {
    let mut pairs: Vec<(i64, &str)> = champions.iter().collect();
    pairs.sort_unstable();
    let list: Vec<Value> = pairs
        .into_iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).context("could not create the data folder")?;
    }
    std::fs::write(path, Value::Array(list).to_string()).context("could not write the file")
}

/// Reads saved names. `None` when the file is missing, broken or empty:
/// callers fall back to ids.
pub fn load(path: &Path) -> Option<Champions> {
    let text = std::fs::read_to_string(path).ok()?;
    let list: Vec<Value> = serde_json::from_str(&text).ok()?;
    let champions = Champions::from_pairs(
        list.iter()
            .filter_map(|entry| Some((entry["id"].as_i64()?, entry["name"].as_str()?.to_owned()))),
    );
    (!champions.is_empty()).then_some(champions)
}

/// The saved names, or none (shown as ids) with a hint why.
pub fn load_or_default() -> Champions {
    default_path()
        .and_then(|path| load(&path))
        .unwrap_or_else(|| {
            info!(
                "No saved champion names, so champions show as ids. \
                 Oxward saves them once it has run with League open."
            );
            Champions::default()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn champions() -> Champions {
        Champions::from_pairs([(222, "Jinx".to_owned()), (103, "Ahri".to_owned())])
    }

    #[test]
    fn saves_and_loads_names() {
        let dir = tempfile::tempdir().unwrap();
        // The folder doesn't exist yet.
        let path = dir.path().join("Oxward").join(FILE_NAME);
        save(&path, &champions()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.name(103), Some("Ahri"));
        assert_eq!(loaded.name(222), Some("Jinx"));
        // Sorted by id, so the file doesn't change between runs.
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"[{"id":103,"name":"Ahri"},{"id":222,"name":"Jinx"}]"#
        );
    }

    #[test]
    fn a_missing_or_broken_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        assert!(load(&path).is_none());
        for broken in ["", "not json", "{}", "[]", r#"[{"id": "x"}]"#, "[1, null]"] {
            std::fs::write(&path, broken).unwrap();
            assert!(load(&path).is_none(), "{broken:?}");
        }
        // Good entries survive a bad neighbour.
        std::fs::write(&path, r#"[{"id": 103, "name": "Ahri"}, 5, {"id": 1}]"#).unwrap();
        assert_eq!(load(&path).unwrap().name(103), Some("Ahri"));
    }

    #[test]
    fn saving_into_an_unwritable_place_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder should be.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        assert!(save(&blocker.join(FILE_NAME), &champions()).is_err());
    }
}
