//! Programs that load, and what they and the compositor take from each other
//! meanwhile.

use std::time::{Duration, Instant};

use openvrx_client::graphics::OpenSwapchain;
use openvrx_client::ClientError;
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::AdapterChoice;
use openvrx_ipc::shared::{FrameTicket, MirrorRequest, MIRROR_BOTH};

use crate::common::{Program, Room, Setup, SECOND};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const REFRESH_NS: u64 = 11_111_111;

/// Draw a frame if there is an image for it, as the OpenVR library does while a
/// program loads.  Returns the ticket and how long the program waited for it.
fn frame(program: &Program, chain: &OpenSwapchain) -> (FrameTicket, Duration) {
    let asked = Instant::now();
    let ticket = program.session.wait_frame(2 * SECOND).expect("a ticket");
    let waited = asked.elapsed();
    program.session.begin_frame(ticket.index);
    match chain.swapchain.next_image(Duration::ZERO) {
        Ok(image) => {
            let head = program.head(&ticket);
            program.submit_image(&ticket, chain, image, [(RED, &[]), (RED, &[])], &head).expect("a frame");
        }
        Err(ClientError::Timeout) => {}
        Err(error) => panic!("{error}"),
    }
    (ticket, waited)
}

#[test]
fn a_program_that_loads_gets_its_tickets_at_once_until_it_draws_steadily() {
    let _room = Room::start();
    let program = Program::scene("loads-with-every-frame");
    let chain = program.swapchain(64, 64, 2);
    frame(&program, &chain);
    // So long that its picture has gone.
    std::thread::sleep(Duration::from_millis(1500));
    let start = Instant::now();
    let mut all = vec![frame(&program, &chain)];
    let mut hurried = 0;
    while start.elapsed() < 2 * SECOND {
        std::thread::sleep(Duration::from_millis(1));
        let next = frame(&program, &chain);
        let last = all.last().expect("the first").0;
        assert!(next.0.display_time_ns > last.display_time_ns, "time goes on: {last:?} {:?}", next.0);
        if program.session.is_hurried(&next.0) {
            assert!(all.iter().all(|(ticket, _)| ticket.period_ns != REFRESH_NS || !program.session.is_hurried(ticket)));
            hurried += 1;
        }
        all.push(next);
    }
    // It could be seen again after 0.3 s, which are 27 refreshes.
    let mut waits: Vec<Duration> = all[1..=hurried].iter().map(|(_, waited)| *waited).collect();
    waits.sort();
    println!("{hurried} frames in a hurry, which waited {:?} in the middle and {:?} at most; {} at the display's pace", waits[waits.len() / 2], waits.last(), all.len() - hurried);
    assert!((40..=140).contains(&hurried), "{hurried}");
    // A busy PC may make any of them late, but not most.
    assert!(waits[waits.len() / 2] < Duration::from_millis(6), "{waits:?}");
    let steady = &all[all.len() - 60..];
    assert!(steady.iter().all(|(ticket, _)| !program.session.is_hurried(ticket)));
    let apart = |pair: &[(FrameTicket, Duration)]| pair[1].0.display_time_ns - pair[0].0.display_time_ns;
    assert!(steady.windows(2).filter(|pair| apart(pair).abs_diff(REFRESH_NS) < 1_000_000).count() > 50, "{steady:?}");
}

/// What the compositor's own pictures cost the graphics card and the processor
/// while a program loads and while it is seen.  A measurement, on this PC's
/// graphics card and with the pictures going nowhere:
///
/// ```text
/// cargo test --release -p openvrx-compositor --features renderer,testing --test renderer -- --ignored --nocapture loading_view
/// ```
#[test]
#[ignore = "a measurement on the graphics card; run it with --release"]
fn what_the_loading_view_costs() {
    let setup = Setup { adapter: AdapterChoice::First, panel: [1080, 1200], display: |_| {}, ..Setup::default() };
    let room = Room::with(setup);
    println!("{}, {:?} pixels for each eye", room.renderer.status().adapter, room.renderer.status().render_size);
    let program = Program::scene("costs");
    let chain = program.swapchain(1512, 1680, 2);
    let watch = || {
        // Without a display, pictures are only drawn while somebody looks.
        let request = MirrorRequest { view: MIRROR_BOTH, width: 640, height: 360, fps: 240, ..MirrorRequest::default() };
        room.view.watch(request, openvrx_core::time::shared_now_ns());
    };
    for (what, draws) in [("the loading view", false), ("a program's picture", true)] {
        let start = Instant::now();
        let mut since = 0;
        let (mut card, mut processor) = (Vec::new(), Vec::new());
        while start.elapsed() < 4 * SECOND {
            watch();
            if draws {
                program.frame(&chain, [(RED, &[]), (RED, &[])]).expect("a frame");
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
            let (timings, next) = room.renderer.frame_timing(since);
            since = next;
            if start.elapsed() > SECOND {
                card.extend(timings.iter().map(|timing| timing.compositor_gpu_ms).filter(|ms| *ms > 0.0));
                processor.extend(timings.iter().map(|timing| timing.compositor_cpu_ms));
            }
        }
        let middle = |values: &mut Vec<f32>| {
            values.sort_by(f32::total_cmp);
            let at = |share: usize| values.get(values.len() * share / 100).copied().unwrap_or(f32::NAN);
            (at(50), at(95))
        };
        println!("{what:<22} graphics card {:.3?} ms, processor {:.3?} ms (middle, 95 %), of {} pictures", middle(&mut card), middle(&mut processor), card.len());
        assert!(!card.is_empty(), "nothing was measured");
    }
}
