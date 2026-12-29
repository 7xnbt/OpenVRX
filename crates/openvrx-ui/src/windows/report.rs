//! System Report: the last problem report, as it was written, and making a new
//! one.  That works without the runtime, too: the logs of one that crashed are
//! what a report is for.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_diagnostics::bundle::{bundle_path, write_bundle};
use openvrx_diagnostics::clean::Names;

use crate::app::AppAction;
use crate::model::{short_duration, Model};

/// Where problems are reported.
const PROBLEMS_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");
/// How long the runtime may take to write its part, in seconds.
const LONGEST_WAIT: f64 = 10.0;

/// A report that is being made.
struct Job {
    /// Show its folder when it is done.
    reveal: bool,
    stage: Stage,
}

enum Stage {
    /// The runtime writes its part, since then.
    Asked(f64),
    /// The file is being put together.
    Writing(Receiver<Result<PathBuf, String>>),
}

/// Window state.
#[derive(Default)]
pub struct ReportWindow {
    /// The report's lines, or why it can't be read; none before the first one
    /// was made.
    report: Option<Result<Vec<String>, String>>,
    /// When the file with it was written.
    written: Option<SystemTime>,
    checked_at: Option<f64>,
    job: Option<Job>,
}

impl ReportWindow {
    /// Read the report again when it was replaced.  Looks once a second.
    fn poll(&mut self, path: &Path, now: f64) {
        if self.checked_at.is_some_and(|at| now - at < 1.0) {
            return;
        }
        self.checked_at = Some(now);
        let written = match std::fs::metadata(path).and_then(|m| m.modified()) {
            Ok(written) => written,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (self.report, self.written) = (None, None);
                return;
            }
            Err(e) => {
                self.written = None;
                self.report = Some(Err(e.to_string()));
                return;
            }
        };
        if self.written != Some(written) {
            self.written = Some(written);
            self.report = Some(std::fs::read_to_string(path).map(|text| text.lines().map(str::to_owned).collect()).map_err(|e| e.to_string()));
        }
    }

    /// Begin to make a report.  Returns whether the runtime, if there is one,
    /// is to be asked for its part; not while a report is being made already.
    pub fn begin(&mut self, reveal: bool, connected: bool, now: f64) -> bool {
        if let Some(job) = &mut self.job {
            job.reveal |= reveal;
            return false;
        }
        // Without a runtime there is nothing to wait for.
        let since = if connected { now } else { f64::NEG_INFINITY };
        self.job = Some(Job { reveal, stage: Stage::Asked(since) });
        true
    }

    /// Go on with the report that is being made.  Returns the file if its
    /// folder is to be shown, or why there is none.
    pub fn step(&mut self, ctx: &egui::Context, model: &Model, failure: Option<&str>, now: f64) -> Option<Result<PathBuf, String>> {
        self.step_in(openvrx_core::logging::runtime_dir(), ctx, model, failure, now)
    }

    fn step_in(&mut self, home: PathBuf, ctx: &egui::Context, model: &Model, failure: Option<&str>, now: f64) -> Option<Result<PathBuf, String>> {
        let job = self.job.as_mut()?;
        match &job.stage {
            Stage::Asked(since) => {
                if model.connected() && model.report.is_none() && now - since < LONGEST_WAIT {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return None;
                }
                let mut names = Names::of_this_pc();
                names.serials = model.devices.iter().map(|device| device.descriptor.serial.clone()).collect();
                let notes = notes(model, failure);
                let (sender, written) = mpsc::channel();
                let ctx = ctx.clone();
                // Reading and cleaning the logs takes longer than a frame.
                std::thread::spawn(move || {
                    // Fails when the app ends.
                    let _ = sender.send(write_bundle(&home, &names, &notes).map_err(|e| e.to_string()));
                    ctx.request_repaint();
                });
                job.stage = Stage::Writing(written);
                None
            }
            Stage::Writing(written) => {
                let result = match written.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return None,
                    Err(TryRecvError::Disconnected) => Err("OpenVRX made a mistake while it put the report together.".to_owned()),
                };
                let reveal = job.reveal;
                self.job = None;
                // It is read at the next look.
                self.checked_at = None;
                if let Err(error) = &result {
                    tracing::error!(%error, "the problem report couldn't be written");
                }
                (reveal || result.is_err()).then_some(result)
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, model: &Model, now: f64, actions: &mut Vec<AppAction>) {
        let p = palette();
        let path = bundle_path(&openvrx_core::logging::runtime_dir());
        self.poll(&path, now);
        ui.ctx().request_repaint_after(Duration::from_secs(1));

        egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let label = if self.job.is_some() { "Creating report…" } else { "Create report" };
                if ui.add_enabled(self.job.is_none(), Btn::primary(label).icon(icons::FILE_TEXT)).clicked() {
                    actions.push(AppAction::Report { reveal: false });
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let Some(Ok(lines)) = &self.report else { return };
                    if ui.add(Btn::secondary("Show in folder").icon(icons::FOLDER_OPEN)).clicked() {
                        actions.push(AppAction::ShowFile(path.clone()));
                    }
                    if ui.add(Btn::secondary("Copy").icon(icons::COPY)).clicked() {
                        ui.ctx().copy_text(lines.join("\n"));
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let text = "Names and serial numbers that OpenVRX recognizes are replaced. Look through the report before you share it. Nothing is sent.";
                ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
                ui.hyperlink_to(RichText::new("Open the page for problems").font(font::regular(12.5)), PROBLEMS_PAGE)
                    .on_hover_text(format!("{PROBLEMS_PAGE}, in your browser"));
            });
            ui.add_space(4.0);
            if let Some(Err(e)) = &model.report {
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Warn, &format!("The runtime couldn't write its part of the report: {e}"));
            }
            match &self.report {
                None => {
                    widgets::empty_state(
                        ui,
                        icons::FILE_MAGNIFYING_GLASS,
                        "No report yet",
                        "A report has OpenVRX's logs, how well each device is tracked, and driver errors. It stays on this PC until you share it.",
                    );
                }
                Some(Err(e)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("Couldn't read {}: {e}", path.display())),
                Some(Ok(lines)) => {
                    let age = self.written.and_then(|at| at.elapsed().ok()).map_or(0.0, |age| age.as_secs_f32());
                    ui.label(RichText::new(format!("Written {} ago", short_duration(age))).font(font::regular(12.0)).color(p.text_dim));
                    egui::Frame::new().fill(p.well).corner_radius(metrics::corner(10)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, font::grown(18.0), lines.len(), |ui, range| {
                            for line in &lines[range] {
                                ui.add(egui::Label::new(RichText::new(line).font(font::mono(12.0)).color(p.text)).extend().selectable(true));
                            }
                        });
                    });
                }
            }
        });
    }
}

/// What the app knows about the runtime, for the beginning of a report.
fn notes(model: &Model, failure: Option<&str>) -> String {
    let mut lines = vec![if model.connected() { "The runtime is running." } else { "The app isn't connected to a runtime." }.to_owned()];
    lines.extend(failure.map(|text| format!("Last failure: {text}")));
    match &model.report {
        Some(Err(error)) => lines.push(format!("The runtime couldn't write its part of the report, which may be an old one: {error}")),
        None if model.connected() => lines.push("The runtime didn't write its part of the report in time, which may be an old one.".to_owned()),
        _ => {}
    }
    if let Some(info) = &model.info {
        if !model.connected() {
            lines.push("What follows is what the runtime said last.".to_owned());
        }
        lines.extend(info.problems.iter().map(|problem| format!("Problem: {problem}")));
        for driver in info.native_drivers.iter().filter(|driver| driver.loaded || driver.selected) {
            let state = if driver.loaded { "runs" } else { driver.error.as_deref().unwrap_or("doesn't run") };
            lines.push(format!("Driver {}: {state}", driver.name));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Conn;

    /// Go on until the report is done, and return what comes of it.
    fn finish(window: &mut ReportWindow, home: &Path, model: &Model, now: f64) -> Option<Result<PathBuf, String>> {
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while window.job.is_some() {
            assert!(start.elapsed() < Duration::from_secs(20));
            if let Some(done) = window.step_in(home.to_owned(), &ctx, model, Some("It crashed"), now) {
                return Some(done);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn a_report_is_made_without_a_runtime() {
        let home = std::env::temp_dir().join(format!("openvrx-problem-{}", std::process::id()));
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::write(home.join("logs/openvrxd.crash.txt"), "what happened, by LHR-00000001\n").unwrap();
        let mut window = ReportWindow::default();
        assert!(window.begin(true, false, 5.0));
        assert!(!window.begin(false, false, 5.0), "one at a time");
        let path = finish(&mut window, &home, &Model::default(), 5.0).unwrap().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for expected in ["The app isn't connected to a runtime.", "Last failure: It crashed", "what happened, by <device 1>"] {
            assert!(text.contains(expected), "{text}");
        }

        // Nobody asked for the folder this time.
        assert!(window.begin(false, false, 6.0));
        assert_eq!(finish(&mut window, &home, &Model::default(), 6.0), None);
        std::fs::remove_dir_all(&home).unwrap();
        // The folder can't be made where a file is.
        std::fs::write(&home, "").unwrap();
        assert!(window.begin(false, false, 7.0));
        assert!(finish(&mut window, &home, &Model::default(), 7.0).unwrap().is_err());
        std::fs::remove_file(&home).unwrap();
    }

    #[test]
    fn a_report_waits_for_the_runtimes_part_but_not_forever() {
        let ctx = egui::Context::default();
        let mut model = Model::default();
        model.conn = Conn::Connected;
        let mut window = ReportWindow::default();
        let home = std::env::temp_dir().join(format!("openvrx-waits-{}", std::process::id()));
        let waits = |window: &ReportWindow| matches!(window.job, Some(Job { stage: Stage::Asked(_), .. }));
        window.begin(false, true, 1.0);
        assert!(window.step_in(home.clone(), &ctx, &model, None, 2.0).is_none() && waits(&window));
        model.report = Some(Ok(String::new()));
        window.step_in(home.clone(), &ctx, &model, None, 2.1);
        assert!(!waits(&window));
        assert_eq!(finish(&mut window, &home, &model, 2.1), None);

        model.report = None;
        window.begin(false, true, 3.0);
        window.step_in(home.clone(), &ctx, &model, None, 3.0 + LONGEST_WAIT);
        assert!(!waits(&window));
        assert_eq!(finish(&mut window, &home, &model, 20.0), None);
        assert!(std::fs::read_to_string(bundle_path(&home)).unwrap().contains("didn't write its part"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_report_is_read_again_when_it_is_replaced() {
        let dir = std::env::temp_dir().join(format!("openvrx-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("report.json");
        let lines = |w: &ReportWindow| w.report.clone().map(|r| r.unwrap().join("|"));

        let mut window = ReportWindow::default();
        window.poll(&path, 0.0);
        assert_eq!(window.report, None);
        std::fs::write(&path, "{\n}\n").unwrap();
        // Not before a second has passed.
        window.poll(&path, 0.5);
        assert_eq!(window.report, None);
        window.poll(&path, 1.0);
        assert_eq!(lines(&window).as_deref(), Some("{|}"));

        std::fs::write(&path, "new").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        window.poll(&path, 2.0);
        assert_eq!(lines(&window).as_deref(), Some("new"));

        std::fs::remove_dir_all(&dir).unwrap();
        window.poll(&path, 3.0);
        assert_eq!(window.report, None);
    }
}
