//! What the program around the app wants to tell the user.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use openvrx_brand::theme::Tone;

use crate::model::Notice;

/// Messages for the user, shown as notifications of the app.  Clones share
/// them; any thread may add one.
#[derive(Debug, Clone, Default)]
pub struct Announcements(Arc<Mutex<Waiting>>);

#[derive(Default)]
struct Waiting {
    notices: Vec<Notice>,
    /// Shows them, once there is an app.
    window: Option<egui::Context>,
}

impl std::fmt::Debug for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waiting").field("notices", &self.notices).finish_non_exhaustive()
    }
}

impl Announcements {
    /// Tell the user something they should know, with a warning's color.
    pub fn warn(&self, title: impl Into<String>, text: impl Into<String>) {
        let window = {
            let mut waiting = self.waiting();
            waiting.notices.push(Notice::new(Tone::Warn, title, text));
            waiting.window.clone()
        };
        if let Some(window) = window {
            window.request_repaint();
        }
    }

    /// The app whose windows show them.
    pub(crate) fn show_in(&self, window: egui::Context) {
        self.waiting().window = Some(window);
    }

    /// Those that weren't shown yet.
    pub(crate) fn take(&self) -> Vec<Notice> {
        std::mem::take(&mut self.waiting().notices)
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_waits_for_the_app_and_is_shown_once() {
        let announcements = Announcements::default();
        announcements.clone().warn("SteamVR was closed", "It can't run now.");
        let titles: Vec<String> = announcements.take().into_iter().map(|notice| notice.title).collect();
        assert_eq!(titles, ["SteamVR was closed"]);
        assert!(announcements.take().is_empty());
    }
}
