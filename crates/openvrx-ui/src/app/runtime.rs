//! Starting, stopping and watching the runtime, and closing OpenVRX.

use std::time::Duration;

use egui::ViewportCommand;
use openvrx_brand::theme::Tone;
use openvrx_core::crash_report::CrashReport;
use openvrx_core::runtime::RuntimeState;

use super::ending::{LONGEST_STOP, LONGEST_STOP_UNASKED};
use super::{Action, App, RuntimeView, WindowKind};
use crate::backend::{Command, Conn};
use crate::daemon::Exit;
use crate::model::Notice;

/// After this many seconds, a runtime that was found is there to stay.  One
/// that ends before belongs to an OpenVRX that was just closed.
const SETTLED: f64 = 5.0;

impl App {
    pub(super) fn view(&self) -> RuntimeView {
        if self.model.connected() {
            return if matches!(self.action, Action::Stopping(_) | Action::Restarting(_)) {
                RuntimeView::Stopping
            } else if self.model.state != Some(RuntimeState::Stopping) {
                RuntimeView::Running
            } else if self.autostart_pending {
                // The next one starts as soon as this one has ended.
                RuntimeView::Starting
            } else {
                RuntimeView::Stopping
            };
        }
        match self.action {
            Action::Starting(_) => RuntimeView::Starting,
            Action::Stopping(_) | Action::Restarting(_) => RuntimeView::Stopping,
            Action::None => {
                if self.daemon.running() || (self.autostart_pending && self.model.conn == Conn::Connecting) {
                    RuntimeView::Starting
                } else {
                    RuntimeView::Stopped
                }
            }
        }
    }

    pub(super) fn start_runtime(&mut self, now: f64) {
        if self.model.connected() {
            return;
        }
        // The runtime's drivers would open the device that is being written.
        if self.state.tools.firmware.busy() {
            self.point_to_update("The runtime starts again when the update is done.", now);
            return;
        }
        self.last_failure = None;
        match self.daemon.start() {
            Ok(()) => {
                self.stop_asked = None;
                self.told_to_end = false;
                self.action = Action::Starting(now);
                self.backend.send(Command::Refresh);
            }
            Err(e) => {
                self.last_failure = Some("Couldn't start the runtime".into());
                self.notify(Notice::new(Tone::Bad, "Couldn't start the runtime", e), now);
            }
        }
    }

    pub(super) fn stop_runtime(&mut self, now: f64, restart: bool) {
        self.autostart_pending = false;
        self.autostart_again = false;
        if self.model.connected() {
            self.ask_to_stop(now);
        }
        self.action = if restart { Action::Restarting(now) } else { Action::Stopping(now) };
    }

    fn ask_to_stop(&mut self, now: f64) {
        self.backend.send(Command::Shutdown);
        self.stop_asked = Some(now);
    }

    /// How long the runtime may take to stop, when it took longer than that.
    /// `since`: when the user wanted it to stop.
    fn stop_overdue(&self, since: f64, now: f64) -> Option<f64> {
        let (since, longest) = match self.stop_asked {
            Some(asked) => (asked, LONGEST_STOP.as_secs_f64()),
            None => (since, LONGEST_STOP_UNASKED.as_secs_f64()),
        };
        (now - since > longest).then_some(longest)
    }

    /// Say that a firmware update must finish first, and show it.
    fn point_to_update(&mut self, text: &str, now: f64) {
        self.open_window(WindowKind::Firmware);
        self.notify(Notice::new(Tone::Warn, "A firmware update is running", text), now);
    }

    pub(super) fn supervise(&mut self, now: f64) {
        // "Close OpenVRX" in the headset, or nobody used it for long.
        self.told_to_end |= self.runtime_leaves || self.model.state == Some(RuntimeState::Stopping);
        let (pid, started) = (self.daemon.pid(), self.daemon.process_start());
        if let Some(mut exit) = self.daemon.poll(&self.crashes.logs) {
            // A driver that is told of crashes may end the process with a code
            // of its own.  What the runtime wrote down says what it was.
            if let (Exit::Failed(_) | Exit::AlreadyRunning, Some(pid)) = (&exit, pid) {
                if let Some(report) = self.crashes.report(pid, started) {
                    exit = Exit::Crashed { pid, code: report.code };
                }
            }
            let why = exit.problem().unwrap_or_default();
            match exit {
                Exit::Failed(_) if !self.is_expected_to_end() => {
                    let text = format!("{why}. Its log is at {}.", self.crashes.log().display());
                    self.last_failure = Some("The runtime stopped unexpectedly".into());
                    self.notify(Notice::new(Tone::Bad, "The runtime stopped unexpectedly", text), now);
                    self.action = Action::None;
                }
                // It ends itself when something in it doesn't stop.
                Exit::Failed(_) => self.tell_of_unclean_end(&format!("{why}."), now),
                Exit::Crashed { pid, .. } => self.after_crash(self.crashes.report(pid, started), &why, now),
                Exit::AlreadyRunning => {
                    // It may be the one of an OpenVRX that was just closed,
                    // and end any moment.
                    self.autostart_pending |= std::mem::take(&mut self.autostart_again);
                    self.found = None;
                    self.backend.send(Command::Refresh);
                }
                Exit::Clean => {}
            }
        }

        if self.autostart_pending {
            match &self.model.conn {
                Conn::Connected if self.model.state == Some(RuntimeState::Stopping) => self.found = None,
                Conn::Connected => self.autostart_pending = now - *self.found.get_or_insert(now) < SETTLED,
                Conn::Down(_) => {
                    self.autostart_pending = false;
                    self.start_runtime(now);
                }
                Conn::Connecting => {}
            }
        }

        match self.action {
            Action::Starting(t) => {
                if self.model.connected() || (!self.daemon.running() && now - t > 1.0) {
                    self.action = Action::None;
                } else if now - t > 15.0 {
                    self.action = Action::None;
                    // Say why the connection failed: most often a runtime of
                    // another OpenVRX version that is still running.
                    let (title, text) = match &self.model.conn {
                        Conn::Down(why) if why.contains("protocol mismatch") => (
                            "Another version of the runtime is running",
                            format!("This app can't work with it ({why}). Stop it, or restart the PC, then start OpenVRX again."),
                        ),
                        Conn::Down(why) => ("The runtime didn't respond", format!("{why}. See Settings → Developer for its log.")),
                        _ => ("The runtime didn't respond", "It was started but never accepted connections. See Settings → Developer for its log.".to_owned()),
                    };
                    self.last_failure = Some(title.into());
                    self.notify(Notice::new(Tone::Bad, title, text), now);
                }
            }
            Action::Stopping(t) | Action::Restarting(t) => {
                let restart = matches!(self.action, Action::Restarting(_));
                // It was still starting when the user wanted it to stop.
                if self.stop_asked.is_none() && self.model.connected() {
                    self.ask_to_stop(now);
                }
                let gone = !self.model.connected() && !self.daemon.running();
                if gone {
                    self.action = Action::None;
                    if restart {
                        self.start_runtime(now);
                    }
                } else if let Some(longest) = self.stop_overdue(t, now) {
                    if self.daemon.running() {
                        self.daemon.wait_or_kill(Duration::ZERO);
                        let text = format!("It did not shut down within {longest:.0} seconds.");
                        self.notify(Notice::new(Tone::Warn, "The runtime was force-stopped", text), now);
                    }
                    if !self.model.connected() {
                        self.action = Action::None;
                        if restart {
                            self.start_runtime(now);
                        }
                    }
                }
            }
            Action::None => {}
        }
    }

    /// Whether somebody wants the runtime to end.
    fn is_expected_to_end(&self) -> bool {
        self.told_to_end || matches!(self.action, Action::Stopping(_) | Action::Restarting(_))
    }

    fn tell_of_unclean_end(&mut self, why: &str, now: f64) {
        let text = format!("{why} Base stations or controllers may still be on. Its log is at {}.", self.crashes.log().display());
        self.notify(Notice::new(Tone::Warn, "The runtime didn't stop cleanly", text), now);
    }

    /// The runtime crashed.  It is started again unless it was to end anyway
    /// or crashes all the time.
    fn after_crash(&mut self, report: Option<CrashReport>, why: &str, now: f64) {
        let place = super::crashes::describe(report.as_ref(), why);
        // The runtime may have crashed before it could say that it ends.
        if self.is_expected_to_end() || report.as_ref().is_some_and(|report| report.ending) {
            return self.tell_of_unclean_end(&place, now);
        }
        self.action = Action::None;
        if self.crashes.note(now) {
            let log = self.crashes.keep_log();
            // It starts as soon as the connection is known to be gone, and
            // not if the user presses Stop or a program was faster.
            (self.autostart_pending, self.found) = (true, None);
            let text = format!("{place} VR programs that were running have to be started again. The log of the crash is at {}.", log.display());
            self.notify(Notice::new(Tone::Bad, "The runtime crashed and starts again", text), now);
        } else {
            let text = format!("{place} Its log is at {}.", self.crashes.log().display());
            self.last_failure = Some("The runtime crashed again and stays off".into());
            self.notify(Notice::new(Tone::Bad, "The runtime crashed again and stays off", text), now);
        }
    }

    /// Close the app when the runtime ends because somebody else wants it to,
    /// such as "Close OpenVRX" in the headset: that means all of OpenVRX.
    pub(super) fn leave_with_the_runtime(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.runtime_leaves) {
            return;
        }
        // Ones that have to do with this app's own wishes, with an OpenVRX
        // that was just closed, or with an update that must finish.
        let expected = self.action != Action::None || self.autostart_pending || self.tour.is_some() || self.state.tools.firmware.busy();
        let settled = self.model.connected_since.is_some_and(|since| since.elapsed().as_secs_f64() > SETTLED);
        if !expected && settled && self.prefs.stop_runtime_on_exit {
            tracing::info!("the runtime was told to end, so OpenVRX closes");
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Keep the window from closing while that would break something.
    /// Otherwise it closes with this frame, and `App::on_exit` sees to the
    /// runtime.
    pub(super) fn handle_close(&mut self, ctx: &egui::Context, now: f64) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        // An update must finish: its remaining parts run in this program.
        if requested && self.state.tools.firmware.busy() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.point_to_update("OpenVRX can be closed when the update is done.", now);
        }
    }
}

#[cfg(test)]
mod tests;
