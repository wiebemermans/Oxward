//! Finding and parsing the League Client `lockfile`.
//!
//! The file holds one line: `LeagueClient:<pid>:<port>:<password>:<protocol>`.

use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// Default install folder used by the Riot installer.
pub const DEFAULT_INSTALL_DIR: &str = r"C:\Riot Games\League of Legends";

/// Riot keeps the real install path of each product in this YAML file.
const PRODUCT_SETTINGS: &str = r"C:\ProgramData\Riot Games\Metadata\league_of_legends.live\league_of_legends.live.product_settings.yaml";

/// Environment variable that overrides the install folder.
pub const INSTALL_DIR_ENV: &str = "OXWARD_LEAGUE_DIR";

/// Connection details for one run of the League Client.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub pid: u32,
    pub port: u16,
    pub password: String,
    pub protocol: String,
}

// Keep the password out of logs.
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("pid", &self.pid)
            .field("port", &self.port)
            .field("password", &"<hidden>")
            .field("protocol", &self.protocol)
            .finish()
    }
}

impl Credentials {
    /// Parses the contents of a lockfile.
    pub fn parse(contents: &str) -> Result<Self> {
        let bad = Error::LockfileFormat;
        // The first part is the process name, which nothing needs.
        let mut parts = contents.trim().split(':').skip(1);
        let pid = parts
            .next()
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| bad("process id"))?;
        let port = parts
            .next()
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| bad("port"))?;
        let password = parts
            .next()
            .filter(|p| !p.is_empty())
            .ok_or_else(|| bad("password"))?;
        let protocol = parts.next().unwrap_or("https");
        Ok(Self {
            pid,
            port,
            password: password.to_owned(),
            protocol: protocol.to_owned(),
        })
    }

    /// Reads the lockfile in `install_dir`.
    pub fn read_from(install_dir: &Path) -> Result<Self> {
        let path = install_dir.join("lockfile");
        match std::fs::read_to_string(&path) {
            Ok(contents) => Self::parse(&contents),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::NotRunning(path)),
            Err(source) => Err(Error::LockfileIo { path, source }),
        }
    }

    /// Finds the install folder and reads its lockfile.
    pub fn discover() -> Result<Self> {
        Self::read_from(&install_dir())
    }

    /// Base URL of the REST API, e.g. `https://127.0.0.1:54321`. The scheme
    /// comes from the lockfile's protocol, which is always `https` for the
    /// real client; plain `http` exists so tests can use fake servers. Any
    /// other protocol is treated as `https`.
    pub fn base_url(&self) -> String {
        let scheme = if self.is_plain_http() {
            "http"
        } else {
            "https"
        };
        format!("{scheme}://127.0.0.1:{}", self.port)
    }

    /// URL of the WebSocket event stream: `wss://127.0.0.1:<port>/` for
    /// `https` and `ws://127.0.0.1:<port>/` for `http`. Any other protocol
    /// is treated as `https`.
    pub fn websocket_url(&self) -> String {
        let scheme = if self.is_plain_http() { "ws" } else { "wss" };
        format!("{scheme}://127.0.0.1:{}/", self.port)
    }

    fn is_plain_http(&self) -> bool {
        self.protocol == "http"
    }
}

/// Works out where League is installed.
///
/// Order: `OXWARD_LEAGUE_DIR`, then Riot's product settings file, then the
/// default folder.
pub fn install_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(INSTALL_DIR_ENV) {
        return PathBuf::from(dir);
    }
    std::fs::read_to_string(PRODUCT_SETTINGS)
        .ok()
        .and_then(|yaml| install_path_from_settings(&yaml))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_INSTALL_DIR))
}

/// Pulls `product_install_full_path` out of Riot's product settings YAML.
/// The file is simple enough that a full YAML parser isn't worth the weight.
fn install_path_from_settings(yaml: &str) -> Option<PathBuf> {
    yaml.lines().find_map(|line| {
        let value = line.trim().strip_prefix("product_install_full_path:")?;
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        (!value.is_empty()).then(|| PathBuf::from(value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lockfile() {
        let c = Credentials::parse("LeagueClient:12345:54321:s3cr3t-Pass_word:https\n").unwrap();
        assert_eq!(c.pid, 12345);
        assert_eq!(c.port, 54321);
        assert_eq!(c.password, "s3cr3t-Pass_word");
        assert_eq!(c.protocol, "https");
        assert_eq!(c.base_url(), "https://127.0.0.1:54321");
        assert_eq!(c.websocket_url(), "wss://127.0.0.1:54321/");
    }

    #[test]
    fn plain_http_lockfile_uses_ws() {
        let c = Credentials::parse("LeagueClient:1:8080:pw:http").unwrap();
        assert_eq!(c.base_url(), "http://127.0.0.1:8080");
        assert_eq!(c.websocket_url(), "ws://127.0.0.1:8080/");
    }

    #[test]
    fn unknown_protocol_is_treated_as_https() {
        let c = Credentials::parse("LeagueClient:1:8080:pw:gopher").unwrap();
        assert_eq!(c.base_url(), "https://127.0.0.1:8080");
        assert_eq!(c.websocket_url(), "wss://127.0.0.1:8080/");
    }

    #[test]
    fn rejects_garbage() {
        assert!(Credentials::parse("").is_err());
        assert!(Credentials::parse("LeagueClient:abc:1:pw:https").is_err());
        assert!(Credentials::parse("LeagueClient:1:2::https").is_err());
    }

    #[test]
    fn errors_name_the_bad_part_and_never_quote_the_file() {
        for (contents, part) in [
            ("", "process id"),
            ("topsecret", "process id"),
            ("LeagueClient:x:2:topsecret:https", "process id"),
            ("LeagueClient:1:x:topsecret:https", "port"),
            ("LeagueClient:1:topsecret:https", "port"),
            ("LeagueClient:1:2", "password"),
        ] {
            let error = Credentials::parse(contents).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("lockfile has an unexpected format: no valid {part}")
            );
            assert!(!format!("{error:?}").contains("topsecret"));
        }
    }

    #[test]
    fn debug_hides_password() {
        let c = Credentials::parse("LeagueClient:1:2:topsecret:https").unwrap();
        assert!(!format!("{c:?}").contains("topsecret"));
    }

    #[test]
    fn reads_install_path_from_settings() {
        let yaml = "product_install_full_path: \"D:/Games/League of Legends\"\nproduct_install_root: \"D:/Games\"\n";
        assert_eq!(
            install_path_from_settings(yaml),
            Some(PathBuf::from("D:/Games/League of Legends"))
        );
        assert_eq!(install_path_from_settings("other: 1"), None);
    }

    #[test]
    fn missing_lockfile_means_not_running() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            Credentials::read_from(dir.path()),
            Err(Error::NotRunning(_))
        ));
        std::fs::write(dir.path().join("lockfile"), "LeagueClient:1:2:pw:https").unwrap();
        assert_eq!(Credentials::read_from(dir.path()).unwrap().port, 2);
    }
}
