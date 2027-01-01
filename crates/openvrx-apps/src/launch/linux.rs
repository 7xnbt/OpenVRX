//! How an application is started on Linux.
//!
//! Steam starts its own games: nearly all VR games are programs for another
//! system that need Steam's Proton, and the others want the libraries that
//! Steam has for them.  Steam runs already, or its first process gives the
//! work to another one, so nothing that OpenVRX puts into an environment
//! reaches such a game.  It finds OpenVRX only as the PC's default runtime,
//! and which process it is only shows later: [`Launched::steam_game`].
//!
//! Everything else is started directly, with the environment that leads to
//! OpenVRX.

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use openvrx_ipc::session::AppApi;

use super::{prepare, uses, Order, RuntimeFiles};
use crate::application::same_path;
use crate::defaults::{default_runtimes, DefaultRuntimes};
use crate::steam;
use crate::system::{now, processes, Process};

/// How long to wait for somebody who still writes a program, such as an
/// update of it.  Linux doesn't start it before that.
const BUSY: Duration = Duration::from_millis(500);

/// Its games go through Steam, which adds their own arguments itself.
pub(crate) const STEAM_STARTS_ITS_GAMES: bool = true;

/// Nothing checks a game's files while it loads them, so there is nothing to
/// do ahead of it.  On Windows this is for the sake of virus scanners.
pub fn open_ahead(_folder: &Path) {}

/// See [`open_ahead`].
pub fn open_ahead_of(_pid: u32) {}

/// An application that was started.  Dropping this doesn't end it.
#[derive(Debug)]
pub struct Launched {
    /// Its process.  It may only be one that starts the actual game.
    ///
    /// Zero when Steam was asked to start it: which process it gets isn't
    /// known then.  [`steam_game`](Self::steam_game) finds it later.
    pub pid: u32,
    /// The key it was told; a game from Steam wasn't told any.
    pub key: String,
    /// What may keep it from running on OpenVRX, in words for the user.
    pub notes: Vec<String>,
    by: By,
}

/// Who started it.
#[derive(Debug)]
enum By {
    /// OpenVRX did.
    Us { process: Process, code: Arc<OnceLock<u32>> },
    /// Steam was asked at this time to start this app.
    Steam { id: u32, asked: u64 },
}

impl Launched {
    /// What it ended with; `None` while it runs.  When a signal has ended it,
    /// that is 128 and the signal's number, as a shell tells it.
    ///
    /// Always `None` for what Steam starts: only Steam learns that.
    pub fn exit_code(&self) -> Option<u32> {
        match &self.by {
            By::Us { code, .. } => code.get().copied(),
            By::Steam { .. } => None,
        }
    }

    /// End the process that was started, for somebody who changed their mind
    /// before it showed anything.  Only that one: a game that a launcher has
    /// started itself goes on.
    ///
    /// An error for what Steam starts.
    pub fn end(&self) -> io::Result<()> {
        match &self.by {
            By::Us { process, .. } => process.end(),
            By::Steam { .. } => Err(io::Error::new(ErrorKind::Unsupported, "Steam started it, so only Steam can end it. Use \"Stop\" in Steam.")),
        }
    }

    /// Always `None`: Steam starts its games itself here, so it doesn't start
    /// them a second time.
    pub fn restarted_by_steam(&self) -> Option<u32> {
        None
    }

    /// The process in which Steam runs the game that it was asked for, once
    /// it is there; the game is below it, and it ends with the game.  `None`
    /// for what OpenVRX has started itself.
    pub fn steam_game(&self) -> Option<u32> {
        let By::Steam { id, asked } = self.by else { return None };
        let all = processes().inspect_err(|error| tracing::warn!(%error, "the running processes can't be listed")).ok()?;
        let app = format!("AppId={id}");
        all.into_iter().map(|(id, _)| id).find(|id| {
            let Some(process) = Process::open(*id) else { return false };
            let arguments = process.arguments().unwrap_or_default();
            // Steam puts this in front of the game's own command line.
            let is_it = arguments.windows(2).any(|pair| pair[0] == "SteamLaunch" && pair[1] == app);
            is_it && process.started().is_some_and(|started| started >= asked)
        })
    }
}

/// Whether something can be started, as far as that shows before.  The error
/// is a reason for the user.
pub(crate) fn check(order: &Order, runtime: &RuntimeFiles) -> Result<(), String> {
    match order.steam {
        Some(_) => {
            steam::program()?;
            leads_to_openvrx(order, runtime, &default_runtimes(), &mut Vec::new())
        }
        None => prepare(order, runtime, &mut Vec::new()).map(|_| ()),
    }
}

/// Start something.  The error is a reason for the user.
pub(crate) fn start(order: Order, runtime: &RuntimeFiles) -> Result<Launched, String> {
    match order.steam {
        Some((id, _)) => {
            let mut notes = Vec::new();
            leads_to_openvrx(&order, runtime, &default_runtimes(), &mut notes)?;
            through_steam(&order, id, &steam::program()?, notes)
        }
        None => directly(&order, runtime),
    }
}

/// Whether a game that Steam starts comes to OpenVRX.
fn leads_to_openvrx(order: &Order, runtime: &RuntimeFiles, defaults: &DefaultRuntimes, notes: &mut Vec<String>) -> Result<(), String> {
    let is = |default: &Option<PathBuf>, ours: &Path| default.as_deref().is_some_and(|default| same_path(default, ours));
    let ways = [
        (AppApi::OpenVr, is(&defaults.openvr, &runtime.openvr_folder) && runtime.openvr_library().is_file(), "OpenVR"),
        (AppApi::OpenXr, is(&defaults.openxr, &runtime.openxr_manifest) && runtime.openxr_manifest.is_file(), "OpenXR"),
    ];
    let used: Vec<_> = ways.iter().filter(|(api, ..)| uses(order.apis, *api)).collect();
    let others: Vec<&str> = used.iter().filter(|(_, ours, _)| !ours).map(|(.., name)| *name).collect();
    if others.len() == used.len() {
        return Err(format!(
            "Steam starts it, and then it uses the PC's default runtime for {}, which isn't OpenVRX at the moment. {} on the \
             Startup page first.",
            others.join(" and "),
            if others == ["OpenXR"] { "Make OpenVRX the OpenXR runtime" } else { "Turn on \"Act as SteamVR\"" }
        ));
    }
    // Proton asks for the file of OpenVR's runtimes to find out whether there is
    // VR at all, for games that only use OpenXR too.
    if uses(order.apis, AppApi::OpenXr) && defaults.openvr.is_none() && is_for_windows(order.program) {
        let note = "It is a game for Windows. Proton believes that there is no VR until \"Act as SteamVR\" is on, on the Startup page.";
        notes.push(note.into());
        return Ok(());
    }
    if others.is_empty() {
        return Ok(());
    }
    notes.push(format!("OpenVRX isn't the PC's default runtime for {}. If it uses that interface, it doesn't run on OpenVRX.", others[0]));
    Ok(())
}

/// Steam runs it with Proton.
fn is_for_windows(program: &Path) -> bool {
    program.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("bat"))
}

/// Ask Steam to start one of its apps.
fn through_steam(order: &Order, id: u32, steam: &Path, mut notes: Vec<String>) -> Result<Launched, String> {
    let arguments = split(&order.arguments)?;
    if !steam::is_running() {
        notes.push("Steam isn't running yet, so it starts first, which can take a while.".into());
    }
    let asked = now();
    let mut command = Command::new(steam);
    command.arg("-applaunch").arg(id.to_string()).args(arguments);
    let (pid, _) = spawn(command, "ask Steam").map_err(|error| format!("Steam can't be started: {error}"))?;
    tracing::info!(key = order.key, id, arguments = order.arguments, pid, "asked Steam to start an application");
    Ok(Launched { pid: 0, key: order.key.to_owned(), notes, by: By::Steam { id, asked } })
}

fn directly(order: &Order, runtime: &RuntimeFiles) -> Result<Launched, String> {
    let mut notes = Vec::new();
    let changes = prepare(order, runtime, &mut notes)?;
    let mut command = Command::new(order.program);
    command.args(split(&order.arguments)?).current_dir(order.folder);
    command.env_clear().envs(environment(std::env::vars_os(), &changes));
    let (pid, code) = spawn(command, "wait for an application").map_err(|error| refusal(&error))?;
    // It can't have been cleaned up without having ended first.
    let process = Process::open(pid).ok_or("It ended at once.")?;
    tracing::info!(key = order.key, program = %order.program.display(), arguments = order.arguments, pid, "started an application");
    Ok(Launched { pid, key: order.key.to_owned(), notes, by: By::Us { process, code } })
}

/// Start a process that doesn't end with this one, and keep an eye on it so
/// that it leaves nothing behind when it ends.
fn spawn(mut command: Command, purpose: &str) -> io::Result<(u32, Arc<OnceLock<u32>>)> {
    // A group of its own: what is typed into OpenVRX's terminal isn't for it.
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    let end = Instant::now() + BUSY;
    let mut child = loop {
        match command.spawn() {
            Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < end => std::thread::sleep(BUSY / 20),
            result => break result?,
        }
    };
    let (pid, code) = (child.id(), Arc::new(OnceLock::new()));
    let result = code.clone();
    let wait = move || match child.wait() {
        Ok(status) => {
            let of_signal = || 128 + status.signal().unwrap_or(0);
            let _ = result.set(status.code().unwrap_or_else(of_signal) as u32);
        }
        Err(error) => tracing::warn!(%error, pid, "it can't be told when a process ends"),
    };
    if let Err(error) = std::thread::Builder::new().name(purpose.into()).spawn(wait) {
        tracing::warn!(%error, pid, "it can't be told when a process ends");
    }
    Ok((pid, code))
}

/// The environment of `present` with some changes: a variable that becomes
/// `None` is left out.
fn environment(present: impl Iterator<Item = (OsString, OsString)>, changes: &[(&'static str, Option<OsString>)]) -> Vec<(OsString, OsString)> {
    let mut variables: Vec<(OsString, OsString)> = present.collect();
    for (name, value) in changes {
        variables.retain(|(other, _)| other != name);
        variables.extend(value.clone().map(|value| ((*name).into(), value)));
    }
    variables
}

/// Take the rest of a command line apart like a shell does it with quotes and
/// backslashes.  Nothing else has a meaning: no shell ever sees it.
fn split(line: &str) -> Result<Vec<String>, String> {
    let (mut arguments, mut present) = (Vec::new(), None::<String>);
    let mut letters = line.chars();
    let open = || "Its arguments have a quote that doesn't end.".to_owned();
    while let Some(letter) = letters.next() {
        match letter {
            ' ' | '\t' | '\n' | '\r' => arguments.extend(present.take()),
            '\'' => {
                let argument = present.get_or_insert_default();
                loop {
                    match letters.next().ok_or_else(open)? {
                        '\'' => break,
                        letter => argument.push(letter),
                    }
                }
            }
            '"' => {
                let argument = present.get_or_insert_default();
                loop {
                    match letters.next().ok_or_else(open)? {
                        '"' => break,
                        '\\' => match letters.next().ok_or_else(open)? {
                            letter @ ('"' | '\\' | '$' | '`') => argument.push(letter),
                            letter => argument.extend(['\\', letter]),
                        },
                        letter => argument.push(letter),
                    }
                }
            }
            '\\' => present.get_or_insert_default().push(letters.next().unwrap_or('\\')),
            letter => present.get_or_insert_default().push(letter),
        }
    }
    arguments.extend(present);
    Ok(arguments)
}

/// Why Linux didn't start a program.
fn refusal(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(libc::EACCES) => "It may not be run. Allow that in the properties of its file.".into(),
        Some(libc::ENOEXEC) => "It is no program that Linux can start.".into(),
        _ => format!("Linux can't start it: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempFolder;
    use openvrx_ipc::session::AppApi::{OpenVr, OpenXr};
    use std::collections::BTreeMap;

    fn runtime(folder: &TempFolder) -> RuntimeFiles {
        RuntimeFiles {
            openxr_manifest: folder.write("runtime/openxr.json", "{}"),
            openvr_folder: folder.write("runtime/openvr/bin/linux64/vrclient.so", "").ancestors().nth(3).unwrap().to_owned(),
            config: folder.at("runtime/config"),
            logs: folder.at("runtime/logs"),
        }
    }

    fn order<'a>(program: &'a Path, folder: &'a Path, arguments: &str) -> Order<'a> {
        Order { key: "my.key", program, arguments: arguments.into(), folder, steam: None, apis: &[] }
    }

    fn wait<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(answer) = ask() {
                return answer;
            }
            assert!(Instant::now() < end, "{what} didn't happen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_program_gets_its_arguments_its_folder_and_the_way_to_openvrx() {
        let folder = TempFolder::new("launch-linux");
        let runtime = runtime(&folder);
        let script = "#!/bin/sh\n{ pwd; for a in \"$@\"; do echo \"[$a]\"; done; env; } > ../out.new; mv ../out.new ../out; exit 7\n";
        let program = folder.write("a b/tool.sh", script);
        let launched = start(order(&program, &folder.at("a b"), r#"--name "a b" & $HOME 'x "y"' a\ b"#), &runtime).unwrap();
        assert_eq!(wait("the end", || launched.exit_code()), 7);
        assert_eq!((launched.key.as_str(), launched.notes.len()), ("my.key", 0));
        assert!(launched.pid > 0 && launched.steam_game().is_none() && launched.restarted_by_steam().is_none());
        launched.end().expect("it has ended already");
        let out = std::fs::read_to_string(folder.at("out")).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[1..8], ["[--name]", "[a b]", "[&]", "[$HOME]", "[x \"y\"]", "[a b]", lines[7]]);
        assert_eq!(Path::new(lines[0]), std::fs::canonicalize(folder.at("a b")).unwrap());
        let variables: BTreeMap<&str, &str> = lines[7..].iter().filter_map(|line| line.split_once('=')).collect();
        let is = |name: &str, path: &Path| assert_eq!(variables.get(name).map(Path::new), Some(path), "{name}");
        is("XR_RUNTIME_JSON", &runtime.openxr_manifest);
        is("VR_OVERRIDE", &runtime.openvr_folder);
        is("VR_CONFIG_PATH", &runtime.config);
        is("VR_LOG_PATH", &runtime.logs);
        is("OPENVRX_APP_KEY", Path::new("my.key"));
        assert!(!variables.contains_key("VR_PATHREG_OVERRIDE") && !variables.contains_key("SteamAppId"));
    }

    #[test]
    fn a_started_program_can_be_ended_and_leaves_nothing_behind() {
        let folder = TempFolder::new("launch-end");
        let program = folder.write("wait.sh", "#!/bin/sh\nexec sleep 20\n");
        let launched = start(order(&program, folder.path(), ""), &runtime(&folder)).unwrap();
        assert_eq!(launched.exit_code(), None);
        launched.end().unwrap();
        assert_eq!(wait("the end", || launched.exit_code()), 128 + 9);
        assert!(Process::open(launched.pid).is_none(), "its number is free again");
    }

    #[test]
    fn what_cannot_be_started_is_explained() {
        let folder = TempFolder::new("launch-linux-errors");
        let runtime = runtime(&folder);
        let refused = |program: &Path, inside: &Path, arguments: &str| start(order(program, inside, arguments), &runtime).unwrap_err();
        let missing = folder.at("none");
        let text = folder.write("text", "this is no program");
        assert!(refused(&missing, folder.path(), "").contains("none is missing"));
        assert!(refused(&text, &missing, "").contains("folder"));
        assert!(refused(&text, folder.path(), "\"a").contains("quote"));
        assert!(refused(&text, folder.path(), "").contains("no program"));
        std::fs::set_permissions(&text, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
        assert!(refused(&text, folder.path(), "").contains("may not be run"));
    }

    #[test]
    fn variables_are_replaced_by_their_exact_name() {
        let present = [("PATH", "x"), ("steamappid", "1"), ("SteamAppId", "1"), ("B", "2")].map(|(a, b)| (a.into(), b.into()));
        let changes = [("SteamAppId", Some("7".into())), ("B", None), ("missing", None)];
        let expected = [("PATH", "x"), ("steamappid", "1"), ("SteamAppId", "7")].map(|(a, b)| (a.into(), b.into()));
        assert_eq!(environment(present.into_iter(), &changes), expected);
    }

    #[test]
    fn arguments_are_taken_apart_like_a_shell_does_it() {
        assert_eq!(split("").unwrap(), [""; 0]);
        assert_eq!(split(r#"  a "" 'b c'd "e \" \n" \"  f\"#).unwrap(), ["a", "", "b cd", r#"e " \n"#, "\"", r"f\"]);
        assert!(split("'a").is_err() && split(r#"a "b\"#).is_err());
    }

    #[test]
    fn steam_is_asked_for_its_games_and_the_game_is_found_later() {
        let folder = TempFolder::new("launch-steam");
        // It starts what Steam starts for a game, and is over.
        let script = "#!/bin/sh\necho \"$@\" > \"$0.new\"; mv \"$0.new\" \"$0.out\"\n\"${0%steam}reaper\" SteamLaunch AppId=\"$2\" -- game &\n";
        let steam = folder.write("steam", script);
        folder.write("reaper", "#!/bin/sh\nwhile [ ! -e \"${0%reaper}stop\" ]; do sleep 0.05; done\n");
        let id = 4_000_000_000 - std::process::id();
        let order = Order { steam: Some((id, folder.path())), ..order(Path::new("game.exe"), folder.path(), "-x 'a b'") };
        let launched = through_steam(&order, id, &steam, Vec::new()).unwrap();
        assert_eq!((launched.pid, launched.exit_code()), (0, None));
        let game = wait("the game's start", || launched.steam_game());
        assert_eq!(std::fs::read_to_string(folder.at("steam.out")).unwrap(), format!("-applaunch {id} -x a b\n"));
        assert!(launched.end().unwrap_err().to_string().contains("Steam"));
        assert!(Process::open(game).is_some(), "nobody has ended it");
        folder.write("stop", "");
        wait("the game's end", || launched.steam_game().is_none().then_some(()));
    }

    #[test]
    fn a_game_from_steam_needs_openvrx_to_be_the_default() {
        let folder = TempFolder::new("launch-default");
        let runtime = runtime(&folder);
        let look = |apis: &[AppApi], openvr: Option<&Path>, openxr: Option<&Path>| {
            let defaults = DefaultRuntimes { openvr: openvr.map(Path::to_owned), openxr: openxr.map(Path::to_owned), openxr_32: None };
            let mut notes = Vec::new();
            leads_to_openvrx(&Order { apis, ..order(Path::new("a"), Path::new(""), "") }, &runtime, &defaults, &mut notes).map(|()| notes)
        };
        let (ours_vr, ours_xr) = (Some(runtime.openvr_folder.as_path()), Some(runtime.openxr_manifest.as_path()));
        let other = Some(Path::new("/other"));
        assert_eq!(look(&[], ours_vr, ours_xr), Ok(Vec::new()));
        assert_eq!(look(&[OpenVr], ours_vr, other), Ok(Vec::new()));
        assert_eq!(look(&[OpenXr], None, ours_xr), Ok(Vec::new()));
        assert!(look(&[OpenVr, OpenXr], ours_vr, other).unwrap()[0].contains("OpenXR"));
        assert!(look(&[OpenVr], other, ours_xr).unwrap_err().contains("OpenVR"));
        assert!(look(&[], None, None).unwrap_err().contains("OpenVR and OpenXR"));
        // They name the setting that helps, and the app's page it is on.
        assert!(look(&[OpenVr], other, ours_xr).unwrap_err().contains("on the Startup page"));
        assert!(look(&[OpenVr], other, ours_xr).unwrap_err().contains("\"Act as SteamVR\""));
        assert!(look(&[OpenXr], ours_vr, other).unwrap_err().contains("Make OpenVRX the OpenXR runtime"));
    }

    #[test]
    fn a_game_for_windows_needs_the_file_of_openvrs_runtimes() {
        let folder = TempFolder::new("launch-proton");
        let runtime = runtime(&folder);
        let notes = |program: &str, openvr: Option<&Path>| {
            let (openvr, openxr) = (openvr.map(Path::to_owned), Some(runtime.openxr_manifest.clone()));
            let defaults = DefaultRuntimes { openvr, openxr, openxr_32: None };
            let order = Order { apis: &[OpenXr], ..order(Path::new(program), Path::new(""), "") };
            let mut notes = Vec::new();
            leads_to_openvrx(&order, &runtime, &defaults, &mut notes).unwrap();
            notes
        };
        assert!(notes("Game.exe", None)[0].contains("Proton"));
        assert_eq!(notes("Game.exe", Some(Path::new("/other"))), [""; 0], "somebody is there");
        assert_eq!(notes("game.x86_64", None), [""; 0]);
    }
}
