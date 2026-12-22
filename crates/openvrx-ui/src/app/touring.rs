//! Doing what the screenshot tour asks for.

use super::{App, AppAction};
use crate::tour::TourRequest;

impl App {
    pub(super) fn apply_tour(&mut self, ctx: &egui::Context, request: TourRequest, now: f64) {
        match request {
            TourRequest::CloseAll => {
                self.open.clear();
                self.menus.close(now);
            }
            TourRequest::Open(kind) => self.open_window(kind),
            TourRequest::Settings(page) => {
                self.prefs.advanced = true;
                self.navigate(page, now - 1.0);
            }
            TourRequest::Menu(kind, sub) => {
                self.menus.open(kind, self.status.menu_anchor(ctx, kind));
                if let Some(sub) = sub {
                    self.menus.open_sub(sub);
                }
            }
            TourRequest::CloseMenu => self.menus.close(now),
            TourRequest::Skin(skin) => self.prefs.skin = *skin,
            TourRequest::Mode(mode) => {
                self.prefs.choose_mode(mode);
                self.apply_theme(ctx, now);
            }
            TourRequest::StatusGraph(on) => self.prefs.status_graph = on,
            TourRequest::SelectDevice(id) => self.state.devices.selected = id,
            TourRequest::Console(line) => self.handle(ctx, vec![AppAction::Console(line)], now),
            TourRequest::VrMode(mode) => self.vrview.mode = mode,
            TourRequest::Notify(n) => self.show_notice(n, now),
            TourRequest::TrackingAdvanced(on) => self.state.tracking.advanced = on,
            TourRequest::DeveloperTab(tab) => self.state.diagnostics.tab = tab,
            TourRequest::Personalize(section, search) => {
                self.state.personalize.go(section);
                self.state.personalize.search(search);
                self.settings.scroll_to = Some(0.0);
            }
            TourRequest::FirstApplication => {
                let first = self.model.live.library().first().map(|a| a.key.clone());
                self.state.apps.open = first;
                self.settings.scroll_to = Some(0.0);
            }
            TourRequest::Scroll(down) => self.settings.scroll_to = Some(down),
            TourRequest::VrSource(source) => self.vrview.source = source,
            TourRequest::Timing(view, details) => (self.perf.view, self.perf.details) = (view, details),
            TourRequest::Theme(name) => {
                if let Some(theme) = crate::themes::built_in(&self.prefs.skin).iter().find(|theme| theme.name == name) {
                    theme.apply(&mut self.prefs);
                    self.apply_theme(ctx, now);
                }
            }
        }
    }
}
