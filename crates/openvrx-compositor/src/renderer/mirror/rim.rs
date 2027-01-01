//! How far the images of a program go, learnt from what was found in them.
//!
//! A black place near the edge of an image can be the program's mask, which
//! leaves out what the lens doesn't show, or just something black.  Only the
//! first stays where it is in the image while the head turns up and down and to
//! the sides.  So an image is believed to end somewhere when it has ended there
//! in nearly all directions, with the head turned in several ways, and there
//! has been light nowhere beyond.  Until that is so, and in a dark scene that
//! may be for ever, everything stays as it was.

use glam::{Quat, Vec2, Vec3};

use super::super::paint::rim::{Rims, WAYS};

/// How exactly an image has to end in the same place, in parts of its size.
const SAME: f32 = 0.005;
/// How far the head has to turn for that, up and down as well as to the sides,
/// in radians.  What stands still in the room is somewhere else by then.
const TURN: f32 = 0.05;
/// While the head turns faster than this, in radians per second, nothing counts:
/// the program's image is a little older than the head's place then, and its
/// edge is shifted with it.
const FAST: f32 = 0.45;
/// Longest between two looks that belong together.
const PAUSE_NS: u64 = 500_000_000;
/// It starts all over after this time, because something has been in the way.
const PATIENCE_NS: u64 = 15_000_000_000;
/// How many of the directions of a quarter of an image have to be sure.
const SURE: usize = WAYS / 4 * 4 / 5;
/// How much another end has to differ from the one that is believed.
const NEWS: f32 = 0.01;
/// How long most of a change takes, in seconds.
const EASE_S: f32 = 0.12;

/// What was found in one direction.
#[derive(Debug, Clone, Copy, Default)]
struct Way {
    /// Where it ended when it was seen to end here first, and the farthest since.
    first: f32,
    most: f32,
    /// How far the head was turned meanwhile, to the sides and up.
    turned: Option<[Vec2; 2]>,
}

impl Way {
    fn see(&mut self, end: f32, turned: Vec2) {
        if self.turned.is_none() || end > self.first + SAME {
            *self = Self { first: end, most: end, turned: Some([turned; 2]) };
        } else if end >= self.first - SAME {
            self.most = self.most.max(end);
            self.turned = self.turned.map(|[least, most]| [least.min(turned), most.max(turned)]);
        }
        // Closer to the middle: something dark is there right now.
    }

    fn is_sure(&self) -> bool {
        self.turned.is_some_and(|[least, most]| (most - least).min_element() >= TURN)
    }
}

/// Learns where the images end.
#[derive(Debug, Default)]
pub struct Learner {
    begun: Option<Begun>,
    last: Option<(Quat, u64)>,
}

#[derive(Debug)]
struct Begun {
    head: Quat,
    at_ns: u64,
    ways: [[Way; WAYS]; 2],
}

impl Learner {
    /// This was found in images that were drawn at `at_ns` for the head turned
    /// like this.  `least`: an end closer to the middle isn't the program's mask.
    /// `believed`: where they were found to end last.  Returns where the images
    /// end, whenever that is sure.
    pub fn see(&mut self, found: &Rims, least: &Rims, believed: &Rims, head: Quat, at_ns: u64) -> Option<Rims> {
        let last = self.last.replace((head, at_ns));
        let (before, before_ns) = last?;
        let passed_ns = at_ns.saturating_sub(before_ns);
        if passed_ns == 0 || passed_ns > PAUSE_NS {
            self.begun = None;
            return None;
        }
        if before.angle_between(head) / (passed_ns as f32 / 1e9) > FAST {
            return None;
        }
        if self.begun.as_ref().is_some_and(|begun| at_ns.saturating_sub(begun.at_ns) > PATIENCE_NS) {
            self.begun = None;
        }
        let begun = self.begun.get_or_insert_with(|| Begun { head, at_ns, ways: [[Way::default(); WAYS]; 2] });
        let ahead = begun.head.inverse() * head * Vec3::NEG_Z;
        for (eye, ways) in begun.ways.iter_mut().enumerate() {
            for (n, way) in ways.iter_mut().enumerate().filter(|(n, _)| found[eye][*n] >= least[eye][*n]) {
                way.see(found[eye][n], Vec2::new(ahead.x, ahead.y));
            }
        }
        let sure = |ways: &[Way; WAYS]| ways.chunks(WAYS / 4).all(|quarter| quarter.iter().filter(|way| way.is_sure()).count() >= SURE);
        if !begun.ways.iter().all(sure) {
            return None;
        }
        let known = begun.ways.map(|ways| ways.map(|way| way.is_sure().then_some(way.most)));
        let ends = [0, 1].map(|eye| filled(&known[eye], &believed[eye]));
        self.begun = None;
        Some(ends)
    }
}

/// Where nothing is known, it is as between the next two directions that are.
/// When those only say what is believed already, that stays: a dark place in the
/// room must not cut off a corner now and give it back later.
fn filled(known: &[Option<f32>; WAYS], believed: &[f32; WAYS]) -> [f32; WAYS] {
    std::array::from_fn(|n| {
        let next = |step: usize| {
            (0..WAYS).find_map(|k| {
                let way = (n + k * step) % WAYS;
                known[way].map(|end| (end, k as f32, (end - believed[way]).abs() <= NEWS))
            })
        };
        let (Some((after, there, same_after)), Some((before, back, same_before))) = (next(1), next(WAYS - 1)) else { return 0.0 };
        if known[n].is_none() && same_after && same_before {
            believed[n]
        } else if there + back > 0.0 {
            before + (after - before) * back / (there + back)
        } else {
            after
        }
    })
}

/// The ends that the picture goes by.  They change seldom, and not at once.
#[derive(Debug, Clone, PartialEq)]
pub struct Ends {
    pub now: Rims,
    /// Where they were found to end last.
    pub goal: Rims,
    at_ns: u64,
}

impl Ends {
    /// These, until others are found.
    pub fn new(ends: Rims) -> Self {
        Self { now: ends, goal: ends, at_ns: 0 }
    }

    /// The images are found to end here.  Returns whether that is news.
    pub fn learn(&mut self, ends: Rims) -> bool {
        let other = self.goal.iter().flatten().zip(ends.iter().flatten()).filter(|(old, new)| (*old - *new).abs() > NEWS).count();
        // One direction alone is something small in the way.
        if other > 1 {
            self.goal = ends;
        }
        other > 1
    }

    /// Go on to this time.  Returns whether anything is different now.
    pub fn go_on(&mut self, at_ns: u64) -> bool {
        let passed = at_ns.saturating_sub(std::mem::replace(&mut self.at_ns, at_ns)) as f32 / 1e9;
        if self.now == self.goal {
            return false;
        }
        let part = 1.0 - (-passed / EASE_S).exp();
        let mut left = 0f32;
        for (now, goal) in self.now.iter_mut().flatten().zip(self.goal.iter().flatten()) {
            *now += (goal - *now) * part;
            left = left.max((goal - *now).abs());
        }
        if left < 5e-4 {
            self.now = self.goal;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAST: Rims = [[0.35; WAYS]; 2];

    /// Somebody looks around, slowly.
    fn head(t: f32) -> Quat {
        Quat::from_rotation_y((t * 0.9).sin() * 0.2) * Quat::from_rotation_x((t * 0.63).sin() * 0.12)
    }

    /// Show an image for some seconds; return what is learnt, and when.
    fn watch(seconds: f32, head: impl Fn(f32) -> Quat, ends: impl Fn(f32, usize) -> f32) -> Option<(f32, Rims)> {
        let mut learner = Learner::default();
        (0..(seconds * 20.0) as u64).find_map(|n| {
            let t = n as f32 / 20.0;
            let found = [0, 1].map(|_| std::array::from_fn(|way| ends(t, way)));
            learner.see(&found, &LEAST, &[[0.5; WAYS]; 2], head(t), 1 + n * 50_000_000).map(|ends| (t, ends))
        })
    }

    #[test]
    fn a_mask_is_learnt_while_somebody_looks_around() {
        // Everything is dark on one side now and then, and a corner always.
        let ends = |t: f32, way: usize| if way == 9 || (t % 2.0 < 0.5 && way > 40) { 0.2 } else { 0.45 };
        let (after, ends) = watch(20.0, head, ends).expect("it is learnt");
        assert!((1.0..8.0).contains(&after), "after {after} s");
        assert!(ends.iter().flatten().all(|end| (end - 0.45).abs() < 1e-6), "{ends:?}");
        // Somebody who doesn't move can't tell it from a picture in the dark.
        assert!(watch(40.0, |_| Quat::IDENTITY, |_, _| 0.45).is_none());
        // Nor who only looks along the horizon.
        assert!(watch(40.0, |t| Quat::from_rotation_y((t * 0.9).sin() * 0.3), |_, _| 0.45).is_none());
    }

    #[test]
    fn what_stands_in_a_dark_room_is_no_mask() {
        // A bright screen, or a round lamp, that fills most of the image.
        for round in [false, true] {
            let ends = |t: f32, way: usize| {
                let ahead = head(t).inverse() * Vec3::NEG_Z;
                let middle = Vec2::new(ahead.x, -ahead.y) / -ahead.z / 2.2;
                let ray = Vec2::from_angle(way as f32 / WAYS as f32 * std::f32::consts::TAU);
                if round {
                    let along = ray.dot(middle);
                    return along + (along * along - middle.length_squared() + 0.42 * 0.42).sqrt();
                }
                let far = |along: f32, middle: f32| (middle * along.signum() + 0.43) / along.abs().max(1e-6);
                far(ray.x, middle.x).min(far(ray.y, middle.y))
            };
            assert!(watch(120.0, head, ends).is_none(), "round {round}");
        }
        assert!(watch(60.0, head, |_, _| 0.0).is_none(), "nothing at all");
    }

    #[test]
    fn something_dark_in_a_corner_leaves_the_picture_as_it_is() {
        // An image that is there to its edges, and nothing but black by one of
        // its corners most of the time.
        let whole: [f32; WAYS] = std::array::from_fn(|way| {
            let ray = Vec2::from_angle(way as f32 / WAYS as f32 * std::f32::consts::TAU);
            0.5 / ray.abs().max_element()
        });
        let (mut learner, mut ends) = (Learner::default(), Ends::new([whole; 2]));
        for n in 0..1200u64 {
            let t = n as f32 / 20.0;
            let found = std::array::from_fn(|way| if t % 10.0 < 7.0 && (7..10).contains(&way) { 0.2 } else { whole[way] });
            if let Some(found) = learner.see(&[found; 2], &LEAST, &ends.goal, head(t), 1 + n * 50_000_000) {
                assert!(!ends.learn(found), "after {t} s: {:?} instead of {:?}", &found[0][7..10], &whole[7..10]);
            }
        }
    }

    #[test]
    fn the_picture_changes_once_and_not_at_once() {
        let mut ends = Ends::new([[0.5; WAYS]; 2]);
        assert!(!ends.go_on(1_000_000_000));
        assert!(!ends.learn([[0.495; WAYS]; 2]));
        assert!(!ends.go_on(1_010_000_000), "that is the same");
        assert!(ends.learn([[0.45; WAYS]; 2]));
        assert!(ends.go_on(1_020_000_000));
        assert!(ends.now[0][0] < 0.5 && ends.now[0][0] > 0.49, "{}", ends.now[0][0]);
        let steps = (1..200u64).take_while(|n| ends.go_on(1_020_000_000 + n * 10_000_000)).count();
        assert!((20..90).contains(&steps) && ends.now == [[0.45; WAYS]; 2], "{steps}");
    }
}
