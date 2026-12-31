//! File dialogs, which `osascript` shows.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, PoisonError};

/// Asks for a file.  The arguments are the title and then the endings to
/// offer, none for every file.
const OPEN: &str = "on run argv
    if (count of argv) > 1 then
        set chosen to choose file with prompt (item 1 of argv) of type (items 2 thru -1 of argv)
    else
        set chosen to choose file with prompt (item 1 of argv)
    end if
    return POSIX path of chosen
end run";

/// Asks where to save.  The arguments are the title and the name.
const SAVE: &str = "on run argv
    return POSIX path of (choose file name with prompt (item 1 of argv) default name (item 2 of argv))
end run";

/// Why dialogs couldn't be shown, for the user.
static PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Why file dialogs couldn't be shown since the last time this was asked.
pub fn take_problems() -> Vec<String> {
    std::mem::take(&mut PROBLEMS.lock().unwrap_or_else(PoisonError::into_inner))
}

fn problem(text: String) {
    tracing::error!("{text}");
    PROBLEMS.lock().unwrap_or_else(PoisonError::into_inner).push(text);
}

/// Show the system's open (or, with `save_as`, save) dialog on its own
/// thread; the receiver gets the chosen path, or `None` if cancelled.
/// `filters` are (description, "*.a;*.b") pairs.  A saved file gets the
/// ending of `save_as` when the user types none.  When no dialog can be shown,
/// that counts as cancelled, and [`take_problems`] says why.
pub fn pick_file(title: &str, filters: &[(&str, &str)], save_as: Option<&str>) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = channel();
    let mut command = Command::new("/usr/bin/osascript");
    match save_as {
        Some(name) => command.args(["-e", SAVE, title, name]),
        None => command.args(["-e", OPEN, title]).args(endings(filters)),
    };
    let save_as = save_as.map(str::to_owned);
    let spawned = std::thread::Builder::new().name("file-dialog".into()).spawn(move || {
        let chosen = choose(&mut command).unwrap_or_else(|why| {
            problem(why);
            None
        });
        // Nobody waits for it any more when the window closed.
        let _ = tx.send(chosen.map(|file| with_ending(file, save_as.as_deref())));
    });
    if let Err(error) = spawned {
        // The receiver is closed, which counts as cancelled.
        problem(format!("A thread for the file dialog can't be started: {error}"));
    }
    rx
}

/// The endings in all filters.  None when one of them is for every file.
fn endings(filters: &[(&str, &str)]) -> Vec<String> {
    let patterns: Vec<&str> = filters.iter().flat_map(|(_, patterns)| patterns.split(';')).collect();
    if patterns.contains(&"*.*") {
        return Vec::new();
    }
    patterns.iter().filter_map(|pattern| pattern.strip_prefix("*.")).map(str::to_owned).collect()
}

fn choose(command: &mut Command) -> Result<Option<PathBuf>, String> {
    let answer = command.stdin(Stdio::null()).output().map_err(|error| format!("The file dialog can't be started: {error}"))?;
    if answer.status.success() {
        return Ok(path_in(answer.stdout));
    }
    let said = String::from_utf8_lossy(&answer.stderr);
    // AppleScript's number for "User canceled".
    if said.contains("-128") {
        return Ok(None);
    }
    Err(format!("The file dialog failed: {}", said.trim()))
}

/// The path in what the program printed, which ends with a line break.
fn path_in(mut printed: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    if printed.last() == Some(&b'\n') {
        printed.pop();
    }
    (!printed.is_empty()).then(|| std::ffi::OsString::from_vec(printed).into())
}

fn with_ending(file: PathBuf, save_as: Option<&str>) -> PathBuf {
    match save_as.and_then(|name| name.rsplit_once('.')) {
        Some((_, ending)) if file.extension().is_none() => file.with_extension(ending),
        _ => file,
    }
}
