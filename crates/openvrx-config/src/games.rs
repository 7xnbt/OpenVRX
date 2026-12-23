//! What happens to the game that runs when another one starts.

use serde::{Deserialize, Serialize};

/// Settings about games, whichever they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamesConfig {
    /// Starting a game closes the one that runs, as SteamVR does: it is asked
    /// to quit, then its windows are closed, and in the end its process is
    /// ended.  Off, it is only asked when the new one opens its session, and
    /// nobody looks whether it goes.
    pub close_running: bool,
}

impl Default for GamesConfig {
    fn default() -> Self {
        Self { close_running: true }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn games_are_closed_unless_the_user_says_no() {
        assert!(crate::parse("").unwrap().games.close_running, "a file from before has no such section");
        assert!(!crate::parse("[games]\nclose_running = false").unwrap().games.close_running);
    }
}
