//! The boundary appears and disappears over time and not from one refresh to
//! the next, whatever made it do so: a controller that is found again right
//! at a wall, the dashboard, or somebody who steps outside.

use super::picture::{BoundaryLook, MAX_BOUNDARY_DEVICES};

/// Time a part takes to appear.  Short: it warns somebody who may be moving
/// fast.
const APPEAR_SECONDS: f32 = 0.1;
/// Time it takes to disappear.
const VANISH_SECONDS: f32 = 0.45;
/// Time all of it takes to change its colour or to appear with the
/// dashboard.
const WHOLE_SECONDS: f32 = 0.25;
/// What is closer than this to where a device was at the last refresh is the
/// same device, metres.
const SAME: f32 = 0.5;

/// Somebody at the edge, as the picture had it last.
#[derive(Debug, Clone, Copy)]
struct Guest {
    device: [f32; 4],
    touch: [f32; 4],
}

impl Guest {
    fn distance(&self, other: &Guest) -> f32 {
        let across = |i: usize| self.device[i] - other.device[i];
        across(0).hypot(across(1)).hypot(self.touch[0] - other.touch[0])
    }
}

/// How much of the boundary is there at the moment.
#[derive(Debug, Default)]
pub struct Reveal {
    guests: Vec<Guest>,
    everywhere: f32,
    warned: f32,
    moved: f32,
    at_ns: u64,
}

fn towards(value: f32, goal: f32, seconds: f32) -> f32 {
    if value < goal {
        (value + seconds / APPEAR_SECONDS).min(goal)
    } else {
        (value - seconds / VANISH_SECONDS).max(goal)
    }
}

fn evenly(value: f32, goal: f32, seconds: f32) -> f32 {
    value + (goal - value).clamp(-seconds / WHOLE_SECONDS, seconds / WHOLE_SECONDS)
}

impl Reveal {
    /// Go on to `now_ns`.  `look` is the boundary as it should be, and
    /// becomes what it is on its way there; `speed` is that of its pattern in
    /// cells a second.
    pub fn follow(&mut self, look: Option<&mut BoundaryLook>, speed: f32, now_ns: u64) {
        // A pause of the compositor doesn't count as time that passed.
        let seconds = (now_ns.saturating_sub(self.at_ns) as f32 / 1e9).min(0.05);
        self.at_ns = now_ns;
        let Some(look) = look else {
            *self = Self { moved: self.moved, at_ns: now_ns, ..Self::default() };
            return;
        };
        // After so many cells the pattern looks the same again.
        self.moved = (self.moved + speed * seconds).fract();
        self.everywhere = evenly(self.everywhere, look.everywhere, seconds);
        self.warned = evenly(self.warned, look.warning[3], seconds);

        let mut before = std::mem::take(&mut self.guests);
        // Places that nobody has are zero, also how far they reach.
        let there = look.devices.iter().zip(&look.touches).filter(|(device, _)| device[3] > 0.0);
        for (device, touch) in there {
            let mut guest = Guest { device: *device, touch: *touch };
            let nearest = (0..before.len()).min_by(|a, b| before[*a].distance(&guest).total_cmp(&before[*b].distance(&guest)));
            let last = nearest.filter(|i| before[*i].distance(&guest) < SAME).map(|i| before.swap_remove(i));
            let (strength, heat) = last.map_or((0.0, 0.0), |last| (last.device[2], last.touch[1]));
            guest.device[2] = towards(strength, device[2], seconds);
            guest.touch[1] = towards(heat, touch[1], seconds);
            self.guests.push(guest);
        }
        // Who is gone fades away where they were last.
        for mut gone in before {
            gone.device[2] = towards(gone.device[2], 0.0, seconds);
            gone.touch[1] = towards(gone.touch[1], 0.0, seconds);
            if (gone.device[2] > 0.0 || gone.touch[1] > 0.0) && self.guests.len() < MAX_BOUNDARY_DEVICES {
                self.guests.push(gone);
            }
        }

        look.moved = self.moved;
        look.everywhere = self.everywhere;
        look.warning[3] = self.warned;
        (look.devices, look.touches) = Default::default();
        for ((device, touch), guest) in look.devices.iter_mut().zip(&mut look.touches).zip(&self.guests) {
            (*device, *touch) = (guest.device, guest.touch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refresh at 100 Hz.
    const REFRESH: u64 = 10_000_000;

    fn look(devices: &[[f32; 2]]) -> BoundaryLook {
        let mut look = BoundaryLook::default();
        for (i, [x, strength]) in devices.iter().enumerate() {
            look.devices[i] = [*x, 0.0, *strength, 1.0];
            look.touches[i] = [1.0, *strength, 0.6, 0.0];
        }
        look
    }

    /// The strengths after some refreshes, and the time.
    fn after(reveal: &mut Reveal, now: &mut u64, refreshes: u32, wanted: &BoundaryLook) -> BoundaryLook {
        let mut shown = *wanted;
        for _ in 0..refreshes {
            *now += REFRESH;
            shown = *wanted;
            reveal.follow(Some(&mut shown), 0.0, *now);
        }
        shown
    }

    #[test]
    fn it_appears_fast_and_disappears_slowly() {
        let (mut reveal, mut now) = (Reveal::default(), 0);
        let near = look(&[[0.0, 1.0]]);
        let first = after(&mut reveal, &mut now, 1, &near);
        assert!(first.devices[0][2] > 0.05 && first.devices[0][2] < 0.2, "{:?}", first.devices[0]);
        let shown = after(&mut reveal, &mut now, 10, &near);
        assert_eq!((shown.devices[0], shown.touches[0]), (near.devices[0], near.touches[0]), "all of it after a tenth of a second");
        let away = look(&[[0.0, 0.0]]);
        let fading = after(&mut reveal, &mut now, 20, &away).devices[0][2];
        assert!(fading > 0.4 && fading < 0.7, "{fading}");
        assert!(!after(&mut reveal, &mut now, 40, &away).shows());
    }

    #[test]
    fn a_walk_to_the_wall_is_followed_at_once() {
        let (mut reveal, mut now) = (Reveal::default(), 0);
        // 0.7 m in half a second.
        for step in 0..=50 {
            let strength = step as f32 / 50.0;
            let shown = after(&mut reveal, &mut now, 1, &look(&[[step as f32 * 0.014, strength]]));
            assert!((shown.devices[0][2] - strength).abs() < 1e-5, "{step}");
        }
    }

    #[test]
    fn a_device_that_is_lost_fades_where_it_was_and_the_others_stay() {
        let (mut reveal, mut now) = (Reveal::default(), 0);
        after(&mut reveal, &mut now, 20, &look(&[[-2.0, 1.0], [2.0, 0.8]]));
        // The second one is the first now.
        let shown = after(&mut reveal, &mut now, 1, &look(&[[2.0, 0.8]]));
        assert_eq!(shown.devices[0][..3], [2.0, 0.0, 0.8]);
        assert_eq!(shown.devices[1][0], -2.0);
        assert!(shown.devices[1][2] > 0.9 && shown.devices_used() == 2);
        let shown = after(&mut reveal, &mut now, 60, &look(&[[2.0, 0.8]]));
        assert_eq!(shown.devices_used(), 1);
    }

    #[test]
    fn a_lost_device_that_only_warned_fades_away_too() {
        let (mut reveal, mut now) = (Reveal::default(), 0);
        let mut warns = look(&[[0.0, 0.0]]);
        warns.touches[0][1] = 1.0;
        after(&mut reveal, &mut now, 20, &warns);
        let shown = after(&mut reveal, &mut now, 10, &look(&[]));
        assert!(shown.touches[0][1] > 0.6 && shown.devices_used() == 1, "{:?}", shown.touches[0]);
        assert_eq!(after(&mut reveal, &mut now, 60, &look(&[])).devices_used(), 0);
    }

    #[test]
    fn the_whole_boundary_and_its_colour_change_over_time() {
        let (mut reveal, mut now) = (Reveal::default(), 0);
        let mut whole = look(&[]);
        (whole.everywhere, whole.warning[3]) = (1.0, 1.0);
        let shown = after(&mut reveal, &mut now, 10, &whole);
        assert!(shown.everywhere > 0.2 && shown.everywhere < 0.6 && shown.warning[3] < 0.6, "{shown:?}");
        let shown = after(&mut reveal, &mut now, 30, &whole);
        assert_eq!((shown.everywhere, shown.warning[3]), (1.0, 1.0));
        // Switched off and on again it starts from nothing.
        reveal.follow(None, 0.0, now);
        assert!(after(&mut reveal, &mut now, 1, &whole).everywhere < 0.2);
    }

    #[test]
    fn a_pause_is_no_jump_and_the_pattern_moves_evenly() {
        let mut reveal = Reveal::default();
        let mut shown = look(&[[0.0, 1.0]]);
        reveal.follow(Some(&mut shown), 0.5, 60_000_000_000);
        assert!(shown.devices[0][2] <= 0.5 && shown.moved <= 0.025 + 1e-6, "{shown:?}");
        let mut now = 60_000_000_000;
        let start = shown.moved;
        for _ in 0..50 {
            now += REFRESH;
            reveal.follow(Some(&mut shown), 0.5, now);
        }
        assert!((shown.moved - start - 0.25).abs() < 1e-3);
        for _ in 0..500 {
            now += REFRESH;
            reveal.follow(Some(&mut shown), 0.5, now);
            assert!((0.0..1.0).contains(&shown.moved));
        }
    }
}
