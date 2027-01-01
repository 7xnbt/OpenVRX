//! The problem report: one text file with the logs, for people to share.
//!
//! It is put together from files alone, so it can be made after the runtime
//! crashed.  Nothing is sent anywhere.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use openvrx_core::crash_report::CrashReport;
use openvrx_core::logging;

use crate::clean::{Cleaner, Names};
use crate::DiagnosticsError;

/// How much is taken of the beginning of a log, where it says what was found
/// at the start, and of its end.
const BEGINNING: u64 = 64 * 1024;
const END: u64 = 256 * 1024;

/// What goes in, in the folder of the runtime.  The logs of single games
/// (`logs/apps`) stay out: their names alone say what somebody plays.
const FILES: [&str; 11] = [
    "logs/openvrxd.crash.txt",
    // The next run puts the report of a crash there when it starts.
    "logs/openvrxd.crash.previous.txt",
    // The log of a run that crashed, put aside before the next one.
    "logs/openvrxd.crashed.log",
    "logs/openvrxd.log",
    "logs/openvrxd.previous.log",
    "reports/openvrx-report.json",
    "logs/openvrx-ui.log",
    "logs/openvrx-ui.previous.log",
    "logs/openvrx-dashboard.log",
    "logs/openvrx-dashboard.previous.log",
    "logs/compat.log",
];

/// Where the notes are that OpenVRX leaves while it starts and stops drivers:
/// those of a run that crashed meanwhile stay.
const NOTES: &str = "driver-data/running";

const INTRODUCTION: &str = "\
Read this file before you share it. Names of people and of this PC, serial numbers and e-mail addresses that OpenVRX
recognized are replaced, but it can have missed some. The logs also name programs, such as the games that were started.
A serial number has the same stand-in everywhere, like <device 1>. The logs of single games (logs/apps) are left out.
";

/// Where the problem report is in the runtime's folder; each new one replaces
/// the last.
pub fn bundle_path(home: &Path) -> PathBuf {
    home.join("reports").join("openvrx-problem-report.txt")
}

/// Write the problem report for the runtime's folder.  `notes` is what the
/// program that asks for it knows; it is cleaned like the rest.
pub fn write_bundle(home: &Path, names: &Names, notes: &str) -> Result<PathBuf, DiagnosticsError> {
    let problem = |e: io::Error| DiagnosticsError::Write(e.to_string());
    let path = bundle_path(home);
    std::fs::create_dir_all(home.join("reports")).map_err(problem)?;
    // In one step, so that nobody reads half of it.
    let unfinished = path.with_extension("tmp");
    std::fs::write(&unfinished, bundle(home, names, notes)).map_err(problem)?;
    std::fs::rename(&unfinished, &path).map_err(problem)?;
    Ok(path)
}

/// Everything that goes in, by its name in the runtime's folder: [`FILES`],
/// whether they are there or not, and what there is of older crashes and of
/// [`NOTES`].
fn contents(home: &Path) -> Vec<String> {
    let mut names: Vec<String> = FILES.map(str::to_owned).into();
    let older = CrashReport::earlier(&home.join(FILES[0]));
    let older = older.iter().skip(1).filter(|file| file.exists()).filter_map(|file| file.file_name());
    names.extend(older.map(|name| format!("logs/{}", name.to_string_lossy())));
    // Without the folder no driver was ever started.
    let notes = std::fs::read_dir(home.join(NOTES)).into_iter().flatten().flatten().map(|entry| entry.file_name());
    let mut notes: Vec<String> = notes.map(|name| format!("{NOTES}/{}", name.to_string_lossy())).collect();
    notes.sort();
    names.extend(notes);
    names
}

fn bundle(home: &Path, names: &Names, notes: &str) -> String {
    let parts: Vec<(String, String)> = contents(home).into_iter().map(|name| (part(&home.join(&name)), name)).collect();
    // A serial number may be recognized in one file only, so all are read
    // before the first is cleaned.
    let mut cleaner = Cleaner::new(names);
    cleaner.learn(notes);
    for (text, _) in &parts {
        cleaner.learn(text);
    }
    let system = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    let mut all = format!("OpenVRX problem report\nMade by OpenVRX {} on {system}\n\n{INTRODUCTION}\n{}\n", logging::build_id(), cleaner.clean(notes.trim_end()));
    for (text, name) in &parts {
        all.push_str(&format!("\n==== {name} ====\n{}\n", cleaner.clean(text.trim_end())));
    }
    all
}

/// What is said about one file: when it was written, and what is in it.
fn part(path: &Path) -> String {
    match read_part(path) {
        // Like the file for crashes while there was none.
        Ok((_, text)) if text.trim().is_empty() => "(It is empty.)".to_owned(),
        Ok((written, text)) => format!("({written})\n{text}"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => "(There is no such file.)".to_owned(),
        Err(e) => format!("(It can't be read: {e})"),
    }
}

fn read_part(path: &Path) -> io::Result<(String, String)> {
    let mut file = File::open(path)?;
    let about = file.metadata()?;
    let written = about.modified().ok().and_then(|at| SystemTime::now().duration_since(at).ok());
    let written = written.map_or_else(|| "written at an unknown time".to_owned(), |age| format!("last written {} before this report", in_words(age.as_secs())));
    let size = about.len();
    let mut read = |length: u64| {
        let mut bytes = Vec::new();
        // Never more, also when a program writes to it just now.
        (&mut file).take(length).read_to_end(&mut bytes).map(|_| bytes)
    };
    if size <= BEGINNING + END {
        return Ok((written, String::from_utf8_lossy(&read(BEGINNING + END)?).into_owned()));
    }
    // Only whole lines: half a serial number isn't recognized.
    let mut beginning = read(BEGINNING)?;
    beginning.truncate(beginning.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1));
    file.seek(SeekFrom::Start(size - END))?;
    let mut end = Vec::new();
    (&mut file).take(END).read_to_end(&mut end)?;
    end.drain(..end.iter().position(|b| *b == b'\n').map_or(end.len(), |at| at + 1));
    let left_out = (size - (beginning.len() + end.len()) as u64) / 1024;
    let text = format!("{}[… {left_out} KB are left out here …]\n{}", String::from_utf8_lossy(&beginning), String::from_utf8_lossy(&end));
    Ok((written, text))
}

fn in_words(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s"),
        120..=7199 => format!("{} min", seconds / 60),
        7200..=172_799 => format!("{} hours", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runtime's folder for one test.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("openvrx-bundle-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("logs/apps")).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, text: impl AsRef<[u8]>) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn report(&self, notes: &str) -> String {
            let names = Names { people: vec!["jodoe".into()], pcs: vec!["DESKTOP-TEST01".into()], serials: vec!["XY-000001".into()] };
            let path = write_bundle(&self.0, &names, notes).unwrap();
            assert_eq!(path, bundle_path(&self.0));
            std::fs::read_to_string(path).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_report_has_the_logs_and_no_names() {
        let home = Home::new("logs");
        home.write("logs/openvrxd.crash.txt", "it crashed in C:\\Users\\jodoe\\x\n");
        home.write("logs/openvrxd.crash.previous.txt", "it crashed in driver_a.dll\n");
        home.write("logs/openvrxd.crash.previous-5.txt", "the oldest one, of jodoe\n");
        home.write("logs/openvrxd.crashed.log", "the last words\n");
        home.write("driver-data/running/lighthouse.json", r#"{ "driver": "lighthouse", "stage": "start", "of": "jodoe" }"#);
        home.write("logs/openvrxd.log", "s/n 12AB3456CD: a dongle\n");
        home.write("logs/openvrxd.previous.log", "Attempting HID Open IMU: 12AB3456CD\n");
        home.write("logs/apps/some game.log", "a game's log\n");
        home.write("reports/openvrx-report.json", r#"{ "host": "DESKTOP-TEST01 (windows)", "tracking": [{ "serial": "LHR-00000001" }] }"#);
        let report = home.report("The runtime of jodoe isn't running. XY-000001 is on.");
        for expected in [
            "Read this file before you share it.",
            "The runtime of <user> isn't running. <device 1> is on.",
            "==== logs/openvrxd.crash.txt ====",
            "it crashed in C:\\Users\\<user>\\x",
            "==== logs/openvrxd.crash.previous.txt ====",
            "it crashed in driver_a.dll",
            "==== logs/openvrxd.crash.previous-5.txt ====",
            "the oldest one, of <user>",
            "==== driver-data/running/lighthouse.json ====",
            r#""stage": "start", "of": "<user>""#,
            "==== logs/openvrxd.crashed.log ====",
            "the last words",
            "s/n <device 2>: a dongle",
            "Attempting HID Open IMU: <device 2>",
            r#""host": "<pc> (windows)""#,
        ] {
            assert!(report.contains(expected), "{expected} isn't in {report}");
        }
        for private in ["jodoe", "TEST01", "XY-000001", "12AB3456CD", "LHR-0", "a game's log"] {
            assert!(!report.contains(private), "{private} is in {report}");
        }
    }

    #[test]
    fn missing_logs_are_named_and_no_error() {
        let home = Home::new("missing");
        let report = home.report("");
        assert_eq!(report.matches("(There is no such file.)").count(), FILES.len());
        // A new report replaces the last.
        home.write("logs/openvrxd.log", "new\n");
        home.write("logs/openvrxd.crash.txt", "");
        let report = home.report("");
        assert_eq!(report.matches("(There is no such file.)").count(), FILES.len() - 2);
        assert!(report.contains("==== logs/openvrxd.crash.txt ====\n(It is empty.)"));
        assert!(!bundle_path(&home.0).with_extension("tmp").exists());
    }

    #[test]
    fn a_long_log_keeps_whole_lines_of_its_beginning_and_end() {
        let home = Home::new("long");
        let mut log = b"the first line\n".to_vec();
        for number in 0..60_000 {
            // Letters of two bytes, so that a cut may go through one.
            log.extend(format!("line {number:06} of LHR-0000ABCD èèè|\n").as_bytes());
        }
        log.extend(b"the last line\n");
        home.write("logs/openvrxd.log", &log);
        let report = home.report("");
        assert!((report.len() as u64) < BEGINNING + END + 8 * 1024, "{} bytes", report.len());
        assert!(report.contains("the first line\nline 000000") && report.contains("the last line\n"));
        assert!(report.contains(" KB are left out here …]"));
        assert!(!report.to_lowercase().contains("0000abcd") && !report.contains('\u{fffd}'));
        for line in report.lines().filter(|line| line.starts_with("line ") || line.ends_with('|')) {
            assert!(line.starts_with("line ") && line.ends_with(" of <device 2> èèè|"), "{line}");
        }
    }

    #[test]
    fn bytes_that_are_no_text_do_no_harm() {
        let home = Home::new("bytes");
        home.write("logs/openvrxd.log", b"C:\\Users\\Jos\xe9\\x\n");
        assert!(home.report("").contains("C:\\Users\\<user>\\x"));
    }
}
