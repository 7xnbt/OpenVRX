//! Games with the times that were measured on a real headset, played at the
//! frame loop's pace against the real tickets, blocks and fences.  Only time
//! is made up, so a minute takes a moment and comes out the same every time.
//!
//! The headset is a first Vive, which refreshes 89.53 times per second.

use openvrx_ipc::session::AppKind;
use openvrx_ipc::shared::{FrameTicket, SessionState};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext4;

use super::*;
use crate::gpu::{AdapterChoice, Gpu};
use crate::ledger::tests::setup;

const REFRESH: u64 = 11_169_441;
const PHOTONS: u64 = 11_000_000;
/// Time between two looks at what everybody does.
const STEP: u64 = 100_000;
/// From picking up frames until the picture is handed in.
const DRAWING: u64 = 600_000;
/// Refreshes until everything has settled, and those that count: 22 s.
const FIRST: u64 = 300;
const COUNTED: u64 = 2000;
/// Images a game has.
const IMAGES: u64 = openvrx_ipc::session::FRAME_IMAGES as u64;

/// Milliseconds in the middle, and what 95 % stay below.
#[derive(Clone, Copy)]
struct Spread(f64, f64);

impl Spread {
    /// The time for frame `n`: always the same one, and as uneven as the
    /// times of real games.
    fn of(self, n: u64, salt: u64) -> u64 {
        let even = |salt: u64| {
            let mixed = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xD6E8_FEB8_6659_FD93)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            ((mixed ^ (mixed >> 31)).wrapping_mul(0x94D0_49BB_1331_11EB) >> 11) as f64 / (1u64 << 53) as f64
        };
        let normal = (-2.0 * even(salt).max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * even(salt + 1)).cos();
        (self.0 * ((self.1 / self.0).ln() / 1.645 * normal).exp() * 1e6) as u64
    }
}

struct Game {
    processor: Spread,
    card: Spread,
    /// Processor time that comes on top once per second.
    hitch_ms: u64,
}

/// What the headset showed, per second.
#[derive(Debug, Clone, Copy)]
struct Shown {
    fresh: f64,
    /// Of those, the ones that were in a picture that wasn't left out.
    seen: f64,
    repeated: f64,
    /// At another refresh than the program was told.
    mistimed: f64,
    /// From the ticket to the refresh in milliseconds, in the middle.
    age_ms: f64,
    /// The game waited for an image to draw to, in milliseconds.
    waited_ms: f64,
}

/// Leads that go from 2 to 10 ms and back in steps of a second.
fn restless(refresh: u64) -> u64 {
    [2, 4, 6, 8, 10, 8, 6, 4][(refresh / 90 % 8) as usize] * 1_000_000
}

fn steady(_: u64) -> u64 {
    3_000_000
}

fn play(game: &Game, limit: f32, lead: impl Fn(u64) -> u64) -> Shown {
    play_with(game, limit, lead, 1_000_000, 0)
}

/// `way_ns`: how long the compositor's own pictures are on the graphics card.
/// `late_every`: one in so many of them is late, so that the display has no
/// room for the next one and it is left out; 0 for none.
fn play_with(game: &Game, limit: f32, lead: impl Fn(u64) -> u64, way_ns: u64, late_every: u64) -> Shown {
    let gpu = Gpu::new(AdapterChoice::Software, false).expect("the software device");
    let fence = gpu.create_shared_fence().expect("a fence");
    let mut session = Session::new(setup(7, AppKind::Scene), fence);
    session.ledger.limits.frame_rate_cap = limit;
    let context: ID3D11DeviceContext4 = gpu.context.cast().expect("a context with fences");
    let block = Arc::clone(&session.ledger.setup.block);
    block.state.store(SessionState::Focused as u32, Ordering::Release);

    // The game: its ticket, when it got it, and when it is ready to submit.
    let mut working: Option<(FrameTicket, u64, u64)> = None;
    let mut submitted = 0u64;
    // For each submission: its ticket, when the game got that, and when the
    // card has finished it.
    let mut frames: Vec<(FrameTicket, u64, u64)> = Vec::new();
    let mut signalled = 0u64;
    // When the card is done with each of the compositor's pictures: the images
    // they were drawn from go back to the game then.
    let (mut pictures, mut drawn): (Vec<u64>, u64) = (vec![0], 0);
    let mut waited = 0;
    let (mut watched_ns, mut refresh) = (0, 2u64);
    let (mut last_seen, mut seen) = (0, 0);
    let (mut picked_up, mut fresh, mut repeated, mut mistimed, mut ages) = (false, 0, 0, 0, Vec::new());
    let mut now_ns = REFRESH;
    while refresh < FIRST + COUNTED {
        now_ns += STEP;
        // The graphics card.
        while frames.get(signalled as usize).is_some_and(|(_, _, done_ns)| *done_ns <= now_ns) {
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
        // The game.
        if working.is_none() {
            let ticket = block.ticket.load();
            if ticket.index > block.begun.load(Ordering::Acquire) {
                block.taken.store(ticket.index as u32, Ordering::Release);
                block.begun.store(ticket.index, Ordering::Release);
                let hitch = if ticket.index.is_multiple_of(90) { game.hitch_ms * 1_000_000 } else { 0 };
                working = Some((ticket, now_ns, now_ns + game.processor.of(ticket.index, 1) + hitch));
            }
        }
        if let Some((ticket, began_ns, _)) = working.filter(|(_, _, ready_ns)| *ready_ns <= now_ns) {
            // The image it needs was last used by this frame.
            let used = (submitted + 1).saturating_sub(IMAGES);
            if used == 0 || used < block.latched.load(Ordering::Acquire) {
                let begins_ns = frames.last().map_or(0, |(_, _, done_ns)| *done_ns).max(now_ns);
                frames.push((ticket, began_ns, begins_ns + game.card.of(ticket.index, 7)));
                submitted = block.submit(FrameSubmission { frame: ticket.index, fence_value: submitted + 1, ..Default::default() });
                working = None;
            } else if refresh >= FIRST {
                waited += STEP;
            }
        }
        // The frame loop.
        while pictures.get(drawn as usize + 1).is_some_and(|done_ns| *done_ns <= now_ns) {
            drawn += 1;
        }
        let (vsync, lead_ns) = (Vsync { index: refresh, time_ns: refresh * REFRESH }, lead(refresh));
        if !picked_up && now_ns + lead_ns >= vsync.time_ns {
            picked_up = true;
            session.watch(now_ns);
            session.look(vsync.time_ns, REFRESH);
            let taken = session.take(now_ns, vsync.time_ns + PHOTONS, pictures.len() as u64 - 1, |_, _| {});
            pictures.push(now_ns + DRAWING + way_ns);
            let left_out = late_every != 0 && refresh.is_multiple_of(late_every);
            if !left_out && session.ledger.stats.shown > last_seen {
                last_seen = session.ledger.stats.shown;
                seen += u32::from(refresh >= FIRST);
            }
            if refresh >= FIRST {
                if taken {
                    let (ticket, began_ns, _) = frames[session.ledger.stats.shown as usize - 1];
                    fresh += 1;
                    mistimed += u32::from((ticket.display_time_ns - PHOTONS).abs_diff(vsync.time_ns) > REFRESH / 2);
                    ages.push(vsync.time_ns - began_ns);
                } else {
                    repeated += 1;
                }
            }
        }
        if picked_up && now_ns + lead_ns >= vsync.time_ns + DRAWING {
            let timing = Timing { now_ns, vsync, refresh_ns: REFRESH, lead_ns, photons_ns: PHOTONS, presenting: true };
            session.ledger.let_go(drawn);
            session.offer_ticket(&timing, Some(session.id()));
            (picked_up, refresh) = (false, refresh + 1);
        } else if now_ns >= watched_ns + WATCH_NS {
            watched_ns = now_ns;
            session.watch(now_ns);
            session.ledger.let_go(drawn);
        }
    }
    ages.sort_unstable();
    let per_second = |count: u32| f64::from(count) / (COUNTED * REFRESH) as f64 * 1e9;
    let age_ms = ages[ages.len() / 2] as f64 / 1e6;
    let waited_ms = waited as f64 / (COUNTED * REFRESH) as f64 * 1e3;
    Shown { fresh: per_second(fresh), seen: per_second(seen), repeated: per_second(repeated), mistimed: per_second(mistimed), age_ms, waited_ms }
}

/// What the user's games needed, as the log of their test says it.
const LIGHT: Game = Game { processor: Spread(3.0, 4.3), card: Spread(5.5, 7.5), hitch_ms: 15 };
const HEAVIER: Game = Game { processor: Spread(3.0, 4.3), card: Spread(8.0, 10.0), hitch_ms: 15 };

#[test]
fn a_game_that_keeps_up_shows_a_frame_at_every_refresh() {
    for (what, game) in [("light", &LIGHT), ("heavier", &HEAVIER)] {
        for (rhythm, lead) in [("steady", steady as fn(u64) -> u64), ("restless", restless)] {
            let shown = play(game, 0.0, lead);
            println!("{what}, {rhythm} lead: {shown:.1?}");
            // One hitch per second takes one or two refreshes.
            assert!(shown.repeated < 2.5, "{what}, {rhythm} lead: {shown:.1?}");
            assert!(shown.mistimed < 2.5, "{what}, {rhythm} lead: {shown:.1?}");
        }
        assert!(play(game, 0.0, steady).age_ms < 24.0, "{what}: frames lie around");
    }
}

#[test]
fn processor_and_graphics_card_may_each_need_nearly_a_refresh() {
    let game = Game { processor: Spread(9.4, 10.3), card: Spread(9.4, 10.3), hitch_ms: 0 };
    let shown = play(&game, 0.0, steady);
    println!("{shown:.1?}");
    assert!(shown.repeated < 1.5 && shown.mistimed < 1.5, "{shown:.1?}");
}

#[test]
fn a_game_that_is_too_slow_loses_no_more_than_it_has_to() {
    // The processor or the graphics card needs 12.5 ms: 80 frames a second.
    for (processor, card) in [(Spread(4.0, 6.0), Spread(12.5, 13.5)), (Spread(12.5, 13.5), Spread(4.0, 6.0))] {
        let shown = play(&Game { processor, card, hitch_ms: 0 }, 0.0, steady);
        println!("{shown:.1?}");
        assert!(shown.fresh > 76.0, "{shown:.1?}");
        assert!(shown.age_ms < 50.0, "the frames don't queue up: {shown:.1?}");
    }
    // Uneven like the game of the second half of that test.
    let shown = play(&Game { processor: Spread(9.2, 15.0), card: Spread(2.6, 12.0), hitch_ms: 0 }, 0.0, steady);
    println!("{shown:.1?}");
    assert!(shown.fresh > 80.0, "{shown:.1?}");
}

#[test]
fn a_limit_shows_every_frame_as_long_as_the_others() {
    let shown = play(&LIGHT, 45.0, steady);
    println!("{shown:.1?}");
    assert!((43.0..45.5).contains(&shown.fresh) && shown.mistimed < 1.5, "{shown:.1?}");
}

/// The refresh that shows the picture before again is the only one a game
/// loses to a late picture: its rhythm goes on.
#[test]
fn a_late_picture_costs_a_game_one_refresh() {
    let game = Game { processor: Spread(4.2, 6.1), card: Spread(1.0, 1.4), hitch_ms: 0 };
    for late_every in [96, 30] {
        let shown = play_with(&game, 0.0, |_| 4_100_000, 600_000, late_every);
        println!("one in {late_every} late: {shown:.1?}");
        let lost = 1e9 / REFRESH as f64 - shown.seen;
        assert!(lost < 1e9 / REFRESH as f64 / late_every as f64 + 0.2, "one in {late_every}: {shown:.1?}");
        assert!(shown.repeated < 0.2 && shown.mistimed < 0.2, "one in {late_every}: {shown:.1?}");
    }
}

/// While the compositor has two pictures under way, a game's images come back
/// later: as soon as the card is done with the compositor's picture, which can
/// be nearly a refresh after the next frame was picked up.
#[test]
fn a_game_does_not_wait_for_images_while_the_compositors_pictures_take_long() {
    for part in [1.25, 1.8] {
        for (what, game) in [
            ("card limited", Game { processor: Spread(3.0, 3.9), card: Spread(10.4, 11.9), hitch_ms: 0 }),
            ("both", Game { processor: Spread(9.5, 12.3), card: Spread(9.5, 10.9), hitch_ms: 0 }),
        ] {
            let way = (REFRESH as f64 * part) as u64;
            let lead = move |_| (way + DRAWING + 600_000).min(REFRESH / 10 * 19);
            let quick = play_with(&game, 0.0, lead, 1_000_000, 0);
            let slow = play_with(&game, 0.0, lead, way, 0);
            println!("{what}, way {part}: {quick:.1?}\n    {slow:.1?}");
            assert!(slow.waited_ms < 60.0, "{what}, way {part}: {slow:.1?}");
            assert!((slow.age_ms - quick.age_ms).abs() < 0.5 && slow.fresh > quick.fresh - 0.5, "{what}, way {part}: {slow:.1?} instead of {quick:.1?}");
        }
    }
}
