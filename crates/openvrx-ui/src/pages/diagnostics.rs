//! Diagnostics: the runtime log, the event stream, the IPC link and support
//! reports.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use egui::{vec2, Align, Color32, Layout, RichText, Ui};
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn, Series};
use openvrx_brand::{icons, metrics};

use super::PageCtx;
use crate::backend::Command;
use crate::model::{describe_event, short_duration};

const MAX_LINES: usize = 3000;
const TAIL_BYTES: u64 = 512 * 1024;

/// Diagnostics tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Log,
    Events,
    Connection,
}

/// Minimum log level shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    #[default]
    All,
    Warnings,
    Errors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LineLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// Incremental reader for the runtime's log file.
#[derive(Default)]
pub struct LogTail {
    path: Option<PathBuf>,
    offset: u64,
    partial: String,
    lines: std::collections::VecDeque<(LineLevel, String)>,
    error: Option<String>,
    last_poll: f64,
}

impl LogTail {
    fn poll(&mut self, path: &Path, now: f64) {
        if now - self.last_poll < 0.5 && self.path.as_deref() == Some(path) {
            return;
        }
        self.last_poll = now;
        if self.path.as_deref() != Some(path) {
            *self = LogTail { path: Some(path.to_path_buf()), last_poll: now, ..Default::default() };
        }
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                self.error = Some(format!("{}: {e}", path.display()));
                return;
            }
        };
        self.error = None;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // The log was truncated or rotated.
            self.offset = 0;
            self.partial.clear();
            self.lines.clear();
        }
        if len == self.offset {
            return;
        }
        let start = self.offset.max(len.saturating_sub(TAIL_BYTES));
        if start > self.offset {
            self.partial.clear();
        }
        let mut buf = Vec::with_capacity((len - start) as usize);
        if let Err(e) = file.seek(SeekFrom::Start(start)).and_then(|_| file.take(len - start).read_to_end(&mut buf)) {
            self.error = Some(format!("{}: {e}", path.display()));
            return;
        }
        self.offset = start + buf.len() as u64;
        let text = String::from_utf8_lossy(&buf);
        let mut text = std::mem::take(&mut self.partial) + &text;
        // Skip a partial first line when we started mid-file.
        if start > 0 && self.lines.is_empty() {
            if let Some(nl) = text.find('\n') {
                text.drain(..=nl);
            }
        }
        let complete = text.ends_with('\n');
        let mut parts: Vec<&str> = text.split('\n').collect();
        if !complete {
            self.partial = parts.pop().unwrap_or_default().to_owned();
        }
        for line in parts {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            self.lines.push_back((classify(line), line.to_owned()));
        }
        while self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
    }
}

fn classify(line: &str) -> LineLevel {
    // The level stands within the first characters.  `get` is `None` for a
    // shorter line and where the cut would split a character.
    let head = line.get(..48).unwrap_or(line);
    if head.contains("ERROR") {
        LineLevel::Error
    } else if head.contains("WARN") {
        LineLevel::Warn
    } else if head.contains("DEBUG") {
        LineLevel::Debug
    } else if head.contains("TRACE") {
        LineLevel::Trace
    } else {
        LineLevel::Info
    }
}

/// Diagnostics page state.
#[derive(Default)]
pub struct State {
    pub tab: Tab,
    pub filter: String,
    pub level: Level,
    pub follow: bool,
    pub tail: LogTail,
    initialised: bool,
}

pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let running = ctx.model.report_running;
    let r = ui.add_enabled(
        ctx.model.connected() && !running,
        Btn::secondary(if running { "Creating report…" } else { "Create report" }).icon(icons::FILE_ZIP),
    );
    if r.clicked() {
        ctx.send(Command::Report);
    }
    if let Some(Ok(path)) = &ctx.model.report {
        if ui.add(Btn::ghost("Show report").icon(icons::FOLDER_OPEN)).clicked() {
            ctx.show_in_explorer(Path::new(path));
        }
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    if !ctx.state.diagnostics.initialised {
        ctx.state.diagnostics.initialised = true;
        ctx.state.diagnostics.follow = true;
    }
    let tab = &mut ctx.state.diagnostics.tab;
    widgets::segmented(ui, "diag-tab", tab, &[(Tab::Log, "Runtime log"), (Tab::Events, "Events"), (Tab::Connection, "Connection")]);
    ui.add_space(12.0);
    let body_h = (height - 120.0).max(320.0);
    match ctx.state.diagnostics.tab {
        Tab::Log => log_tab(ui, ctx, body_h),
        Tab::Events => events_tab(ui, ctx, body_h),
        Tab::Connection => connection_tab(ui, ctx),
    }
}

fn log_path(ctx: &PageCtx<'_>) -> PathBuf {
    ctx.model
        .info
        .as_ref()
        .map(|i| PathBuf::from(&i.log_path))
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(openvrx_core::logging::daemon_log_path)
}

fn log_tab(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    let p = palette();
    let path = log_path(ctx);
    let now = ctx.now;
    let st = &mut ctx.state.diagnostics;
    st.tail.poll(&path, now);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));

    let mut show_file = false;
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            // From the right, so the filter gets the room left.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                show_file = widgets::icon_button(ui, icons::FOLDER_OPEN, "Show the log file").clicked();
                ui.add_space(4.0);
                widgets::toggle(ui, &mut st.follow);
                ui.label(RichText::new("Follow").color(p.text_dim));
                ui.add_space(8.0);
                widgets::segmented(ui, "log-level", &mut st.level, &[(Level::All, "All"), (Level::Warnings, "Warnings"), (Level::Errors, "Errors")]);
                ui.add_space(6.0);
                ui.add(widgets::text_field(&mut st.filter, format!("{}  Filter", icons::MAGNIFYING_GLASS)).desired_width(f32::INFINITY));
            });
        });
        ui.add_space(8.0);
        if let Some(err) = &st.tail.error {
            widgets::callout(ui, icons::WARNING, Tone::Warn, &format!("The runtime log isn't readable yet ({err})."));
            return;
        }
        let needle = st.filter.trim().to_lowercase();
        let min = match st.level {
            Level::All => LineLevel::Trace,
            Level::Warnings => LineLevel::Warn,
            Level::Errors => LineLevel::Error,
        };
        let lines: Vec<&(LineLevel, String)> =
            st.tail.lines.iter().filter(|(lvl, l)| *lvl >= min && (needle.is_empty() || l.to_lowercase().contains(&needle))).collect();
        egui::Frame::new().fill(p.well).corner_radius(metrics::corner(10)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            let row_h = font::grown(18.0);
            egui::ScrollArea::both()
                .id_salt("log-scroll")
                .max_height(height - 70.0)
                .min_scrolled_height(height - 70.0)
                .auto_shrink([false, false])
                .stick_to_bottom(st.follow)
                .show_rows(ui, row_h, lines.len(), |ui, range| {
                    for (lvl, line) in &lines[range] {
                        let color = level_color(*lvl);
                        ui.add(egui::Label::new(RichText::new(line).font(font::mono(12.5)).color(color)).extend());
                    }
                });
        });
        ui.label(
            RichText::new(format!("{} of {} lines · {}", lines.len(), st.tail.lines.len(), path.display()))
                .font(font::regular(12.0))
                .color(p.text_faint),
        );
    });
    if show_file {
        ctx.show_in_explorer(&path);
    }
}

fn level_color(lvl: LineLevel) -> Color32 {
    let p = palette();
    match lvl {
        LineLevel::Error => p.bad,
        LineLevel::Warn => p.warn,
        LineLevel::Info => p.text,
        LineLevel::Debug | LineLevel::Trace => p.text_faint,
    }
}

fn events_tab(ui: &mut Ui, ctx: &mut PageCtx<'_>, height: f32) {
    let p = palette();
    widgets::card(ui, |ui| {
        let n = ctx.model.events.len();
        widgets::card_header(ui, icons::LIST_BULLETS, "Event stream", Some(&format!("{n} events since this window connected")), |_| {});
        ui.add_space(8.0);
        if n == 0 {
            ui.label(RichText::new("No events yet.").color(p.text_dim));
            return;
        }
        egui::ScrollArea::vertical().id_salt("events").max_height(height - 60.0).auto_shrink([false, true]).show(ui, |ui| {
            for e in ctx.model.events.iter().rev() {
                let (icon, tone, text) = describe_event(ctx.model, &e.event);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        vec2(font::grown(64.0), font::grown(18.0)),
                        egui::Label::new(RichText::new(short_duration(e.at.elapsed().as_secs_f32())).font(font::mono(12.0)).color(p.text_faint)),
                    );
                    widgets::line_icon(ui, icon, 15.0, p.tone(tone));
                    ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
                });
            }
        });
    });
}

fn connection_tab(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    super::two_columns(
        ui,
        0.5,
        ctx,
        |ui, ctx| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::PLUGS_CONNECTED, "IPC link", Some("This app and the runtime"), |_| {});
                ui.add_space(10.0);
                let (state, tone) = match &ctx.model.conn {
                    crate::backend::Conn::Connected => ("Connected".to_owned(), Tone::Ok),
                    crate::backend::Conn::Connecting => ("Connecting".to_owned(), Tone::Info),
                    crate::backend::Conn::Down(why) => (format!("Down: {why}"), Tone::Neutral),
                };
                widgets::status_pill(ui, &state, tone, tone == Tone::Ok);
                ui.add_space(8.0);
                let rtt: Vec<f32> = ctx.model.rtt_ms.iter().copied().collect();
                let top = rtt.iter().copied().fold(1.0f32, f32::max) * 1.2;
                let last = rtt.last().copied();
                ui.horizontal(|ui| {
                    widgets::stat(ui, "Round trip", &last.map(|v| format!("{v:.2}")).unwrap_or("—".into()), "ms", p.text_strong);
                    ui.add_space(24.0);
                    let avg = (!rtt.is_empty()).then(|| rtt.iter().sum::<f32>() / rtt.len() as f32);
                    widgets::stat(ui, "Average", &avg.map(|v| format!("{v:.2}")).unwrap_or("—".into()), "ms", p.text_strong);
                });
                ui.add_space(6.0);
                widgets::plot(ui, &[Series { values: &rtt, color: p.accent }], (0.0, top), vec2(ui.available_width(), 110.0), " ms");
                if let Some(info) = &ctx.model.info {
                    ui.add_space(8.0);
                    widgets::kv(ui, "Endpoint", RichText::new(&info.endpoint).font(font::mono(12.5)));
                }
            });
        },
        |ui, ctx| {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::INFO, "Runtime", None, |_| {});
                ui.add_space(8.0);
                let mut show = None;
                match &ctx.model.info {
                    None => {
                        ui.label(RichText::new("Start the runtime to see its details.").color(p.text_dim));
                    }
                    Some(info) => {
                        widgets::kv(ui, "Build", info.build_id.as_str());
                        if let Some(secs) = ctx.model.uptime_secs() {
                            widgets::kv(ui, "Running for", short_duration(secs));
                        }
                        widgets::kv(ui, "Process id", info.pid.to_string());
                        widgets::kv(ui, "Host", info.host.as_str());
                        widgets::kv(ui, "Runtime loop", format!("{:.0} Hz", info.housekeeping_hz));
                        ui.add_space(6.0);
                        for (label, path) in [
                            ("Runtime folder", info.runtime_dir.as_str()),
                            ("Configuration", info.config_path.as_str()),
                            ("Room setup", info.room_setup_path.as_str()),
                            ("Log", info.log_path.as_str()),
                        ] {
                            ui.horizontal(|ui| {
                                // The button comes first, so a long path is cut off before it.
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if widgets::icon_button(ui, icons::FOLDER_OPEN, "Show in Explorer").clicked() {
                                        show = Some(PathBuf::from(path));
                                    }
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        ui.label(RichText::new(label).color(p.text_dim));
                                        ui.add(egui::Label::new(RichText::new(path).font(font::mono(12.0)).color(p.text)).truncate());
                                    });
                                });
                            });
                        }
                    }
                }
                if let Some(path) = show {
                    ctx.show_in_explorer(&path);
                }
            });
            widgets::card(ui, |ui| {
                widgets::card_header(
                    ui,
                    icons::FILE_ZIP,
                    "Support report",
                    Some("This PC, each device's tracking quality and driver errors in one file"),
                    |_| {},
                );
                ui.add_space(8.0);
                match &ctx.model.report {
                    None if ctx.model.report_running => {
                        widgets::spinner(ui, 20.0);
                    }
                    None => {
                        ui.label(RichText::new("Create one from the button at the top of this page when reporting a problem.").color(p.text_dim));
                    }
                    Some(Ok(path)) => {
                        ui.label(RichText::new("Last report").color(p.text_dim));
                        ui.add(egui::Label::new(RichText::new(path).font(font::mono(12.0)).color(p.text)).truncate());
                    }
                    Some(Err(e)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, e),
                }
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_in_any_language_are_classified() {
        assert_eq!(classify("2026-12-15T07:02:16.485395Z  WARN openvrxd: slow"), LineLevel::Warn);
        assert_eq!(classify("2026-12-15T07:02:16.485395Z ERROR openvrxd: gone"), LineLevel::Error);
        assert_eq!(classify("short"), LineLevel::Info);
        // Accented letters take two bytes, so in one of these the 48th byte is
        // in the middle of a letter.
        for lead in 0..4 {
            let line = format!("{}{}", "x".repeat(lead), "è".repeat(40));
            assert_eq!(classify(&line), LineLevel::Info);
        }
    }
}
