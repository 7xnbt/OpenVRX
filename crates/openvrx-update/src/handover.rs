//! How an OpenVRX that runs hands over to the installer of a newer one.
//!
//! **This can't change any more.**  Every OpenVRX from 0.1.3 on calls the
//! installers of all later versions in this way, however old it is by then:
//!
//! ```text
//! openvrx-0.1.4-setup.exe --update --exe <program> --wait-pid <process> --log <file> --result <file> [--with <argument>]...
//! ```
//!
//! | argument | what the installer does with it |
//! |---|---|
//! | `--update` | comes first; replaces a program instead of showing the installer |
//! | `--exe` | the program to replace, where it is and as it is called, installed or not |
//! | `--wait-pid` | the process of OpenVRX that has to end before that; it closes by itself, with the runtime |
//! | `--log` | a file to add lines to about what happens, the first one at once |
//! | `--result` | where to put the note of how it went, see [`Outcome`] |
//! | `--with` | an argument for the program when it starts again, once for each |
//!
//! An installer writes arguments that it doesn't know into its log and goes
//! on, so that a later version can say more to a still later one.
//!
//! The first line in the log says that the installer works on this PC, so it
//! must come before anything that takes long.  OpenVRX closes only when it has
//! seen it.  If the installer ends before that or says nothing for 15 seconds,
//! OpenVRX ends it, stays open and tells the user.
//!
//! The note is a JSON object with `version`, the one that was to be installed,
//! and `problem`, a sentence for the user that is only there when it didn't
//! work.  The installer writes it before it starts a program, the new one or,
//! after a problem, the old one again.  The program reads it and deletes it
//! as soon as its window is there.  That is how the installer knows that the
//! new version works; if the note stays, it puts the old one back.  So a
//! program may only look for parts of the note that it knows, and must delete
//! it whatever is in it.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::client::Problem;
use crate::download::Downloaded;
use crate::place::{hold, patiently, reason, PATIENCE};
use crate::sha256::Sha256;

/// The argument that comes first.
pub const UPDATE: &str = "--update";

/// How long an installer may take to write its first line.  A virus scanner
/// may look at it before it runs.
const FIRST_SIGN: Duration = Duration::from_secs(15);
/// Time between two looks at whether it did.
const LOOK: Duration = Duration::from_millis(50);

/// What a running OpenVRX asks a newer installer to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The program to replace.
    pub program: PathBuf,
    /// The process that ends before that.
    pub wait_for: u32,
    pub log: PathBuf,
    /// Where the note belongs.
    pub result: PathBuf,
    /// What the program is started with again.
    pub start_with: Vec<String>,
}

impl Request {
    /// Ask for the program at `program` to be replaced once this process has
    /// ended.  It is started `with` these arguments then.
    pub fn from_this_process(program: PathBuf, with: Vec<String>) -> Request {
        Request {
            program,
            wait_for: std::process::id(),
            log: log_path(),
            result: result_path(),
            start_with: with,
        }
    }

    /// The command line, without the installer itself.
    pub fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![UPDATE.into(), "--exe".into(), self.program.clone().into(), "--wait-pid".into()];
        arguments.push(self.wait_for.to_string().into());
        arguments.extend(["--log".into(), self.log.clone().into(), "--result".into(), self.result.clone().into()]);
        arguments.extend(self.start_with.iter().flat_map(|argument| ["--with".into(), argument.into()]));
        arguments
    }

    /// Read a command line, and what of it isn't known.
    pub fn read(arguments: &[String]) -> Result<(Request, Vec<String>), String> {
        let (mut program, mut wait_for, mut log, mut result) = (None, None, None, None);
        let (mut start_with, mut unknown) = (Vec::new(), Vec::new());
        let mut rest = arguments.iter();
        while let Some(argument) = rest.next() {
            let mut value = || rest.next().cloned().ok_or_else(|| format!("{argument} needs a value"));
            match argument.as_str() {
                UPDATE => {}
                "--exe" => program = Some(PathBuf::from(value()?)),
                "--wait-pid" => {
                    let number = value()?;
                    wait_for = Some(number.parse().map_err(|_| format!("'{number}' is no process"))?);
                }
                "--log" => log = Some(PathBuf::from(value()?)),
                "--result" => result = Some(PathBuf::from(value()?)),
                "--with" => start_with.push(value()?),
                _ => unknown.push(argument.clone()),
            }
        }
        let missing = |name: &str| format!("{name} is missing");
        let request = Request {
            program: program.filter(|file| file.is_absolute()).ok_or_else(|| missing("--exe with a whole path"))?,
            wait_for: wait_for.ok_or_else(|| missing("--wait-pid"))?,
            log: log.ok_or_else(|| missing("--log"))?,
            result: result.ok_or_else(|| missing("--result"))?,
            start_with,
        };
        Ok((request, unknown))
    }
}

/// What the installers write about their updates.
pub fn log_path() -> PathBuf {
    openvrx_core::logging::log_dir().join("openvrx-update.log")
}

/// Where the note is while it is on its way.
pub fn result_path() -> PathBuf {
    crate::folder().join("result.json")
}

/// The note of how an update went.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Outcome {
    /// The version that was to be installed.
    pub version: String,
    /// Why it isn't, as a sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl Outcome {
    /// The note at `path`.  `None` when there is none; one that can't be read
    /// is about nothing, but must be deleted like any other.
    pub fn read(path: &Path) -> Option<Outcome> {
        let text = std::fs::read(path).ok()?;
        Some(serde_json::from_slice(&text).unwrap_or_else(|error| {
            tracing::warn!(%error, "the note about the update can't be read");
            Outcome::default()
        }))
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        crate::store::write_whole(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Delete the note at `path`: the program that read it works.
    pub fn delete(path: &Path) -> io::Result<()> {
        match patiently(PATIENCE, || std::fs::remove_file(path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }
}

/// Look at the installer once more, start it with `request`, and wait until
/// it says that it is there.  Nobody can change its file in between, or as
/// long as what this returns is open.
pub(crate) fn start(installer: &Downloaded, request: &Request) -> Result<File, Problem> {
    start_within(FIRST_SIGN, installer, request)
}

fn start_within(longest: Duration, installer: &Downloaded, request: &Request) -> Result<File, Problem> {
    let not_started = |error: io::Error| Problem::NotStarted(reason(&error));
    let file = patiently(PATIENCE, || hold(&installer.file)).map_err(not_started)?;
    if Sha256::of(&file).map_err(not_started)? != (installer.sum, installer.size) {
        return Err(Problem::WrongFile);
    }
    let log = &request.log;
    can_be_written(log).map_err(|error| Problem::NotStarted(format!("{} can't be written: {}", log.display(), reason(&error))))?;
    let before = look_of(log);
    let mut command = Command::new(&installer.file);
    command.args(request.arguments()).current_dir(installer.file.parent().unwrap_or(Path::new("."))).stdin(Stdio::null());
    let mut process = command.spawn().map_err(not_started)?;
    tracing::info!(pid = process.id(), installer = %installer.file.display(), "the installer was started");
    if let Err(problem) = first_sign(&mut process, longest, || look_of(log) != before) {
        // OpenVRX stays open, so nothing may wait for its end any more.
        if let Err(error) = process.kill() {
            tracing::error!(%error, "the installer can't be ended");
        }
        return Err(problem);
    }
    tracing::info!("the installer runs and waits for OpenVRX to close");
    Ok(file)
}

/// Wait until the installer has `said` something.  It must be there then.
fn first_sign(process: &mut Child, longest: Duration, said: impl Fn() -> bool) -> Result<(), Problem> {
    let since = Instant::now();
    loop {
        let (is_late, said) = (since.elapsed() >= longest, said());
        if let Some(status) = process.try_wait().map_err(|error| Problem::NotStarted(reason(&error)))? {
            tracing::error!(%status, "the installer ended before it did anything");
            return Err(Problem::NotStarted("it ended right away. An antivirus program may have stopped it".into()));
        }
        if said {
            return Ok(());
        }
        if is_late {
            return Err(Problem::NotStarted(format!("nothing was heard of it for {} seconds, so OpenVRX ended it", longest.as_secs())));
        }
        std::thread::sleep(LOOK);
    }
}

/// Look whether lines can be added to a log, so that a missing one is the
/// installer's fault.
fn can_be_written(log: &Path) -> io::Result<()> {
    if let Some(folder) = log.parent() {
        std::fs::create_dir_all(folder)?;
    }
    File::options().create(true).append(true).open(log).map(drop)
}

/// What changes in a log with every new line.
fn look_of(log: &Path) -> Option<(u64, SystemTime)> {
    let known = std::fs::metadata(log).ok()?;
    Some((known.len(), known.modified().ok()?))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::tests::Temp;

    /// Windows' command interpreter, which can take the place of an installer:
    /// it does what comes after `--with`.
    #[cfg(windows)]
    pub(crate) fn shell() -> Vec<u8> {
        std::fs::read(std::env::var_os("ComSpec").unwrap()).unwrap()
    }

    /// It goes on for a few seconds and ends by itself.  The space keeps the
    /// quotation mark that comes after it out of the command.
    #[cfg(windows)]
    pub(crate) const LINGERS: &str = "for /l %i in (1,1,3000000) do @rem ";

    fn request() -> Request {
        let program = if cfg!(windows) { r"C:\Tools\My VR.exe" } else { "/tools/my vr" };
        Request {
            program: program.into(),
            wait_for: 4711,
            log: "update.log".into(),
            result: "result.json".into(),
            start_with: vec!["--no-runtime".into(), "--settings".into(), "about".into()],
        }
    }

    fn strings(arguments: &[OsString]) -> Vec<String> {
        arguments.iter().map(|argument| argument.to_str().unwrap().to_owned()).collect()
    }

    /// If this test fails, change the code and not the test: the versions
    /// that are out there ask in this way.
    #[test]
    fn the_command_line_stays_as_it_is() {
        let program = request().program.to_str().unwrap().to_owned();
        let expected = [
            "--update", "--exe", &program, "--wait-pid", "4711", "--log", "update.log", "--result", "result.json", "--with", "--no-runtime", "--with",
            "--settings", "--with", "about",
        ];
        assert_eq!(strings(&request().arguments()), expected);
        assert_eq!(Request::read(&expected.map(String::from)), Ok((request(), vec![])));
    }

    /// The same is true for this one.
    #[test]
    fn the_note_stays_as_it_is() {
        let temp = Temp::new("note");
        let path = temp.0.join("updates").join("result.json");
        let worked = Outcome { version: "0.1.4".into(), problem: None };
        let failed = Outcome { problem: Some("The disk is full.".into()), ..worked.clone() };
        for (text, outcome) in [(r#"{"version":"0.1.4"}"#, worked), (r#"{"version":"0.1.4","problem":"The disk is full."}"#, failed)] {
            outcome.write(&path).unwrap();
            let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(written, serde_json::from_str::<serde_json::Value>(text).unwrap());
            assert_eq!(Outcome::read(&path), Some(outcome));
        }
        Outcome::delete(&path).unwrap();
        assert_eq!(Outcome::read(&path), None);
        Outcome::delete(&path).unwrap();
    }

    #[test]
    fn what_later_versions_add_is_no_problem() {
        let mut arguments = strings(&request().arguments());
        arguments.extend(["--color".into(), "blue".into()]);
        assert_eq!(Request::read(&arguments), Ok((request(), vec!["--color".into(), "blue".into()])));

        let temp = Temp::new("later");
        let path = temp.0.join("result.json");
        std::fs::write(&path, r#"{"version":"0.2.0","new":[1,2],"problem":null}"#).unwrap();
        assert_eq!(Outcome::read(&path), Some(Outcome { version: "0.2.0".into(), ..Outcome::default() }));
        std::fs::write(&path, "half of").unwrap();
        assert_eq!(Outcome::read(&path), Some(Outcome::default()), "it is there, and has to go");
    }

    #[test]
    fn a_command_line_with_something_missing_is_refused() {
        let whole = strings(&request().arguments());
        for name in ["--exe", "--wait-pid", "--log", "--result"] {
            let at = whole.iter().position(|argument| argument == name).unwrap();
            let mut without = whole.clone();
            without.drain(at..at + 2);
            assert!(Request::read(&without).unwrap_err().contains(name), "{name}");
        }
        assert!(Request::read(&whole[..whole.len() - 1]).is_err());
        for (from, to) in [("4711", "somebody"), (whole[2].as_str(), "openvrx.exe")] {
            let wrong: Vec<String> = whole.iter().map(|argument| if argument == from { to.to_owned() } else { argument.clone() }).collect();
            assert!(Request::read(&wrong).is_err(), "{to}");
        }
    }

    /// An installer with these `bytes`.
    fn installer(temp: &Temp, bytes: &[u8]) -> Downloaded {
        let file = temp.0.join("openvrx-0.1.4-setup.exe");
        std::fs::write(&file, bytes).unwrap();
        let (sum, size) = Sha256::of(bytes).unwrap();
        Downloaded { file, size, sum }
    }

    fn request_with_log(temp: &Temp) -> Request {
        Request { log: temp.0.join("update.log"), ..request() }
    }

    #[test]
    fn a_changed_installer_isnt_started() {
        let temp = Temp::new("changed");
        let (installer, request) = (installer(&temp, b"what was published"), request_with_log(&temp));
        // It is right, but no program.
        assert!(matches!(start(&installer, &request), Err(Problem::NotStarted(_))));
        std::fs::write(&installer.file, "what was publishes").unwrap();
        assert!(matches!(start(&installer, &request), Err(Problem::WrongFile)));
        std::fs::remove_file(&installer.file).unwrap();
        assert!(matches!(start(&installer, &request), Err(Problem::NotStarted(_))));
    }

    #[cfg(windows)]
    mod with_a_stand_in {
        use super::*;

        /// Start one that `does` something, and say what became of it.
        fn started(temp: &Temp, longest: Duration, does: &str) -> Result<File, Problem> {
            let request = Request { start_with: vec![format!("/c {does}")], ..request_with_log(temp) };
            start_within(longest, &installer(temp, &shell()), &request)
        }

        /// Nobody can delete the file of a program that runs.
        #[track_caller]
        fn assert_ends(temp: &Temp) {
            let file = temp.0.join("openvrx-0.1.4-setup.exe");
            patiently(Duration::from_secs(20), || std::fs::remove_file(&file)).expect("the installer has ended");
        }

        #[test]
        fn an_installer_counts_as_started_once_it_has_written_its_first_line() {
            let temp = Temp::new("first line");
            // The log is that of earlier updates, too.
            std::fs::write(temp.0.join("update.log"), "updating\r\nit works\r\n").unwrap();
            // It is busy for a while before it says anything.
            let does = format!("(for /l %i in (1,1,200000) do @if a==b exit) & echo it runs>>update.log& {LINGERS}");
            let held = started(&temp, FIRST_SIGN, &does).unwrap();
            assert_eq!(std::fs::read_to_string(temp.0.join("update.log")).unwrap(), "updating\r\nit works\r\nit runs\r\n");

            // A program that runs could be renamed, and another one be put in its place.
            let file = temp.0.join("openvrx-0.1.4-setup.exe");
            assert!(std::fs::rename(&file, temp.0.join("aside.exe")).is_err());
            drop(held);
            std::fs::rename(&file, temp.0.join("aside.exe")).unwrap();
            std::fs::rename(temp.0.join("aside.exe"), &file).unwrap();
            assert_ends(&temp);
        }

        #[test]
        fn an_installer_that_ends_right_away_didnt_start() {
            let temp = Temp::new("ends");
            let problem = started(&temp, FIRST_SIGN, "exit 3").unwrap_err();
            assert_eq!(problem.to_string(), "The installer didn't start: it ended right away. An antivirus program may have stopped it.");
        }

        #[test]
        fn an_installer_that_says_nothing_is_ended() {
            let temp = Temp::new("silent");
            let problem = started(&temp, Duration::from_secs(1), LINGERS).unwrap_err();
            assert_eq!(problem, Problem::NotStarted("nothing was heard of it for 1 seconds, so OpenVRX ended it".into()));
            assert_ends(&temp);
        }

        #[test]
        fn an_installer_that_cant_write_its_log_isnt_started() {
            let temp = Temp::new("no log");
            std::fs::create_dir(temp.0.join("update.log")).unwrap();
            let problem = started(&temp, FIRST_SIGN, "echo it runs>started.txt").unwrap_err();
            assert!(problem.to_string().contains("update.log can't be written: "), "{problem}");
            assert_ends(&temp);
            assert!(!temp.0.join("started.txt").exists());
        }
    }
}
