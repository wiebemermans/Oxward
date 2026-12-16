//! Settings from a `.env` file, read without a crate.
//!
//! The file is not loaded into the process environment (that needs unsafe code
//! in Rust 2024). Instead a `Config` answers lookups, and real environment
//! variables take priority over the file.

use std::collections::HashMap;
use std::path::PathBuf;

use tracing::warn;

/// Name of the settings file.
const FILE_NAME: &str = ".env";

/// Settings from `.env`, with real environment variables taking priority.
pub struct Config {
    values: HashMap<String, String>,
}

// The file holds the Riot API key, so only the key names are printed.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&str> = self.values.keys().map(String::as_str).collect();
        keys.sort_unstable();
        f.debug_struct("Config").field("keys", &keys).finish()
    }
}

impl Config {
    /// Reads `.env` from the current folder; if there is none, from the folder of the running executable.
    /// A missing file means no file values. An unreadable file logs a warning (path only, never contents) and also means none.
    pub fn load() -> Self {
        let Some(path) = find_file() else {
            return Self::parse("");
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(err) => {
                warn!(path = %path.display(), error = %err, "could not read settings file");
                Self::parse("")
            }
        }
    }

    /// Parses `.env` text.
    pub fn parse(text: &str) -> Self {
        // Notepad and PowerShell 5 may save UTF-8 with a byte order mark,
        // which would otherwise stick to the first key.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut values = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").map_or(line, str::trim_start);
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            values.insert(key.to_string(), parse_value(value.trim()));
        }
        Self { values }
    }

    /// The setting: the environment variable if set and non-empty, else the file's value. Empty values count as unset.
    pub fn get(&self, key: &str) -> Option<String> {
        self.get_with(key, |k| std::env::var(k).ok())
    }

    /// Same, with the environment lookup passed in, for tests.
    fn get_with(&self, key: &str, env: impl Fn(&str) -> Option<String>) -> Option<String> {
        env(key)
            .filter(|v| !v.is_empty())
            .or_else(|| self.values.get(key).filter(|v| !v.is_empty()).cloned())
    }
}

/// The `.env` in the current folder, or else the one next to the executable.
fn find_file() -> Option<PathBuf> {
    let here = PathBuf::from(FILE_NAME);
    if here.is_file() {
        return Some(here);
    }
    let beside_exe = std::env::current_exe().ok()?.parent()?.join(FILE_NAME);
    beside_exe.is_file().then_some(beside_exe)
}

/// Turns the text after `=` into the value: a quoted value is what lies
/// between its quotes (anything after the closing quote, such as a comment,
/// is dropped), and an unquoted value loses a trailing ` #comment`.
fn parse_value(raw: &str) -> String {
    if let Some(quote) = raw.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        if let Some(end) = raw[1..].find(quote) {
            return raw[1..=end].to_string();
        }
    }
    strip_comment(raw).trim().to_string()
}

/// Cuts the text at the first `#` that follows whitespace.
fn strip_comment(raw: &str) -> &str {
    let mut prev_is_space = false;
    for (i, c) in raw.char_indices() {
        if c == '#' && prev_is_space {
            return &raw[..i];
        }
        prev_is_space = c.is_whitespace();
    }
    raw
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lookup in which the environment has nothing set.
    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn skips_blank_lines_comments_and_lines_without_equals() {
        let config = Config::parse("\n   \n# a comment\nno equals here\nKEY=value\n");
        assert_eq!(config.get_with("KEY", no_env), Some("value".to_string()));
        assert_eq!(config.values.len(), 1);
    }

    #[test]
    fn accepts_export_prefix() {
        let config = Config::parse("export RIOT_API_KEY=abc");
        assert_eq!(
            config.get_with("RIOT_API_KEY", no_env),
            Some("abc".to_string())
        );
    }

    #[test]
    fn splits_at_first_equals_and_trims_key_and_value() {
        let config = Config::parse("  KEY  =  a=b=c  ");
        assert_eq!(config.get_with("KEY", no_env), Some("a=b=c".to_string()));
    }

    #[test]
    fn removes_matching_quotes_and_keeps_inner_hash() {
        let config = Config::parse("A=\"x # not a comment\"\nB='y # also kept'");
        assert_eq!(
            config.get_with("A", no_env),
            Some("x # not a comment".to_string())
        );
        assert_eq!(
            config.get_with("B", no_env),
            Some("y # also kept".to_string())
        );
    }

    #[test]
    fn unquoted_value_drops_trailing_comment() {
        let config = Config::parse("KEY=value # note\nOTHER=a#b");
        assert_eq!(config.get_with("KEY", no_env), Some("value".to_string()));
        assert_eq!(config.get_with("OTHER", no_env), Some("a#b".to_string()));
    }

    #[test]
    fn mismatched_quotes_are_kept() {
        let config = Config::parse("KEY=\"open");
        assert_eq!(config.get_with("KEY", no_env), Some("\"open".to_string()));
    }

    #[test]
    fn ignores_a_byte_order_mark() {
        let config = Config::parse("\u{feff}RIOT_API_KEY=abc\n");
        assert_eq!(
            config.get_with("RIOT_API_KEY", no_env).as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn quoted_value_may_be_followed_by_a_comment() {
        let config = Config::parse("A=\"x # y\" # note\nB='z' #c\n");
        assert_eq!(config.get_with("A", no_env).as_deref(), Some("x # y"));
        assert_eq!(config.get_with("B", no_env).as_deref(), Some("z"));
    }

    #[test]
    fn later_duplicates_win() {
        let config = Config::parse("KEY=first\nKEY=second");
        assert_eq!(config.get_with("KEY", no_env), Some("second".to_string()));
    }

    #[test]
    fn environment_beats_file() {
        let config = Config::parse("KEY=from-file");
        let env = |k: &str| (k == "KEY").then(|| "from-env".to_string());
        assert_eq!(config.get_with("KEY", env), Some("from-env".to_string()));
    }

    #[test]
    fn empty_environment_value_falls_back_to_file() {
        let config = Config::parse("KEY=from-file");
        let env = |_: &str| Some(String::new());
        assert_eq!(config.get_with("KEY", env), Some("from-file".to_string()));
    }

    #[test]
    fn empty_file_value_is_none() {
        let config = Config::parse("KEY=\nQUOTED=\"\"");
        assert_eq!(config.get_with("KEY", no_env), None);
        assert_eq!(config.get_with("QUOTED", no_env), None);
    }

    #[test]
    fn missing_key_is_none() {
        let config = Config::parse("KEY=value");
        assert_eq!(config.get_with("OTHER", no_env), None);
    }

    #[test]
    fn debug_output_hides_values() {
        let config = Config::parse("RIOT_API_KEY=RGAPI-secret-value-123");
        let text = format!("{config:?}");
        assert!(text.contains("RIOT_API_KEY"));
        assert!(!text.contains("RGAPI-secret-value-123"));
        assert!(!text.contains("secret"));
    }
}
