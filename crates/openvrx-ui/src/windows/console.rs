//! Debug Commands: the runtime's commands as a searchable list, with a box
//! to type them in and their output below.
//!
//! The box does both jobs: what is typed filters the list, and Enter runs
//! it.  Arrow keys browse the history and Tab completes a name.

use egui::{pos2, vec2, Align, Align2, Key, Layout, RichText, Sense, Stroke, Ui};
use openvrx_brand::theme::{font, palette};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};
use openvrx_ipc::console::{ConsoleCommand, COMMANDS};

use crate::app::AppAction;
use crate::model::{ConsoleKind, Model};

/// Height of the command box and of each command in the list.
const ROW: f32 = 35.0;
/// Space between two commands.
const GAP: f32 = 9.0;
/// Space around the window's content.
const MARGIN: f32 = 12.0;

/// Window state.
#[derive(Default)]
pub struct ConsoleWindow {
    input: String,
    history: Vec<String>,
    cursor: Option<usize>,
    focused: bool,
}

impl ConsoleWindow {
    pub fn show(&mut self, ui: &mut Ui, model: &Model, actions: &mut Vec<AppAction>) {
        egui::Frame::new().inner_margin(MARGIN).show(ui, |ui| {
            let mut run = self.command_box(ui, model, actions);
            ui.add_space(GAP);

            let left = ui.available_height();
            // A little under half the window for the output, as long as the
            // list keeps a few rows.
            let output = (left * 0.42).clamp(120.0, (left - 3.0 * (ROW + GAP)).max(120.0));
            let mut fill = None;
            ui.allocate_ui(vec2(ui.available_width(), left - output - GAP), |ui| {
                egui::ScrollArea::vertical().id_salt("commands").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = GAP;
                    let found: Vec<&ConsoleCommand> = COMMANDS.iter().filter(|c| self.lists(c)).collect();
                    if found.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new("No command matches.").color(palette().text_dim));
                    }
                    for command in found {
                        if command_row(ui, command, model.connected()).clicked() {
                            if command.args.is_empty() {
                                run = Some(command.name.to_owned());
                            } else {
                                fill = Some(format!("{} ", command.name));
                            }
                        }
                    }
                });
            });
            if let Some(text) = fill {
                self.input = text;
                self.focused = false;
            }
            output_panel(ui, model, actions);

            if let Some(line) = run {
                self.run(line, actions);
            }
        });
    }

    /// Whether a command belongs in the list: every one that fits what is
    /// typed, and the one whose arguments are being typed.
    fn lists(&self, command: &ConsoleCommand) -> bool {
        match self.input.split_once(' ') {
            Some((word, _)) if COMMANDS.iter().any(|c| c.name == word) => command.name == word,
            _ => command.matches(&self.input),
        }
    }

    /// The box at the top.  Returns a line to run.
    fn command_box(&mut self, ui: &mut Ui, model: &Model, actions: &mut Vec<AppAction>) -> Option<String> {
        let p = palette();
        let mut line = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = font::grown(ROW);
            let edit = widgets::text_field(&mut self.input, "Search or type a command")
                .min_size(vec2(0.0, font::grown(ROW)))
                .desired_width(ui.available_width() - font::grown(64.0) - ui.spacing().item_spacing.x - 20.0)
                .text_color(p.text_strong);
            // Arrows and Tab are the box's own here: taken before it sees them.
            let (up, down, tab) = ui.input_mut(|i| {
                let mut take = |key| i.consume_key(egui::Modifiers::NONE, key);
                (take(Key::ArrowUp), take(Key::ArrowDown), take(Key::Tab))
            });
            let response = ui.add(edit);
            if !std::mem::replace(&mut self.focused, true) {
                response.request_focus();
                move_cursor_to_end(ui, &response, &self.input);
            }
            if up || down {
                self.browse(up);
                response.request_focus();
                move_cursor_to_end(ui, &response, &self.input);
            }
            if tab {
                if let Some(note) = self.complete() {
                    actions.push(AppAction::ConsoleInfo(note));
                }
                response.request_focus();
                move_cursor_to_end(ui, &response, &self.input);
            }
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ready = model.connected() && !self.input.trim().is_empty();
            let button = ui.add_enabled(ready, Btn::primary("Run").min_width(font::grown(64.0)));
            if !model.connected() {
                button.on_disabled_hover_text("The runtime isn't running.");
            } else if (button.clicked() || enter) && ready {
                line = Some(self.input.trim().to_owned());
            }
            if enter {
                response.request_focus();
            }
        });
        line
    }

    fn run(&mut self, line: String, actions: &mut Vec<AppAction>) {
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        self.cursor = None;
        self.input.clear();
        actions.push(AppAction::Console(line));
    }

    /// Put an older or newer line of the history into the box.
    fn browse(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        self.cursor = match (self.cursor, older) {
            (None, true) => Some(last),
            (None, false) => return,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i < last => Some(i + 1),
            (Some(_), false) => None,
        };
        self.input = self.cursor.map(|i| self.history[i].clone()).unwrap_or_default();
    }

    /// Complete the command's name.  Returns the candidates when there are
    /// several.
    fn complete(&mut self) -> Option<String> {
        let word = self.input.trim_start();
        if word.contains(' ') {
            return None;
        }
        let names: Vec<&str> = COMMANDS.iter().map(|c| c.name).filter(|n| n.starts_with(word)).collect();
        match names.as_slice() {
            [] => None,
            [one] => {
                self.input = format!("{one} ");
                None
            }
            many => Some(many.join("  ")),
        }
    }
}

fn move_cursor_to_end(ui: &Ui, response: &egui::Response, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
        let end = egui::text::CCursor::new(text.chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), response.id);
    }
}

/// One command: its name, what it does, and its arguments as a chip.
fn command_row(ui: &mut Ui, command: &ConsoleCommand, enabled: bool) -> egui::Response {
    let p = palette();
    let size = vec2(ui.available_width(), font::grown(ROW));
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let hovered = enabled && (response.hovered() || response.has_focus());
        let (fill, edge) = if hovered { (p.accent_soft, p.accent) } else { (p.surface, p.stroke) };
        ui.painter().rect(rect, metrics::corner(8), fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        let ink = if enabled { p.text_strong } else { p.text_faint };
        let name = ui.painter().text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, command.name, font::semibold(13.5), ink);
        let mut right = rect.right() - 10.0;
        if !command.args.is_empty() {
            let max = rect.width() * 0.42;
            let args = widgets::elided(ui, command.args, font::mono(11.5), p.text_dim, max - 14.0);
            let chip = egui::Rect::from_min_max(
                pos2(right - args.size().x - 14.0, rect.center().y - font::grown(10.0)),
                pos2(right, rect.center().y + font::grown(10.0)),
            );
            ui.painter().rect_filled(chip, metrics::corner(6), p.surface_top);
            ui.painter().galley(chip.center() - args.size() * 0.5, args, p.text_dim);
            right = chip.left() - 10.0;
        }
        let left = name.right() + 12.0;
        if right - left > 24.0 {
            let help = widgets::elided(ui, command.help, font::regular(12.5), p.text_dim, right - left);
            ui.painter().galley(pos2(left, rect.center().y - help.size().y * 0.5), help, p.text_dim);
        }
    }
    let usage = if command.args.is_empty() { command.name.to_owned() } else { format!("{} {}", command.name, command.args) };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, command.name));
    response.on_hover_text(format!("{usage}\n{}", command.help))
}

/// What the commands printed.
fn output_panel(ui: &mut Ui, model: &Model, actions: &mut Vec<AppAction>) {
    let p = palette();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Output").font(font::semibold(14.0)).color(p.text_strong));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let some = !model.console.is_empty();
            if ui.add_enabled(some, Btn::ghost("Clear").icon(icons::TRASH).small()).clicked() {
                actions.push(AppAction::ClearConsole);
            }
            if ui.add_enabled(some, Btn::ghost("Copy").icon(icons::COPY).small()).clicked() {
                let text: Vec<String> = model.console.iter().map(|l| format!("{}{}", prompt(l.kind), l.text)).collect();
                ui.ctx().copy_text(text.join("\n"));
            }
        });
    });
    egui::Frame::new().fill(p.well).corner_radius(metrics::corner(8)).inner_margin(10).show(ui, |ui| {
        let size = ui.available_size();
        ui.set_min_size(size);
        // Output keeps its columns: long lines scroll sideways.
        egui::ScrollArea::both().id_salt("output").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if model.console.is_empty() {
                let hint = if model.connected() { "What a command prints appears here." } else { "The runtime isn't running." };
                ui.label(RichText::new(hint).color(p.text_faint));
            }
            for line in &model.console {
                let color = match line.kind {
                    ConsoleKind::Input => p.accent_text,
                    ConsoleKind::Output => p.text,
                    ConsoleKind::Error => p.bad,
                    ConsoleKind::Info => p.text_faint,
                };
                ui.add(egui::Label::new(RichText::new(format!("{}{}", prompt(line.kind), line.text)).font(font::mono(12.5)).color(color)).extend());
            }
            if model.console_pending > 0 {
                ui.label(RichText::new("…").font(font::mono(12.5)).color(p.text_faint));
            }
        });
    });
}

fn prompt(kind: ConsoleKind) -> &'static str {
    if kind == ConsoleKind::Input {
        "> "
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(input: &str) -> Vec<&'static str> {
        let window = ConsoleWindow { input: input.into(), ..Default::default() };
        COMMANDS.iter().filter(|c| window.lists(c)).map(|c| c.name).collect()
    }

    #[test]
    fn typing_filters_the_list() {
        assert_eq!(listed("").len(), COMMANDS.len());
        assert!(listed("dev").contains(&"devices"));
        assert!(listed("seated").contains(&"recenter"));
        // Once arguments are typed, the command they belong to stays.
        assert_eq!(listed("config get compositor"), ["config"]);
    }

    #[test]
    fn history_goes_back_and_forth() {
        let mut window = ConsoleWindow::default();
        let mut actions = Vec::new();
        for line in ["status", "devices", "devices"] {
            window.run(line.into(), &mut actions);
        }
        assert_eq!(window.history, ["status", "devices"]);
        assert_eq!(actions.len(), 3);
        window.browse(false);
        assert_eq!(window.input, "");
        window.browse(true);
        assert_eq!(window.input, "devices");
        window.browse(true);
        window.browse(true);
        assert_eq!(window.input, "status");
        window.browse(false);
        window.browse(false);
        assert_eq!(window.input, "");
    }

    #[test]
    fn tab_completes_names() {
        let mut window = ConsoleWindow { input: "resc".into(), ..Default::default() };
        assert_eq!(window.complete(), None);
        assert_eq!(window.input, "rescan ");
        window.input = "device".into();
        assert_eq!(window.complete().as_deref(), Some("devices  device"));
        assert_eq!(window.input, "device");
    }
}
