//! account-v1: turns a Riot ID (`Name#TAG`) into a PUUID.
//!
//! Served per [`Region`]; any region knows every account.

use std::fmt;

use serde::Deserialize;

use crate::{Region, Result, RiotClient, segment};

/// A Riot account. Only the fields Oxward uses.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    /// The player's stable id, the key every other endpoint takes.
    pub puuid: String,
    /// The part of the Riot ID before the `#`.
    pub game_name: String,
    /// The part of the Riot ID after the `#`.
    pub tag_line: String,
}

// Every field says who it is: keep them out of logs.
impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Account(<hidden>)")
    }
}

impl RiotClient {
    /// Looks up an account by Riot ID, such as `Ferris` and `EUW`. Fails with
    /// `NotFound` when no such account exists.
    pub async fn account_by_riot_id(
        &self,
        region: Region,
        game_name: &str,
        tag_line: &str,
    ) -> Result<Account> {
        let path = format!(
            "/riot/account/v1/accounts/by-riot-id/{}/{}",
            segment(game_name),
            segment(tag_line)
        );
        self.get(region, "account-v1.by-riot-id", &path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_who_it_is() {
        let account = Account {
            puuid: "p-alice".into(),
            game_name: "Alice".into(),
            tag_line: "EUW1".into(),
        };
        assert_eq!(format!("{account:?}"), "Account(<hidden>)");
    }
}
