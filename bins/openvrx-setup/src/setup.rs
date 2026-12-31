//! What installing and uninstalling OpenVRX do, step by step.
//!
//! OpenVRX is a single program: to install it, the running one copies itself
//! into its folder, and the installed copy is also the uninstaller.
//!
//! Everything that touches Windows itself (known folders, shortcuts, the
//! Apps & features entry, start at sign-in) goes through [`System`], so the
//! whole flow can be tested in a temporary folder.  File operations are
//! real everywhere.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use openvrx_update::PARKED;

/// Version being installed.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The program's name in the install folder, whatever the download is called.
pub const PROGRAM: &str = "openvrx.exe";

/// What else earlier versions installed, when OpenVRX was several files.
pub const FORMER: &[&str] = &["openvrxd.exe", "openvrxctl.exe", "openvrx-setup.exe", "openvrx_openvr.dll", "openvrx_openxr.dll"];

/// Shortcut file name (Start menu and desktop).
pub const SHORTCUT: &str = "OpenVRX.lnk";

/// How long the runtime gets to say goodbye to VR programs and end.
const PATIENCE: Duration = Duration::from_secs(20);

/// Where shortcuts go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    StartMenu,
    Desktop,
}

/// The parts of Windows the installer changes.
pub trait System {
    /// Folder holding shortcuts for `place`.
    fn shortcut_dir(&self, place: Place) -> Result<PathBuf, String>;
    /// Create (or replace) a shortcut at `lnk` to `target`.
    fn create_shortcut(&self, lnk: &Path, target: &Path, workdir: &Path) -> Result<(), String>;
    /// Add or update the Apps & features entry for an install in `dir`.
    fn register(&self, dir: &Path, bytes: u64) -> Result<(), String>;
    /// Remove the Apps & features entry.
    fn unregister(&self) -> Result<(), String>;
    /// The current OpenVRX install, from the Apps & features entry.
    fn installed(&self) -> Option<Installed>;
    /// The "start at sign-in" command line, if one is registered.
    fn autostart(&self) -> Option<String>;
    /// Register `exe` to start at sign-in, or remove the registration.
    fn set_autostart(&self, exe: Option<&Path>) -> Result<(), String>;
    /// Whether OpenVRX's window is open.
    fn app_running(&self) -> bool;
    /// Whether a runtime exists, from whatever folder.
    fn runtime_running(&self) -> bool;
    /// Ask the runtime to end, with `program` if there is one.
    fn stop_runtime(&self, program: &Path);
    /// Whether the process with this number still runs, which is older than
    /// this one.
    fn still_runs(&self, process: u32) -> bool;
}

/// An existing install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub dir: PathBuf,
    pub version: String,
}

/// What to install and where.
#[derive(Debug, Clone)]
pub struct Options {
    pub dir: PathBuf,
    pub start_menu: bool,
    pub desktop: bool,
    pub autostart: bool,
}

/// What an install did.
#[derive(Debug, Clone, Default)]
pub struct InstallReport {
    pub dir: PathBuf,
    pub bytes: u64,
    /// OpenVRX was open and keeps running the old version until restarted.
    pub was_running: bool,
    pub shortcuts: Vec<PathBuf>,
}

/// What an uninstall did.
#[derive(Debug, Clone, Default)]
pub struct UninstallReport {
    /// Settings, room setup and logs that were kept.
    pub kept_data: Option<PathBuf>,
    /// Files that couldn't be removed.
    pub leftovers: Vec<PathBuf>,
    /// The running program is the installed copy: delete it (and the folder)
    /// once this process has exited, see [`remove_after_exit`].
    pub remove_self: Option<PathBuf>,
}

/// The command line that starts OpenVRX at sign-in (the same format the app
/// itself writes from Settings → Startup).
pub fn autostart_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Whether two paths name the same existing file or folder.
pub fn same(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Wait until something has happened; `false` when it doesn't in time.
fn wait_until(patience: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + patience;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Take `path` away: delete it or, as Windows doesn't delete a program that
/// is running but does rename it, set it aside under a name that the next
/// install or uninstall sweeps.  Says whether it had to be set aside.
pub fn clear(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => fs::rename(path, parked_name(path)).map(|()| true).map_err(|_| e),
    }
}

/// A free name beside `path` for a file that nobody needs any more.
pub fn parked_name(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (0u32..).map(|i| path.with_file_name(format!("{name}{PARKED}{i}"))).find(|p| !p.exists()).expect("a free name exists")
}

/// Remove files set aside earlier; returns those still in use.
fn sweep_parked(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let ours = |name: &str| FORMER.iter().chain([&PROGRAM]).any(|f| name.starts_with(&format!("{f}{PARKED}")));
    let parked = entries.flatten().filter(|e| ours(&e.file_name().to_string_lossy())).map(|e| e.path());
    parked.filter(|path| fs::remove_file(path).is_err()).collect()
}

/// Install (or update) OpenVRX into `options.dir`; `me` is the program to
/// install.  `step` is told what is happening.  Stops at the first failure
/// and says which step failed.
pub fn install(options: &Options, me: &Path, system: &dyn System, step: &mut dyn FnMut(&str)) -> Result<InstallReport, String> {
    let dir = &options.dir;
    let program = dir.join(PROGRAM);
    if same(me, &program) {
        return Err("This is the installed copy of OpenVRX. To update it, open the installer of the new version.".into());
    }
    // A runtime left running without a window would stay the old version.
    let runtime = || system.runtime_running() || in_use(&dir.join("openvrxd.exe"));
    if !system.app_running() && runtime() {
        step("Stopping the runtime");
        system.stop_runtime(&program);
        if !wait_until(PATIENCE, || !runtime()) {
            return Err("the OpenVRX runtime doesn't end. Close the VR programs that are running, then try again; nothing was changed.".into());
        }
    }

    step("Copying the program");
    fs::create_dir_all(dir).map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
    sweep_parked(dir);
    let was_running = clear(&program).map_err(|e| format!("couldn't replace {}: {e}", program.display()))?;
    let bytes = fs::copy(me, &program).map_err(|e| format!("couldn't copy OpenVRX into {}: {e}", dir.display()))?;
    for name in FORMER {
        let path = dir.join(name);
        clear(&path).map_err(|e| format!("couldn't remove {}, a file of the earlier version: {e}", path.display()))?;
    }
    let mut report = InstallReport { dir: dir.clone(), bytes, was_running, shortcuts: Vec::new() };

    step("Adding shortcuts");
    for (wanted, place) in [(options.start_menu, Place::StartMenu), (options.desktop, Place::Desktop)] {
        let lnk = system.shortcut_dir(place)?.join(SHORTCUT);
        if wanted {
            system.create_shortcut(&lnk, &program, dir)?;
            report.shortcuts.push(lnk);
        } else if lnk.exists() {
            // Unticked on an update: take away the one an earlier install made.
            fs::remove_file(&lnk).map_err(|e| format!("couldn't remove {}: {e}", lnk.display()))?;
        }
    }

    step("Registering with Windows");
    system.register(dir, report.bytes)?;
    if options.autostart {
        system.set_autostart(Some(&program))?;
    } else if starts_at_sign_in(system, dir) {
        system.set_autostart(None)?;
    }
    Ok(report)
}

/// Whether the install in `dir` is what starts at sign-in.
pub fn starts_at_sign_in(system: &dyn System, dir: &Path) -> bool {
    system.autostart().is_some_and(|c| c.eq_ignore_ascii_case(&autostart_command(&dir.join(PROGRAM))))
}

/// Whether a file can't be removed right now (a running program).
#[cfg(windows)]
fn in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    path.is_file() && fs::OpenOptions::new().write(true).share_mode(0).open(path).is_err()
}

#[cfg(not(windows))]
fn in_use(_path: &Path) -> bool {
    false
}

/// Remove OpenVRX from `dir`.  `me` is this program's own path: when it is
/// the installed copy it can't delete itself, and the report asks for
/// [`remove_after_exit`].  `data` is the folder with settings, room setup and
/// logs, deleted only when `purge` is set.
pub fn uninstall(dir: &Path, me: &Path, data: &Path, purge: bool, system: &dyn System, step: &mut dyn FnMut(&str)) -> Result<UninstallReport, String> {
    if system.app_running() {
        return Err("OpenVRX is open. Close it first (≡ menu → Exit OpenVRX), then uninstall again.".into());
    }
    step("Stopping the runtime");
    let files: Vec<PathBuf> = [&PROGRAM].into_iter().chain(FORMER).map(|name| dir.join(name)).collect();
    let busy = || files.iter().filter(|f| !same(f, me) && in_use(f)).filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).collect::<Vec<_>>();
    if system.runtime_running() || !busy().is_empty() {
        system.stop_runtime(&dir.join(PROGRAM));
        wait_until(PATIENCE, || !system.runtime_running() && busy().is_empty());
    }
    if let Some(name) = busy().first() {
        return Err(format!("{name} is still running. Close OpenVRX and the VR programs that use it, then try again; nothing was removed."));
    }
    if system.runtime_running() {
        return Err("The OpenVRX runtime doesn't end. Close the VR programs that are running, then try again; nothing was removed.".into());
    }

    step("Removing shortcuts");
    for place in [Place::StartMenu, Place::Desktop] {
        let lnk = system.shortcut_dir(place)?.join(SHORTCUT);
        match fs::remove_file(&lnk) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("couldn't remove {}: {e}", lnk.display())),
        }
    }
    if starts_at_sign_in(system, dir) {
        system.set_autostart(None)?;
    }
    system.unregister()?;

    step("Removing the program");
    let mut report = UninstallReport::default();
    for path in files {
        if same(&path, me) {
            report.remove_self = Some(path);
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => report.leftovers.push(path),
        }
    }
    report.leftovers.extend(sweep_parked(dir));
    if report.remove_self.is_none() {
        // Only an empty folder goes: anything the user put there stays.
        let _ = fs::remove_dir(dir);
    }
    // The libraries that games load, which the runtime puts there, and
    // downloaded installers.
    for name in [openvrx_core::logging::CLIENT_FOLDER, openvrx_update::FOLDER] {
        let folder = data.join(name);
        if folder.exists() && fs::remove_dir_all(&folder).is_err() {
            report.leftovers.push(folder);
        }
    }

    if purge {
        step("Removing settings and logs");
        match fs::remove_dir_all(data) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("the program was removed, but {} couldn't be deleted: {e}", data.display())),
        }
    } else if data.exists() {
        report.kept_data = Some(data.to_path_buf());
    }
    Ok(report)
}

/// Delete the installed program `exe` (and its folder, if then empty) once
/// this process has exited: a running program can't delete itself.
#[cfg(windows)]
pub fn remove_after_exit(exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = exe.parent().ok_or("the program has no folder")?;
    // `ping` is the delay that works without a console; `rmdir` without /s
    // only removes the folder when it is empty.  The paths come from
    // variables that are put in after the line was taken apart, so no
    // character in them can mean anything.
    let script = "/d /v:on /c (for /l %i in (1,1,30) do if exist \"!OPENVRX_REMOVE!\" (ping -n 2 127.0.0.1 >NUL & del /f /q \"!OPENVRX_REMOVE!\")) & rmdir \"!OPENVRX_REMOVE_DIR!\"";
    std::process::Command::new("cmd.exe")
        .raw_arg(script)
        .env("OPENVRX_REMOVE", exe)
        .env("OPENVRX_REMOVE_DIR", dir)
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't schedule removing {}: {e}", exe.display()))
}

#[cfg(not(windows))]
pub fn remove_after_exit(exe: &Path) -> Result<(), String> {
    fs::remove_file(exe).map_err(|e| e.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A temporary folder removed on drop.
    pub(crate) struct Temp(pub PathBuf);
    impl Temp {
        pub fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("openvrx-setup-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        /// A file in this folder.
        pub fn file(&self, path: &str, text: &str) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Records what the installer asked of Windows.
    #[derive(Default)]
    pub(crate) struct FakeSystem {
        pub root: PathBuf,
        pub registered: RefCell<Option<(PathBuf, u64)>>,
        pub autostart: RefCell<Option<String>>,
        pub window: bool,
        pub runtime: Cell<bool>,
        /// It doesn't end when it is asked to.
        pub stubborn: bool,
        pub asked_to_stop: Cell<u32>,
        /// How many looks it takes until OpenVRX has closed.
        pub closes_after: Cell<u32>,
    }
    impl System for FakeSystem {
        fn shortcut_dir(&self, place: Place) -> Result<PathBuf, String> {
            Ok(self.root.join(format!("{place:?}")))
        }
        fn create_shortcut(&self, lnk: &Path, target: &Path, _workdir: &Path) -> Result<(), String> {
            fs::create_dir_all(lnk.parent().unwrap()).unwrap();
            fs::write(lnk, target.display().to_string()).map_err(|e| e.to_string())
        }
        fn register(&self, dir: &Path, bytes: u64) -> Result<(), String> {
            *self.registered.borrow_mut() = Some((dir.to_path_buf(), bytes));
            Ok(())
        }
        fn unregister(&self) -> Result<(), String> {
            *self.registered.borrow_mut() = None;
            Ok(())
        }
        fn installed(&self) -> Option<Installed> {
            self.registered.borrow().as_ref().map(|(dir, _)| Installed { dir: dir.clone(), version: VERSION.into() })
        }
        fn autostart(&self) -> Option<String> {
            self.autostart.borrow().clone()
        }
        fn set_autostart(&self, exe: Option<&Path>) -> Result<(), String> {
            *self.autostart.borrow_mut() = exe.map(autostart_command);
            Ok(())
        }
        fn app_running(&self) -> bool {
            self.window
        }
        fn runtime_running(&self) -> bool {
            self.runtime.get()
        }
        fn stop_runtime(&self, _program: &Path) {
            self.asked_to_stop.set(self.asked_to_stop.get() + 1);
            self.runtime.set(self.stubborn);
        }
        fn still_runs(&self, _process: u32) -> bool {
            let left = self.closes_after.get();
            self.closes_after.set(left.saturating_sub(1));
            left > 0
        }
    }

    fn options(dir: &Path) -> Options {
        Options { dir: dir.to_path_buf(), start_menu: true, desktop: false, autostart: false }
    }

    #[test]
    fn install_then_uninstall_round_trip() {
        let t = Temp::new("roundtrip");
        // Whatever the download is called.
        let download = t.file("Downloads/openvrx (1).exe", "new build");
        let dir = t.0.join("Programs").join("OpenVRX");
        let data = t.0.join("data");
        t.file("data/ui.toml", "mode = \"light\"");
        t.file("data/client/bin/vrclient_x64.dll", "library");
        t.file("data/updates/openvrx-9.9.9-setup.exe", "an update that didn't work");
        let system = FakeSystem { root: t.0.join("shell"), ..Default::default() };

        let mut steps = Vec::new();
        let r = install(&Options { autostart: true, ..options(&dir) }, &download, &system, &mut |s| steps.push(s.to_owned())).unwrap();
        assert_eq!(fs::read_to_string(dir.join(PROGRAM)).unwrap(), "new build");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "one file is everything");
        assert!(download.exists() && !r.was_running);
        assert_eq!((r.bytes, r.shortcuts), (9, vec![t.0.join("shell").join("StartMenu").join(SHORTCUT)]));
        assert_eq!(system.installed().map(|i| i.dir), Some(dir.clone()));
        assert_eq!(system.autostart(), Some(autostart_command(&dir.join(PROGRAM))));
        assert_eq!(steps.len(), 3);

        // Updating with the option unticked takes our autostart away again.
        install(&options(&dir), &download, &system, &mut |_| {}).unwrap();
        assert_eq!(system.autostart(), None);

        // An autostart pointing somewhere else is not ours to remove.
        *system.autostart.borrow_mut() = Some("\"C:\\dev\\openvrx.exe\" --background".into());
        let r = uninstall(&dir, &download, &data, false, &system, &mut |_| {}).unwrap();
        assert!(r.leftovers.is_empty(), "{:?}", r.leftovers);
        assert_eq!((r.remove_self, r.kept_data), (None, Some(data.clone())));
        assert!(!dir.exists(), "the empty install folder is removed");
        assert!(!t.0.join("shell").join("StartMenu").join(SHORTCUT).exists());
        assert!(system.installed().is_none());
        assert!(system.autostart().is_some());
        assert!(data.join("ui.toml").exists(), "settings stay unless purged");
        assert!(!data.join("client").exists(), "the libraries for games go with the program");
        assert!(!data.join("updates").exists(), "and so do the downloads");
    }

    #[test]
    fn the_installed_copy_uninstalls_itself() {
        let t = Temp::new("self");
        let download = t.file("openvrx.exe", "build");
        let dir = t.0.join("OpenVRX");
        let data = t.0.join("data");
        fs::create_dir_all(&data).unwrap();
        let system = FakeSystem { root: t.0.join("shell"), ..Default::default() };
        install(&Options { desktop: true, start_menu: false, ..options(&dir) }, &download, &system, &mut |_| {}).unwrap();
        let installed = dir.join(PROGRAM);

        let e = install(&options(&dir), &installed, &system, &mut |_| {}).unwrap_err();
        assert!(e.contains("installed copy"), "{e}");
        assert_eq!(fs::read_to_string(&installed).unwrap(), "build", "the program is untouched");

        // A file the user keeps in the folder is never touched.
        fs::write(dir.join("notes.txt"), "mine").unwrap();
        let r = uninstall(&dir, &installed, &data, true, &system, &mut |_| {}).unwrap();
        assert_eq!(r.remove_self, Some(installed));
        assert!(dir.join("notes.txt").exists());
        assert!(!data.exists(), "purge deletes settings and logs");
        assert!(!t.0.join("shell").join("Desktop").join(SHORTCUT).exists());
    }

    #[test]
    fn versions_of_several_files_become_one() {
        let t = Temp::new("former");
        let download = t.file("new/openvrx.exe", "new");
        let dir = t.0.join("OpenVRX");
        for name in FORMER.iter().chain([&PROGRAM]) {
            t.file(&format!("OpenVRX/{name}"), "old");
        }
        t.file("OpenVRX/notes.txt", "mine");
        let system = FakeSystem { root: t.0.join("shell"), ..Default::default() };
        install(&options(&dir), &download, &system, &mut |_| {}).unwrap();
        let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["notes.txt", PROGRAM]);
        assert_eq!(fs::read_to_string(dir.join(PROGRAM)).unwrap(), "new");
    }

    #[test]
    fn an_open_window_is_left_alone() {
        let t = Temp::new("open");
        let download = t.file("openvrx.exe", "build");
        let dir = t.0.join("OpenVRX");
        let system = FakeSystem { root: t.0.join("shell"), window: true, runtime: Cell::new(true), ..Default::default() };
        // An update replaces the program under it.
        install(&options(&dir), &download, &system, &mut |_| {}).unwrap();
        assert_eq!(system.asked_to_stop.get(), 0);
        let e = uninstall(&dir, &download, &t.0.join("data"), false, &system, &mut |_| {}).unwrap_err();
        assert!(e.contains("Close it first"), "{e}");
        assert!(dir.join(PROGRAM).exists(), "nothing is removed");
    }

    #[test]
    fn a_runtime_without_a_window_is_ended() {
        let t = Temp::new("runtime");
        let download = t.file("openvrx.exe", "build");
        let dir = t.0.join("OpenVRX");
        let system = FakeSystem { root: t.0.join("shell"), runtime: Cell::new(true), ..Default::default() };
        install(&options(&dir), &download, &system, &mut |_| {}).unwrap();
        assert_eq!(system.asked_to_stop.get(), 1);
        system.runtime.set(true);
        uninstall(&dir, &download, &t.0.join("data"), false, &system, &mut |_| {}).unwrap();
        assert_eq!(system.asked_to_stop.get(), 2);
        assert!(!dir.exists());
    }

    #[test]
    fn parked_files_get_free_names_and_are_swept() {
        let t = Temp::new("parked");
        let exe = t.file(PROGRAM, "old");
        let first = parked_name(&exe);
        assert_eq!(first.file_name().unwrap(), "openvrx.exe.replaced-0");
        fs::write(&first, "older").unwrap();
        assert_eq!(parked_name(&exe).file_name().unwrap(), "openvrx.exe.replaced-1");
        t.file("notes.replaced-0", "not ours");
        assert!(sweep_parked(&t.0).is_empty());
        assert!(!first.exists() && exe.exists() && t.0.join("notes.replaced-0").exists());
    }

    /// A copy of a real program that runs for about `seconds`, so Windows
    /// holds its file open.
    #[cfg(windows)]
    fn run_for(path: &Path, seconds: u32) -> std::process::Child {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(std::env::var_os("ComSpec").map_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"), PathBuf::from), path).unwrap();
        let child = std::process::Command::new(path).args(["/c", &format!("ping -n {} 127.0.0.1 >NUL", seconds + 1)]).spawn().unwrap();
        assert!(wait_until(Duration::from_secs(5), || in_use(path)));
        child
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_is_replaced_and_can_be_removed_later() {
        let t = Temp::new("running");
        let download = t.file("new.exe", "new");
        let dir = t.0.join("OpenVRX");
        let system = FakeSystem { root: t.0.join("shell"), window: true, ..Default::default() };
        let mut child = run_for(&dir.join(PROGRAM), 2);
        let report = install(&options(&dir), &download, &system, &mut |_| {}).unwrap();
        assert!(report.was_running);
        assert_eq!(fs::read_to_string(dir.join(PROGRAM)).unwrap(), "new");
        assert_eq!(sweep_parked(&dir).len(), 1, "the old one is still running");
        child.wait().unwrap();
        assert!(sweep_parked(&dir).is_empty());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn the_program_is_deleted_after_it_has_ended() {
        let t = Temp::new("after");
        // Characters that mean something to the command interpreter.
        let dir = t.0.join("A & B 100% (x86) ^!");
        let exe = dir.join(PROGRAM);
        let mut child = run_for(&exe, 2);
        remove_after_exit(&exe).unwrap();
        child.wait().unwrap();
        assert!(wait_until(Duration::from_secs(20), || !dir.exists()), "{:?}", fs::read_dir(&dir).map(|d| d.count()));
    }
}
