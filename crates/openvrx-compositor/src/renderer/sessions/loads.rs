//! Programs that load, at the frame loop's pace against the real tickets, blocks
//! and fences.  Only time is made up, as in [`super::replay`].

use openvrx_ipc::shared::{FrameTicket, SessionState};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext4;

use super::*;
use crate::gpu::{AdapterChoice, Gpu};
use crate::ledger::tests::setup;

const REFRESH: u64 = 11_111_111;
const PHOTONS: u64 = 11_000_000;
const LEAD: u64 = 4_000_000;
/// From picking up frames until the tickets are due.
const DRAWING: u64 = 600_000;
const STEP: u64 = 100_000;
const MS: u64 = 1_000_000;

/// What a frame needs of the processor and of the graphics card, in milliseconds.
type Needs = (u64, u64);

/// How the frames of a program went.
#[derive(Debug, Default)]
struct Went {
    /// Until the last one was handed over, in milliseconds.
    took_ms: u64,
    /// The longest wait for a ticket, while it couldn't be seen and in all.
    waited_ns: u64,
    longest_ns: u64,
    /// All of them.
    waited_in_all_ms: u64,
    /// Every ticket, when the program got it, and whether it could be seen then.
    tickets: Vec<(FrameTicket, u64, bool)>,
    /// The most frames that were on the graphics card at the same time.
    piled_up: usize,
}

/// Have a program that has just come draw these frames, one after the other.
/// `shown` is whether the headset shows this program's world.
fn draw(frames: &[Needs], limit: f32, shown: bool) -> Went {
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
    let fence = gpu.create_shared_fence().expect("a fence");
    let mut session = Session::new(setup(7, AppKind::Scene), fence);
    session.ledger.limits.frame_rate_cap = limit;
    let context: ID3D11DeviceContext4 = gpu.context.cast().expect("a context with fences");
    let block = Arc::clone(&session.ledger.setup.block);
    block.state.store(SessionState::Focused as u32, Ordering::Release);
    let scene = shown.then_some(session.id());

    let mut went = Went::default();
    let mut left = frames.iter();
    // The frame it works on, when that is ready, and since when it waits.
    let (mut working, mut waits_ns): (Option<(u64, u64, u64)>, u64) = (None, 100 * REFRESH);
    // When the graphics card has finished each frame.
    let (mut card, mut signalled): (Vec<u64>, u64) = (Vec::new(), 0);
    let (mut refresh, mut picked_up, mut watched_ns, mut seen) = (100, false, 0, false);
    let mut now_ns = refresh * REFRESH;
    refresh += 1;
    let began_ns = now_ns;
    loop {
        now_ns += STEP;
        assert!(now_ns < began_ns + 600_000 * MS, "it gets on");
        while card.get(signalled as usize).is_some_and(|done_ns| *done_ns <= now_ns) {
            signalled += 1;
            // SAFETY: plain COM calls; nobody else uses the device.
            unsafe {
                context.Signal(&session.ledger.fence.fence, signalled).expect("signalling works");
                context.Flush();
            }
            while session.ledger.fence.state(signalled) != FenceState::Reached {
                std::thread::yield_now();
            }
        }
        if let Some((frame, _, on_card)) = working.filter(|(_, ready_ns, _)| *ready_ns <= now_ns) {
            card.push(card.last().map_or(0, |done_ns| *done_ns).max(now_ns) + on_card * MS);
            block.submit(FrameSubmission { frame, fence_value: card.len() as u64, ..Default::default() });
            went.piled_up = went.piled_up.max(card.len() - signalled as usize);
            (working, waits_ns) = (None, now_ns);
        }
        if working.is_none() {
            let ticket = block.ticket.load();
            if ticket.index > block.begun.load(Ordering::Acquire) {
                let Some((processor, on_card)) = left.next().copied() else {
                    went.took_ms = (waits_ns - began_ns) / MS;
                    return went;
                };
                block.taken.store(ticket.index as u32, Ordering::Release);
                block.begun.store(ticket.index, Ordering::Release);
                went.longest_ns = went.longest_ns.max(now_ns - waits_ns);
                if !seen {
                    went.waited_ns = went.waited_ns.max(now_ns - waits_ns);
                }
                went.waited_in_all_ms += (now_ns - waits_ns) / MS;
                went.tickets.push((ticket, now_ns, seen));
                working = Some((ticket.index, now_ns + processor * MS, on_card));
            }
        }
        // The frame loop.
        let vsync = Vsync { index: refresh, time_ns: refresh * REFRESH };
        if !picked_up && now_ns + LEAD >= vsync.time_ns {
            picked_up = true;
            session.watch(now_ns);
            session.look(now_ns, vsync.time_ns, REFRESH);
            session.take(now_ns, vsync.time_ns + PHOTONS, refresh, |_, _| {});
            seen = session.presence.is_here(now_ns, false);
        }
        if picked_up && now_ns + LEAD >= vsync.time_ns + DRAWING {
            let timing = Timing { now_ns, vsync, refresh_ns: REFRESH, lead_ns: LEAD, photons_ns: PHOTONS, presenting: true };
            session.offer_ticket(&timing, scene);
            (picked_up, refresh) = (false, refresh + 1);
        } else if now_ns >= watched_ns + WATCH_NS {
            watched_ns = now_ns;
            session.watch(now_ns);
        }
    }
}

/// Loading as the log of a headset had it: long frames, and many short ones in
/// between that load a little each.
fn loading() -> Vec<Needs> {
    (0..10).flat_map(|_| [(1500, 5)].into_iter().chain([(3, 1); 40])).collect()
}

#[test]
fn a_program_that_loads_hardly_waits() {
    let went = draw(&loading(), 0.0, true);
    let paced = draw(&loading(), 0.0, false);
    println!("in a hurry: {} ms, {} of them waiting; one ticket per refresh: {} ms, {} waiting", went.took_ms, went.waited_in_all_ms, paced.took_ms, paced.waited_in_all_ms);
    assert!(went.longest_ns <= REFRESH, "{} ns", went.longest_ns);
    assert!(went.took_ms + 1500 < paced.took_ms, "{} instead of {} ms", went.took_ms, paced.took_ms);
}

#[test]
fn time_goes_on_for_a_program_that_loads_and_it_cannot_spin() {
    // One that does nothing at all in its frames.
    let frames: Vec<Needs> = (0..10).flat_map(|_| [(1500, 0)].into_iter().chain([(0, 0); 100])).collect();
    let went = draw(&frames, 0.0, true);
    for pair in went.tickets.windows(2) {
        let [(last, _, _), (next, _, _)] = pair else { unreachable!() };
        assert!(next.display_time_ns >= last.display_time_ns + REFRESH / HURRY, "{last:?} {next:?}");
    }
    for (ticket, now_ns, _) in &went.tickets {
        assert!(ticket.display_time_ns > *now_ns && ticket.display_time_ns < now_ns + PHOTONS + 5 * REFRESH, "{ticket:?} at {now_ns}");
    }
    // Any four refreshes in a row, with the one that may have lain there.
    let most = went.tickets.iter().enumerate().map(|(i, (_, from_ns, _))| went.tickets[i..].iter().take_while(|(_, at_ns, _)| at_ns - from_ns < 4 * REFRESH).count()).max();
    assert!(most <= Some(4 * HURRY as usize + 1), "{most:?}");
}

#[test]
fn a_program_that_draws_steadily_gets_a_ticket_per_refresh_and_is_soon_drawn_for_the_next() {
    let went = draw(&[[(1500, 60); 3].as_slice(), &[(3, 4); 400]].concat(), 0.0, true);
    let first = went.tickets.iter().rposition(|(_, _, seen)| !seen).expect("it couldn't be seen") + 2;
    let played = &went.tickets[first..];
    assert!(played.len() > 200, "{}", played.len());
    for pair in played.windows(2) {
        let [(last, _, _), (next, _, _)] = pair else { unreachable!() };
        assert!(next.display_time_ns.abs_diff(last.display_time_ns + REFRESH) < MS, "{last:?} {next:?}");
        assert_eq!(next.period_ns, REFRESH);
    }
    // The slow frames before it was seen are forgotten.
    let (ticket, now_ns, _) = played[0];
    assert!(ticket.display_time_ns - now_ns < PHOTONS + 2 * REFRESH, "{ticket:?} at {now_ns}");
}

#[test]
fn a_limit_or_a_slow_graphics_card_does_not_hold_up_loading() {
    let limited = draw(&loading(), 30.0, true);
    assert!(limited.waited_ns <= REFRESH && limited.longest_ns < 4 * REFRESH, "{} and {}", limited.waited_ns, limited.longest_ns);
    // Every frame has the graphics card copy something for 40 ms.
    let frames: Vec<Needs> = (0..5).flat_map(|_| [(1500, 40)].into_iter().chain([(3, 40); 20])).collect();
    let copying = draw(&frames, 0.0, true);
    println!("{} ms, {} of them waiting, {} frames piled up", copying.took_ms, copying.waited_in_all_ms, copying.piled_up);
    assert!(copying.waited_ns <= REFRESH, "{}", copying.waited_ns);
}

/// Another program's world is shown, or none at all.
#[test]
fn a_program_that_is_not_the_one_to_be_seen_does_not_hurry() {
    let went = draw(&loading(), 0.0, false);
    assert!(went.tickets.iter().all(|(ticket, _, _)| ticket.period_ns == REFRESH));
}

#[test]
fn a_program_that_never_draws_hurries_only_for_a_while() {
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
    let mut session = Session::new(setup(7, AppKind::Scene), gpu.create_shared_fence().expect("a fence"));
    let block = Arc::clone(&session.ledger.setup.block);
    let mut hurried = |index: u64| {
        let timing = Timing {
            now_ns: index * REFRESH - LEAD,
            vsync: Vsync { index, time_ns: index * REFRESH },
            refresh_ns: REFRESH,
            lead_ns: LEAD,
            photons_ns: PHOTONS,
            presenting: true,
        };
        session.offer_ticket(&timing, Some(7));
        block.begun.store(session.ledger.ticket().index, Ordering::Release);
        session.ledger.ticket().period_ns < REFRESH
    };
    assert!(hurried(100) && hurried(20_000));
    assert!(!hurried(30_000) && !hurried(30_001) && !hurried(90_000));
}
