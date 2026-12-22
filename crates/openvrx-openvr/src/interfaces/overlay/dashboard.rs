//! The dashboard, and waiting for the display.

use std::time::{Duration, Instant};

use openvrx_core::time::shared_now_ns;
use openvrx_ipc::session::{AppRequest, OverlayPurpose};
use openvrx_ipc::shared::RUNTIME_DASHBOARD_OPEN;

use super::{own, OverlayError};
use crate::abi::{Out, Text};
use crate::handles;
use crate::program::Program;

/// `VRMessageOverlayResponse_CouldntFindSystemOverlay`.
const NO_SYSTEM_OVERLAY: i32 = 4;
/// How often a wait looks whether the program wants to leave.
const SLICE: Duration = Duration::from_millis(20);

pub(super) fn is_dashboard_visible(program: &Program) -> bool {
    program.has_flag(RUNTIME_DASHBOARD_OPEN)
}

pub(super) fn is_active_dashboard_overlay(program: &Program, handle: u64) -> bool {
    is_dashboard_visible(program)
        && handles::overlay_id(handle)
            .and_then(|id| own::detail(program, id).ok())
            .is_some_and(|detail| detail.purpose == OverlayPurpose::DashboardPage && detail.state.visible)
}

/// The page is listed only while this process draws the world.
pub(super) fn set_dashboard_overlay_scene_process(program: &Program, handle: u64, process: u32) -> OverlayError {
    own::change(program, handle, |looks| {
        looks.scene_process = process;
        OverlayError::NONE
    })
}

pub(super) fn get_dashboard_overlay_scene_process(program: &Program, handle: u64, process: Out<u32>) -> OverlayError {
    own::read(program, handle, process, |looks| Ok(looks.scene_process))
}

/// Open the dashboard, at the page with this key if there is one.
pub(super) fn show_dashboard(program: &Program, key: Text) {
    let page = key.get().filter(|key| !key.is_empty()).and_then(|key| match own::with_key(program, key) {
        Ok(page) => Some(page),
        Err(code) => {
            tracing::info!(key, code = code.0, "the dashboard has no such page");
            None
        }
    });
    if let Err(error) = program.link().tell(AppRequest::ShowDashboard { visible: true, page }) {
        tracing::warn!("the dashboard can't be opened: {error}");
    }
}

/// OpenVRX has no messages that wait for an answer.
pub(super) fn show_message_overlay(_: &Program, text: Text, _: Text, _: Text, _: Text, _: Text, _: Text) -> i32 {
    tracing::warn!(text = text.or_empty(), "the program wants to ask the user something, which can't be shown");
    NO_SYSTEM_OVERLAY
}

/// None is ever open.
pub(super) fn close_message_overlay(_: &Program) {}

/// Wait until the display shows the next picture.
pub(super) fn wait_frame_sync(program: &Program, timeout_ms: u32) -> OverlayError {
    let until = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    let next = || {
        let clock = program.link().block().display.load();
        let (seconds, _) = clock.since_vsync(shared_now_ns())?;
        Instant::now().checked_add(Duration::from_nanos(clock.refresh_ns).saturating_sub(Duration::from_secs_f32(seconds)))
    };
    let mut end = next();
    loop {
        let left = end.unwrap_or(until).min(until).saturating_duration_since(Instant::now());
        if left.is_zero() || program.is_ending() {
            break;
        }
        std::thread::sleep(left.min(SLICE));
        // The display may have been off until now.
        end = end.or_else(next);
    }
    if end.is_some_and(|end| end <= Instant::now()) { OverlayError::NONE } else { OverlayError::TIMED_OUT }
}
