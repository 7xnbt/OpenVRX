//! The sounds of notifications on macOS, through the system's own player
//! `afplay`.

use std::path::Path;
use std::process::{Command, Stdio};

/// What a sound is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Message,
    Warning,
    Error,
}

/// Play a file until its end.  The error is for the log.
pub fn play_file(file: &Path) -> Result<(), String> {
    let mut command = Command::new("/usr/bin/afplay");
    let run = command.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    match run {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{} can't be played: afplay ended with {status}", file.display())),
        Err(error) => Err(format!("afplay can't be started: {error}")),
    }
}

/// Play one of the system's sounds until its end.
pub fn play_event(event: Event) -> Result<(), String> {
    let name = match event {
        Event::Message => "Glass",
        Event::Warning => "Sosumi",
        Event::Error => "Basso",
    };
    play_file(&Path::new("/System/Library/Sounds").join(name).with_extension("aiff"))
}
