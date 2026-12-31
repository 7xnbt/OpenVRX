//! What programs do instead of drawing on Linux, where the runtime shares no
//! textures yet: they get their tickets and submit frames without a picture.

use std::sync::Arc;

use openvrx_client::runtime::RuntimeLink;
use openvrx_client::session::{Overlay, Session};
use openvrx_client::ClientError;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::session::{AppApi, AppErrorCode, AppKind, SwapchainRequest};
use openvrx_ipc::shared::{FrameSubmission, SessionState};
use openvrx_sessions::testing::{wait_until, TestRuntime};

use super::{connect, SECOND};

/// Programs can't draw yet.
pub const HAS_PICTURES: bool = false;

/// Stands where a program has its images.
pub struct NoImages;

/// A program without a graphics device.
pub struct Program {
    pub session: Arc<Session>,
}

impl Program {
    pub fn start(key: &str, kind: AppKind) -> Self {
        Self::on(connect(key, ClientKind::Application), kind)
    }

    pub fn on(link: Arc<RuntimeLink>, kind: AppKind) -> Self {
        Self { session: link.open_session(AppApi::OpenXr, kind, None).expect("a session") }
    }

    /// The runtime says clearly that there are no textures.
    pub fn swapchain(&self, width: u32, height: u32, slices: u32) -> NoImages {
        let error = self.session.create_swapchain(SwapchainRequest::new(width, height, slices, 28)).expect_err("no textures yet");
        assert_eq!(error.code(), Some(AppErrorCode::NotImplemented));
        assert!(error.to_string().contains("on Linux yet"), "{error}");
        NoImages
    }

    /// Submit one frame.  Returns its number, 0 for the image it doesn't have
    /// and the ticket's display time.
    pub fn frame(&self, _: &NoImages, _left: [f32; 4], _right: [f32; 4]) -> Result<(u64, u32, u64), ClientError> {
        let ticket = self.session.wait_frame(2 * SECOND)?;
        self.session.begin_frame(ticket.index);
        let submission = FrameSubmission { frame: ticket.index, display_time_ns: ticket.display_time_ns, ..Default::default() };
        Ok((self.session.submit(submission), 0, ticket.display_time_ns))
    }

    /// There is nothing to show on an overlay.
    pub fn fill(&self, _overlay: &Overlay) -> NoImages {
        self.swapchain(8, 8, 1)
    }
}

#[test]
fn what_a_program_submits_arrives() {
    let test = TestRuntime::start();
    let program = Program::start("submits", AppKind::Scene);
    let session = &program.session;
    wait_until("the program may begin", || session.state() == SessionState::Ready);
    session.set_running(true);
    wait_until("the program has the user's attention", || session.state() == SessionState::Focused);
    assert_eq!(test.compositor.scene(), Some(session.id()));
    for n in 1..=20 {
        let (number, _, display_time) = program.frame(&NoImages, [0.0; 4], [0.0; 4]).expect("a frame");
        assert_eq!(number, n);
        wait_until("the frame is taken over", || test.compositor.last_frame(session.id()).is_some_and(|f| f.number == n));
        assert_eq!(test.compositor.last_frame(session.id()).unwrap().display_time_ns, display_time);
    }
    wait_until("the program hears of it", || session.stats().shown == 20);
    // A frame that waits for a graphics card would wait forever.
    session.submit(FrameSubmission { fence_value: 1, ..Default::default() });
    program.frame(&NoImages, [0.0; 4], [0.0; 4]).unwrap();
    wait_until("the one after it is taken over", || test.compositor.last_frame(session.id()).is_some_and(|f| f.number == 22));
    assert_eq!(session.stats().fresh, 21);

    let id = session.id();
    drop(program);
    wait_until("the session is gone", || test.manager.sessions().is_empty());
    assert_eq!(test.compositor.scene(), None);
    assert!(test.compositor.stats(id).is_none());
}

#[test]
fn a_program_hears_that_there_is_no_fence_for_it_yet() {
    let _test = TestRuntime::start();
    let program = Program::start("fence", AppKind::Scene);
    let error = program.session.take_fence().expect_err("no fence yet");
    assert!(matches!(&error, ClientError::Graphics(text) if text.contains("on Linux yet")), "{error}");
    assert_eq!(program.session.link().display().expect("a display").adapter_luid, None);
}
