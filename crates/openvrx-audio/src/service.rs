//! The thread that keeps Windows' sound in line with what the runtime
//! wants: the headset as the default device, the mirror, and giving
//! everything back at the end.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::route::{Change, Endpoints, Flow, Request, Router, Switched};

/// How often devices that come and go are looked at again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// How long the end waits for the defaults to be given back.
const END_WAIT: Duration = Duration::from_secs(3);

/// What the runtime wants, including the mirror.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The default devices.
    pub route: Request,
    /// Mirror the headset's speakers.
    pub mirror: bool,
    /// Where to mirror to, by Windows' name or as `Output:<name>`; empty is
    /// the device that was the default before the headset.
    pub mirror_device: String,
}

enum Message {
    Want(Box<Wanted>),
    End(Sender<()>),
}

/// The sound thread.  Ending it (or dropping it) gives Windows its default
/// devices back when that was asked for.
pub struct AudioService {
    messages: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl AudioService {
    /// Start the thread with Windows' devices.  `memory` is the file that
    /// remembers what was switched, so that a run that ended without giving
    /// the defaults back has them given back by the next one.
    #[cfg(windows)]
    pub fn start(memory: PathBuf) -> std::io::Result<Self> {
        Self::start_with(memory, || crate::wasapi::WindowsEndpoints::new().map(|e| Box::new(e) as Box<dyn Endpoints>), true)
    }

    /// Start the thread with the devices of the user's sound server.  `memory`
    /// is the file that remembers what was switched, so that a run that ended
    /// without giving the defaults back has them given back by the next one.
    #[cfg(target_os = "linux")]
    pub fn start(memory: PathBuf) -> std::io::Result<Self> {
        Self::start_with(memory, || crate::pulse::PulseEndpoints::new().map(|e| Box::new(e) as Box<dyn Endpoints>), true)
    }

    /// Start the thread, which ends at once and says why in the log.
    #[cfg(target_os = "macos")]
    pub fn start(memory: PathBuf) -> std::io::Result<Self> {
        Self::start_with(memory, || Err(crate::AudioError::Unsupported), false)
    }

    /// Start the thread with any [`Endpoints`], made on the thread itself
    /// as Windows' must be.  `mirror` allows starting the sound mirror.
    pub fn start_with<F>(memory: PathBuf, endpoints: F, mirror: bool) -> std::io::Result<Self>
    where
        F: FnOnce() -> Result<Box<dyn Endpoints>, crate::AudioError> + Send + 'static,
    {
        let (messages, inbox) = mpsc::channel();
        let thread = std::thread::Builder::new().name("openvrx-audio".into()).spawn(move || match endpoints() {
            Ok(endpoints) => Worker::new(memory, endpoints, mirror).run(inbox),
            Err(error) => tracing::warn!(%error, "sound devices can't be switched"),
        })?;
        Ok(Self { messages, thread: Some(thread) })
    }

    /// Tell the thread what is wanted now.
    pub fn want(&self, wanted: Wanted) {
        if self.messages.send(Message::Want(Box::new(wanted))).is_err() {
            tracing::debug!("the sound thread has ended");
        }
    }

    /// Give everything back and end the thread, waiting a few seconds at
    /// most.
    pub fn end(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        let (done, wait) = mpsc::channel();
        if self.messages.send(Message::End(done)).is_ok() && wait.recv_timeout(END_WAIT).is_err() {
            tracing::warn!("the sound thread didn't end in time");
            return;
        }
        if thread.join().is_err() {
            tracing::warn!("the sound thread panicked");
        }
    }
}

impl Drop for AudioService {
    fn drop(&mut self) {
        self.end();
    }
}

struct Worker {
    memory: PathBuf,
    /// What the file says, unless it couldn't be written.
    remembered: Option<Switched>,
    endpoints: Box<dyn Endpoints>,
    router: Router,
    wanted: Wanted,
    allow_mirror: bool,
    #[cfg(windows)]
    mirror: Option<crate::mirror::Mirror>,
    /// The mirror failed to start for these devices; not tried again until
    /// they change.
    mirror_failed: Option<(String, String)>,
}

impl Worker {
    fn new(memory: PathBuf, endpoints: Box<dyn Endpoints>, allow_mirror: bool) -> Self {
        let router = Router::resume(read_memory(&memory));
        Self {
            memory,
            remembered: None,
            endpoints,
            router,
            wanted: Wanted::default(),
            allow_mirror,
            #[cfg(windows)]
            mirror: None,
            mirror_failed: None,
        }
    }

    fn run(mut self, inbox: Receiver<Message>) {
        let mut known = false;
        loop {
            match inbox.recv_timeout(LOOK_AGAIN) {
                Ok(Message::Want(wanted)) => {
                    self.wanted = *wanted;
                    known = true;
                }
                Ok(Message::End(done)) => {
                    self.finish();
                    // The runtime may have stopped waiting.
                    let _ = done.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.finish();
                    return;
                }
            }
            // Until the runtime says what it wants, an earlier run's switch
            // is neither kept nor given back.
            if known {
                self.step();
            }
        }
    }

    fn step(&mut self) {
        match self.router.apply(self.endpoints.as_mut(), &self.wanted.route) {
            Ok(changes) => report(&changes),
            Err(error) => tracing::debug!(%error, "sound devices not switched"),
        }
        self.remember();
        self.mirror();
    }

    fn finish(&mut self) {
        #[cfg(windows)]
        {
            self.mirror = None;
        }
        if self.wanted.route.restore {
            report(&self.router.restore_all(self.endpoints.as_mut()));
        }
        self.remember();
    }

    fn remember(&mut self) {
        let switched = self.router.switched();
        if self.remembered.as_ref() == Some(switched) {
            return;
        }
        let result = if switched.is_empty() {
            match std::fs::remove_file(&self.memory) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        } else {
            toml::to_string(switched).map_err(std::io::Error::other).and_then(|text| std::fs::write(&self.memory, text))
        };
        match result {
            Ok(()) => self.remembered = Some(switched.clone()),
            Err(error) => tracing::warn!(%error, path = %self.memory.display(), "can't remember the switched sound devices"),
        }
    }

    /// The headset's speakers and where to mirror them, by Windows' names.
    fn mirror_pair(&mut self) -> Option<(String, String)> {
        if !self.wanted.mirror || !self.wanted.route.active || !self.allow_mirror {
            return None;
        }
        let devices = self.endpoints.list(Flow::Playback).ok()?;
        let name_of = |id: &str| devices.iter().find(|d| d.id == id).map(|d| d.name.clone());
        let source = Router::wanted(&self.wanted.route, Flow::Playback, &devices).map(|d| d.name)?;
        let chosen = self.wanted.mirror_device.trim();
        let chosen = chosen.strip_prefix("Output:").unwrap_or(chosen);
        let sink = if chosen.is_empty() {
            let previous = self.router.switched().of(Flow::Playback).and_then(|s| s.previous.clone())?;
            name_of(&previous)?
        } else {
            chosen.to_owned()
        };
        (source != sink).then_some((source, sink))
    }

    #[cfg(windows)]
    fn mirror(&mut self) {
        let pair = self.mirror_pair();
        let running = self.mirror.as_ref().filter(|m| !m.is_broken()).map(|m| (m.source.clone(), m.sink.clone()));
        if pair == running {
            return;
        }
        self.mirror = None;
        let Some((source, sink)) = pair else { return };
        if self.mirror_failed.as_ref() == Some(&(source.clone(), sink.clone())) {
            return;
        }
        match crate::mirror::Mirror::start(&source, &sink) {
            Ok(mirror) => {
                self.mirror = Some(mirror);
                self.mirror_failed = None;
            }
            Err(error) => {
                tracing::warn!(%error, source, sink, "the headset's sound can't be mirrored");
                self.mirror_failed = Some((source, sink));
            }
        }
    }

    #[cfg(not(windows))]
    fn mirror(&mut self) {
        if self.mirror_pair().is_some() && self.mirror_failed.is_none() {
            tracing::warn!("mirroring the headset's sound is not available on {}", if cfg!(target_os = "macos") { "macOS" } else { "Linux yet" });
            self.mirror_failed = Some(Default::default());
        }
    }
}

fn report(changes: &[Change]) {
    let (default, owner) = if cfg!(windows) { ("Windows' default", "Windows") } else { ("the default", "the PC") };
    for change in changes {
        match change {
            Change::Switched { flow, to } => tracing::info!(?flow, to, "made the headset's device {default}"),
            Change::Restored { flow, to } => tracing::info!(?flow, to, "gave {owner} its default sound device back"),
            Change::LeftAlone { flow } => tracing::info!(?flow, "left the default sound device the user picked"),
        }
    }
}

fn read_memory(path: &Path) -> Switched {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "unreadable memory of switched sound devices; ignored");
            Switched::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Switched::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "can't read the memory of switched sound devices");
            Switched::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::route::{Endpoint, FakeEndpoints, HeadsetEndpoints};
    use crate::AudioError;

    /// A stand-in shared with the test, so that it can be looked at while
    /// the thread uses it.
    struct Shared(Arc<Mutex<FakeEndpoints>>);

    impl Endpoints for Shared {
        fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError> {
            self.0.lock().unwrap().list(flow)
        }
        fn default_id(&mut self, flow: Flow) -> Result<Option<String>, AudioError> {
            self.0.lock().unwrap().default_id(flow)
        }
        fn set_default(&mut self, flow: Flow, id: &str) -> Result<(), AudioError> {
            self.0.lock().unwrap().set_default(flow, id)
        }
    }

    fn pc() -> Arc<Mutex<FakeEndpoints>> {
        let mut pc = FakeEndpoints::default();
        pc.add(Flow::Playback, "{speakers}", "Speakers");
        pc.add(Flow::Playback, "{hmd}", "Headset");
        pc.user_picks(Flow::Playback, "{speakers}");
        Arc::new(Mutex::new(pc))
    }

    fn start(pc: &Arc<Mutex<FakeEndpoints>>, memory: &Path) -> AudioService {
        let shared = Arc::clone(pc);
        AudioService::start_with(memory.to_owned(), move || Ok(Box::new(Shared(shared)) as Box<dyn Endpoints>), false).unwrap()
    }

    fn headset() -> Wanted {
        let headset = HeadsetEndpoints { playback: Some("{hmd}".into()), recording: None };
        Wanted { route: Request { active: true, follow_headset: true, headset, restore: true, ..Default::default() }, ..Default::default() }
    }

    fn memory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("openvrx-audio-test-{}-{name}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path); // Left over from an earlier run or not there; either is fine.
        path
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(200));
    }

    #[test]
    fn the_end_gives_windows_its_default_back_and_forgets_it() {
        let pc = pc();
        let memory = memory("end");
        let mut service = start(&pc, &memory);
        service.want(headset());
        settle();
        assert_eq!(pc.lock().unwrap().default_of(Flow::Playback), Some("{hmd}"));
        assert!(memory.exists(), "remembered while switched");
        service.end();
        assert_eq!(pc.lock().unwrap().default_of(Flow::Playback), Some("{speakers}"));
        assert!(!memory.exists());
    }

    #[test]
    fn the_memory_is_only_written_when_something_was_switched() {
        let pc = pc();
        let memory = memory("calm");
        let mut worker = Worker::new(memory.clone(), Box::new(Shared(Arc::clone(&pc))), false);
        worker.wanted = headset();
        worker.step();
        assert!(memory.exists());
        std::fs::write(&memory, "as it was").unwrap();
        worker.step();
        assert_eq!(std::fs::read_to_string(&memory).unwrap(), "as it was", "nothing was switched since");
        worker.finish();
        assert!(!memory.exists());
    }

    #[test]
    fn a_run_that_ended_badly_is_made_good_by_the_next() {
        let pc = pc();
        let memory = memory("crash");
        // What a run that died while switched leaves behind.
        pc.lock().unwrap().user_picks(Flow::Playback, "{hmd}");
        std::fs::write(&memory, "[playback]\nprevious = \"{speakers}\"\nours = \"{hmd}\"\n").unwrap();
        let mut next = start(&pc, &memory);
        next.want(Wanted { route: Request { active: false, ..headset().route }, ..headset() });
        settle();
        assert_eq!(pc.lock().unwrap().default_of(Flow::Playback), Some("{speakers}"));
        next.end();
        assert!(!memory.exists());
    }
}
