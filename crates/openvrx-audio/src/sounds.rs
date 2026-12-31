//! Short sounds on Linux, played by the programs that come with PipeWire,
//! PulseAudio or ALSA.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a sound of the desktop is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Message,
    Warning,
    Error,
}

impl Event {
    /// Its name in the sound themes ("Sound Naming Specification").
    fn name(self) -> &'static str {
        match self {
            Event::Message => "message",
            Event::Warning => "dialog-warning",
            Event::Error => "dialog-error",
        }
    }
}

/// Programs that play a file, with the arguments before it.  The last one
/// only knows `.wav`.
const PLAYERS: [(&str, &[&str]); 3] = [("pw-play", &[]), ("paplay", &[]), ("aplay", &["--quiet"])];

/// Play a file and wait until its end.
pub fn play_file(file: &Path) -> Result<(), String> {
    let mut problems = Vec::new();
    for (player, arguments) in PLAYERS {
        match run(Command::new(player).args(arguments).arg(file)) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(why) => problems.push(why),
        }
    }
    if problems.is_empty() {
        return Err("no program that plays sounds is installed (pw-play, paplay or aplay)".to_owned());
    }
    Err(format!("{} can't be played: {}", file.display(), problems.join("; ")))
}

/// Play the desktop's sound for an event and wait until its end.
pub fn play_event(event: Event) -> Result<(), String> {
    // Knows the theme the user chose.
    if run(Command::new("canberra-gtk-play").args(["--id", event.name()])) == Ok(true) {
        return Ok(());
    }
    let file = themed(event).ok_or("the desktop's own sounds aren't installed (package sound-theme-freedesktop)")?;
    play_file(&file)
}

/// The event's file in the theme that all desktops fall back to.
fn themed(event: Event) -> Option<PathBuf> {
    let folders = std::env::var("XDG_DATA_DIRS").ok().filter(|folders| !folders.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let file = |folder: &str| Path::new(folder).join("sounds/freedesktop/stereo").join(format!("{}.oga", event.name()));
    folders.split(':').map(file).find(|file| file.is_file())
}

/// Whether the program could do it; `Ok(false)` when it isn't installed.
fn run(command: &mut Command) -> Result<bool, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = match command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output() {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{name} can't be started: {error}")),
    };
    if output.status.success() {
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!("{name}: {}", said.lines().next().map_or_else(|| output.status.to_string(), str::to_owned)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_is_not_there_is_told_from_one_that_fails() {
        assert_eq!(run(&mut Command::new("openvrx-no-such-player")), Ok(false));
        assert_eq!(run(&mut Command::new("true")), Ok(true));
        assert_eq!(run(Command::new("sh").args(["-c", "echo no sound card >&2; exit 1"])), Err("sh: no sound card".to_owned()));
    }

    #[test]
    fn a_file_that_is_missing_is_an_error() {
        let error = play_file(Path::new("/no/such/sound.wav")).unwrap_err();
        assert!(error.contains("sound.wav") || error.contains("no program that plays sounds"), "{error}");
    }
}
