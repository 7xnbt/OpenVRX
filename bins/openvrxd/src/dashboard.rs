//! The dashboard is a program of its own, so that whatever goes wrong in it
//! can't take the runtime along.  This keeps it running.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// One that ends sooner than this after its start counts as failed.
const SHORTEST_LIFE: Duration = Duration::from_secs(20);
/// Failures in a row before it isn't started again.
const ATTEMPTS: u32 = 3;
/// How often its process is looked at.
const INTERVAL: Duration = Duration::from_millis(500);
/// Time to leave by itself when the runtime ends.
const FAREWELL: Duration = Duration::from_secs(2);

/// A program with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Its file.
    pub file: PathBuf,
    /// Its arguments.
    pub arguments: Vec<String>,
}

/// The dashboard's process and the thread that looks after it.
pub struct DashboardProcess {
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl DashboardProcess {
    /// Start it, and start it again when it crashes.  `failed` is told when
    /// that doesn't help, in words for the user.
    pub fn start(program: Program, failed: impl Fn(String) + Send + 'static) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::Builder::new().name("dashboard".into()).spawn(move || look_after(&program, &stopped, &failed))?;
        Ok(Self { stop, thread: Some(thread) })
    }

    /// The runtime ends: the dashboard sees that and leaves, which is no
    /// failure, and it isn't started again.  Doesn't wait for it.
    pub fn let_go(&self) {
        // The thread may have ended already.
        let _ = self.stop.send(());
    }
}

impl Drop for DashboardProcess {
    /// Makes sure that it has left.
    fn drop(&mut self) {
        self.let_go();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn look_after(program: &Program, stopped: &mpsc::Receiver<()>, failed: &dyn Fn(String)) {
    let job = Job::new();
    let mut failures = 0;
    loop {
        let began = Instant::now();
        let ended = match spawn(program, job.as_ref()) {
            Ok(mut child) => match watch(&mut child, stopped) {
                Some(ended) => ended,
                None => return,
            },
            Err(error) => format!("{} can't be started: {error}", program.file.display()),
        };
        failures = if began.elapsed() < SHORTEST_LIFE { failures + 1 } else { 1 };
        tracing::error!(ended, failures, "the dashboard ended");
        if failures >= ATTEMPTS {
            return failed(format!("The dashboard doesn't work: {ended}. Its log says more."));
        }
        match stopped.recv_timeout(Duration::from_secs(1)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
    }
}

fn spawn(program: &Program, job: Option<&Job>) -> std::io::Result<Child> {
    let child = Command::new(&program.file)
        .args(&program.arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    if let Some(job) = job {
        job.add(&child);
    }
    tracing::info!(pid = child.id(), "the dashboard is running");
    Ok(child)
}

/// Wait until the process ends and return how, or `None` when it was told to.
fn watch(child: &mut Child, stopped: &mpsc::Receiver<()>) -> Option<String> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(format!("it ended with {status}")),
            Ok(None) => {}
            Err(error) => return Some(format!("its process can't be watched: {error}")),
        }
        match stopped.recv_timeout(INTERVAL) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    let deadline = Instant::now() + FAREWELL;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    tracing::warn!(pid = child.id(), "the dashboard didn't leave by itself");
    if let Err(error) = child.kill() {
        tracing::warn!(%error, "the dashboard can't be ended");
    }
    // Without this it would stay around as long as the runtime.
    let _ = child.wait();
    None
}

/// Ends the processes in it when this process ends, however it does.
struct Job(HANDLE);

impl Job {
    fn new() -> Option<Self> {
        // SAFETY: the structure is plain data for which zeros are valid, and
        // it outlives the call.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = Self(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&limits) as u32;
            let set = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, std::ptr::from_ref(&limits).cast(), size);
            (set != 0).then_some(job)
        }
    }

    fn add(&self, child: &Child) {
        // SAFETY: both handles are valid for the duration of the call.
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            // It still notices by itself when the runtime is gone.
            tracing::debug!(error = %std::io::Error::last_os_error(), "the dashboard isn't in the runtime's job");
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this object alone.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(line: &str) -> Program {
        let shell = std::env::var_os("ComSpec").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into());
        Program { file: shell, arguments: vec!["/d".into(), "/c".into(), line.into()] }
    }

    #[test]
    fn one_that_keeps_failing_is_given_up() {
        let (sender, failures) = mpsc::channel();
        let dashboard = DashboardProcess::start(program("exit 7"), move |text| sender.send(text).unwrap()).unwrap();
        let text = failures.recv_timeout(Duration::from_secs(20)).expect("a message");
        assert!(text.contains('7'), "{text}");
        drop(dashboard);
        assert!(failures.recv().is_err(), "told once");
    }

    #[test]
    fn one_that_leaves_with_the_runtime_is_not_started_again() {
        let folder = std::env::temp_dir().join(format!("openvrxd-dashboard-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let starts = folder.join("starts.txt");
        let starts_so_far = || std::fs::read_to_string(&starts).unwrap_or_default().lines().count();
        let (sender, failures) = mpsc::channel();
        // It leaves by itself a second after its start.
        let line = format!("echo started>>{}& ping -n 2 127.0.0.1 >nul", starts.display());
        let dashboard = DashboardProcess::start(program(&line), move |text| sender.send(text).unwrap()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while starts_so_far() == 0 {
            assert!(Instant::now() < deadline, "it doesn't start");
            std::thread::sleep(Duration::from_millis(10));
        }
        dashboard.let_go();
        // The runtime still waits for other programs meanwhile.
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(starts_so_far(), 1);
        drop(dashboard);
        assert!(failures.recv().is_err(), "that was no failure");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_missing_program_is_reported() {
        let (sender, failures) = mpsc::channel();
        let missing = Program { file: r"C:\there\is\no\such.exe".into(), arguments: vec![] };
        let _dashboard = DashboardProcess::start(missing, move |text| sender.send(text).unwrap()).unwrap();
        assert!(failures.recv_timeout(Duration::from_secs(20)).unwrap().contains("can't be started"));
    }

    #[test]
    fn one_that_stays_is_ended_with_the_runtime() {
        let (sender, failures) = mpsc::channel();
        let dashboard = DashboardProcess::start(program("ping -n 30 127.0.0.1 >nul"), move |text| sender.send(text).unwrap()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let began = Instant::now();
        drop(dashboard);
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        assert!(failures.recv().is_err(), "that was no failure");
    }
}
