//! Reads and writes `games.jsonl`: every game you played, one per line.
//!
//! Lines are only ever added. Nothing in the file is changed or taken out, so a
//! mistake can't cost you the games that are in it.

use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use tracing::warn;

use crate::files;
use crate::played::{Account, Played};

pub const FILE_NAME: &str = "games.jsonl";

/// Two games of one account that start closer together than this are the same
/// one, in milliseconds. Nobody plays two at once, and another source may have a
/// slightly different time.
const SAME_GAME: i64 = 60_000;

pub struct GameBook {
    /// `None` when Windows doesn't say where; then nothing can be saved.
    path: Option<PathBuf>,
    /// Which games are in the file. The games themselves stay there.
    saved: Vec<Saved>,
}

/// The part of a line that says which game it is.
#[derive(Deserialize)]
struct Saved {
    account: Account,
    start: i64,
    /// Where the line starts in the file.
    #[serde(skip)]
    at: u64,
}

impl GameBook {
    /// No file is the normal first run. Lines that can't be read are skipped,
    /// with a warning, and stay in the file.
    pub fn load(path: Option<PathBuf>) -> Self {
        let saved = path.as_deref().map_or_else(Vec::new, |path| {
            let (saved, broken) = read(path).unwrap_or_else(|e| {
                warn!(path = %path.display(), "could not read the saved games: {e}");
                (Vec::new(), 0)
            });
            if broken > 0 {
                warn!(path = %path.display(), "skipped {broken} lines that are no game");
            }
            saved
        });
        Self { path, saved }
    }

    /// When the saved games of this account started.
    pub fn starts(&self, account: &Account) -> Vec<i64> {
        let mine = self.saved.iter().filter(|game| game.account == *account);
        mine.map(|game| game.start).collect()
    }

    /// The game of this account that was played last.
    pub fn last(&self, account: &Account) -> Option<Played> {
        let mine = self.saved.iter().filter(|game| game.account == *account);
        self.read(mine.max_by_key(|game| game.start)?)
    }

    /// The game of this account that started then.
    pub fn game(&self, account: &Account, start: i64) -> Option<Played> {
        let mut mine = self.saved.iter().filter(|game| game.account == *account);
        self.read(mine.find(|game| game.start == start)?)
    }

    fn read(&self, saved: &Saved) -> Option<Played> {
        let game = read_line(self.path.as_deref()?, saved.at);
        let game = game.and_then(|game| {
            // Lines move when somebody changes the file while Oxward runs.
            let same = game.account == saved.account && game.start == saved.start;
            same.then_some(game).context("it is another game by now")
        });
        game.inspect_err(|e| warn!("could not read a saved game: {e:#}"))
            .ok()
    }

    /// Adds a game. False when it is in there already.
    ///
    /// Reads the file again first: another Oxward may be writing in it, such as
    /// the terminal view next to the window.
    pub fn add(&mut self, played: &Played) -> Result<bool> {
        let Some(path) = &self.path else {
            bail!("there is no folder to save games in");
        };
        (self.saved, _) = read(path).context("could not read the saved games")?;
        if is_in(&self.saved, &played.account, played.start) {
            return Ok(false);
        }
        let line = serde_json::to_string(played).context("could not write the game")?;
        let at = append(path, &line).context("could not save the game")?;
        self.saved.push(Saved {
            account: played.account.clone(),
            start: played.start,
            at,
        });
        Ok(true)
    }
}

/// Whether a game that started then is one of these.
pub fn is_known(starts: &[i64], start: i64) -> bool {
    starts
        .iter()
        .any(|known| known.abs_diff(start) < SAME_GAME.unsigned_abs())
}

fn is_in(saved: &[Saved], account: &Account, start: i64) -> bool {
    let mut mine = saved.iter().filter(|game| game.account == *account);
    mine.any(|game| is_known(&[game.start], start))
}

/// Which games are in the file, and how many lines are none.
fn read(path: &Path) -> std::io::Result<(Vec<Saved>, usize)> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(e),
    };
    let (mut saved, mut broken) = (Vec::new(), 0);
    let mut reader = BufReader::new(file);
    // Bytes: a line may be cut off in the middle of a letter.
    let mut line = Vec::new();
    let mut next = 0;
    while reader.read_until(b'\n', &mut line)? > 0 {
        let at = next;
        next += line.len() as u64;
        let text = String::from_utf8_lossy(&line);
        let text = files::without_bom(&text).trim();
        if !text.is_empty() {
            match serde_json::from_str::<Saved>(text) {
                // Two Oxwards at once may both have written a game.
                Ok(game) if is_in(&saved, &game.account, game.start) => {}
                Ok(game) => saved.push(Saved { at, ..game }),
                Err(_) => broken += 1,
            }
        }
        line.clear();
    }
    Ok((saved, broken))
}

/// The game on the line that starts there.
fn read_line(path: &Path, at: u64) -> Result<Played> {
    let mut file = BufReader::new(File::open(path)?);
    file.seek(SeekFrom::Start(at))?;
    let mut line = String::new();
    file.read_line(&mut line)?;
    // The error would quote the file.
    let game = serde_json::from_str(files::without_bom(&line));
    game.map_err(|_| anyhow!("that line is no game"))
}

/// Writes `line` at the end of the file, on a line of its own, and says where
/// that line starts.
fn append(path: &Path, line: &str) -> std::io::Result<u64> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    let mut file = options.read(true).append(true).create(true).open(path)?;
    // A crash or a full disk may have left half a line.
    let mut last = *b"\n";
    let length = file.metadata()?.len();
    if length > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    let before = if last == *b"\n" { "" } else { "\n" };
    file.write_all(format!("{before}{line}\n").as_bytes())?;
    Ok(length + before.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::played::samples::account;

    const MINUTE: i64 = 60_000;

    fn in_temp_dir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        // The folder doesn't exist yet.
        let path = dir.path().join("Oxward").join(FILE_NAME);
        (dir, path)
    }

    fn played(start: i64) -> Played {
        Played {
            account: account(),
            start,
            champion: 57,
            ..Played::default()
        }
    }

    fn write(path: &Path, text: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The games in the file, whole.
    fn games(path: &Path) -> Vec<Played> {
        let text = std::fs::read(path).unwrap();
        let text = String::from_utf8_lossy(&text);
        let lines = text.trim_start_matches('\u{feff}').lines();
        lines
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    #[test]
    fn every_game_gets_a_line() {
        let (_dir, path) = in_temp_dir();
        let mut book = GameBook::load(Some(path.clone()));
        assert!(book.starts(&account()).is_empty());
        assert!(!path.exists(), "loading doesn't create the file");

        assert!(book.add(&played(10 * MINUTE)).unwrap());
        // An older one can come later.
        assert!(book.add(&played(5 * MINUTE)).unwrap());
        for book in [book, GameBook::load(Some(path.clone()))] {
            assert_eq!(book.starts(&account()), [10 * MINUTE, 5 * MINUTE]);
        }
        assert_eq!(games(&path), [played(10 * MINUTE), played(5 * MINUTE)]);
        assert!(std::fs::read_to_string(&path).unwrap().ends_with("}\n"));
    }

    #[test]
    fn finds_the_game_that_was_played_last() {
        let (_dir, path) = in_temp_dir();
        // Half a line to start with, and a byte order mark before it.
        write(&path, "\u{feff}{\"account".as_bytes());
        let mut book = GameBook::load(Some(path.clone()));
        assert_eq!(book.last(&account()), None);
        let other = Played {
            account: Account::of("puuid-9").unwrap(),
            ..played(90 * MINUTE)
        };
        // Older games can be added after newer ones.
        for game in [played(50 * MINUTE), played(20 * MINUTE), other.clone()] {
            book.add(&game).unwrap();
        }
        for book in [book, GameBook::load(Some(path.clone()))] {
            assert_eq!(book.last(&account()), Some(played(50 * MINUTE)));
            assert_eq!(book.last(&other.account), Some(other.clone()));
            assert_eq!(book.last(&Account::of("puuid-1").unwrap()), None);
        }

        // The first line of a file, after a byte order mark.
        let line = serde_json::to_string(&played(5 * MINUTE)).unwrap();
        write(&path, format!("\u{feff}{line}\n").as_bytes());
        let book = GameBook::load(Some(path.clone()));
        assert_eq!(book.last(&account()), Some(played(5 * MINUTE)));
        // Somebody changed the file in the meantime.
        write(&path, b"something else");
        assert_eq!(book.last(&account()), None);
    }

    #[test]
    fn finds_any_saved_game_by_its_start() {
        let (_dir, path) = in_temp_dir();
        let mut book = GameBook::load(Some(path.clone()));
        let other = Played {
            account: Account::of("puuid-9").unwrap(),
            ..played(20 * MINUTE)
        };
        for game in [played(50 * MINUTE), other.clone(), played(10 * MINUTE)] {
            book.add(&game).unwrap();
        }
        for start in [50 * MINUTE, 10 * MINUTE] {
            assert_eq!(book.game(&account(), start), Some(played(start)));
        }
        assert_eq!(book.game(&account(), 20 * MINUTE), None, "not your game");
        assert_eq!(book.game(&other.account, 20 * MINUTE), Some(other.clone()));

        // Somebody took out your first game, and now that of the other account
        // is on that line.
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, rest) = text.split_once('\n').unwrap();
        write(&path, rest.as_bytes());
        assert_eq!(book.game(&account(), 50 * MINUTE), None);
    }

    #[test]
    fn the_same_game_is_saved_once() {
        let (_dir, path) = in_temp_dir();
        let mut book = GameBook::load(Some(path.clone()));
        let start = 100 * MINUTE;
        assert!(book.add(&played(start)).unwrap());
        for again in [start, start + 59_999, start - 59_999] {
            assert!(!book.add(&played(again)).unwrap(), "{again}");
            assert!(
                !GameBook::load(Some(path.clone()))
                    .add(&played(again))
                    .unwrap()
            );
        }
        assert!(book.add(&played(start + MINUTE)).unwrap());

        // Another account can play at the same time.
        let other = Played {
            account: Account::of("puuid-9").unwrap(),
            ..played(start)
        };
        // Written by another Oxward, which this one finds out in time.
        assert!(GameBook::load(Some(path.clone())).add(&other).unwrap());
        assert!(!book.add(&other).unwrap());
        assert_eq!(book.starts(&other.account), [start]);
        assert_eq!(book.starts(&account()).len(), 2);
        assert_eq!(games(&path).len(), 3);

        // Both at the same moment: the second one doesn't count.
        let twice = std::fs::read_to_string(&path).unwrap().repeat(2);
        write(&path, twice.as_bytes());
        let book = GameBook::load(Some(path));
        assert_eq!(book.starts(&account()).len(), 2);
    }

    #[test]
    fn a_broken_line_is_skipped_and_stays() {
        let good = serde_json::to_string(&played(5 * MINUTE)).unwrap();
        let newer = good.replace("\"champion\":57", "\"champion\":57,\"new\":[1]");
        let mut text = format!("\u{feff}{good}\n\nnot json\n{{\"start\": 5}}\n").into_bytes();
        // Cut off in the middle of a letter, which isn't valid text.
        text.extend_from_slice(b"{\"account\": \"\xc3\n");
        text.extend_from_slice(newer.replace("300000", "900000").as_bytes());
        text.extend_from_slice(b"\r\n");
        let (_dir, path) = in_temp_dir();
        write(&path, &text);

        let mut book = GameBook::load(Some(path.clone()));
        assert_eq!(book.starts(&account()), [5 * MINUTE, 15 * MINUTE]);
        book.add(&played(30 * MINUTE)).unwrap();
        let after = std::fs::read(&path).unwrap();
        assert!(after.starts_with(&text), "nothing in the file changed");
        assert_eq!(GameBook::load(Some(path)).starts(&account()).len(), 3);
    }

    #[test]
    fn half_a_line_at_the_end_does_not_cost_the_next_game() {
        let whole = serde_json::to_string(&played(5 * MINUTE)).unwrap();
        for left in [&whole[..40], &whole[..]] {
            let (_dir, path) = in_temp_dir();
            write(&path, left.as_bytes());
            GameBook::load(Some(path.clone()))
                .add(&played(20 * MINUTE))
                .unwrap();
            let book = GameBook::load(Some(path.clone()));
            assert!(book.starts(&account()).contains(&(20 * MINUTE)), "{left}");
            assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
        }
    }

    #[test]
    fn a_file_that_cannot_be_used_is_left_alone() {
        // A folder where the file should be.
        let (_dir, path) = in_temp_dir();
        std::fs::create_dir_all(&path).unwrap();
        let mut book = GameBook::load(Some(path.clone()));
        assert!(book.add(&played(MINUTE)).is_err());
        assert!(path.is_dir());
        // It isn't saved, so it can be tried again.
        assert!(book.starts(&account()).is_empty());

        let mut nowhere = GameBook::load(None);
        assert!(nowhere.add(&played(MINUTE)).is_err());
    }
}
