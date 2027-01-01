//! Starting and supervising the runtime.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use openvrx_core::crash_report::CrashReport;

use crate::Program;

/// Exit code the runtime uses when another instance already serves the pipe.
pub const EXIT_ALREADY_RUNNING: i32 = 3;

/// How the last daemon process we started ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Exited cleanly.
    Clean,
    /// Another runtime was already running; it stays in charge.
    AlreadyRunning,
    /// Exited with an error code, or somebody ended it.
    Failed(String),
    /// It crashed.
    Crashed {
        /// The number of its process.
        pid: u32,
        /// Windows' number for what happened, or that of the signal on Linux.
        code: u32,
    },
}

impl Exit {
    fn of(pid: u32, code: Option<i32>) -> Exit {
        match code {
            Some(0) => Exit::Clean,
            Some(EXIT_ALREADY_RUNNING) => Exit::AlreadyRunning,
            Some(code) if is_crash(code as u32) => Exit::Crashed { pid, code: code as u32 },
            Some(code) => Exit::Failed(format!("exit code {code}")),
            None => Exit::Failed("terminated".into()),
        }
    }

    /// What went wrong, if something did.
    pub fn problem(&self) -> Option<String> {
        match self {
            Exit::Clean | Exit::AlreadyRunning => None,
            Exit::Failed(why) => Some(why.clone()),
            Exit::Crashed { code, .. } => Some(crash_text(*code)),
        }
    }
}

/// Whether Windows ended a program with this code because it crashed.  The
/// runtime itself uses small numbers, and so does the Task Manager.
fn is_crash(code: u32) -> bool {
    /// Ctrl+C, or the console was closed.
    const CONTROL_C: u32 = 0xC000_013A;
    /// It never ran: a library or something in one is missing, or one of them
    /// refused.  Windows also does that while the user signs out.
    const NOT_STARTED: [u32; 3] = [0xC000_0135, 0xC000_0139, 0xC000_0142];
    const BREAKPOINT: u32 = 0x8000_0003;
    // The upper end leaves out -1 and the like, with which programs end others.
    let error = code == BREAKPOINT || (0xC000_0000..0xF000_0000).contains(&code);
    error && code != CONTROL_C && !NOT_STARTED.contains(&code)
}

#[cfg(windows)]
fn crash_text(code: u32) -> String {
    format!("exit code {code:#010X}")
}

#[cfg(windows)]
fn how(pid: u32, status: std::process::ExitStatus) -> Exit {
    Exit::of(pid, status.code())
}

/// The signals with which Linux ends a program for a mistake of its own, by
/// their names.  Others, such as SIGKILL, come from somebody who ends it.
#[cfg(target_os = "linux")]
const CRASHES: [(i32, &str); 7] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGABRT, "SIGABRT"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGTRAP, "SIGTRAP"),
    (libc::SIGSYS, "SIGSYS"),
];

#[cfg(target_os = "linux")]
fn crash_text(signal: u32) -> String {
    let name = CRASHES.iter().find(|(number, _)| *number as u32 == signal).map_or("a signal", |(_, name)| name);
    format!("{name}, signal {signal}")
}

#[cfg(target_os = "linux")]
fn how(pid: u32, status: std::process::ExitStatus) -> Exit {
    use std::os::unix::process::ExitStatusExt;
    match status.signal() {
        Some(signal) if CRASHES.iter().any(|(number, _)| *number == signal) => Exit::Crashed { pid, code: signal as u32 },
        Some(signal) => Exit::Failed(format!("ended by signal {signal}")),
        None => Exit::of(pid, status.code()),
    }
}

/// The runtime's process, if this app started it.
pub struct DaemonControl {
    program: Option<Program>,
    child: Option<Child>,
    started: Option<Instant>,
}

impl DaemonControl {
    /// Use `program`, or the `openvrxd` next to this executable.
    pub fn new(program: Option<Program>) -> Self {
        DaemonControl { program: program.or_else(locate), child: None, started: None }
    }

    /// The file that contains the runtime, when found.
    pub fn exe(&self) -> Option<&Path> {
        self.program.as_ref().map(|program| program.file.as_path())
    }

    /// True while a daemon we started is alive.
    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    /// The number of that daemon's process.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// When that process was started, as crash reports have it, where that can
    /// be told.
    pub fn process_start(&self) -> Option<u64> {
        self.child.as_ref().and_then(process_start)
    }

    /// Hand over the daemon; this one is left with none.
    pub fn take(&mut self) -> DaemonControl {
        DaemonControl { program: self.program.clone(), child: self.child.take(), started: self.started.take() }
    }

    /// Start the daemon with the hardware that is plugged in.
    pub fn start(&mut self) -> Result<(), String> {
        if self.child.is_some() {
            return Ok(());
        }
        let program = self.program.clone().or_else(locate).ok_or("The runtime wasn't found next to OpenVRX. Install OpenVRX again.")?;
        let exe = &program.file;
        let mut cmd = Command::new(exe);
        cmd.args(&program.arguments);
        // Real hardware only.  It is the runtime's default too; saying so
        // keeps a runtime from before that default real as well.
        cmd.arg("--no-simulator");
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        // Ctrl+C in the app's terminal is for the app, which ends the runtime
        // properly.
        #[cfg(target_os = "linux")]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
        tracing::info!(pid = child.id(), exe = %exe.display(), "runtime started");
        self.program = Some(program);
        self.child = Some(child);
        self.started = Some(Instant::now());
        Ok(())
    }

    /// Reap the daemon if it exited; returns how it ended (once).  When it
    /// crashed and couldn't write that down itself, this does, in `logs`.
    pub fn poll(&mut self, logs: &Path) -> Option<Exit> {
        let child = self.child.as_mut()?;
        let pid = child.id();
        match child.try_wait() {
            Ok(Some(status)) => {
                let started = process_start(child);
                self.child = None;
                self.started = None;
                let exit = how(pid, status);
                tracing::info!(?exit, "runtime process ended");
                if let Exit::Crashed { pid, code } = exit {
                    write_down(logs, pid, started, code);
                }
                Some(exit)
            }
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "could not query the runtime process");
                None
            }
        }
    }

    /// Wait up to `timeout` for our daemon to exit, then kill it.
    pub fn wait_or_kill(&mut self, timeout: std::time::Duration) {
        let Some(child) = self.child.as_mut() else { return };
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                self.child = None;
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        tracing::warn!(pid = child.id(), "runtime did not stop in time; terminating it");
        let _ = child.kill();
        let _ = child.wait();
        self.child = None;
    }
}

/// When Windows started the process, in its own count, by which the runtime's
/// notes about its drivers tell processes with the same number apart.  An
/// ended one still knows as long as its handle is open.
#[cfg(windows)]
fn process_start(child: &Child) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: the handle is open as long as `child` lives, and the places for
    // the answer are ours.
    let answered = unsafe { GetProcessTimes(child.as_raw_handle(), created, ended, kernel, user) };
    (answered != 0).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Linux forgets that with the process.  Numbers of processes are used again
/// much later there.
#[cfg(target_os = "linux")]
fn process_start(_: &Child) -> Option<u64> {
    None
}

/// Write down that the runtime crashed, unless it has done so itself.  Some
/// ends leave it no time: a broken stack, or a driver that has Windows end
/// the process at once.  Without this nobody could tell them from somebody
/// ending it.
fn write_down(logs: &Path, pid: u32, started: Option<u64>, code: u32) {
    if CrashReport::kept_in(logs).iter().any(|report| report.is_about(pid, started)) {
        return;
    }
    if let Err(error) = CrashReport::add(logs, pid, started, code) {
        tracing::warn!(%error, "the runtime's crash can't be written down");
    }
}

fn locate() -> Option<Program> {
    let name = if cfg!(windows) { "openvrxd.exe" } else { "openvrxd" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join(name);
    candidate.is_file().then(|| Program { file: candidate, arguments: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a runtime ends that does this, and the reports there are then.  It
    /// ran with the number that is returned.
    fn end_of(name: &str, powershell: &str, sh: &str, before: impl FnOnce(&Path, u32)) -> (u32, Exit, Vec<CrashReport>) {
        let logs = std::env::temp_dir().join(format!("openvrx-ui-test-daemon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&logs);
        std::fs::create_dir_all(&logs).unwrap();
        // The app adds arguments of its own, which the `#` leaves out.
        let program = if cfg!(windows) {
            let arguments = ["-NoProfile", "-Command", &format!("{powershell} #")].map(String::from).to_vec();
            Program { file: "powershell.exe".into(), arguments }
        } else {
            Program { file: "sh".into(), arguments: ["-c", sh].map(String::from).to_vec() }
        };
        let mut daemon = DaemonControl::new(Some(program));
        daemon.start().unwrap();
        let pid = daemon.pid().unwrap();
        before(&logs, pid);
        let start = Instant::now();
        let exit = loop {
            if let Some(exit) = daemon.poll(&logs) {
                break exit;
            }
            assert!(start.elapsed().as_secs() < 20, "it never ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let reports = CrashReport::kept_in(&logs);
        std::fs::remove_dir_all(&logs).unwrap();
        (pid, exit, reports)
    }

    /// What the exit code of a program that gave up is.
    const GAVE_UP: u32 = if cfg!(windows) { 0xC000_0409 } else { 6 };
    const GIVE_UP: (&str, &str) = ("exit -1073740791", "kill -ABRT $$");

    #[test]
    fn a_crash_that_left_no_report_gets_one() {
        // Another process had the same number once.
        let earlier = |logs: &Path, pid: u32| {
            let started = if cfg!(windows) { "started 1\n" } else { "" };
            let process = if cfg!(windows) { pid } else { pid + 1 };
            std::fs::write(CrashReport::path_in(logs), format!("process {process}\n{started}code 0xb\n")).unwrap();
        };
        let (pid, exit, reports) = end_of("none", GIVE_UP.0, GIVE_UP.1, earlier);
        assert_eq!(exit, Exit::Crashed { pid, code: GAVE_UP });
        let report = reports.iter().find(|report| report.code == GAVE_UP).unwrap_or_else(|| panic!("{reports:?}"));
        assert_eq!((reports.len(), report.process, &report.place), (2, pid, &None));
        assert_eq!(report.started.is_some(), cfg!(windows));
    }

    #[test]
    fn a_crash_that_was_written_down_isnt_again() {
        let own = |logs: &Path, pid: u32| {
            let text = format!("process {pid}\ncode {GAVE_UP:#x}\nin driver_a.dll+0x1\n");
            std::fs::write(CrashReport::path_in(logs), text).unwrap();
        };
        let (_, exit, reports) = end_of("own", GIVE_UP.0, GIVE_UP.1, own);
        assert!(matches!(exit, Exit::Crashed { .. }));
        assert_eq!((reports.len(), reports[0].driver()), (1, Some("driver_a.dll")));
    }

    #[test]
    fn a_runtime_that_somebody_ends_leaves_no_report() {
        for (powershell, sh) in [("exit 1", "exit 1"), ("Stop-Process -Force $PID", "kill -KILL $$")] {
            let (_, exit, reports) = end_of("ended", powershell, sh, |_, _| {});
            assert!(matches!(exit, Exit::Failed(_)), "{exit:?}");
            assert_eq!(reports, []);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_crash_counts_as_one() {
        use std::os::unix::process::ExitStatusExt;
        let of = |status| how(7, std::process::ExitStatus::from_raw(status));
        assert_eq!(of(libc::SIGSEGV), Exit::Crashed { pid: 7, code: 11 });
        assert_eq!(of(libc::SIGABRT | 0x80), Exit::Crashed { pid: 7, code: 6 }, "with a core dump");
        assert_eq!(of(libc::SIGSEGV).problem().as_deref(), Some("SIGSEGV, signal 11"));
        // Somebody ended it, or it gave up.
        assert_eq!(of(libc::SIGKILL), Exit::Failed("ended by signal 9".into()));
        assert_eq!(of(1 << 8), Exit::Failed("exit code 1".into()));
        assert_eq!((of(0), of(3 << 8)), (Exit::Clean, Exit::AlreadyRunning));
    }

    #[cfg(windows)]
    #[test]
    fn only_a_crash_counts_as_one() {
        let of = |code: u32| Exit::of(7, Some(code as i32));
        for code in [0xC000_0005, 0xC000_0409, 0xC000_0374, 0xC000_00FD, 0xE06D_7363, 0x8000_0003] {
            assert_eq!(of(code), Exit::Crashed { pid: 7, code });
        }
        // The runtime gave up or was ended, by a program, a console or Windows.
        for code in [1, 2, 0xFFFF_FFFF, 0xC000_013A, 0xC000_0142, 0x4001_0004] {
            assert!(matches!(of(code), Exit::Failed(_)), "{code:#x}");
        }
        assert_eq!((of(0), of(3)), (Exit::Clean, Exit::AlreadyRunning));
        assert_eq!(of(0xC000_0005).problem().as_deref(), Some("exit code 0xC0000005"));
        assert_eq!(of(1).problem().as_deref(), Some("exit code 1"));
    }
}
