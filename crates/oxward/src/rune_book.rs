//! Reads and writes `runes.toml`: the rune page the user saved for each
//! champion.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use oxward_lcu::perks::Runes;
use oxward_ui::model::Champion;
use toml::{Table, Value};
use tracing::warn;

use crate::files;

pub const FILE_NAME: &str = "runes.toml";

const HEADER: &str = "\
# The rune pages you saved in Oxward, by champion id. Oxward writes this file
# whenever you save one, so edit it while Oxward is closed.

";

/// The saved pages. Kept as the file's own table, so saving one champion leaves
/// every other entry as it is, also one that this version can't read.
pub struct RuneBook {
    /// `None` when Windows doesn't say where; then nothing can be saved.
    path: Option<PathBuf>,
    pages: Table,
}

impl RuneBook {
    /// No file is the normal first run. One that can't be read or understood
    /// gives no pages, with a warning, and is left alone.
    pub fn load(path: Option<PathBuf>) -> Self {
        let pages = path.as_deref().map_or_else(Table::new, |path| {
            read(path).unwrap_or_else(|e| {
                warn!(path = %path.display(), "{e:#}; no saved runes");
                Table::new()
            })
        });
        Self { path, pages }
    }

    /// The runes saved for this champion.
    pub fn get(&self, champion: i64) -> Option<Runes> {
        runes_of(&self.pages, champion)
    }

    /// Saves the runes for this champion, in place of the earlier ones. Says
    /// whether that made a difference: nothing is written when the same page
    /// is in the file already.
    ///
    /// Reads the file again first, and fails when that doesn't work: writing
    /// over a file with a typo in it would lose every page the user saved.
    pub fn save(&mut self, champion: &Champion, runes: &Runes) -> Result<bool> {
        let Some(path) = &self.path else {
            bail!("there is no folder to save runes in");
        };
        let mut pages = read(path)?;
        if runes_of(&pages, champion.id).is_some_and(|saved| saved.same_as(runes)) {
            self.pages = pages;
            return Ok(false);
        }
        let perks = runes.perks.iter().copied().map(Value::Integer).collect();
        let page = Table::from_iter([
            // Only for who reads the file.
            ("champion".to_owned(), Value::String(champion.name.clone())),
            (
                "primary_style".to_owned(),
                Value::Integer(runes.primary_style),
            ),
            ("sub_style".to_owned(), Value::Integer(runes.sub_style)),
            ("runes".to_owned(), Value::Array(perks)),
        ]);
        pages.insert(champion.id.to_string(), Value::Table(page));
        let text = toml::to_string(&pages).context("could not write the runes")?;
        files::replace(path, &format!("{HEADER}{text}"))?;
        self.pages = pages;
        Ok(true)
    }
}

/// The runes of a champion in the file. `None` also for an entry that isn't a
/// complete page.
fn runes_of(pages: &Table, champion: i64) -> Option<Runes> {
    let page = pages.get(&champion.to_string())?;
    let id = |key| page.get(key).and_then(Value::as_integer);
    let perks: Option<Vec<i64>> = page
        .get("runes")?
        .as_array()?
        .iter()
        .map(Value::as_integer)
        .collect();
    Runes::new(id("primary_style")?, id("sub_style")?, perks?)
}

/// The errors don't quote the file.
fn read(path: &Path) -> Result<Table> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Table::new()),
        Err(e) => return Err(e).context("could not read the runes file"),
    };
    match toml::from_str(files::without_bom(&text)) {
        Ok(pages) => Ok(pages),
        Err(_) => bail!("the runes file isn't valid"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_temp_dir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        // The folder doesn't exist yet.
        let path = dir.path().join("Oxward").join(FILE_NAME);
        (dir, path)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn champion(id: i64, name: &str) -> Champion {
        Champion {
            id,
            name: name.to_owned(),
        }
    }

    fn runes(first: i64) -> Runes {
        Runes::new(8100, 8000, vec![first, 8126, 5008]).unwrap()
    }

    #[test]
    fn saved_runes_come_back_per_champion() {
        let (_dir, path) = in_temp_dir();
        let mut book = RuneBook::load(Some(path.clone()));
        assert_eq!(book.get(103), None);
        assert!(!path.exists(), "loading doesn't create the file");

        book.save(&champion(103, "Ahri"), &runes(1)).unwrap();
        book.save(&champion(222, "Jinx"), &runes(2)).unwrap();
        // Saving again replaces only that champion's.
        book.save(&champion(103, "Ahri"), &runes(3)).unwrap();

        for book in [book, RuneBook::load(Some(path.clone()))] {
            assert_eq!(book.get(103), Some(runes(3)));
            assert_eq!(book.get(222), Some(runes(2)));
            assert_eq!(book.get(1), None);
        }
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE_NAME], "no temporary file stays behind");
    }

    #[test]
    fn saving_the_same_page_again_makes_no_difference() {
        let (_dir, path) = in_temp_dir();
        let mut book = RuneBook::load(Some(path.clone()));
        let page = |runes: &[i64]| Runes::new(8100, 8000, runes.to_vec()).unwrap();
        let (ahri, jinx) = (champion(103, "Ahri"), champion(222, "Jinx"));
        assert!(book.save(&ahri, &page(&[1, 2, 3])).unwrap());
        assert!(!book.save(&ahri, &page(&[1, 2, 3])).unwrap());
        // The same runes, clicked in another order.
        assert!(!book.save(&ahri, &page(&[1, 3, 2])).unwrap());
        assert_eq!(book.get(103), Some(page(&[1, 2, 3])));

        assert!(book.save(&jinx, &page(&[1, 2, 3])).unwrap());
        assert!(book.save(&ahri, &page(&[1, 2, 4])).unwrap());
        // What counts is the file, not what was read before.
        std::fs::remove_file(&path).unwrap();
        assert!(book.save(&ahri, &page(&[1, 2, 4])).unwrap());
        assert!(path.exists());
    }

    #[test]
    fn the_file_is_readable() {
        let (_dir, path) = in_temp_dir();
        let mut book = RuneBook::load(Some(path.clone()));
        book.save(&champion(103, "Ahri"), &runes(8112)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with('#'), "{text}");
        for line in [
            "[103]",
            "champion = \"Ahri\"",
            "primary_style = 8100",
            "sub_style = 8000",
            "runes = [8112, 8126, 5008]",
        ] {
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
    }

    #[test]
    fn a_broken_file_is_never_written_over() {
        for broken in ["[103\n", "this is not toml", "[103]\n[103]\n"] {
            let (_dir, path) = in_temp_dir();
            write(&path, broken);
            let mut book = RuneBook::load(Some(path.clone()));
            assert_eq!(book.get(103), None);
            assert!(book.save(&champion(103, "Ahri"), &runes(1)).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);

            // Works again once the user fixed it, without a restart.
            write(&path, "");
            book.save(&champion(103, "Ahri"), &runes(1)).unwrap();
            assert_eq!(book.get(103), Some(runes(1)));
        }
    }

    #[test]
    fn an_entry_that_cannot_be_used_is_no_page_and_stays_in_the_file() {
        let good = "primary_style = 8100\nsub_style = 8000\nrunes = [1, 8126, 5008]\n";
        let (_dir, path) = in_temp_dir();
        let text = format!(
            "\u{feff}note = \"mine\"\n5 = 5\n[1]\nrunes = [1]\n\
             [2]\nprimary_style = 8100\nsub_style = 8000\nrunes = [1, \"x\"]\n\
             [3]\nprimary_style = 0\nsub_style = 8000\nrunes = [1]\n\
             [4]\nfrom_a_newer_version = 1\n{good}"
        );
        write(&path, &text);
        let mut book = RuneBook::load(Some(path.clone()));
        for id in [1, 2, 3, 5] {
            assert_eq!(book.get(id), None, "{id}");
        }
        assert_eq!(book.get(4), Some(runes(1)));

        let before = read(&path).unwrap();
        book.save(&champion(103, "Ahri"), &runes(2)).unwrap();
        let mut after = read(&path).unwrap();
        assert!(after.remove("103").is_some());
        assert_eq!(after, before);
    }

    #[test]
    fn without_a_folder_nothing_is_saved() {
        let mut book = RuneBook::load(None);
        assert!(book.save(&champion(103, "Ahri"), &runes(1)).is_err());
        assert_eq!(book.get(103), None);
    }
}
