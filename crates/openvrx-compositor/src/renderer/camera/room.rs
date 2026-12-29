//! Where the things are that the camera sees, as well as one number can say
//! it.
//!
//! The camera isn't where the eyes are, and between two of its pictures the
//! head goes on moving.  Both only matter for what is near, so somebody has to
//! say how near things are.  The floor is known, and most of the rest is about
//! as far away as the walls: a round wall that stands on the floor around the
//! head comes close to that ([`RoomShape`]).

use glam::{Affine3A, Vec3};
use openvrx_config::camera::USUAL_ROOM_DISTANCE;
use openvrx_core::camera::CameraInfo;
use openvrx_ipc::shared::Placement;

use crate::renderer::picture::RoomShape;

/// Cameras further from the middle of the head than this, or from each other,
/// in metres, aren't on it.
const ON_HEAD: f32 = 0.25;
/// What the pictures say about the distance of things counts within this.
const BELIEVED: std::ops::RangeInclusive<f32> = 0.8..=12.0;
/// The seconds it takes to go most of the way to another distance.  A sudden
/// one would be seen as a jump.
const FOLLOWS_SECS: f32 = 0.7;
/// Not shown for so long, the camera begins with the right distance.
const FORGOTTEN_NS: u64 = 500_000_000;
/// How high above the floor a head may be.  Otherwise the floor isn't where
/// the room says, as before anybody has set the room up.
const HEAD_HEIGHT: std::ops::Range<f32> = 0.1..2.8;
/// Nobody moves further than this, in metres, between the taking of a picture
/// and the last time it is shown.  From there to twice as much less and less
/// is believed: a jump is one of the tracking.
const MOVED: f32 = 0.25;
/// The same for the time in which one picture is taken.
const MOVED_WHILE_TAKEN: f32 = 0.1;

/// Why the places of the cameras on the head can't be used, in words for the
/// log.
pub(super) fn doubt(info: &CameraInfo) -> Option<String> {
    let mut places = info.to_head[..info.layout.cameras()].iter();
    let Some(places) = places.try_fold(Vec::new(), |mut all, place: &Option<Affine3A>| {
        all.push(Vec3::from(place.as_ref()?.translation));
        Some(all)
    }) else {
        return Some("the driver doesn't say where the camera is on the headset".into());
    };
    let far = |distance: f32| distance > ON_HEAD;
    if let Some(place) = places.iter().find(|place| far(place.length())) {
        return Some(format!("the driver says that a camera is at {place} m on the headset, which can't be"));
    }
    let apart = places.first().zip(places.last()).map_or(0.0, |(first, last)| first.distance(*last));
    far(apart).then(|| format!("the driver says that the headset's cameras are {apart:.2} m apart, which can't be"))
}

/// The distance of the room, which only changes slowly.
#[derive(Default)]
pub(super) struct Distance {
    /// The last one the pictures told.
    measured: Option<f32>,
    /// What is shown, as one over metres, which is what the eyes see of it,
    /// and when.
    shown: Option<(u64, f32)>,
}

impl Distance {
    /// The camera has stopped: the next pictures may be of another room.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// What a new picture says.
    pub fn learn(&mut self, measured: Option<f32>) {
        // One that says nothing takes nothing back.
        self.measured = measured.filter(|metres| metres.is_finite() && *metres > 0.0).or(self.measured);
    }

    /// The one to show at `now_ns`.  `chosen` by the user, or 0.
    pub fn at(&mut self, now_ns: u64, chosen: f32) -> f32 {
        let believed = self.measured.map(|metres| metres.clamp(*BELIEVED.start(), *BELIEVED.end()));
        let wanted = 1.0 / if chosen > 0.0 { chosen } else { believed.unwrap_or(USUAL_ROOM_DISTANCE) };
        let near = match self.shown {
            Some((last_ns, near)) if now_ns.saturating_sub(last_ns) < FORGOTTEN_NS => {
                let secs = now_ns.saturating_sub(last_ns) as f32 / 1e9;
                near + (wanted - near) * (1.0 - (-secs / FOLLOWS_SECS).exp())
            }
            _ => wanted,
        };
        self.shown = Some((now_ns, near));
        1.0 / near
    }
}

/// Where the head was when the first and the last row of a picture were taken,
/// given where it is `now`.  How it was turned is always known; where it was,
/// only while it is tracked (`placed`) and doesn't jump.  As far as that isn't
/// known, it was where it is now.
pub(super) fn heads_then(heads: [Placement; 2], placed: bool, now: &Placement) -> [Placement; 2] {
    let [first, last] = heads.map(|head| head.translation());
    let off = first.lerp(last, 0.5).distance(now.translation());
    if placed && off <= MOVED && first.distance(last) <= MOVED_WHILE_TAKEN {
        return heads;
    }
    let share = if placed && first.distance(last) <= MOVED_WHILE_TAKEN { (2.0 - off / MOVED).clamp(0.0, 1.0) } else { 0.0 };
    heads.map(|head| {
        let there = head.translation();
        let believed = if share > 0.0 { now.translation().lerp(there, share) } else { now.translation() };
        Placement::new(believed, head.rotation())
    })
}

/// The room around a head that was there while a picture was taken.  `floor`:
/// its height, if it is known, wherever the head is.
pub(super) fn shape(heads: &[Placement; 2], distance: f32, floor: Option<f32>) -> RoomShape {
    let middle = heads[0].translation().lerp(heads[1].translation(), 0.5);
    RoomShape { middle, distance, floor: floor.filter(|floor| HEAD_HEIGHT.contains(&(middle.y - floor))) }
}

#[cfg(test)]
mod tests {
    use glam::Quat;
    use openvrx_core::camera::FrameLayout;

    use super::*;

    const MS: u64 = 1_000_000;

    fn at(x: f32) -> Placement {
        Placement::new(Vec3::new(x, 1.6, 0.0), Quat::from_rotation_y(x))
    }

    #[test]
    fn cameras_that_arent_on_the_head_are_doubted() {
        let info = |places: [Option<f32>; 2]| CameraInfo {
            layout: FrameLayout::LeftRight,
            to_head: places.map(|x| x.map(|x| Affine3A::from_translation(Vec3::new(x, 0.0, -0.06)))),
            ..CameraInfo::default()
        };
        assert_eq!(doubt(&info([Some(-0.06), Some(0.06)])), None);
        assert!(doubt(&info([Some(-0.06), None])).is_some_and(|why| why.contains("doesn't say")));
        assert!(doubt(&info([Some(-0.06), Some(0.3)])).is_some_and(|why| why.contains("at [0.3, 0, -0.06] m")));
        assert!(doubt(&info([Some(-0.15), Some(0.15)])).is_some_and(|why| why.contains("0.30 m apart")));
        let one = CameraInfo { layout: FrameLayout::Mono, ..info([Some(0.0), None]) };
        assert_eq!(doubt(&one), None, "the second place of a single camera means nothing");
    }

    #[test]
    fn the_distance_follows_slowly_and_the_users_counts_more() {
        let mut distance = Distance::default();
        assert_eq!(distance.at(0, 0.0), USUAL_ROOM_DISTANCE, "nobody knows better");
        distance.forget();
        distance.learn(Some(4.0));
        assert_eq!(distance.at(10 * MS, 0.0), 4.0, "nothing to go on from");
        distance.learn(None);
        distance.learn(Some(f32::NAN));
        assert_eq!(distance.at(20 * MS, 0.0), 4.0, "it stays known");
        let mut last = 4.0;
        for step in 0..400 {
            let now = distance.at((30 + step * 11) * MS, 1.0);
            assert!(now <= last && 1.0 / now - 1.0 / last < 0.02, "a jump from {last} to {now}");
            last = now;
        }
        assert!((last - 1.0).abs() < 0.01, "{last}");
        assert!((distance.at(6000 * MS, 3.0) - 3.0).abs() < 1e-6, "nobody saw the last one");
        distance.learn(Some(300.0));
        assert!((distance.at(9000 * MS, 0.0) - BELIEVED.end()).abs() < 1e-4);
    }

    #[test]
    fn a_head_that_is_lost_or_jumps_only_turns() {
        let (then, now) = ([at(0.0), at(0.02)], at(0.1));
        assert_eq!(heads_then(then, true, &now), then);
        for (then, placed, now, why) in [
            (then, false, now, "the headset isn't tracked"),
            (then, true, at(0.9), "it jumped after the picture was taken"),
            ([at(0.0), at(0.2)], true, now, "it jumped while it was taken"),
            ([at(f32::NAN), at(0.0)], true, now, "that is no place"),
        ] {
            let seen = heads_then(then, placed, &now);
            assert!(seen.iter().all(|head| head.position == now.position), "{why}: {seen:?}");
            assert_eq!(seen[1].orientation, then[1].orientation, "{why}");
        }
        // Whoever only is quick sees no jump on the way there.
        let mut last = 0.0;
        for step in 0..60 {
            let x = step as f32 * 0.01;
            let left = x - heads_then([at(0.0); 2], true, &at(x))[0].position[0];
            assert!((left - last).abs() < 0.035, "from {last} to {left} at {x}");
            last = left;
        }
        assert_eq!(last, 0.0);
    }

    #[test]
    fn a_floor_that_isnt_below_the_head_doesnt_count() {
        let floor = |height: f32| shape(&[at(0.0); 2], 2.5, Some(height)).floor;
        assert_eq!((floor(0.0), floor(1.4)), (Some(0.0), Some(1.4)));
        assert_eq!((floor(1.6), floor(2.0), floor(-2.0), floor(f32::NAN)), (None, None, None, None));
    }
}
