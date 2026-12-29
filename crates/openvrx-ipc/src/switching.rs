//! Changing from one game to the next, and quitting one: how far the closing
//! of a game is, in the words that both apps show.

use serde::{Deserialize, Serialize};

/// How far the closing of a game is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosingStep {
    /// It was asked to quit.
    Asked,
    /// It has heard that and needs more time, to save or to ask the user.
    MoreTime,
    /// It didn't go, so its windows were asked to close.
    Windows,
    /// It didn't go then either, so its process is being ended.
    Ended,
}

/// A game that was told to start and waits until the one before it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingStart {
    /// The key of what is to start.
    pub key: String,
    /// Its name.
    pub name: String,
    /// The name of the game that is being closed.
    pub closing: String,
    /// How far that is.
    pub step: ClosingStep,
}

impl WaitingStart {
    /// What is being waited for, as a line for the user.
    pub fn words(&self) -> String {
        let closing = &self.closing;
        match self.step {
            ClosingStep::Asked => format!("Waiting for {closing} to close"),
            ClosingStep::MoreTime => format!("{closing} needs more time to close"),
            ClosingStep::Windows => format!("Closing the window of {closing}"),
            ClosingStep::Ended => format!("Ending {closing}, which didn't close"),
        }
    }
}

/// A program that the user asked to quit and that is still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closing {
    /// Its process, for [`crate::protocol::Request::EndApplication`].
    pub pid: u32,
    /// Its key in the library, or the one it calls itself.
    pub key: String,
    /// Its name.
    pub name: String,
    /// How long ago it was asked, in whole seconds.
    pub seconds: u32,
    /// It still uses VR.  One that doesn't goes on on the PC.
    pub in_vr: bool,
    /// It has had time to quit by itself, so the user may have it ended.
    #[serde(default)]
    pub can_end: bool,
}

impl Closing {
    /// How far it is, as a line for the user.
    pub fn words(&self) -> String {
        match (self.in_vr, self.seconds) {
            // Every program needs a moment for that.
            (false, _) if !self.can_end => "It has left VR and is closing".into(),
            (false, _) => "It has left VR and is still open on the PC".into(),
            (true, 0..2) => "Asked to quit".into(),
            (true, seconds) => format!("Asked to quit · {seconds} s"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_closes_says_how_far_it_is() {
        let mut closing = Closing { pid: 7, key: "a".into(), name: "A".into(), seconds: 0, in_vr: true, can_end: false };
        assert_eq!(closing.words(), "Asked to quit");
        closing.seconds = 6;
        assert_eq!(closing.words(), "Asked to quit · 6 s");
        closing.in_vr = false;
        assert_eq!(closing.words(), "It has left VR and is closing");
        closing.can_end = true;
        assert_eq!(closing.words(), "It has left VR and is still open on the PC");
    }
}
