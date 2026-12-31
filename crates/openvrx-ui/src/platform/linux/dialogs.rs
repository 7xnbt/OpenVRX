//! File dialogs: the desktop's own through its portal, else those of the
//! programs `kdialog` or `zenity`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, PoisonError};

use super::{is_installed, portal};

/// Kinds of files a dialog offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    /// As a shell writes them: `*.[pP][nN][gG]`.
    pub patterns: Vec<String>,
}

impl Filter {
    /// From Windows' way to write them, `*.a;*.b`, where the case of letters
    /// doesn't count and `*.*` is every file.
    fn from((name, patterns): (&str, &str)) -> Filter {
        let any_case = |pattern: &str| -> String {
            let both = |letter: char| match letter.is_ascii_alphabetic() {
                true => format!("[{}{}]", letter.to_ascii_lowercase(), letter.to_ascii_uppercase()),
                false => letter.to_string(),
            };
            if pattern == "*.*" { "*".into() } else { pattern.chars().map(both).collect() }
        };
        Filter { name: name.to_owned(), patterns: patterns.split(';').map(any_case).collect() }
    }
}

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
    let (title, save_as) = (title.to_owned(), save_as.map(str::to_owned));
    let filters: Vec<Filter> = filters.iter().copied().map(Filter::from).collect();
    let spawned = std::thread::Builder::new().name("file-dialog".into()).spawn(move || {
        let chosen = choose(&title, &filters, save_as.as_deref()).unwrap_or_else(|why| {
            problem(why);
            None
        });
        // Nobody waits for it any more when the window closed.
        let _ = tx.send(chosen.map(|file| with_ending(file, save_as.as_deref())));
    });
    if let Err(e) = spawned {
        // The receiver is closed, which counts as cancelled.
        problem(format!("A thread for the file dialog can't be started: {e}"));
    }
    rx
}

fn choose(title: &str, filters: &[Filter], save_as: Option<&str>) -> Result<Option<PathBuf>, String> {
    let why = match portal::choose_file(title, filters, save_as) {
        Ok(chosen) => return Ok(chosen),
        Err(why) => why,
    };
    let Some(program) = Program::installed() else {
        return Err(format!(
            "No file dialog can be shown: {why}. Install xdg-desktop-portal with the part for your desktop, or the program zenity or kdialog."
        ));
    };
    tracing::info!(why, ?program, "the desktop has no file dialog of its own; using a program for it");
    let answer = program.command(title, filters, save_as).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let answer = answer.map_err(|e| format!("The file dialog can't be started: {e}"))?;
    match answer.status.code() {
        Some(0) => Ok(path_in(answer.stdout)),
        // Cancelled, or its window was closed.
        Some(1) => Ok(None),
        _ => Err(format!("The file dialog failed ({})", answer.status)),
    }
}

/// A program that shows a dialog and prints the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    Zenity,
    KDialog,
}

impl Program {
    /// One that is here, KDE's first on its own desktop.
    fn installed() -> Option<Program> {
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|names| names.split(':').any(|name| name == "KDE"));
        let order = if kde { [Program::KDialog, Program::Zenity] } else { [Program::Zenity, Program::KDialog] };
        order.into_iter().find(|program| is_installed(program.name()))
    }

    fn name(self) -> &'static str {
        match self {
            Program::Zenity => "zenity",
            Program::KDialog => "kdialog",
        }
    }

    fn command(self, title: &str, filters: &[Filter], save_as: Option<&str>) -> Command {
        let mut command = Command::new(self.name());
        match self {
            Program::Zenity => {
                command.args(["--file-selection", "--title", title]);
                if let Some(name) = save_as {
                    command.args(["--save", "--confirm-overwrite", "--filename", name]);
                }
                for filter in filters {
                    command.arg(format!("--file-filter={} | {}", filter.name, filter.patterns.join(" ")));
                }
            }
            Program::KDialog => {
                command.args(["--title", title, if save_as.is_some() { "--getsavefilename" } else { "--getopenfilename" }]);
                let home = super::home().unwrap_or_else(|| "/".into());
                command.arg(save_as.map_or(home.clone(), |name| home.join(name)));
                let filters: Vec<String> = filters.iter().map(|filter| format!("{}|{}", filter.patterns.join(" "), filter.name)).collect();
                command.arg(filters.join("\n"));
            }
        }
        command
    }
}

/// The path in what a program printed, which ends with a line break.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(command: &Command) -> Vec<String> {
        command.get_args().map(|argument| argument.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn filters_find_files_whatever_the_case_of_their_ending() {
        assert_eq!(Filter::from(("Fonts", "*.ttf;*.o1")).patterns, ["*.[tT][tT][fF]", "*.[oO]1"]);
        assert_eq!(Filter::from(("All files", "*.*")).patterns, ["*"], "many files here have no ending");
    }

    #[test]
    fn the_programs_get_the_same_question() {
        let filters = [("Themes", "*.x"), ("All files", "*.*")].map(Filter::from);
        let zenity = arguments(&Program::Zenity.command("Import", &filters, None));
        assert_eq!(zenity, ["--file-selection", "--title", "Import", "--file-filter=Themes | *.[xX]", "--file-filter=All files | *"]);
        let zenity = arguments(&Program::Zenity.command("Export", &[], Some("a.x")));
        assert_eq!(zenity, ["--file-selection", "--title", "Export", "--save", "--confirm-overwrite", "--filename", "a.x"]);
        let kdialog = arguments(&Program::KDialog.command("Import", &filters, None));
        assert_eq!(kdialog[..3], ["--title", "Import", "--getopenfilename"]);
        assert!(kdialog[3].starts_with('/') && kdialog[4] == "*.[xX]|Themes\n*|All files", "{kdialog:?}");
    }

    #[test]
    fn a_saved_file_gets_an_ending_if_the_user_typed_none() {
        let saved = |file: &str, name| with_ending(file.into(), name);
        assert_eq!(saved("/a/mine", Some("theme.toml")), PathBuf::from("/a/mine.toml"));
        assert_eq!(saved("/a/mine.txt", Some("theme.toml")), PathBuf::from("/a/mine.txt"));
        assert_eq!(saved("/a/mine", None), PathBuf::from("/a/mine"), "it was opened");
    }

    #[test]
    fn only_the_line_break_after_a_path_is_left_out() {
        assert_eq!(path_in(b"/a b \n".to_vec()), Some(PathBuf::from("/a b ")));
        assert_eq!(path_in(b"\n".to_vec()), None);
    }
}
