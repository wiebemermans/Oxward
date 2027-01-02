use std::fmt;

use serde::Deserialize;

/// The client's number of a game.
///
/// With it and an API key anyone can look up who played, also those who hid
/// their name. So it stays out of logs and error messages: `Debug` doesn't show
/// it, and there is no `Display`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(transparent)]
pub struct GameId(i64);

impl GameId {
    pub fn new(number: i64) -> Self {
        Self(number)
    }

    /// The client has 0 where there is no game.
    pub fn is_game(self) -> bool {
        self.0 > 0
    }

    /// For a path of the client's API.
    pub(crate) fn number(self) -> i64 {
        self.0
    }
}

impl fmt::Debug for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GameId(<hidden>)")
    }
}
