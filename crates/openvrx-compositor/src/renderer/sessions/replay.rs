//! Games with the times that were measured on a real headset, played at the
//! frame loop's pace against the real tickets, blocks and fences.  Only time
//! is made up, so a minute takes a moment and comes out the same every time.
//!
//! The headset is a first Vive, which refreshes 89.53 times per second.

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

/// What some frames of a game need on top of the usual, in milliseconds.
#[derive(Clone, Copy, Default)]
struct Odd {
    /// One in so many frames, 0 for none.
    every: u64,
    /// Not at even distances but anywhere, so that some lie close together.
    scattered: bool,
    /// Before it begins, while it draws, and on the graphics card.
    begins: f64,
    processor: f64,
    card: f64,
    /// After it handed the frame over, until it asks for its next ticket.
    after: f64,
    /// Refreshes between the frames that the game begins by its own clock, 0
    /// without one, and where within a refresh it does.
    beat: f64,
    phase: f64,
}

/// Refreshes without a new frame of the game, by the reason that was found.
#[derive(Debug, Default)]
struct Reasons {
    on_card: u32,
    drawing: u32,
    not_begun: u32,
    no_ticket: u32,
    /// How long after the pick-up missing frames were finished, in milliseconds.
    overdue_ms: Vec<f64>,
    /// All of them.
    repeated: u32,
    /// How often a new frame came this many refreshes after the one before, the
    /// last for more.
    apart: [u32; 6],
}

impl Reasons {
    fn note(&mut self, doing: &Doing) {
        self.overdue_ms.extend(doing.overdue_ns.map(|ns| ns as f64 / 1e6));
        self.repeated += u32::from(!doing.fresh);
        match doing.without {
            None => assert!(doing.fresh, "a refresh without a frame has a reason"),
            Some(_) if doing.fresh => panic!("there was one"),
            Some(Without::OnCard) => self.on_card += 1,
            Some(Without::Drawing) => self.drawing += 1,
            Some(Without::NotBegun) => self.not_begun += 1,
            Some(Without::NoTicket) => self.no_ticket += 1,
        }
    }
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
    play_odd(game, limit, lead, |_| DRAWING, way_ns, late_every, Odd::default()).0
}

/// The same with frames that need more than the others, and why the game had no
/// frame at some refreshes.  `drawing` is how long the compositor itself needs at
/// a refresh until it can give out tickets.
fn play_odd(
    game: &Game,
    limit: f32,
    lead: impl Fn(u64) -> u64,
    drawing: impl Fn(u64) -> u64,
    way_ns: u64,
    late_every: u64,
    odd: Odd,
) -> (Shown, Reasons) {
    let mut reasons = Reasons::default();
    let extra = |frame: u64, ms: f64| {
        let n = if odd.scattered { Spread(1e3, 2e3).of(frame, 53) } else { frame };
        if odd.every != 0 && n.is_multiple_of(odd.every) { (ms * 1e6) as u64 } else { 0 }
    };
    // When it has seen the ticket that it begins a while later.
    let mut seen_ticket = (0, 0);
    // Until when it is busy with something else after a frame.
    let mut busy_until = 0;
    let (beat, mut next_beat) = ((odd.beat * REFRESH as f64) as u64, ((10.0 + odd.phase) * REFRESH as f64) as u64);
    let mut last_fresh = 0;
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
    // It has started already.  How that goes is in [`super::loads`].
    session.presence.frame(now_ns);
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
            if ticket.index != seen_ticket.0 {
                seen_ticket = (ticket.index, now_ns);
            }
            if ticket.index > block.begun.load(Ordering::Acquire) && now_ns >= busy_until && (beat == 0 || now_ns >= next_beat) && now_ns >= seen_ticket.1 + extra(ticket.index, odd.begins) {
                block.taken.store(ticket.index as u32, Ordering::Release);
                block.begun.store(ticket.index, Ordering::Release);
                while beat != 0 && next_beat <= now_ns {
                    next_beat += beat;
                }
                let hitch = if ticket.index.is_multiple_of(90) { game.hitch_ms * 1_000_000 } else { 0 };
                working = Some((ticket, now_ns, now_ns + game.processor.of(ticket.index, 1) + hitch + extra(ticket.index, odd.processor)));
            }
        }
        if let Some((ticket, began_ns, _)) = working.filter(|(_, _, ready_ns)| *ready_ns <= now_ns) {
            // The image it needs was last used by this frame.
            let used = (submitted + 1).saturating_sub(IMAGES);
            if used == 0 || used < block.latched.load(Ordering::Acquire) {
                let begins_ns = frames.last().map_or(0, |(_, _, done_ns)| *done_ns).max(now_ns);
                frames.push((ticket, began_ns, begins_ns + game.card.of(ticket.index, 7) + extra(ticket.index, odd.card)));
                submitted = block.submit(FrameSubmission { frame: ticket.index, fence_value: submitted + 1, ..Default::default() });
                busy_until = now_ns + extra(ticket.index, odd.after);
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
            session.look(now_ns, vsync.time_ns, REFRESH);
            let taken = session.take(now_ns, vsync.time_ns + PHOTONS, pictures.len() as u64 - 1, |_, _| {});
            session.presence.is_here(now_ns, false);
            pictures.push(now_ns + drawing(refresh) + way_ns);
            let left_out = late_every != 0 && refresh.is_multiple_of(late_every);
            if !left_out && session.ledger.stats.shown > last_seen {
                last_seen = session.ledger.stats.shown;
                seen += u32::from(refresh >= FIRST);
            }
            if refresh >= FIRST {
                let doing = session.doing(now_ns);
                assert_eq!(doing.fresh, taken);
                reasons.note(&doing);
                if taken {
                    reasons.apart[(refresh - last_fresh).min(5) as usize] += 1;
                    last_fresh = refresh;
                    let (ticket, began_ns, _) = frames[session.ledger.stats.shown as usize - 1];
                    fresh += 1;
                    mistimed += u32::from((ticket.display_time_ns - PHOTONS).abs_diff(vsync.time_ns) > REFRESH / 2);
                    ages.push(vsync.time_ns - began_ns);
                } else {
                    repeated += 1;
                }
            }
        }
        if picked_up && now_ns + lead_ns >= vsync.time_ns + drawing(refresh) {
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
    let shown = Shown { fresh: per_second(fresh), seen: per_second(seen), repeated: per_second(repeated), mistimed: per_second(mistimed), age_ms, waited_ms };
    (shown, reasons)
}

/// The game of the log whose lost frames nothing explained: far quicker than a
/// refresh nearly always.
const QUICK: Game = Game { processor: Spread(3.0, 4.0), card: Spread(1.5, 2.0), hitch_ms: 0 };

/// Play it with some odd frames, and say why it had none at some refreshes.
fn lost(odd: Odd) -> Reasons {
    let (shown, mut reasons) = play_odd(&QUICK, 0.0, steady, |_| DRAWING, 1_000_000, 0, odd);
    println!("{shown:.1?}\n    {reasons:.1?}");
    assert_eq!(reasons.on_card + reasons.drawing + reasons.not_begun + reasons.no_ticket, reasons.repeated);
    reasons.overdue_ms.sort_by(f64::total_cmp);
    reasons
}

#[test]
fn a_game_that_is_always_in_time_lost_nothing() {
    let reasons = lost(Odd::default());
    assert_eq!((reasons.repeated, reasons.overdue_ms.len()), (0, 0));
}

/// Now and then a frame needs 11 to 12 ms in all: planned for the next refresh all
/// the same, and ready a moment after it was looked for.
#[test]
fn frames_that_are_just_too_slow_are_found_where_they_got_stuck() {
    let card = lost(Odd { every: 200, card: 6.5, ..Odd::default() });
    assert!(card.repeated >= 8 && card.on_card * 10 >= card.repeated * 9, "{card:.1?}");
    let middle = card.overdue_ms[card.overdue_ms.len() / 2];
    assert!((0.1..2.0).contains(&middle), "{card:.1?}");
    let drawing = lost(Odd { every: 200, processor: 9.0, ..Odd::default() });
    assert!(drawing.repeated >= 8 && drawing.drawing * 10 >= drawing.repeated * 9, "{drawing:.1?}");
}

#[test]
fn frames_that_are_begun_too_late_are_not_taken_for_slow_ones() {
    for begins in [8.0, 10.0, 12.0] {
        let reasons = lost(Odd { every: 200, begins, ..Odd::default() });
        assert!(reasons.repeated >= 8 && reasons.not_begun * 10 >= reasons.repeated * 9, "{begins}: {reasons:.1?}");
    }
}

#[test]
fn a_rare_long_frame_on_the_card_accounts_for_all_it_holds_up() {
    let reasons = lost(Odd { every: 300, card: 40.0, ..Odd::default() });
    assert!(reasons.repeated >= 12 && reasons.on_card * 10 >= reasons.repeated * 7, "{reasons:.1?}");
    assert!(reasons.overdue_ms.last().is_some_and(|most| *most > 25.0), "{reasons:.1?}");
}

/// Under a limit the refreshes in between get no ticket.
#[test]
fn a_limit_is_not_taken_for_a_slow_game() {
    let (_, reasons) = play_odd(&QUICK, 45.0, steady, |_| DRAWING, 1_000_000, 0, Odd::default());
    assert!(reasons.repeated > 900 && reasons.no_ticket == reasons.repeated, "{reasons:.1?}");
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

/// A compositor that starts 6.9 to 7.6 ms before a refresh and changes that all
/// the time, as in the log of a headset with 90 Hz.
fn wandering(refresh: u64) -> u64 {
    6_900_000 + Spread(0.3, 0.6).of(refresh, 31).min(700_000)
}

/// Frames that nearly fill a refresh, and tickets that come sooner or later
/// after the pick-up, because the compositor's own work isn't always as quick.
/// The game went back and forth between two plans, and every time a refresh had
/// no frame: "200 refreshes had no new frame, 200 without a ticket" in the
/// 30 seconds of a log.
#[test]
fn a_game_at_the_edge_stays_with_one_plan() {
    // The graphics card and the compositor's own work, and the refreshes of the
    // 2000 that had no frame when a plan was made anew for each ticket.
    let games = [
        (4.0, Spread(0.6, 1.5), 30),
        (4.0, Spread(0.8, 2.2), 126),
        (4.5, Spread(0.6, 1.5), 78),
        (4.5, Spread(0.8, 2.2), 168),
        (5.0, Spread(0.6, 1.5), 12),
        (5.0, Spread(0.8, 2.2), 10),
    ];
    for (card, own, before) in games {
        let game = Game { processor: Spread(3.0, 3.6), card: Spread(card, card + 0.8), hitch_ms: 0 };
        let drawing = |refresh| own.of(refresh, 41).min(3_000_000);
        let (shown, reasons) = play_odd(&game, 0.0, wandering, drawing, 1_000_000, 0, Odd::default());
        println!("card {card}, own work {} to {}: {before} refreshes without a frame before, {} now; {:.1} ms old", own.0, own.1, reasons.repeated, shown.age_ms);
        assert!(reasons.repeated <= 5, "{reasons:.1?}");
        assert!(shown.mistimed < 0.2, "{shown:.1?}");
    }
}

/// The same compositor, and games with a few milliseconds to spare: they draw for
/// the very next refresh and get their tickets at once, so their frames are no
/// older than a refresh, the compositor's lead and what is left of its own work.
#[test]
fn a_game_that_clearly_fits_is_always_drawn_for_the_next_refresh() {
    for card in [1.5, 3.0] {
        let game = Game { processor: Spread(3.0, 3.6), card: Spread(card, card + 0.8), hitch_ms: 0 };
        let drawing = |refresh| Spread(0.8, 2.2).of(refresh, 41).min(3_000_000);
        let (shown, reasons) = play_odd(&game, 0.0, wandering, drawing, 1_000_000, 0, Odd::default());
        println!("card {card}: {shown:.1?}");
        assert_eq!(reasons.repeated, 0, "{reasons:.1?}");
        assert!(shown.age_ms < 18.0, "{shown:.1?}");
    }
}

/// The game of a player who saw it stutter, on a first Vive: far quicker than a
/// refresh, but now and then it does something else for a while after a frame, and
/// asks for the next one late.
const STUTTERS: Game = Game { processor: Spread(5.4, 7.0), card: Spread(1.1, 2.2), hitch_ms: 0 };

/// 35 of its 37 pauses of 16 ms cost a refresh, "without a ticket" as in the log.
#[test]
fn a_game_that_asks_late_catches_up() {
    for (after, most) in [(4.0, 3), (8.0, 4), (12.0, 1), (14.0, 1), (16.0, 3), (20.0, 26)] {
        let drawing = |refresh| Spread(0.6, 1.0).of(refresh, 41).min(1_700_000);
        let odd = Odd { every: 53, after, ..Odd::default() };
        let (shown, reasons) = play_odd(&STUTTERS, 0.0, |_| 4_100_000, drawing, 1_000_000, 0, odd);
        println!("{after} ms: {} of 37 cost a refresh, {:.1} ms old; {reasons:.1?}", reasons.repeated, shown.age_ms);
        assert!(reasons.repeated <= most && shown.mistimed < 0.2, "{after} ms: {shown:.1?} {reasons:.1?}");
        assert!(shown.age_ms < 26.0, "{after} ms: {shown:.1?}");
    }
}

/// Two of them a second, whatever held them up.
#[test]
fn frames_that_often_just_miss_a_refresh_get_more_time() {
    for odd in [Odd { card: 6.5, ..Odd::default() }, Odd { processor: 9.0, ..Odd::default() }, Odd { begins: 10.0, ..Odd::default() }] {
        let reasons = lost(Odd { every: 40, ..odd });
        assert!(reasons.repeated <= 2, "{reasons:.1?}");
    }
}

/// Under a limit too, a frame has every second refresh for itself.
#[test]
fn catching_up_keeps_to_a_limit() {
    let odd = Odd { every: 53, after: 16.0, ..Odd::default() };
    let shown = play_odd(&STUTTERS, 45.0, |_| 4_100_000, |_| DRAWING, 1_000_000, 0, odd).0;
    assert!((44.0..45.0).contains(&shown.fresh) && shown.mistimed < 0.2, "{shown:.1?}");
}

/// Later than that, frames under a limit miss their refresh as well.  More time
/// helps them only if it isn't waited away.
#[test]
fn a_limited_game_that_asks_late_becomes_even_too() {
    // Frames that came a refresh late, and later than that.  Before it were 21
    // and none, and 9 and 13.  30 ms are too long to be made up for.
    for (after, late, later) in [(25.0, 12, 0), (30.0, 30, 3)] {
        let odd = Odd { every: 53, after, ..Odd::default() };
        let (shown, reasons) = play_odd(&STUTTERS, 45.0, |_| 4_100_000, |_| DRAWING, 1_000_000, 0, odd);
        println!("{after} ms: apart {:?}, {:.1} ms old", reasons.apart, shown.age_ms);
        assert!(reasons.apart[3] <= late && reasons.apart[4] <= later, "{after} ms: {:?}", reasons.apart);
    }
}

/// A game that limits itself to half the rate, or needs that long, shows its
/// frames as evenly as it draws them.
#[test]
fn a_game_with_its_own_slower_rhythm_is_shown_evenly() {
    let game = |processor, card| Game { processor: Spread(processor, processor + 1.0), card: Spread(card, card + 1.0), hitch_ms: 0 };
    for (what, game) in [("quick", QUICK), ("5 and 9 ms", game(5.0, 9.0)), ("3 and 8 ms", game(3.0, 8.0))] {
        for phase in (0..10).map(|n| f64::from(n) / 10.0) {
            let (shown, reasons) = play_odd(&game, 0.0, steady, |_| DRAWING, 1_000_000, 0, Odd { beat: 2.0, phase, ..Odd::default() });
            println!("{what}, phase {phase}: apart {:?}, {shown:.1?}", reasons.apart);
            assert!(reasons.apart[2] >= 980, "{what}, phase {phase}: {:?}", reasons.apart);
        }
    }
    // 23 ms and a bit for every frame: a little more than two refreshes.
    let (shown, reasons) = play_odd(&QUICK, 0.0, steady, |_| DRAWING, 1_000_000, 0, Odd { every: 1, after: 20.0, ..Odd::default() });
    println!("busy: apart {:?}, {shown:.1?}", reasons.apart);
    assert!(reasons.apart[1] < 5, "{:?}", reasons.apart);
}

/// Its next ticket is there already while the frame that is missing is drawn, and
/// after that nothing more is lost.
#[test]
fn a_hitch_costs_no_more_than_it_has_to_and_is_named() {
    let own = |refresh| Spread(0.6, 1.5).of(refresh, 41).min(3_000_000);
    // Refreshes without a frame for each of 20 hitches.
    for (what, game, most) in [
        ("quick", QUICK, 3.5),
        ("5 and 9 ms", Game { processor: Spread(5.0, 6.0), card: Spread(9.0, 10.0), hitch_ms: 0 }, 3.6),
    ] {
        let (_, reasons) = play_odd(&game, 0.0, steady, own, 1_000_000, 0, Odd { every: 100, processor: 40.0, ..Odd::default() });
        println!("{what}: {reasons:.1?}");
        assert!(f64::from(reasons.repeated) <= most * 20.0, "{what}: {reasons:.1?}");
        assert!(reasons.drawing >= 40 && reasons.not_begun <= 6 && reasons.no_ticket <= 8, "{what}: {reasons:.1?}");
    }
}

/// The same player's next log: frames of 5 ms in all, and yet 75 to 244 of the
/// 2685 refreshes of quiet half minutes had none, every one "without a ticket".
/// One in 28 to one in 11 tickets was begun late, at no even distances.
#[test]
fn a_game_that_asks_late_often_and_unevenly_catches_up() {
    let game = Game { processor: Spread(3.0, 4.5), card: Spread(2.0, 3.6), hitch_ms: 0 };
    for every in [28, 11] {
        // 50, 65, 64 and 70 of the 2000 were lost before with one in 28, and 0,
        // 123, 143 and 142 with one in 11.
        let most = if every == 28 { [4, 4, 25, 55] } else { [2, 6, 40, 95] };
        for (begins, most) in [7.0, 9.0, 12.0, 15.0].into_iter().zip(most) {
            let drawing = |refresh| Spread(0.7, 1.0).of(refresh, 41).min(1_700_000);
            let odd = Odd { every, scattered: true, begins, ..Odd::default() };
            let (shown, reasons) = play_odd(&game, 0.0, |_| 4_100_000, drawing, 1_000_000, 0, odd);
            println!("one in {every}, {begins} ms: {} of 2000 lost ({} without a ticket), {:.1} ms old, apart {:?}", reasons.repeated, reasons.no_ticket, shown.age_ms, reasons.apart);
            assert!(reasons.repeated <= most, "one in {every}, {begins} ms: {reasons:.1?}");
        }
    }
}
