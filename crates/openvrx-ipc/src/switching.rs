//! Changing from one game to the next: how far the closing of the old one is,
//! in the words that both apps show.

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
