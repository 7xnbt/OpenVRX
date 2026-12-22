//! Starting, stopping and watching the runtime, and closing OpenVRX.

use std::time::Duration;

use egui::ViewportCommand;
use openvrx_brand::theme::Tone;

use super::{Action, App, RuntimeView, WindowKind};
use crate::backend::{Command, Conn};
use crate::daemon::Exit;
use crate::model::Notice;

/// How long the runtime may take to stop once it was asked to, in seconds.
/// It puts the base stations to rest and saves the room meanwhile, and ends
/// itself by force after 20 s (`LONGEST_END` in openvrxd), so this is longer.
const LONGEST_STOP: f64 = 22.0;
/// The same for a runtime that couldn't be asked, because it never accepted
/// a connection.
const LONGEST_STOP_UNASKED: f64 = 6.0;

impl App {
    pub(super) fn view(&self) -> RuntimeView {
        if self.model.connected() {
            return if matches!(self.action, Action::Stopping(_) | Action::Restarting(_)) || self.closing.is_some() {
                RuntimeView::Stopping
            } else {
                RuntimeView::Running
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
            Some(asked) => (asked, LONGEST_STOP),
            None => (since, LONGEST_STOP_UNASKED),
        };
        (now - since > longest).then_some(longest)
    }

    /// Say that a firmware update must finish first, and show it.
    fn point_to_update(&mut self, text: &str, now: f64) {
        self.open_window(WindowKind::Firmware);
        self.notify(Notice::new(Tone::Warn, "A firmware update is running", text), now);
    }

    pub(super) fn supervise(&mut self, now: f64) {
        if let Some(exit) = self.daemon.poll() {
            let expected = matches!(self.action, Action::Stopping(_) | Action::Restarting(_)) || self.closing.is_some();
            match exit {
                Exit::Failed(why) if !expected => {
                    let log = openvrx_core::logging::daemon_log_path();
                    self.last_failure = Some("The runtime stopped unexpectedly".into());
                    self.notify(Notice::new(Tone::Bad, "The runtime stopped unexpectedly", format!("{why}. Its log is at {}.", log.display())), now);
                    self.action = Action::None;
                }
                // It ends itself when something in it doesn't stop.
                Exit::Failed(why) if self.closing.is_none() => {
                    let log = openvrx_core::logging::daemon_log_path();
                    let text = format!("{why}. Base stations or controllers may still be on. Its log is at {}.", log.display());
                    self.notify(Notice::new(Tone::Warn, "The runtime didn't stop cleanly", text), now);
                }
                Exit::AlreadyRunning => self.backend.send(Command::Refresh),
                _ => {}
            }
        }

        if self.autostart_pending {
            match &self.model.conn {
                Conn::Connected => self.autostart_pending = false,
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

    pub(super) fn handle_close(&mut self, ctx: &egui::Context, now: f64) {
        if self.tour.is_some() {
            return;
        }
        let requested = ctx.input(|i| i.viewport().close_requested());
        // An update must finish: its remaining parts run in this program.
        if requested && self.state.tools.firmware.busy() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.point_to_update("OpenVRX can be closed when the update is done.", now);
            return;
        }
        let runtime_up = self.model.connected() || self.daemon.running();
        if requested && self.closing.is_none() {
            self.save_prefs_on_exit();
            if self.prefs.stop_runtime_on_exit && runtime_up {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.closing = Some(now);
                self.stop_runtime(now, false);
            }
            return;
        }
        if let Some(since) = self.closing {
            if requested {
                self.daemon.wait_or_kill(Duration::from_millis(300));
                return;
            }
            let done = !runtime_up;
            if done || self.stop_overdue(since, now).is_some() {
                self.daemon.wait_or_kill(Duration::from_millis(500));
                self.closing = None;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests;
