//! What is left to do once OpenVRX's windows are gone: give the runtime a
//! setting that was changed just before, and end it.
//!
//! The runtime ends properly, which takes a few seconds: it puts the base
//! stations to rest, saves the room and gives SteamVR its place back.  The
//! windows don't wait for that.  A thread sees to it, and by force when it
//! takes too long.  A second one ends this process if even that doesn't work,
//! so that no OpenVRX without a window stays behind.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use openvrx_core::runtime::RuntimeState;
use openvrx_ipc::{Client, ClientKind, Endpoint, Request, Response};

use super::{Action, App};
use crate::backend::Conn;
use crate::daemon::DaemonControl;
use crate::platform::{self, OtherProcess};

/// How long the runtime may take to stop once it was asked to.  It ends
/// itself by force after 20 s (`LONGEST_END` in openvrxd), so this is longer.
pub(super) const LONGEST_STOP: Duration = Duration::from_secs(22);
/// How long to try to ask a runtime that never accepted a connection.
pub(super) const LONGEST_STOP_UNASKED: Duration = Duration::from_secs(6);
/// The same for one that did, and just doesn't answer now.
const LONGEST_SILENCE: Duration = Duration::from_secs(12);
/// This process doesn't live longer than this without its windows.  The
/// runtime has ended by then: `LONGEST_SILENCE` and `LONGEST_STOP` are over,
/// and `LONGEST_STOP_UNASKED` and `LONGEST_STOP` for one that took over.
const LONGEST_WITHOUT_WINDOWS: Duration = Duration::from_secs(70);
/// How long one question to the runtime may take.
const ANSWER: Duration = Duration::from_millis(1500);
/// The same for using changed settings, which its devices take part in.
const SETTINGS_ANSWER: Duration = Duration::from_secs(4);
/// How often the processes are looked at.
const PACE: Duration = Duration::from_millis(50);

/// How the runtime ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    /// As it should, or there was none.
    Properly,
    /// By itself, but something in it didn't stop.
    Uncleanly(String),
    /// It took too long and was ended by force.
    Forced,
    /// It didn't: the user wants it to keep running.
    KeepsRunning,
}

/// The process that was asked to stop, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    pid: u32,
    at: Instant,
}

/// The runtime that has to end, and how far that is.
pub(crate) struct Ending {
    /// It is to end.  Otherwise it only gets `change`.
    pub(super) stops: bool,
    /// Settings (TOML) that the user changed just before closing, which the
    /// runtime doesn't have yet.
    pub(super) change: Option<String>,
    /// The process this app started, if it did.
    daemon: DaemonControl,
    /// The process of the runtime this app talked to, when somebody else
    /// started it: a game, or an earlier app.
    other: Option<OtherProcess>,
    /// A runtime may be there whose process isn't known yet; the one that
    /// answers is it.
    unknown: bool,
    endpoint: Endpoint,
    /// Who was asked to stop.  Another one may take its place: this app
    /// started one that was still waiting for the runtime before it to end.
    asked: Option<Asked>,
    /// For how long it is tried to ask it.
    patience: Duration,
}

/// Why the runtime wasn't asked to stop.
enum Unasked {
    /// There is none at the endpoint.
    Nobody(String),
    /// It couldn't be asked this time.
    Failed(String),
}

impl From<String> for Unasked {
    fn from(why: String) -> Self {
        Unasked::Failed(why)
    }
}

impl App {
    /// Take the runtime out of the app to end it.  `None` when there is
    /// nothing left to do: it doesn't run, or it keeps running and has all
    /// settings.
    pub(super) fn ending(&mut self) -> Option<Ending> {
        // The tour may show a runtime that somebody uses: only its own ends.
        let tour = self.tour.is_some();
        let stopping = matches!(self.action, Action::Stopping(_));
        // The runtime is the same program, which an update replaces.
        let stops = self.prefs.stop_runtime_on_exit || tour || stopping || self.makes_way();
        let change = self.unsaved_settings();
        if !stops && change.is_none() {
            return None;
        }
        let daemon = self.daemon.take();
        let connected = self.model.connected() && !tour;
        let pid = self.model.info.as_ref().map(|info| info.pid).filter(|_| connected);
        // What was known may be about a runtime before this one.
        let is_runtime = |process: &OtherProcess| {
            let (runs, runtime) = (process.program(), daemon.exe());
            runs.is_some_and(|file| runtime.is_some_and(|exe| file.file_name() == exe.file_name()))
        };
        let other = pid.filter(|pid| daemon.pid() != Some(*pid)).and_then(|pid| OtherProcess::open(pid, true)).filter(is_runtime);
        let known = other.is_some() || daemon.running();
        let maybe_there = !tour && !matches!(self.model.conn, Conn::Down(_));
        if !known && !maybe_there {
            return None;
        }
        let ending = stopping && self.stop_asked.is_some() || self.model.state == Some(RuntimeState::Stopping);
        let asked = self.model.info.as_ref().map(|info| info.pid).or(daemon.pid()).filter(|_| ending);
        Some(Ending {
            stops,
            change,
            asked: asked.map(|pid| Asked { pid, at: Instant::now() }),
            patience: if connected { LONGEST_SILENCE } else { LONGEST_STOP_UNASKED },
            unknown: maybe_there && other.is_none() && !(connected && pid.is_some() && pid == daemon.pid()),
            endpoint: self.endpoint.clone(),
            daemon,
            other,
        })
    }

    /// Settings that were changed just before closing and that the runtime
    /// doesn't have yet, as it takes them.
    fn unsaved_settings(&mut self) -> Option<String> {
        let change = self.state.config.take_unsaved(self.model.config.as_ref())?;
        // The tour's changes are only for its pictures.
        if self.tour.is_some() {
            return None;
        }
        if !self.model.connected() {
            tracing::error!("a setting that was changed just before closing isn't saved: the runtime doesn't run");
            return None;
        }
        let text = toml::to_string_pretty(&change);
        text.inspect_err(|error| tracing::error!(%error, "a setting that was changed just before closing can't be written")).ok()
    }
}

impl Ending {
    /// Do it on a thread of its own.  Wait for the thread before the process
    /// ends.
    pub(super) fn start(self) -> Option<JoinHandle<Ended>> {
        let run = std::thread::Builder::new().name("ending".into()).spawn(move || {
            let since = Instant::now();
            let ended = self.run();
            let log = openvrx_core::logging::daemon_log_path();
            match &ended {
                Ended::Properly => tracing::info!(after = ?since.elapsed(), "the runtime has ended"),
                Ended::Uncleanly(why) => {
                    tracing::warn!(why, log = %log.display(), "the runtime didn't stop cleanly; base stations or controllers may still be on")
                }
                Ended::Forced => {
                    tracing::warn!(log = %log.display(), "the runtime was ended by force; base stations or controllers may still be on")
                }
                Ended::KeepsRunning => tracing::info!("the runtime keeps running, as the settings say"),
            }
            ended
        });
        run.inspect_err(|error| tracing::error!(%error, "the runtime can't be told that OpenVRX closes, so it keeps running")).ok()
    }

    /// Tell the runtime what it has to know, and end it if it is to end.
    fn run(mut self) -> Ended {
        let ended = if self.stops { self.stop() } else { self.hand_over() };
        if self.change.is_some() {
            tracing::error!("a setting that was changed just before closing isn't saved: the runtime didn't take it");
        }
        ended
    }

    /// Give a runtime that keeps running the last change.
    fn hand_over(&mut self) -> Ended {
        let start = Instant::now();
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(questions) => {
                while start.elapsed() < self.patience {
                    match questions.block_on(self.ask()) {
                        Ok(()) => break,
                        Err(Unasked::Nobody(why)) => {
                            tracing::debug!(why, "the runtime is gone");
                            break;
                        }
                        Err(Unasked::Failed(why)) => tracing::debug!(why, "the runtime didn't get the last change"),
                    }
                    std::thread::sleep(PACE);
                }
            }
            Err(error) => tracing::error!(%error, "the runtime can't be told the last change"),
        }
        Ended::KeepsRunning
    }

    /// End the runtime.  Returns within `patience` and `LONGEST_STOP`, or
    /// within `LONGEST_STOP_UNASKED` and `LONGEST_STOP` after that when
    /// another one took its place.
    fn stop(&mut self) -> Ended {
        let mut start = Instant::now();
        let mut exit = None;
        let questions = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let questions = questions.inspect_err(|error| tracing::error!(%error, "the runtime can't be asked to stop")).ok();
        loop {
            exit = self.daemon.poll(&openvrx_core::logging::log_dir()).or(exit);
            if !self.unknown && !self.daemon.running() && !self.other.as_ref().is_some_and(OtherProcess::is_running) {
                return match exit.and_then(|exit| exit.problem()) {
                    Some(why) => Ended::Uncleanly(why),
                    None => Ended::Properly,
                };
            }
            if let Some(gone) = self.asked.filter(|asked| !self.unknown && !self.is_running(asked.pid)) {
                tracing::info!(pid = gone.pid, "that runtime has ended, and the one that waited for it is asked to stop, too");
                self.asked = None;
                start = Instant::now();
                self.patience = LONGEST_STOP_UNASKED;
            }
            if self.asked.is_none() || self.unknown || self.change.is_some() {
                match questions.as_ref().map(|runtime| runtime.block_on(self.ask())) {
                    Some(Ok(())) => {}
                    Some(Err(Unasked::Nobody(why))) => {
                        tracing::debug!(why, "nobody to ask to stop");
                        self.unknown = false;
                        // One that is ending doesn't listen again.
                        if self.asked.is_some() && self.change.take().is_some() {
                            tracing::error!("a setting that was changed just before closing isn't saved: the runtime was ending already");
                        }
                    }
                    Some(Err(Unasked::Failed(why))) => tracing::debug!(why, "the runtime wasn't asked to stop"),
                    None => {
                        self.unknown = false;
                        if self.change.take().is_some() {
                            tracing::error!("a setting that was changed just before closing isn't saved");
                        }
                    }
                }
            }
            let overdue = match self.asked {
                Some(asked) => asked.at.elapsed() > LONGEST_STOP,
                None => start.elapsed() > self.patience,
            };
            if overdue {
                return self.force();
            }
            std::thread::sleep(PACE);
        }
    }

    /// Whether a process of the runtime that this is about still runs.
    fn is_running(&self, pid: u32) -> bool {
        let other = self.other.as_ref().filter(|other| other.pid() == pid);
        (self.daemon.pid() == Some(pid) && self.daemon.running()) || other.is_some_and(OtherProcess::is_running)
    }

    /// Give the runtime the last change and then ask it to stop, if it is to.
    /// Not when another one answers: OpenVRX may have been started again
    /// meanwhile.
    async fn ask(&mut self) -> Result<(), Unasked> {
        let stream = openvrx_ipc::transport::connect(&self.endpoint).await.map_err(|error| Unasked::Nobody(error.to_string()))?;
        let connecting = Client::from_stream(stream, ClientKind::ControlPanel, "openvrx-control-center".into());
        let client = tokio::time::timeout(ANSWER, connecting).await.map_err(|_| "it doesn't accept a connection".to_owned())??;
        let client = &client;
        let request = |request, longest| async move {
            let answer = tokio::time::timeout(longest, client.request(request)).await;
            answer.unwrap_or_else(|_| Err("it doesn't answer".into()))
        };
        let Response::RuntimeInfo { info } = request(Request::GetRuntimeInfo, ANSWER).await? else {
            return Err(Unasked::Failed("it doesn't say which process it is".into()));
        };
        let known = self.daemon.pid() == Some(info.pid) || self.other.as_ref().is_some_and(|other| other.pid() == info.pid);
        if !known {
            if !self.unknown {
                return Err(Unasked::Failed(format!("another runtime answers, process {}", info.pid)));
            }
            self.other = OtherProcess::open(info.pid, true);
            if self.other.is_none() {
                tracing::warn!(pid = info.pid, "the runtime's process can't be watched; it is only asked to end");
            }
        }
        self.unknown = false;
        if let Some(toml) = self.change.take() {
            // Only once: a runtime that takes long for it has it already.
            match request(Request::SetConfig { toml }, SETTINGS_ANSWER).await {
                Ok(Response::Error { message, .. }) | Err(message) => {
                    tracing::error!(message, "a setting that was changed just before closing may not be saved")
                }
                Ok(_) => tracing::info!("the runtime has the setting that was changed just before closing"),
            }
        }
        if self.stops {
            let answer = request(Request::Shutdown, ANSWER).await?;
            if let Response::Error { message, .. } = answer {
                return Err(message.into());
            }
            tracing::info!(pid = info.pid, "asked the runtime to stop");
            if self.asked.is_none_or(|asked| asked.pid != info.pid) {
                self.asked = Some(Asked { pid: info.pid, at: Instant::now() });
            }
        }
        client.close().await;
        Ok(())
    }

    fn force(&mut self) -> Ended {
        if self.unknown {
            return Ended::Uncleanly("it doesn't answer, and which process it is isn't known".into());
        }
        self.daemon.wait_or_kill(Duration::ZERO);
        if let Some(other) = self.other.as_ref().filter(|other| other.is_running()) {
            if let Err(error) = other.terminate() {
                tracing::error!(pid = other.pid(), %error, "the runtime can't be ended");
            }
            // Windows takes a moment to end it.
            let since = Instant::now();
            while other.is_running() && since.elapsed() < ANSWER {
                std::thread::sleep(PACE);
            }
        }
        Ended::Forced
    }
}

/// End this process if it is still there a while after its windows are gone.
pub(super) fn end_process_at_last() {
    end_after(LONGEST_WITHOUT_WINDOWS);
}

fn end_after(time: Duration) {
    let watchdog = std::thread::Builder::new().name("watchdog".into()).spawn(move || {
        std::thread::sleep(time);
        tracing::error!("something doesn't stop; the process ends without it");
        platform::end_process(crate::EXIT_FAILED);
    });
    if let Err(error) = watchdog {
        tracing::warn!(%error, "nothing will end the process if it hangs");
    }
}

#[cfg(test)]
mod tests;
