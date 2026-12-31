//! Doing what the user wants.

use std::time::Instant;

use openvrx_config::RuntimeConfig;
use openvrx_ipc::session::AppRequest;
use openvrx_room_setup::{RoomSetup, TOO_CLOSE_TO_CENTER};

use super::{typing, App};
use crate::desktop::InputEvent;
use crate::placement::heading_of;
use crate::state::{Action, DesktopView, Direction, Edit, Page, Popover, SoundChange, Starting};
use crate::worker::Order;

/// Pages that are remembered to go back to.
const BACK: usize = 20;

impl App {
    /// Carry out what a button asks for.
    pub(super) fn act(&mut self, action: Action) {
        self.view.dirty = true;
        match action {
            Action::Show(page) => self.show_page(page),
            Action::Back => {
                // Pages of programs that have ended are skipped.
                while let Some(page) = self.state.back.pop() {
                    let there = match page {
                        Page::Playing => self.has_game(),
                        Page::Other(overlay) => self.state.others.iter().any(|p| p.overlay == overlay),
                        _ => true,
                    };
                    if there && page != self.state.page {
                        self.show_page(page);
                        // The one it came from isn't one to go back to.
                        self.state.back.pop();
                        break;
                    }
                }
            }
            Action::Search(open) => self.switch_search(open),
            Action::ClearSearch => {
                self.state.search.clear();
                if let Some(typing) = self.state.keyboard.as_mut().filter(|_| self.typing == typing::For::Search) {
                    typing.text.clear();
                }
            }
            Action::Toggle(popover, at) => {
                self.state.popover = if self.state.popover == Some(popover) { None } else { Some(popover) };
                self.view.popover_at = at;
            }
            Action::SwitchMenu(popover) => self.state.popover = Some(popover),
            Action::CloseMenu => self.state.popover = None,
            Action::Close => self.close(),
            Action::Launch(key) => self.launch(key),
            Action::CancelLaunch(key) => self.worker.order(Order::CancelLaunch(key)),
            Action::Favorite(key) => self.switch_favorite(key),
            Action::Order(order) => self.choose_order(order),
            Action::Quit(session) => self.worker.order(Order::Quit(session)),
            Action::AskToEnd(pid) => self.state.ending = pid,
            Action::End(pid) => {
                // Only what the user was asked about.
                if self.state.ending.take() == Some(pid) {
                    self.worker.order(Order::EndApplication(pid));
                }
            }
            Action::Shutdown => self.worker.order(Order::Shutdown),
            Action::Recenter => self.recenter(),
            Action::Configure(edit) => self.configure(edit),
            Action::Monitor(monitor) => {
                self.release_mouse();
                self.source.stop();
                self.pc.center();
                let desktop = &mut self.state.desktop;
                (desktop.selected, desktop.shown, desktop.problem) = (monitor, false, None);
            }
            Action::Zoom(zoom) => {
                self.pc.center_on_pointer();
                self.state.desktop.zoom = zoom;
            }
            Action::DesktopView(view) => {
                self.move_desktop(view);
                // It is on that page, and nowhere to be seen on another one.
                if view == DesktopView::Panel && self.view.open {
                    self.show_page(Page::Desktop);
                }
            }
            Action::BringDesktop => self.bring_desktop(),
            Action::NextClick(click) => {
                // Nothing that is held down stays so for ever.
                self.release_mouse();
                self.state.desktop.click = click;
            }
            Action::Hotkey(hotkey) => {
                self.refresh_layout();
                let strokes: Vec<InputEvent> = hotkey.strokes(&self.state.keys.layout).into_iter().map(InputEvent::Key).collect();
                self.send_input(&strokes);
            }
            Action::Keyboard(open) => self.switch_keyboard(open),
            Action::DesktopKeyboard(open) => self.switch_desktop_keyboard(open),
            Action::Key(key) => self.press(key),
            Action::Sound(change) => self.change_sound(change),
            Action::Identify(device) => self.worker.order(Order::Identify(device)),
            Action::TurnOff(device) => self.worker.order(Order::TurnOff(device)),
            Action::ShowCamera(visible) => self.worker.order(Order::ShowCamera(visible)),
            Action::HeadsetTracker(request) => self.worker.order(Order::HeadsetTracker(request)),
            Action::MeasureFloor(start) => self.measure_floor(start),
            Action::ConfirmFloor => self.confirm_floor(),
            Action::SetUpRoom(step) => self.set_up_room(step),
            Action::TurnFront => {
                let Some(head) = self.view.head else {
                    self.state.problem = Some("The headset isn't tracked at the moment, so nobody knows where you look.".into());
                    return;
                };
                self.change_room(|room| room.turn_front(heading_of(&head)));
            }
            Action::FitRoom => self.change_room(|room| {
                room.fit_play_area();
            }),
            Action::CenterRoom => {
                let Some(head) = self.view.head else {
                    self.state.problem = Some("The headset isn't tracked at the moment, so nobody knows where you are.".into());
                    return;
                };
                let mut centered = true;
                self.change_room(|room| centered = room.center_on(head.translation(), heading_of(&head)));
                if !centered {
                    self.state.problem = Some(TOO_CLOSE_TO_CENTER.into());
                }
            }
            Action::RestoreRoom => {
                if let Some(old) = self.state.room.undo.take() {
                    self.set_room(old);
                }
            }
            Action::DismissProblem => self.state.problem = None,
            Action::DismissNotice => {
                if let Some(notice) = self.state.notice.take() {
                    self.notices.dismiss(notice.id);
                }
            }
            Action::ClosePage(overlay) => self.close_page(overlay),
        }
    }

    /// Show a page.  The keyboard belongs to the old one.
    pub(super) fn show_page(&mut self, page: Page) {
        self.state.popover = None;
        self.state.ending = None;
        self.page_asked = !self.view.open;
        if self.state.page == page {
            // The way home leads to the whole library again.
            if page == Page::Library && !self.state.search.is_empty() {
                if self.typing == typing::For::Search {
                    self.close_keyboard(false);
                }
                self.state.search.clear();
                self.view.dirty = true;
            }
            return;
        }
        if matches!(self.typing, typing::For::Desktop | typing::For::Page(_) | typing::For::Search) {
            self.close_keyboard(false);
        }
        if page == Page::Desktop {
            self.state.desktop.monitors = self.source.monitors();
            let last = self.state.desktop.monitors.len().saturating_sub(1);
            self.state.desktop.selected = self.state.desktop.selected.min(last);
            self.state.desktop.problem = None;
            self.pc.center();
        }
        self.stop_room_work();
        let before = std::mem::replace(&mut self.state.page, page);
        self.state.back.push(before);
        if self.state.back.len() > BACK {
            self.state.back.remove(0);
        }
        self.view.dirty = true;
    }

    /// Close the dashboard.  The runtime tells when it is.
    pub(super) fn close(&mut self) {
        self.tell(AppRequest::ShowDashboard { visible: false, page: None });
    }

    fn launch(&mut self, key: String) {
        if self.typing == typing::For::Search {
            self.close_keyboard(false);
        }
        let name = self.name_of(&key);
        self.state.problem = None;
        self.state.starting = Some(Starting { key: key.clone(), name, since: Instant::now() });
        self.worker.order(Order::Launch(key));
    }

    /// Put the seated origin and the dashboard where the user is.
    fn recenter(&mut self) {
        if let Err(error) = self.link.reset_seated_origin() {
            self.state.problem = Some(format!("The view can't be recentered: {error}."));
            return;
        }
        (self.view.stand, self.view.moved) = (None, (0.0, 0.0));
        self.let_go_of_screen();
        self.place_screen_again();
        self.state.popover = None;
    }

    /// Change the settings.  They count here at once, and the worker saves
    /// them.
    pub(super) fn configure(&mut self, edit: Edit) {
        self.change_config(|config| edit.apply(config));
        self.edit += 1;
        self.edits.retain(|(_, e)| e.name != edit.name);
        self.edits.push((self.edit, edit.clone()));
        self.worker.order(Order::Configure(self.edit, edit));
    }

    /// Change what is shown of the settings.
    pub(super) fn change_config(&mut self, change: impl FnOnce(&mut RuntimeConfig)) {
        let side = self.state.config.dashboard.layout.rail_side;
        change(&mut self.state.config);
        let moved = self.state.config.dashboard.layout.rail_side != side;
        if moved && matches!(self.state.popover, Some(Popover::Menu | Popover::Sure)) {
            // The button it belongs to is somewhere else now.
            self.state.popover = None;
        }
    }

    fn change_sound(&mut self, change: SoundChange) {
        let (SoundChange::Level(direction, _) | SoundChange::Mute(direction, _)) = change;
        let endpoint = match direction {
            Direction::Output => &mut self.state.sound.output,
            Direction::Input => &mut self.state.sound.input,
        };
        if let Some(endpoint) = endpoint {
            match change {
                SoundChange::Level(_, level) => endpoint.level = level,
                SoundChange::Mute(_, muted) => endpoint.muted = muted,
            }
        }
        self.changed_sound = Some(Instant::now());
        self.worker.order(Order::Sound(change));
    }

    fn set_room(&mut self, room: RoomSetup) {
        self.worker.order(Order::Room(Box::new(room.clone())));
        self.changed_room = Some(Instant::now());
        self.state.room.setup = Some(room);
        self.view.dirty = true;
    }

    /// Change the room so that it can be undone.
    pub(super) fn change_room(&mut self, change: impl FnOnce(&mut RoomSetup)) {
        let Some(old) = self.state.room.setup.clone() else {
            self.state.problem = Some("The room hasn't been read yet. Try again in a moment.".into());
            return;
        };
        let mut room = old.clone();
        change(&mut room);
        if room != old {
            self.state.room.undo = Some(old);
            self.set_room(room);
        }
    }
}
