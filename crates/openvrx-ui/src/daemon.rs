//! Starting and supervising the runtime.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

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
    /// Exited with an error code or crashed.
    Failed(String),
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
        let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
        tracing::info!(pid = child.id(), exe = %exe.display(), "runtime started");
        self.program = Some(program);
        self.child = Some(child);
        self.started = Some(Instant::now());
        Ok(())
    }

    /// Reap the daemon if it exited; returns how it ended (once).
    pub fn poll(&mut self) -> Option<Exit> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child = None;
                self.started = None;
                let exit = match status.code() {
                    Some(0) => Exit::Clean,
                    Some(EXIT_ALREADY_RUNNING) => Exit::AlreadyRunning,
                    Some(code) => Exit::Failed(format!("exit code {code}")),
                    None => Exit::Failed("terminated".into()),
                };
                tracing::info!(?exit, "runtime process ended");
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

fn locate() -> Option<Program> {
    let name = if cfg!(windows) { "openvrxd.exe" } else { "openvrxd" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join(name);
    candidate.is_file().then(|| Program { file: candidate, arguments: Vec::new() })
}
