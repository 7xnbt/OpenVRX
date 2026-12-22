//! System Report: the runtime's last support report, as it was written.

use std::path::Path;
use std::time::SystemTime;

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

use crate::app::AppAction;
use crate::model::{short_duration, Model};

/// Window state.
#[derive(Default)]
pub struct ReportWindow {
    /// The report's lines, or why it can't be read; none before the first one
    /// was made.
    report: Option<Result<Vec<String>, String>>,
    /// When the file with it was written.
    written: Option<SystemTime>,
    checked_at: Option<f64>,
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
                *self = ReportWindow { checked_at: self.checked_at, ..ReportWindow::default() };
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

    pub fn show(&mut self, ui: &mut Ui, model: &Model, now: f64, actions: &mut Vec<AppAction>) {
        let p = palette();
        let path = openvrx_core::logging::report_path();
        self.poll(&path, now);
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));

        egui::Frame::new().inner_margin(egui::Margin::same(16)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let label = if model.report_running { "Creating report…" } else { "Create report" };
                let create = ui.add_enabled(model.connected() && !model.report_running, Btn::primary(label).icon(icons::FILE_TEXT));
                if create.on_disabled_hover_text("The runtime writes the report, so it has to be running.").clicked() {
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
            if let Some(Err(e)) = &model.report {
                widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, &format!("The last report couldn't be written: {e}"));
            }
            match &self.report {
                None => {
                    widgets::empty_state(
                        ui,
                        icons::FILE_MAGNIFYING_GLASS,
                        "No report yet",
                        "A report lists this PC, how well each device is tracked, and driver errors. It stays on this PC until you share it.",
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

#[cfg(test)]
mod tests {
    use super::*;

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
