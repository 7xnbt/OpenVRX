//! What the runtime says about hardware, the picture in the headset and
//! applications, and what that means for the user.

mod frames;
mod headset;

use std::collections::VecDeque;

use openvrx_core::hardware::HardwareReport;
use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::protocol::CameraStatus;
use openvrx_ipc::status::{ApplicationEntry, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::switching::WaitingStart;

pub use self::frames::{FrameSummary, Spread, Verdict};
pub use self::headset::{headset_troubles, is_unused, panel_text, Fix, Trouble};

/// Display refreshes kept for the performance graph: half a minute at 120 Hz.
pub const FRAMES_LEN: usize = 3600;

/// News about one of these.
#[derive(Debug, Clone)]
pub enum LiveUpdate {
    /// What is plugged in, or why the runtime can't tell.
    Hardware(Result<HardwareReport, String>),
    /// How the compositor is doing.
    Compositor(CompositorStatus),
    /// The programs that have a session, and what waits until one of them is
    /// gone.
    Sessions(Vec<SessionSummary>, Option<WaitingStart>),
    /// The VR applications on this PC, or why the runtime can't tell.
    Applications(Result<Vec<ApplicationEntry>, String>),
    /// New display refreshes.
    Frames(Vec<RefreshTiming>),
    /// How the headset's camera is, or why the runtime can't tell.
    Camera(Result<CameraStatus, String>),
}

/// What is known about them; nothing while the runtime isn't there.
#[derive(Debug, Default)]
pub struct Live {
    pub hardware: Option<Result<HardwareReport, String>>,
    pub compositor: Option<CompositorStatus>,
    pub sessions: Vec<SessionSummary>,
    /// A game that starts once the one before it is gone.
    pub waiting: Option<WaitingStart>,
    pub applications: Option<Result<Vec<ApplicationEntry>, String>>,
    pub frames: VecDeque<RefreshTiming>,
    /// The headset's camera.
    pub camera: Option<Result<CameraStatus, String>>,
    /// The dashboard is open.
    pub dashboard: bool,
}

impl Live {
    /// Take in news.
    pub fn apply(&mut self, update: LiveUpdate) {
        match update {
            LiveUpdate::Hardware(report) => self.hardware = Some(report),
            LiveUpdate::Compositor(status) => self.compositor = Some(status),
            LiveUpdate::Sessions(sessions, waiting) => (self.sessions, self.waiting) = (sessions, waiting),
            LiveUpdate::Applications(applications) => self.applications = Some(applications),
            LiveUpdate::Camera(camera) => self.camera = Some(camera),
            LiveUpdate::Frames(new) => {
                // A compositor that was started again numbers from 0 again.
                if let (Some(last), Some(first)) = (self.frames.back(), new.first()) {
                    if first.seq <= last.seq {
                        self.frames.clear();
                    }
                }
                self.frames.extend(new);
                let extra = self.frames.len().saturating_sub(FRAMES_LEN);
                self.frames.drain(..extra);
            }
        }
    }

    /// The library, when there is one.
    pub fn library(&self) -> &[ApplicationEntry] {
        match &self.applications {
            Some(Ok(applications)) => applications,
            _ => &[],
        }
    }

    /// Whether frames go to the headset, or to what stands in for it.
    pub fn presenting(&self) -> bool {
        self.compositor.as_ref().is_some_and(|c| c.presenting)
    }

    /// Whether there are pictures for the VR View: the compositor draws them
    /// for it also when they go nowhere else, and when they can't go to the
    /// headset.  Without a headset it has no size to draw them in.
    pub fn drawing(&self) -> bool {
        self.compositor.as_ref().is_some_and(|c| c.presenting || c.render_size != [0, 0])
    }

    /// The program that draws the world.  Only one at a time has the user's
    /// attention; that one comes first.
    pub fn scene(&self) -> Option<&SessionSummary> {
        let rank = |state| match state {
            SessionState::Focused => 4,
            SessionState::Visible => 3,
            SessionState::Ready => 2,
            SessionState::Idle => 1,
            SessionState::Stopping => 0,
        };
        self.sessions.iter().filter(|s| s.kind == AppKind::Scene).max_by_key(|s| rank(s.state))
    }

    /// The name an application is known by: the library's, or else its key.
    pub fn name_of<'a>(&'a self, key: &'a str) -> &'a str {
        let listed = self.library().iter().find(|a| a.key == key).map(|a| a.name.as_str());
        let running = self.sessions.iter().find(|s| s.app_key == key).map(|s| s.name.as_str());
        listed.or(running).filter(|name| !name.is_empty()).unwrap_or(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::session::AppApi;

    fn refresh(seq: u64) -> RefreshTiming {
        RefreshTiming { seq, ..RefreshTiming::default() }
    }

    fn session(number: u32, kind: AppKind, state: SessionState) -> SessionSummary {
        SessionSummary {
            session: number,
            api: AppApi::OpenVr,
            kind,
            name: format!("Program {number}"),
            app_key: format!("test.program{number}"),
            pid: 4000 + number,
            state,
            fps: 90.0,
            render_size: [0, 0],
        }
    }

    #[test]
    fn refreshes_are_kept_for_half_a_minute_and_start_over_with_the_compositor() {
        let mut live = Live::default();
        live.apply(LiveUpdate::Frames((0..3000).map(refresh).collect()));
        live.apply(LiveUpdate::Frames((3000..5000).map(refresh).collect()));
        assert_eq!(live.frames.len(), FRAMES_LEN);
        assert_eq!(live.frames.back().map(|f| f.seq), Some(4999));
        live.apply(LiveUpdate::Frames(vec![refresh(0), refresh(1)]));
        assert_eq!(live.frames.len(), 2, "numbers that start again belong to another compositor");
    }

    #[test]
    fn the_scene_the_user_is_in_comes_first() {
        let mut live = Live::default();
        assert!(live.scene().is_none());
        live.apply(LiveUpdate::Sessions(vec![
            session(1, AppKind::Scene, SessionState::Visible),
            session(2, AppKind::Scene, SessionState::Focused),
            session(3, AppKind::Overlay, SessionState::Focused),
            session(4, AppKind::Scene, SessionState::Stopping),
        ], None));
        assert_eq!(live.scene().map(|s| s.session), Some(2));
        assert_eq!(live.name_of("test.program3"), "Program 3");
        assert_eq!(live.name_of("steam.app.1"), "steam.app.1", "without a name the key has to do");
    }

    #[test]
    fn the_vr_view_has_pictures_also_when_the_headset_cant_show_them() {
        let drawing = |presenting, problem: Option<&str>, render_size| {
            let mut live = Live::default();
            live.apply(LiveUpdate::Compositor(CompositorStatus { presenting, problem: problem.map(str::to_owned), render_size, ..Default::default() }));
            live.drawing()
        };
        assert!(drawing(true, None, [1080, 1200]) && drawing(false, None, [1080, 1200]));
        assert!(drawing(false, Some("Its cable is out."), [1080, 1200]), "they are drawn all the same");
        assert!(!drawing(false, Some("No headset is connected."), [0, 0]) && !Live::default().drawing());
    }
}
