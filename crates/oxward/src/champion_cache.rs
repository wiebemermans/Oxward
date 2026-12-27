//! Champion names saved on disk, so a replay shows names instead of `#103`
//! without League running. Written after every successful load from the
//! client; the names come from the client's own game data.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use oxward_lcu::champ_select::{ChampionSummary, Champions};
use serde_json::{Value, json};
use tracing::info;

use crate::paths;

const FILE_NAME: &str = "champions.json";

/// The cache file in Oxward's data folder.
pub fn default_path() -> Option<PathBuf> {
    paths::data_dir().map(|dir| dir.join(FILE_NAME))
}

/// Writes the names as a JSON array of `{"id", "name"}` plus `"alias"` where
/// there is one, sorted by id, creating the folder if needed. An empty list
/// is not written: it would only replace the names of an earlier run.
pub fn save(path: &Path, champions: &Champions) -> Result<()> {
    if champions.is_empty() {
        return Ok(());
    }
    let mut pairs: Vec<(i64, &str)> = champions.iter().collect();
    pairs.sort_unstable();
    let list: Vec<Value> = pairs
        .into_iter()
        .map(|(id, name)| {
            let mut entry = json!({"id": id, "name": name});
            // Left out when unknown, so the file looks like older versions' files.
            if let Some(alias) = champions.alias(id) {
                entry["alias"] = json!(alias);
            }
            entry
        })
        .collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).context("could not create the data folder")?;
    }
    std::fs::write(path, Value::Array(list).to_string()).context("could not write the file")
}

/// Reads saved names. `None` when the file is missing, broken or empty:
/// callers fall back to ids. Entries without a usable alias (older files, or
/// a wrong type) keep their name.
pub fn load(path: &Path) -> Option<Champions> {
    let text = std::fs::read_to_string(path).ok()?;
    let list: Vec<Value> = serde_json::from_str(&text).ok()?;
    let champions = Champions::from_summaries(list.iter().filter_map(|entry| {
        Some(ChampionSummary {
            id: entry["id"].as_i64()?,
            name: entry["name"].as_str()?.to_owned(),
            alias: entry["alias"].as_str().unwrap_or_default().to_owned(),
        })
    }));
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
    fn an_empty_list_leaves_the_saved_names_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        save(&path, &champions()).unwrap();
        save(&path, &Champions::default()).unwrap();
        assert_eq!(load(&path).unwrap().len(), 2);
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
    fn aliases_survive_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let summaries = [
            ChampionSummary {
                id: 62,
                name: "Wukong".into(),
                alias: "MonkeyKing".into(),
            },
            ChampionSummary {
                id: 103,
                name: "Ahri".into(),
                alias: String::new(),
            },
        ];
        save(&path, &Champions::from_summaries(summaries)).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.name(62), Some("Wukong"));
        assert_eq!(loaded.alias(62), Some("MonkeyKing"));
        assert_eq!(loaded.id_by_alias("monkeyking"), Some(62));
        // No alias was saved, so none is written for this one.
        assert_eq!(loaded.alias(103), None);
        let text: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(text[1].get("alias").is_none());
    }

    #[test]
    fn a_file_without_aliases_still_loads_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, r#"[{"id": 103, "name": "Ahri"}]"#).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.name(103), Some("Ahri"));
        assert_eq!(loaded.alias(103), None);
    }

    #[test]
    fn an_alias_of_the_wrong_type_keeps_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, r#"[{"id": 62, "name": "Wukong", "alias": 5}]"#).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.name(62), Some("Wukong"));
        assert_eq!(loaded.alias(62), None);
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
