//! Update Device: firmware updates as SteamVR's window does them.  The
//! runtime says which devices need one and how
//! (`openvrx_ipc::tools::FirmwareStatus`, from SteamVR's firmware manifests);
//! this window stops the runtime, as SteamVR pauses itself, runs SteamVR's
//! own updater for each part with SteamVR's arguments, shows what it says,
//! and starts the runtime again.

use std::io::Read;
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use egui::{Align, Layout, RichText, ScrollArea, Ui};
use openvrx_assets::firmware::{exit_meaning, understand, Progress};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_ipc::tools::{FirmwareDevice, FirmwareStatus, FirmwareStep, ToolRequest, ToolResponse};

use super::device_tools::{unexpected, Ask};
use crate::app::{AppAction, RuntimeView};
use crate::pages::PageCtx;

/// How often the list is asked for while the window is open.
const EVERY: f64 = 5.0;
/// How long to wait after the runtime stopped, so that the device is free
/// (SteamVR waits as long for itself to pause).
const SETTLE: f64 = 3.0;
/// The longest the runtime may take to stop.
const STOP_TIMEOUT: f64 = 30.0;
/// SteamVR tries a failed part once more after this long.
const RETRY_AFTER: Duration = Duration::from_secs(3);

/// Where an update is.
enum Phase {
    /// The list.
    List,
    /// The user is asked to confirm.
    Confirm(FirmwareDevice),
    /// The runtime is stopping.
    Stopping { device: FirmwareDevice, since: f64, stopped_at: Option<f64> },
    /// SteamVR's updater runs.
    Updating { device: FirmwareDevice, run: Run },
    /// Done.  `restarts`: the runtime was asked to start again.
    Done { device: FirmwareDevice, outcome: Result<(), String>, lines: Vec<String>, restarts: bool },
}

/// The window's state.
pub struct Firmware {
    status: Option<FirmwareStatus>,
    error: Option<String>,
    looking: Ask,
    asked_at: Option<f64>,
    phase: Phase,
}

impl Default for Firmware {
    fn default() -> Self {
        Self { status: None, error: None, looking: Ask::default(), asked_at: None, phase: Phase::List }
    }
}

/// What the thread that runs the updater says.
#[derive(Debug, PartialEq)]
enum News {
    /// It starts a part (number, from 0).
    Step(usize),
    /// A line of output, or of OpenVRX about it.
    Line(String),
    /// It ended.
    Finished(Result<(), String>),
}

/// A running update.
struct Run {
    news: mpsc::Receiver<News>,
    step: usize,
    stage: String,
    lines: Vec<String>,
}

impl Run {
    /// Start the thread that runs every step.
    fn start(steps: Vec<FirmwareStep>, ctx: egui::Context) -> Result<Self, String> {
        let (tx, news) = mpsc::channel();
        std::thread::Builder::new()
            .name("firmware update".into())
            .spawn(move || {
                run_steps(&steps, &|news| {
                    let _ = tx.send(news);
                    ctx.request_repaint();
                })
            })
            .map_err(|error| format!("the update can't be started: {error}"))?;
        Ok(Self { news, step: 0, stage: "Starting".into(), lines: Vec::new() })
    }

    /// Take what the thread said; the outcome once it ended.
    fn take(&mut self) -> Option<Result<(), String>> {
        loop {
            match self.news.try_recv() {
                Ok(News::Step(step)) => self.step = step,
                Ok(News::Line(line)) => {
                    if let Some(Progress::Stage(stage)) = understand(&line) {
                        self.stage = stage;
                    }
                    self.lines.push(line);
                }
                Ok(News::Finished(outcome)) => return Some(outcome),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => return Some(Err("the update ended without saying how".into())),
            }
        }
    }
}

/// Run every step, one after the other, trying a failed one once more as
/// SteamVR does.  Stops at the first that fails.
fn run_steps(steps: &[FirmwareStep], tell: &dyn Fn(News)) {
    for (number, step) in steps.iter().enumerate() {
        tell(News::Step(number));
        tell(News::Line(format!("{}: {}", step.part, command_line(step))));
        let mut outcome = run_step(step, tell);
        if let Err(error) = &outcome {
            tell(News::Line(format!("{error}. Trying once more in {} seconds, as SteamVR does.", RETRY_AFTER.as_secs())));
            std::thread::sleep(RETRY_AFTER);
            outcome = run_step(step, tell);
        }
        if let Err(error) = outcome {
            tell(News::Finished(Err(format!("{}: {error}", step.part))));
            return;
        }
    }
    tell(News::Finished(Ok(())));
}

/// The whole command, as SteamVR's log writes it.
fn command_line(step: &FirmwareStep) -> String {
    std::iter::once(step.program.as_str()).chain(step.arguments.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
}

/// Run SteamVR's updater once, passing on every line it prints.
fn run_step(step: &FirmwareStep, tell: &dyn Fn(News)) -> Result<(), String> {
    let mut process = Process::new(&step.program);
    process.args(&step.arguments).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(folder) = std::path::Path::new(&step.program).parent().filter(|folder| folder.is_dir()) {
        process.current_dir(folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`
        const NO_WINDOW: u32 = 0x0800_0000;
        process.creation_flags(NO_WINDOW);
    }
    let mut child = process.spawn().map_err(|error| format!("SteamVR's updater can't be started: {error}"))?;
    let errors = child.stderr.take().map(|stderr| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || lines(stderr, &|line| drop(tx.send(line))));
        rx
    });
    let said_error = std::cell::RefCell::new(None);
    let take = |line: String| {
        if let Some(Progress::Error(error)) = understand(&line) {
            *said_error.borrow_mut() = Some(error);
        }
        tell(News::Line(line));
    };
    if let Some(stdout) = child.stdout.take() {
        lines(stdout, &take);
    }
    let status = child.wait().map_err(|error| format!("the updater can't be waited for: {error}"))?;
    if let Some(errors) = errors {
        for line in errors.iter() {
            take(line);
        }
    }
    let said_error = said_error.into_inner();
    match status.code() {
        Some(0) => match said_error {
            Some(error) => Err(error),
            None => Ok(()),
        },
        Some(code) => Err(match said_error {
            Some(error) => format!("{} ({error})", exit_meaning(code)),
            None => exit_meaning(code),
        }),
        None => Err("the updater was ended".into()),
    }
}

/// Read text and hand on each line; the updater ends lines with `\r`, `\n`
/// or both.
fn lines(mut from: impl Read, each: &dyn Fn(String)) {
    let each = |line: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(line).trim().to_owned();
        line.clear();
        if !text.is_empty() {
            each(text);
        }
    };
    let (mut buffer, mut line) = ([0u8; 512], Vec::new());
    loop {
        match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                for &byte in &buffer[..count] {
                    if byte == b'\n' || byte == b'\r' {
                        each(&mut line);
                    } else {
                        line.push(byte);
                    }
                }
            }
        }
    }
    each(&mut line);
}

impl Firmware {
    /// The window with devices in it, for pictures.
    #[cfg(all(test, windows))]
    pub fn showing(status: FirmwareStatus) -> Self {
        Self { status: Some(status), looking: Ask::unanswered(), ..Self::default() }
    }

    /// The window while the updater runs, and what makes it end.
    #[cfg(test)]
    pub fn updating() -> (Self, impl FnOnce()) {
        let (tx, news) = mpsc::channel();
        let run = Run { news, step: 0, stage: String::new(), lines: Vec::new() };
        let end = move || tx.send(News::Finished(Ok(()))).expect("the window listens");
        (Self { phase: Phase::Updating { device: FirmwareDevice::default(), run }, ..Self::default() }, end)
    }

    /// The window while the runtime stops, since `since`.
    #[cfg(test)]
    pub fn stopping(since: f64) -> Self {
        Self { phase: Phase::Stopping { device: FirmwareDevice::default(), since, stopped_at: None }, ..Self::default() }
    }

    /// An update is under way: neither the window nor OpenVRX may close, and
    /// the runtime may not start.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Stopping { .. } | Phase::Updating { .. })
    }

    fn poll(&mut self, ctx: &mut PageCtx<'_>, egui: &egui::Context) {
        if let Some(answer) = self.looking.answer() {
            match answer {
                Ok(Some(ToolResponse::Firmware { status })) => {
                    self.error = None;
                    self.status = Some(status);
                }
                Ok(other) => self.error = Some(unexpected(&other)),
                Err(error) => self.error = Some(error),
            }
        }
        let due = self.asked_at.is_none_or(|at| ctx.now - at >= EVERY);
        if matches!(self.phase, Phase::List) && ctx.model.connected() && due && !self.looking.busy() {
            self.looking.send(ctx.backend, ToolRequest::Firmware, ctx.now);
            self.asked_at = Some(ctx.now);
        }
        // Moving on.
        let phase = std::mem::replace(&mut self.phase, Phase::List);
        self.phase = match phase {
            Phase::Stopping { device, since, stopped_at } => match (ctx.view, stopped_at) {
                (RuntimeView::Stopped, None) => Phase::Stopping { device, since, stopped_at: Some(ctx.now) },
                (RuntimeView::Stopped, Some(at)) if ctx.now - at >= SETTLE => {
                    let steps = device.steps.clone();
                    match Run::start(steps, egui.clone()) {
                        Ok(run) => Phase::Updating { device, run },
                        Err(error) => self.finish(ctx, device, Err(error), Vec::new()),
                    }
                }
                (RuntimeView::Running | RuntimeView::Stopping, _) if ctx.now - since > STOP_TIMEOUT => {
                    self.finish(ctx, device, Err("the runtime didn't stop, so the update didn't start".into()), Vec::new())
                }
                (RuntimeView::Starting | RuntimeView::Running, Some(_)) => {
                    self.finish(ctx, device, Err("the runtime was started again before the update began".into()), Vec::new())
                }
                (_, stopped_at) => Phase::Stopping { device, since, stopped_at },
            },
            Phase::Updating { device, mut run } => match run.take() {
                Some(outcome) => {
                    let lines = std::mem::take(&mut run.lines);
                    self.finish(ctx, device, outcome, lines)
                }
                None => Phase::Updating { device, run },
            },
            other => other,
        };
    }

    /// The update ended: start the runtime again and say how it went.
    fn finish(&mut self, ctx: &mut PageCtx<'_>, device: FirmwareDevice, outcome: Result<(), String>, lines: Vec<String>) -> Phase {
        match &outcome {
            Ok(()) => tracing::info!(device = device.name, "firmware updated"),
            Err(error) => tracing::warn!(device = device.name, error, "the firmware update failed"),
        }
        let restarts = ctx.view == RuntimeView::Stopped;
        if restarts {
            ctx.actions.push(AppAction::StartRuntime);
        }
        self.status = None;
        self.asked_at = None;
        Phase::Done { device, outcome, lines, restarts }
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    let mut firmware = std::mem::take(&mut ctx.state.tools.firmware);
    firmware.poll(ctx, &ui.ctx().clone());
    egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| match &firmware.phase {
        Phase::List => list(ui, ctx, &mut firmware),
        Phase::Confirm(device) => {
            let device = device.clone();
            confirm(ui, ctx, &mut firmware, device);
        }
        Phase::Stopping { device, stopped_at, .. } => {
            let text = if stopped_at.is_some() { "Waiting for the device to be free…" } else { "Stopping the runtime…" };
            working(ui, device, text, 0, &[]);
        }
        Phase::Updating { device, run } => working(ui, device, &run.stage, run.step, &run.lines),
        Phase::Done { device, outcome, lines, restarts } => {
            if done(ui, device, outcome, lines, *restarts) {
                firmware.phase = Phase::List;
            }
        }
    });
    ctx.state.tools.firmware = firmware;
}

fn list(ui: &mut Ui, ctx: &mut PageCtx<'_>, firmware: &mut Firmware) {
    let p = palette();
    if crate::pages::runtime_required(ui, ctx, "which devices need an update") {
        return;
    }
    if let Some(error) = &firmware.error {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, error);
        ui.add_space(6.0);
    }
    let Some(status) = &firmware.status else {
        ui.horizontal(|ui| {
            widgets::spinner(ui, 16.0);
            ui.label(RichText::new("Looking at the devices…").color(p.text_dim));
        });
        return;
    };
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, problem);
        return;
    }
    if status.devices.is_empty() {
        widgets::empty_state(ui, icons::CHECK_CIRCLE, "Nothing to update", "No connected device reports firmware that SteamVR's updater knows.");
        return;
    }
    let mut chosen = None;
    ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
        for device in &status.devices {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&device.name).strong().color(p.text_strong));
                        ui.label(RichText::new(&device.serial).color(p.text_dim));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if device.can_update() {
                            if ui.add(Btn::primary("Update").icon(icons::DOWNLOAD_SIMPLE)).clicked() {
                                chosen = Some(device.clone());
                            }
                        } else if device.steps.is_empty() && device.problem.is_none() {
                            widgets::pill(ui, "Up to date", Tone::Ok);
                        }
                    });
                });
                for step in &device.steps {
                    ui.label(RichText::new(format!("{}: {} → {}", step.part, step.existing, step.required)).color(p.text));
                }
                if let Some(problem) = &device.problem {
                    ui.label(RichText::new(capital(problem)).color(p.text_dim));
                }
                if device.driver_says_update && device.steps.is_empty() {
                    ui.label(RichText::new("Its driver says an update is available.").color(p.text_dim));
                }
                if let Some(url) = &device.manual_url {
                    ui.hyperlink_to("How to update it by hand", url);
                }
                if !device.missing.is_empty() {
                    ui.label(RichText::new(format!("Missing from SteamVR: {}", device.missing.join(", "))).color(p.text_dim));
                }
            });
            ui.add_space(6.0);
        }
    });
    if let Some(steamvr) = &status.steamvr {
        ui.label(RichText::new(format!("Uses SteamVR's updater and firmware files in {steamvr}")).small().color(p.text_faint));
    }
    if let Some(device) = chosen {
        firmware.phase = Phase::Confirm(device);
    }
}

fn confirm(ui: &mut Ui, ctx: &mut PageCtx<'_>, firmware: &mut Firmware, device: FirmwareDevice) {
    let p = palette();
    ui.label(RichText::new(format!("Update {}", device.name)).font(font::semibold(16.0)).color(p.text_strong));
    ui.add_space(6.0);
    for step in &device.steps {
        ui.label(RichText::new(format!("{}: {} → {}", step.part, step.existing, step.required)).color(p.text));
    }
    ui.add_space(8.0);
    widgets::callout(
        ui,
        icons::INFO,
        Tone::Warn,
        "The runtime stops during the update, and games with it, so that SteamVR's updater can reach the device. \
         Connect the device to the PC with its USB cable and keep it connected until the update is done. \
         The runtime starts again afterwards.",
    );
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.add(Btn::primary("Stop runtime and update").icon(icons::DOWNLOAD_SIMPLE)).clicked() {
            tracing::info!(device = device.name, "a firmware update was started");
            ctx.actions.push(AppAction::StopRuntime);
            firmware.phase = Phase::Stopping { device: device.clone(), since: ctx.now, stopped_at: None };
        }
        if ui.add(Btn::secondary("Cancel")).clicked() {
            firmware.phase = Phase::List;
        }
    });
}

fn working(ui: &mut Ui, device: &FirmwareDevice, stage: &str, step: usize, lines: &[String]) {
    let p = palette();
    ui.label(RichText::new(format!("Updating {}", device.name)).font(font::semibold(16.0)).color(p.text_strong));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        widgets::spinner(ui, 16.0);
        let part = device.steps.get(step).map(|s| format!("{} ({} of {}): ", s.part, step + 1, device.steps.len())).unwrap_or_default();
        ui.label(RichText::new(format!("{part}{stage}")).color(p.text));
    });
    ui.add_space(4.0);
    ui.label(RichText::new("Don't unplug the device. The runtime is stopped meanwhile.").color(p.text_dim));
    ui.add_space(8.0);
    output(ui, lines);
}

/// The end; true when the user goes back to the list.
fn done(ui: &mut Ui, device: &FirmwareDevice, outcome: &Result<(), String>, lines: &[String], restarts: bool) -> bool {
    let p = palette();
    let then = if restarts { " The runtime is starting again." } else { "" };
    ui.label(RichText::new(device.name.as_str()).font(font::semibold(16.0)).color(p.text_strong));
    ui.add_space(6.0);
    match outcome {
        Ok(()) => widgets::callout(ui, icons::CHECK_CIRCLE, Tone::Ok, &format!("The firmware was updated.{then}")),
        Err(error) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("The update failed: {error}.{then}")),
    }
    ui.add_space(8.0);
    let back = ui.add(Btn::secondary("Back to the list")).clicked();
    ui.add_space(8.0);
    output(ui, lines);
    back
}

fn output(ui: &mut Ui, lines: &[String]) {
    let p = palette();
    if lines.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("What the updater said").small().color(p.text_dim));
        if ui.add(Btn::ghost("Copy").icon(icons::COPY).small()).clicked() {
            ui.ctx().copy_text(lines.join("\n"));
        }
    });
    widgets::card(ui, |ui| {
        ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).max_height(ui.available_height().max(120.0)).show(ui, |ui| {
            for line in lines {
                ui.label(RichText::new(line).font(font::mono(12.0)).color(p.text));
            }
        });
    });
}

/// A sentence starts with a capital.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str().trim_end_matches('.')),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn output_is_split_at_every_kind_of_line_end() {
        let got = Mutex::new(Vec::new());
        lines(&b"Searching...\r\nFound1 matching device\rSending data...\n\n..\nDone"[..], &|line| got.lock().unwrap().push(line));
        assert_eq!(got.into_inner().unwrap(), ["Searching...", "Found1 matching device", "Sending data...", "..", "Done"]);
    }

    #[test]
    fn a_sentence_gets_a_capital_and_one_full_stop() {
        assert_eq!(capital("its driver says so."), "Its driver says so.");
        assert_eq!(capital(""), "");
    }

    fn step(script: &str) -> FirmwareStep {
        let (program, first) = if cfg!(windows) {
            (std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()), "/C")
        } else {
            ("/bin/sh".into(), "-c")
        };
        FirmwareStep { part: "Main firmware".into(), program, arguments: vec![first.into(), script.into()], ..FirmwareStep::default() }
    }

    fn news_of(steps: &[FirmwareStep]) -> Vec<News> {
        let news = Mutex::new(Vec::new());
        run_steps(steps, &|one| news.lock().unwrap().push(one));
        news.into_inner().unwrap()
    }

    /// The updater is stood in for by `cmd` or `sh`, printing what SteamVR's log
    /// shows the updater print.
    #[test]
    fn a_step_that_works_is_run_once_and_its_lines_are_passed_on() {
        let news = news_of(&[step("echo Starting update...&& echo Successfully updated firmware.")]);
        assert_eq!(news.first(), Some(&News::Step(0)));
        assert!(news.contains(&News::Line("Successfully updated firmware.".into())), "{news:?}");
        assert_eq!(news.last(), Some(&News::Finished(Ok(()))));
        assert_eq!(news.iter().filter(|n| matches!(n, News::Step(_))).count(), 1);
    }

    #[test]
    fn a_failing_step_is_tried_once_more_and_stops_the_rest() {
        let failing = step("echo Error: update completed but device did not reconnect&& exit 22");
        let news = news_of(&[failing, step("echo never")]);
        let tries = news.iter().filter(|n| matches!(n, News::Line(line) if line.starts_with("Error:"))).count();
        assert_eq!(tries, 2, "{news:?}");
        assert!(!news.contains(&News::Line("never".into())));
        match news.last() {
            Some(News::Finished(Err(error))) => {
                assert!(error.starts_with("Main firmware: "), "{error}");
                assert!(error.contains("didn't come back") && error.contains("did not reconnect"), "{error}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_error_line_with_a_good_exit_is_still_an_error() {
        let news = news_of(&[step("echo Found0 matching devices")]);
        assert!(matches!(news.last(), Some(News::Finished(Err(error))) if error.contains("wasn't found")), "{news:?}");
    }

    #[test]
    fn a_missing_updater_is_said() {
        let missing = FirmwareStep { part: "Radio".into(), program: "Z:/no/such/updater.exe".into(), ..FirmwareStep::default() };
        let error = run_step(&missing, &|_| {}).unwrap_err();
        assert!(error.starts_with("SteamVR's updater can't be started"), "{error}");
    }
}
