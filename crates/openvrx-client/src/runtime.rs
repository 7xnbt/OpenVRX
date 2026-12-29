//! Finding the runtime, and what it publishes to every program.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openvrx_core::components::HapticEvent;
use openvrx_core::time::shared_now_ns;
use openvrx_ipc::launch::RuntimeProgram;
use openvrx_ipc::protocol::{endpoint, ClientKind, Endpoint, Request, Response};
use openvrx_ipc::session::{AppErrorCode, AppRequest, AppResponse, DeviceDetail, DisplayDetail};
use openvrx_ipc::tools::{ToolRequest, ToolResponse};
use openvrx_ipc::shared::{runtime_block_name, AppEvent, DevicePose, RuntimeBlock, SharedBlock, MAX_DEVICES, RUNTIME_STARTING};
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    PROCESS_SYNCHRONIZE,
};

use crate::connection::{lock, Connection};
use crate::identity::{AppIdentity, APP_KEY_VARIABLE};
use crate::ClientError;

/// How long the runtime may take to answer an ordinary request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Details of a device are read again at most this often.
const REFRESH_INTERVAL: Duration = Duration::from_millis(100);

/// How to connect.
#[derive(Debug, Clone)]
pub struct ConnectOptions {
    /// Who is connecting.
    pub identity: AppIdentity,
    /// Rights to ask for.  Applications are [`ClientKind::Application`].
    pub client: ClientKind,
    /// Start the runtime when it isn't running.
    pub start_runtime: bool,
    /// How long everything may take, including starting the runtime.
    pub timeout: Duration,
}

impl ConnectOptions {
    /// Those of an ordinary application.
    pub fn application(identity: AppIdentity, start_runtime: bool) -> Self {
        Self { identity, client: ClientKind::Application, start_runtime, timeout: Duration::from_secs(30) }
    }
}

struct Cached<T> {
    generation: u32,
    read: Instant,
    value: Option<Arc<T>>,
}

/// The connection of a program to the runtime.
pub struct RuntimeLink {
    connection: Connection,
    block: SharedBlock<RuntimeBlock>,
    /// The runtime's process, to notice when it ends.
    process: Option<OwnedHandle>,
    identity: AppIdentity,
    devices: Mutex<Vec<Option<Cached<DeviceDetail>>>>,
    display: Mutex<Option<Cached<DisplayDetail>>>,
}

impl RuntimeLink {
    /// Find the runtime, or start it, and introduce the program.
    pub fn connect(options: &ConnectOptions) -> Result<Arc<Self>, ClientError> {
        let deadline = Instant::now() + options.timeout;
        let connection = match Self::open(options, deadline) {
            Err(ClientError::NotRunning) if options.start_runtime => Self::start(options, deadline)?,
            other => other?,
        };
        let name = runtime_block_name();
        let block = SharedBlock::<RuntimeBlock>::open(&name, false).map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidData => ClientError::Incompatible(error.to_string()),
            _ => ClientError::Disconnected(format!("the runtime has no shared memory ({error}); it may be an older version")),
        })?;
        let pid = match connection.server_pid() {
            0 => block.daemon_pid.load(Ordering::Acquire),
            pid => pid,
        };
        // SAFETY: plain Win32 call; the new handle gets one owner.
        let process = unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
        };
        tracing::info!(runtime = pid, "connected to the runtime");
        Ok(Arc::new(Self {
            connection,
            block,
            process,
            identity: options.identity.clone(),
            devices: Mutex::new((0..MAX_DEVICES).map(|_| None).collect()),
            display: Mutex::new(None),
        }))
    }

    /// True when a runtime is running, without talking to it.
    pub fn is_running() -> bool {
        SharedBlock::<RuntimeBlock>::open(&runtime_block_name(), false).is_ok_and(|block| {
            let age = shared_now_ns().saturating_sub(block.heartbeat_ns.load(Ordering::Acquire));
            age < 10_000_000_000
        })
    }

    fn open(options: &ConnectOptions, deadline: Instant) -> Result<Connection, ClientError> {
        let Endpoint::NamedPipe(name) = endpoint() else {
            return Err(ClientError::NotRunning);
        };
        Connection::open(&name, options.client, &options.identity.app_key, deadline).map(|(connection, _)| connection)
    }

    /// Start the runtime the way its last run noted down, and connect.
    fn start(options: &ConnectOptions, deadline: Instant) -> Result<Connection, ClientError> {
        let command = RuntimeProgram::load()
            .map_err(|_| ClientError::StartFailed("it has never run on this PC; start the OpenVRX app once".into()))?;
        if !command.program.is_file() {
            return Err(ClientError::StartFailed(format!("{} doesn't exist any more", command.program.display())));
        }
        if is_elevated() {
            // It would run as administrator too, and then no ordinary
            // program could talk to it.
            return Err(ClientError::StartFailed("this program runs as administrator; start OpenVRX first".into()));
        }
        tracing::info!(program = %command.program.display(), "starting the runtime");
        let spawn = |flags: u32| {
            let mut process = std::process::Command::new(&command.program);
            process
                .args(&command.arguments)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(flags);
            if let Some(folder) = command.program.parent() {
                process.current_dir(folder);
            }
            // What describes this program must not describe the runtime.
            for name in [APP_KEY_VARIABLE, "SteamAppId", "SteamGameId", "SteamOverlayGameId", "VR_OVERRIDE", "XR_RUNTIME_JSON"] {
                process.env_remove(name);
            }
            process.spawn()
        };
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
        // Out of the program's job, if it is in one that lets it, so that
        // the runtime doesn't end with the program.
        let mut process = spawn(flags | CREATE_BREAKAWAY_FROM_JOB)
            .or_else(|_| spawn(flags))
            .map_err(|e| ClientError::StartFailed(format!("{}: {e}", command.program.display())))?;
        loop {
            match Self::open(options, deadline) {
                Err(ClientError::NotRunning) => {}
                other => return other,
            }
            if let Ok(Some(status)) = process.try_wait() {
                // It may have found another one that was just starting.
                std::thread::sleep(Duration::from_millis(300));
                return Self::open(options, deadline)
                    .map_err(|_| ClientError::StartFailed(format!("the runtime ended at once ({status}); see its log")));
            }
            if Instant::now() >= deadline {
                return Err(ClientError::StartFailed("the runtime didn't get ready in time; see its log".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The program.
    pub fn identity(&self) -> &AppIdentity {
        &self.identity
    }

    /// The shared memory every program reads.
    pub fn block(&self) -> &RuntimeBlock {
        &self.block
    }

    /// False once the runtime has ended.
    pub fn is_alive(&self) -> bool {
        // SAFETY: a valid process handle.
        let ended = self.process.as_ref().is_some_and(|p| unsafe { WaitForSingleObject(p.as_raw_handle(), 0) } != WAIT_TIMEOUT);
        !ended && !self.connection.is_broken()
    }

    /// Ask for something that isn't special to applications.
    pub fn request(&self, request: Request) -> Result<Response, ClientError> {
        match self.connection.request(request, REQUEST_TIMEOUT)? {
            Response::Error { message } => Err(ClientError::Refused { code: AppErrorCode::Internal, message }),
            response => Ok(response),
        }
    }

    /// Ask what the device tools ask: pairing, base stations, firmware, the
    /// headset tracker.  `None` when it was done and there is nothing to
    /// answer.  The runtime refuses applications.
    pub fn tool(&self, tool: ToolRequest) -> Result<Option<ToolResponse>, ClientError> {
        match self.request(Request::Tool { tool })? {
            Response::Tool { tool } => Ok(Some(tool)),
            Response::Ok => Ok(None),
            other => Err(ClientError::Incompatible(format!("the runtime answered with {other:?}"))),
        }
    }

    /// Make a request of an application.
    pub fn app(&self, request: AppRequest) -> Result<AppResponse, ClientError> {
        match self.request(Request::App { app: request })? {
            Response::App { app: AppResponse::Failed { code, message } } => Err(ClientError::Refused { code, message }),
            Response::App { app } => Ok(app),
            other => Err(ClientError::Incompatible(format!("the runtime answered with {other:?}"))),
        }
    }

    /// Make a request whose only answer is that it was done.
    pub fn tell(&self, request: AppRequest) -> Result<(), ClientError> {
        self.app(request).map(|_| ())
    }

    /// Properties and components of the device `index`; `None` when there is
    /// no such device.
    ///
    /// Cheap enough to call every frame: the runtime is only asked when
    /// something changed, and not more than ten times a second.
    pub fn device(&self, index: u32) -> Option<Arc<DeviceDetail>> {
        let shared = self.block.devices.get(index as usize)?;
        if shared.class.load(Ordering::Acquire) == 0 {
            return None;
        }
        let generation = shared.generation.load(Ordering::Acquire);
        let mut devices = lock(&self.devices);
        let slot = devices.get_mut(index as usize)?;
        refresh(slot, generation, || match self.app(AppRequest::GetDevice { index })? {
            AppResponse::Device { device } => Ok(device),
            other => Err(ClientError::Incompatible(format!("the runtime answered with {other:?}"))),
        })
    }

    /// The headset's display; `None` without one.
    pub fn display(&self) -> Option<Arc<DisplayDetail>> {
        let shared = &self.block.devices[0];
        if shared.class.load(Ordering::Acquire) == 0 {
            return None;
        }
        let generation = self.block.display_generation.load(Ordering::Acquire);
        refresh(&mut lock(&self.display), generation, || match self.app(AppRequest::GetDisplay)? {
            AppResponse::Display { display } => Ok(display),
            other => Err(ClientError::Incompatible(format!("the runtime answered with {other:?}"))),
        })
    }

    /// The headset's display, waiting for it while the runtime is still
    /// starting drivers.
    pub fn wait_for_display(&self, timeout: Duration) -> Option<Arc<DisplayDetail>> {
        let deadline = Instant::now() + timeout;
        loop {
            // The flag first: a headset that appears right before it is
            // cleared must not be missed.
            let starting = self.block.flags.load(Ordering::Acquire) & RUNTIME_STARTING != 0;
            let display = self.display();
            if display.is_some() || !starting || Instant::now() >= deadline || !self.is_alive() {
                return display;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A device's latest pose in the tracking space.  To know where it will
    /// be at a moment, use [`DevicePose::predict`].
    pub fn device_pose(&self, index: u32) -> DevicePose {
        self.block.devices.get(index as usize).map(|d| d.pose.load()).unwrap_or_default()
    }

    /// Number of the newest event.  Start from here to skip what happened
    /// before the program was there.
    pub fn newest_event(&self) -> u64 {
        self.block.events.newest.load(Ordering::Acquire)
    }

    /// The next event after `cursor` that concerns `session` (or everybody).
    /// Moves the cursor.
    pub fn next_event(&self, cursor: &mut u64, session: u32) -> Option<AppEvent> {
        while let Some(event) = self.block.events.after(*cursor) {
            *cursor = event.number;
            if event.session == 0 || event.session == session {
                return Some(event);
            }
        }
        None
    }

    /// Vibrate a device.
    pub fn trigger_haptic(&self, index: u32, component: Option<u32>, event: HapticEvent) -> Result<(), ClientError> {
        self.tell(AppRequest::TriggerHaptic { index, component, event })
    }

    /// Make the headset's position the seated origin.
    pub fn reset_seated_origin(&self) -> Result<(), ClientError> {
        self.tell(AppRequest::ResetSeatedOrigin)
    }
}

impl std::fmt::Debug for RuntimeLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeLink").field("identity", &self.identity).field("alive", &self.is_alive()).finish_non_exhaustive()
    }
}

/// Return what is cached, reading it again first when it is out of date.
/// When that fails, the old value is better than none.
fn refresh<T>(slot: &mut Option<Cached<T>>, generation: u32, read: impl FnOnce() -> Result<Option<T>, ClientError>) -> Option<Arc<T>> {
    if let Some(cached) = slot {
        if cached.generation == generation || cached.read.elapsed() < REFRESH_INTERVAL {
            return cached.value.clone();
        }
    }
    match read() {
        Ok(value) => {
            let value = value.map(Arc::new);
            *slot = Some(Cached { generation, read: Instant::now(), value: value.clone() });
            value
        }
        Err(_) => {
            let cached = slot.as_mut()?;
            // Not again at once: every attempt may take a while.
            cached.read = Instant::now();
            cached.value.clone()
        }
    }
}

fn is_elevated() -> bool {
    let mut token = std::ptr::null_mut();
    // SAFETY: plain Win32 calls; the token handle gets one owner, and the
    // structure has the size that is passed.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0;
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0
            && elevation.TokenIsElevated != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_values_are_read_again_only_when_out_of_date() {
        let mut slot = None;
        let reads = std::cell::Cell::new(0);
        let mut get = |generation: u32, result: Result<Option<u32>, ClientError>| {
            refresh(&mut slot, generation, || {
                reads.set(reads.get() + 1);
                result
            })
            .map(|v| *v)
        };
        assert_eq!(get(1, Ok(Some(10))), Some(10));
        assert_eq!(get(1, Ok(Some(11))), Some(10));
        assert_eq!(get(2, Ok(Some(12))), Some(10), "changed, but read a moment ago");
        std::thread::sleep(REFRESH_INTERVAL);
        assert_eq!(get(2, Err(ClientError::Timeout)), Some(10), "the old value when it can't be read");
        std::thread::sleep(REFRESH_INTERVAL);
        assert_eq!(get(2, Ok(Some(13))), Some(13));
        assert_eq!(reads.get(), 3);
    }
}
