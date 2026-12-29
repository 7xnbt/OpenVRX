use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::Arc;
use std::time::Duration;

use openvrx_ipc::shared::{NamedEvent, SessionBlock, SharedBlock};

use super::*;
use crate::gpu::{AdapterChoice, Gpu};

const REFRESH: u64 = 11_111_111;

/// A program with a block of its own.
pub fn setup(id: u32, kind: AppKind) -> SessionSetup {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let name = format!("Local\\OpenVRX.ledger.{}.{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let block = SharedBlock::<SessionBlock>::create(&name).expect("shared memory");
    block.publish();
    let event = |what: &str| Arc::new(NamedEvent::create(&format!("{name}.{what}")).expect("an event"));
    SessionSetup {
        id,
        kind,
        name: "test".into(),
        pid: std::process::id(),
        block: Arc::new(block),
        frame_event: event("frame"),
        image_event: event("image"),
        limits: AppLimits::default(),
    }
}

fn ledger(kind: AppKind) -> (Gpu, Ledger) {
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
    let fence = gpu.create_shared_fence().expect("a fence");
    (gpu, Ledger::new(setup(7, kind), fence))
}

fn submit(ledger: &Ledger, fence_value: u64) -> u64 {
    ledger.setup.block.submit(FrameSubmission { fence_value, ..Default::default() })
}

/// Overwrite everything the program can reach.
fn fill(block: &SessionBlock, word: u32) {
    let words = (block as *const SessionBlock).cast::<AtomicU32>();
    for i in 0..std::mem::size_of::<SessionBlock>() / 4 {
        // SAFETY: inside the block, which consists of words that may have
        // any value.
        unsafe { (*words.add(i)).store(word, Ordering::Relaxed) };
    }
}

#[test]
fn every_frame_is_taken_once_and_skipped_ones_are_counted() {
    let (_gpu, mut ledger) = ledger(AppKind::Scene);
    assert!(ledger.newest_frame(|_| true).is_none());
    submit(&ledger, 0);
    let first = ledger.newest_frame(|_| true).expect("a frame");
    ledger.took_over(first.number, 500, 0);
    assert!(ledger.newest_frame(|_| true).is_none(), "taken already");
    ledger.repeated();
    for _ in 0..3 {
        submit(&ledger, 0);
    }
    // The last one isn't drawn yet.
    submit(&ledger, 1);
    let newest = ledger.newest_frame(|_| true).expect("a frame");
    ledger.took_over(newest.number, 900, 0);
    assert_eq!(ledger.stats, FrameStats { fresh: 2, reprojected: 1, dropped: 2, shown: 4, shown_ns: 900 });
    ledger.publish_stats();
    assert_eq!(ledger.setup.block.stats.load(), ledger.stats);
}

#[test]
fn images_are_let_go_when_the_gpu_has_finished_reading_them() {
    let (_gpu, mut ledger) = ledger(AppKind::Scene);
    let latched = |ledger: &Ledger| ledger.setup.block.latched.load(Ordering::Acquire);
    ledger.took_over(1, 0, 0);
    ledger.let_go(0);
    assert_eq!(latched(&ledger), 1, "there was nothing older to read");
    assert!(ledger.setup.image_event.wait(Duration::ZERO));
    // Frame 2 replaces frame 1, which refresh 5 read last.
    ledger.took_over(2, 0, 5);
    ledger.took_over(3, 0, 6);
    ledger.let_go(4);
    assert_eq!(latched(&ledger), 1);
    assert!(!ledger.setup.image_event.wait(Duration::ZERO));
    ledger.let_go(5);
    assert_eq!(latched(&ledger), 2);
    ledger.let_go(9);
    assert_eq!(latched(&ledger), 3);
    assert!(ledger.setup.image_event.wait(Duration::ZERO));
}

#[test]
fn overlay_changes_are_announced_in_order() {
    let mut updates = OverlayUpdates::default();
    assert_eq!(updates.finished(100), None);
    updates.requested(1, 1);
    updates.requested(2, 2);
    // The second one is drawn first.
    updates.took_effect(2, 10);
    assert_eq!(updates.finished(100), None, "the first one is still waiting");
    updates.took_effect(1, 101);
    assert_eq!(updates.finished(100), None, "the GPU still reads the picture it replaced");
    assert_eq!(updates.finished(101), Some(2));
    assert_eq!(updates.finished(102), None, "announced already");
}

#[test]
fn a_picture_replaced_before_it_was_shown_keeps_the_old_one_busy() {
    let mut updates = OverlayUpdates::default();
    // Overlay 1 shows a picture.  Change 1 would replace it, but isn't drawn
    // when change 3 comes.  Change 2 is about another overlay.
    updates.requested(1, 1);
    updates.requested(2, 2);
    updates.took_effect(2, 0);
    updates.requested(1, 3);
    assert_eq!(updates.finished(9), None, "overlay 1 still shows its first picture");
    updates.took_effect(1, 0);
    assert_eq!(updates.finished(9), Some(3));
}

#[test]
fn tickets_come_at_the_allowed_rate_and_not_before_the_last_is_used() {
    let (_gpu, mut ledger) = ledger(AppKind::Scene);
    let mut vsync = 1_000_000_000;
    assert!(ledger.ticket_is_due(vsync, REFRESH));
    ledger.issue_ticket(false, vsync, REFRESH, vsync + 2 * REFRESH, true);
    let ticket = ledger.setup.block.ticket.load();
    assert_eq!((ticket.index, ticket.period_ns, ticket.should_render), (1, REFRESH, 1));
    assert!(ledger.setup.frame_event.wait(Duration::ZERO));
    vsync += REFRESH;
    assert!(!ledger.ticket_is_due(vsync, REFRESH), "the program hasn't begun it");
    // Bringing it up to date doesn't wake the program again.
    ledger.issue_ticket(true, vsync, REFRESH, vsync + 2 * REFRESH, false);
    assert_eq!(ledger.setup.block.ticket.load().index, 1);
    assert!(!ledger.setup.frame_event.wait(Duration::ZERO));
    ledger.setup.block.begun.store(1, Ordering::Release);
    assert!(!ledger.ticket_is_due(vsync, REFRESH), "one per refresh");
    vsync += REFRESH;
    assert!(ledger.ticket_is_due(vsync, REFRESH));

    ledger.limits.frame_rate_cap = 45.0;
    ledger.issue_ticket(false, vsync, REFRESH, 0, true);
    ledger.setup.block.begun.store(2, Ordering::Release);
    assert_eq!(ledger.ticket().period_ns, 2 * REFRESH);
    assert!(!ledger.ticket_is_due(vsync + REFRESH, REFRESH));
    assert!(ledger.ticket_is_due(vsync + 2 * REFRESH, REFRESH));
}

#[test]
fn only_worlds_draw_every_second_picture_for_motion_smoothing() {
    for (kind, period) in [(AppKind::Scene, 2 * REFRESH), (AppKind::Overlay, REFRESH)] {
        let (_gpu, mut ledger) = ledger(kind);
        ledger.limits.motion_smoothing = true;
        ledger.issue_ticket(false, 1_000_000_000, REFRESH, 0, true);
        assert_eq!(ledger.ticket().period_ns, REFRESH, "only late frames are made up for");
        ledger.setup.block.begun.store(1, Ordering::Release);
        ledger.limits.smoothing_half_rate = true;
        ledger.issue_ticket(false, 2_000_000_000, REFRESH, 0, true);
        assert_eq!(ledger.ticket().period_ns, period, "{kind:?}");
    }
}

#[test]
fn only_what_is_shown_needs_to_be_drawn() {
    let (_gpu, scene) = ledger(AppKind::Scene);
    let set = |l: &Ledger, state: SessionState| l.setup.block.state.store(state as u32, Ordering::Release);
    assert!(!scene.is_seen(true, Some(7)), "idle");
    set(&scene, SessionState::Visible);
    assert!(scene.is_seen(true, Some(7)));
    assert!(!scene.is_seen(false, Some(7)), "no headset");
    assert!(!scene.is_seen(true, Some(8)) && !scene.is_seen(true, None), "another one is shown");
    let (_gpu, overlay) = ledger(AppKind::Overlay);
    set(&overlay, SessionState::Focused);
    assert!(overlay.is_seen(true, Some(8)));
}

#[test]
fn a_program_that_writes_nonsense_gains_nothing() {
    let (_gpu, mut ledger) = ledger(AppKind::Scene);
    for word in [u32::MAX, 0x8000_0000, 1, 0] {
        fill(&ledger.setup.block, word);
        assert!(ledger.newest_frame(|_| true).is_none(), "{word:#x}");
        // None of these may wait for the program or read its numbers back.
        ledger.issue_ticket(false, 5, REFRESH, 6, true);
        ledger.publish_stats();
        ledger.let_go(3);
        assert!(ledger.ticket().index < 10);
    }
    // A number far ahead, with a frame that claims to be it.
    let absurd = u64::MAX;
    let block = &ledger.setup.block;
    block.submissions[absurd as usize % 4].store(FrameSubmission { number: absurd, ..Default::default() });
    block.submitted.store(absurd, Ordering::Release);
    assert!(ledger.newest_frame(|_| true).is_none());
    // Behaving again is enough to go on.
    block.submitted.store(0, Ordering::Release);
    submit(&ledger, 0);
    assert_eq!(ledger.newest_frame(|_| true).expect("a frame").number, 1);
}
