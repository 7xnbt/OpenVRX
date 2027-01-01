//! Which of the user's clicks are heard, and as what.
//!
//! Heard is what the user does now and then and what changes something
//! beyond the place that was clicked: the dock's buttons, switches, starting
//! something, the dashboard coming and going, and that something didn't
//! work.  Everything that is done many times in a row stays silent, and so
//! does what happens by itself.  [`Click::cue`] is the whole list.

use std::time::{Duration, Instant};

use openvrx_audio::cues::{Cue, CuePlayer};
use openvrx_config::AudioConfig;

use crate::easel::Panel;
use crate::state::{Action, Page, SetupStep, SoundChange};

/// The least time between the beginnings of two sounds.
const GAP: Duration = Duration::from_millis(80);
/// The setting of the sounds' volume, as its [`Edit`](crate::state::Edit)
/// is called.
pub const VOLUME: &str = "dashboard-volume";

/// What came of a click on a panel.
#[derive(Debug, Clone)]
pub struct Click {
    /// Where it was.
    pub panel: Panel,
    /// What a switch was switched to, if it was one.
    pub switched: Option<bool>,
    /// What it asks for.
    pub actions: Vec<Action>,
}

fn switch(on: bool) -> Cue {
    if on {
        Cue::On
    } else {
        Cue::Off
    }
}

impl Click {
    /// How it sounds: as the first of its actions that is heard at all.
    pub fn cue(&self) -> Option<Cue> {
        // Every switch is one, whatever it is good for.
        self.switched.map(switch).or_else(|| self.actions.iter().find_map(|action| self.cue_of(action)))
    }

    fn cue_of(&self, action: &Action) -> Option<Cue> {
        match action {
            Action::Launch(_) => Some(Cue::Start),

            // The list of sections is gone through one by one.
            Action::Show(Page::Settings(_)) if self.panel == Panel::Main => None,
            Action::Show(_) | Action::Back => Some(Cue::Page),

            Action::ShowCamera(shown) => Some(switch(*shown)),
            Action::Sound(SoundChange::Mute(_, muted)) => Some(switch(!muted)),

            // Buttons of the dock and its menus, and of questions.
            Action::Toggle(..) | Action::SwitchMenu(_) | Action::Recenter => Some(Cue::Press),
            Action::Quit(_) | Action::AskToEnd(_) | Action::End(_) | Action::Shutdown | Action::CancelLaunch(_) => Some(Cue::Press),
            // The desktop goes somewhere else, or the keyboard comes or goes.
            Action::DesktopView(_) | Action::BringDesktop | Action::Keyboard(_) | Action::DesktopKeyboard(_) => Some(Cue::Press),
            // Sliders of the room setup, its steps of 1 cm, and choices.
            Action::SetUpRoom(SetupStep::Size(_) | SetupStep::Radius(_) | SetupStep::MoveFloor(_)) => None,
            Action::SetUpRoom(SetupStep::Choose(_) | SetupStep::Use(_)) => None,
            // The room is changed now and then, often without looking at the
            // panel.
            Action::MeasureFloor(_) | Action::ConfirmFloor | Action::SetUpRoom(_) => Some(Cue::Press),
            Action::CenterRoom | Action::TurnFront | Action::FitRoom | Action::RestoreRoom => Some(Cue::Press),

            // The strip below the desktop has buttons only, and no sliders.
            Action::Configure(_) if self.panel == Panel::Strip => Some(Cue::Press),
            // Sliders, and one of several choices.
            Action::Configure(_) | Action::Sound(SoundChange::Level(..)) | Action::Order(_) => None,
            // Typing.
            Action::Key(_) | Action::Search(_) | Action::ClearSearch => None,
            // Done to the desktop, one after the other.
            Action::Hotkey(_) | Action::NextClick(_) | Action::Zoom(_) | Action::Monitor(_) => None,
            // Entries of lists.
            Action::Favorite(_) | Action::Identify(_) | Action::TurnOff(_) | Action::HeadsetTracker(_) | Action::ClosePage(_) => None,
            // The dashboard is heard when it has closed, and what else goes
            // away has been seen.
            Action::Close | Action::CloseMenu | Action::DismissProblem | Action::DismissNotice => None,
        }
    }
}

fn is_heard(audio: &AudioConfig) -> bool {
    audio.dashboard_sounds && audio.dashboard_volume > 0.0
}

/// Has sounds played, one at a time.
pub struct Cues {
    player: Box<dyn CuePlayer>,
    /// The dashboard is open, as far as the user has heard.
    open: bool,
    /// The player was told that sounds may come.
    ready: bool,
    /// The dashboard is about to close by itself for what was started, which
    /// was heard.
    makes_way: bool,
    /// When the last sound begins.
    last: Option<Instant>,
    /// What didn't work, and was heard.
    problem: Option<String>,
    /// The volume was changed by a hand that still holds the slider.
    volume_changed: bool,
}

impl Cues {
    /// Have them played by a player.
    pub fn new(player: Box<dyn CuePlayer>) -> Self {
        Self { player, open: false, ready: false, makes_way: false, last: None, problem: None, volume_changed: false }
    }

    /// Whether the dashboard is open.  To be called all the time.
    pub fn dashboard(&mut self, open: bool, audio: &AudioConfig, now: Instant) {
        let ready = open && is_heard(audio);
        let changed = ready != std::mem::replace(&mut self.ready, ready);
        // The sound device is there before the first sound, and isn't given
        // back before the last one.
        if changed && ready {
            self.player.stay_ready(true);
        }
        if open != std::mem::replace(&mut self.open, open) {
            let makes_way = std::mem::take(&mut self.makes_way);
            let cue = if open { Some(Cue::Open) } else { (!makes_way).then_some(Cue::Close) };
            self.play(cue, audio, now);
        }
        if changed && !ready {
            self.player.stay_ready(false);
        }
    }

    /// The dashboard closes next because what the user started is there.
    pub fn make_way(&mut self) {
        self.makes_way = true;
    }

    /// What doesn't work at the moment.  It is heard when it is new.
    pub fn problem(&mut self, problem: Option<&str>, audio: &AudioConfig, now: Instant) {
        if self.problem.as_deref() == problem {
            return;
        }
        self.problem = problem.map(str::to_owned);
        if problem.is_some() {
            self.play(Some(Cue::Trouble), audio, now);
        }
    }

    /// Remember that the sounds' volume is being changed.
    pub fn changed_by(&mut self, action: &Action) {
        self.volume_changed |= matches!(action, Action::Configure(edit) if edit.name == VOLUME);
    }

    /// Let the user hear the new volume once it is let go of.
    pub fn let_go(&mut self, held: bool, audio: &AudioConfig, now: Instant) {
        if !held && std::mem::take(&mut self.volume_changed) {
            self.play(Some(Cue::Press), audio, now);
        }
    }

    /// Play a sound, unless it is too close to the one before.  Only that
    /// something didn't work is always heard, a little later if need be.
    pub fn play(&mut self, cue: Option<Cue>, audio: &AudioConfig, now: Instant) {
        let Some(cue) = cue.filter(|_| is_heard(audio)) else { return };
        let after = self.last.map_or(Duration::ZERO, |last| (last + GAP).saturating_duration_since(now));
        if after.is_zero() || cue == Cue::Trouble {
            self.last = Some(now + after);
            self.player.play(cue, audio.dashboard_volume, after);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use openvrx_config::RuntimeConfig;

    use super::*;
    use crate::state::{Direction, Edit, Popover, Section};

    fn cue(panel: Panel, actions: Vec<Action>) -> Option<Cue> {
        Click { panel, switched: None, actions }.cue()
    }

    fn setting(name: &str) -> Action {
        Action::Configure(Edit::new(name, |_: &mut RuntimeConfig| {}))
    }

    #[test]
    fn the_dock_is_heard() {
        let at = egui::Pos2::ZERO;
        for panel in [Panel::Bar, Panel::Rail] {
            assert_eq!(cue(panel, vec![Action::Show(Page::Library)]), Some(Cue::Page));
            assert_eq!(cue(panel, vec![Action::Show(Page::Settings(Section::Sound))]), Some(Cue::Page));
            assert_eq!(cue(panel, vec![Action::Show(Page::Desktop), Action::Monitor(1)]), Some(Cue::Page), "one sound for one click");
            assert_eq!(cue(panel, vec![Action::Toggle(Popover::Menu, at)]), Some(Cue::Press));
            assert_eq!(cue(panel, vec![Action::Recenter]), Some(Cue::Press));
            assert_eq!(cue(panel, vec![Action::ShowCamera(true)]), Some(Cue::On));
            assert_eq!(cue(panel, vec![Action::ShowCamera(false)]), Some(Cue::Off));
        }
        assert_eq!(cue(Panel::Popover, vec![Action::Quit(3), Action::CloseMenu]), Some(Cue::Press));
        assert_eq!(cue(Panel::Main, vec![Action::Launch("game".into())]), Some(Cue::Start));
        assert_eq!(cue(Panel::Main, vec![Action::Back]), Some(Cue::Page));
        assert_eq!(cue(Panel::Main, vec![Action::SetUpRoom(SetupStep::Next)]), Some(Cue::Press));
        assert_eq!(cue(Panel::Strip, vec![setting("detached-follow")]), Some(Cue::Press));
    }

    #[test]
    fn switches_go_up_and_down() {
        for (on, heard) in [(true, Cue::On), (false, Cue::Off)] {
            let click = Click { panel: Panel::Main, switched: Some(on), actions: vec![setting("haptics")] };
            assert_eq!(click.cue(), Some(heard));
            let mute = Action::Sound(SoundChange::Mute(Direction::Input, !on));
            assert_eq!(cue(Panel::Popover, vec![mute]), Some(heard));
        }
    }

    #[test]
    fn what_is_done_many_times_is_silent() {
        let silent = [
            setting("brightness"),
            setting("colors"),
            Action::Sound(SoundChange::Level(Direction::Output, 0.5)),
            Action::Key(crate::desktop::keymap::Key::Space),
            Action::Zoom(2.0),
            Action::NextClick(crate::state::Click::Right),
            Action::Monitor(1),
            Action::Favorite("game".into()),
            Action::Search(true),
            Action::Show(Page::Settings(Section::Video)),
            Action::DismissProblem,
            Action::SetUpRoom(SetupStep::Radius(1.0)),
            Action::SetUpRoom(SetupStep::Size(glam::Vec2::ONE)),
            Action::SetUpRoom(SetupStep::MoveFloor(0.01)),
            Action::SetUpRoom(SetupStep::Use(openvrx_room_setup::Method::Size)),
            Action::SetUpRoom(SetupStep::Choose(openvrx_room_setup::SpaceKind::Stationary)),
            // The dashboard is heard when it has closed.
            Action::Close,
        ];
        for action in silent {
            assert_eq!(cue(Panel::Main, vec![action.clone()]), None, "{action:?}");
        }
        assert_eq!(cue(Panel::Bar, Vec::new()), None);
    }

    #[derive(Clone, Default)]
    struct Heard(Arc<Mutex<Vec<(Cue, u64)>>>, Arc<Mutex<Vec<(bool, usize)>>>);

    impl CuePlayer for Heard {
        fn play(&mut self, cue: Cue, volume: f32, after: Duration) {
            assert_eq!(volume, AudioConfig::default().dashboard_volume);
            self.0.lock().unwrap().push((cue, after.as_millis() as u64));
        }

        fn stay_ready(&mut self, ready: bool) {
            // And how many sounds came before.
            self.1.lock().unwrap().push((ready, self.0.lock().unwrap().len()));
        }
    }

    impl Heard {
        fn taken(&self) -> Vec<(Cue, u64)> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    fn bench() -> (Cues, Heard, AudioConfig, impl Fn(u64) -> Instant) {
        let (heard, start) = (Heard::default(), Instant::now());
        (Cues::new(Box::new(heard.clone())), heard, AudioConfig::default(), move |ms| start + Duration::from_millis(ms))
    }

    #[test]
    fn two_sounds_are_never_closer_than_the_gap() {
        let (mut cues, heard, audio, at) = bench();
        for ms in [0, 10, 79, 80, 159, 161] {
            cues.play(Some(Cue::Press), &audio, at(ms));
        }
        assert_eq!(heard.taken().len(), 3, "at 0, 80 and 161");
        cues.problem(Some("it is broken"), &audio, at(171));
        assert_eq!(heard.taken(), [(Cue::Trouble, 70)], "it waits");
        cues.play(Some(Cue::Press), &audio, at(300));
        assert!(heard.taken().is_empty(), "the gap counts from where that begins");
        cues.play(Some(Cue::Press), &audio, at(321));
        assert_eq!(heard.taken(), [(Cue::Press, 0)]);
    }

    #[test]
    fn a_problem_is_heard_once_and_not_when_it_goes() {
        let (mut cues, heard, audio, at) = bench();
        cues.problem(None, &audio, at(0));
        for ms in [100, 200, 300] {
            cues.problem(Some("no"), &audio, at(ms));
        }
        cues.problem(None, &audio, at(400));
        assert_eq!(heard.taken(), [(Cue::Trouble, 0)]);
        cues.problem(Some("no"), &audio, at(500));
        assert_eq!(heard.taken(), [(Cue::Trouble, 0)]);
        // A click that leads to it has one sound, not two.
        cues.problem(Some("another"), &audio, at(600));
        cues.play(Some(Cue::Press), &audio, at(600));
        assert_eq!(heard.taken(), [(Cue::Trouble, 0)]);
    }

    #[test]
    fn the_dashboard_is_heard_when_it_opens_and_closes() {
        let (mut cues, heard, audio, at) = bench();
        for (ms, open) in [(0, false), (20, true), (40, true), (1000, false), (1020, false)] {
            cues.dashboard(open, &audio, at(ms));
        }
        assert_eq!(heard.taken(), [(Cue::Open, 0), (Cue::Close, 0)]);
        assert_eq!(*heard.1.lock().unwrap(), [(true, 0), (false, 2)], "the sound device is there from the first to the last");
        // What was started takes its place.
        cues.dashboard(true, &audio, at(2000));
        cues.play(Some(Cue::Start), &audio, at(3000));
        cues.make_way();
        cues.dashboard(false, &audio, at(9000));
        assert_eq!(heard.taken(), [(Cue::Open, 0), (Cue::Start, 0)]);
        // Unless the user closes it before that is there.
        cues.dashboard(true, &audio, at(12_000));
        cues.play(Some(Cue::Start), &audio, at(13_000));
        cues.dashboard(false, &audio, at(14_000));
        assert_eq!(heard.taken(), [(Cue::Open, 0), (Cue::Start, 0), (Cue::Close, 0)]);
    }

    #[test]
    fn switched_off_nothing_is_heard_or_kept_open() {
        let (mut cues, heard, mut audio, at) = bench();
        audio.dashboard_sounds = false;
        cues.dashboard(true, &audio, at(0));
        cues.play(Some(Cue::Press), &audio, at(100));
        cues.problem(Some("no"), &audio, at(200));
        assert!(heard.taken().is_empty() && heard.1.lock().unwrap().is_empty());
        audio.dashboard_sounds = true;
        cues.dashboard(true, &audio, at(300));
        cues.play(Some(Cue::On), &audio, at(300));
        assert_eq!(heard.taken(), [(Cue::On, 0)], "the switch itself is the sample");
        assert_eq!(*heard.1.lock().unwrap(), [(true, 0)]);
        audio.dashboard_volume = 0.0;
        cues.dashboard(true, &audio, at(500));
        cues.play(Some(Cue::Press), &audio, at(500));
        assert!(heard.taken().is_empty());
        assert_eq!(heard.1.lock().unwrap().last(), Some(&(false, 0)), "at no volume neither");
    }

    #[test]
    fn a_new_volume_is_heard_when_the_slider_is_let_go_of() {
        let (mut cues, heard, audio, at) = bench();
        cues.changed_by(&setting("brightness"));
        cues.let_go(false, &audio, at(0));
        for ms in [100, 200, 300] {
            cues.changed_by(&setting(VOLUME));
            cues.let_go(true, &audio, at(ms));
        }
        assert!(heard.taken().is_empty());
        cues.let_go(false, &audio, at(400));
        cues.let_go(false, &audio, at(500));
        assert_eq!(heard.taken(), [(Cue::Press, 0)]);
    }
}
