//! The user's distance between the eyes in place of the headset's.
//!
//! The headset's driver doesn't have to know about it:
//!
//! * `Prop_UserIpdMeters_Float` of the headset: what its driver writes is
//!   kept here, and while the override is on, the override goes into the
//!   registry in its place.  Programs read it there, and hear
//!   `VREvent_IpdChanged`; SteamVR's readout of the IPD shows the override
//!   the same way.
//! * The places of the eyes ([`crate::display`]): they keep their turn
//!   (canted displays) and their height and depth.  Only their sideways
//!   positions move, spread evenly about their old midpoint.
//!
//! Turning the override off puts the headset's latest value back, including
//! changes it made in the meantime, such as an IPD knob that was turned.
//!
//! When the headset's own value moves, also while the override stands in,
//! the program around the host hears it
//! ([`HostEvent::HeadsetIpd`](crate::HostEvent::HeadsetIpd)): it shows the
//! new distance in the headset, as SteamVR does while the knob is turned.
//!
//! A headset that measures the distance never says the same twice: the Index
//! flickers by some hundredths of a millimetre, a hundred times a second, and
//! its driver writes each of them down, and new places of the eyes with it.
//! Both are taken over only once they are [`STEP`] away from what was taken
//! last.  Noise smaller than that can't go back and forth between two values,
//! wherever the knob rests, a knob that is turned is followed in steps nobody
//! can see, and what stands is never further off than one step.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use openvrx_core::device::DeviceClass;
use openvrx_core::properties::{id as prop, PropertyValue};

use crate::device::property_changed;
use crate::display::dirty;
use crate::driver::Shared;
use crate::openvr::types::Matrix34;
use crate::sync::lock;

/// The headset's index.
pub(crate) const HEADSET: u32 = 0;

/// How far the distance has to be from the last one that counted, in metres.
const STEP: f32 = 0.0001;
/// Nobody turns a knob this far, in metres, between two reports.  The Index's
/// driver writes 63 mm once while it starts, for a hundredth of a second.
const JUMP: f32 = 0.001;
/// How long a distance that was jumped to has to last before the user is told.
const LASTING: Duration = Duration::from_millis(50);
/// How long the knob has to rest for the log to say where.
const RESTING: Duration = Duration::from_millis(500);

/// Whether the override is on, and what the headset said.
#[derive(Debug, Default)]
pub(crate) struct IpdOverride(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// The distance in metres; `None` is the headset's own.
    wanted: Option<f32>,
    /// What the headset's driver last wrote, if anything, apart from noise.
    headset: Option<PropertyValue>,
    /// The distance the user was last told, or could have been.
    told: Option<f32>,
    /// Since when it is somewhere else all of a sudden.
    jumped: Option<Instant>,
    /// When it last moved, until the log says where to.
    moved: Option<Instant>,
}

impl State {
    /// The headset's own distance, if what its driver wrote is one.
    fn metres(&self) -> Option<f32> {
        self.headset.as_ref().and_then(PropertyValue::as_float).filter(|metres| is_distance(*metres))
    }

    /// Take over what the headset's driver writes.  Returns the new distance
    /// if the user should see it now.
    fn take(&mut self, value: Option<PropertyValue>, at: Instant) -> Option<f32> {
        let before = self.metres();
        let now = value.as_ref().and_then(PropertyValue::as_float).filter(|metres| is_distance(*metres));
        if before.zip(now).is_some_and(|(before, now)| is_noise(now - before, STEP)) {
            return None;
        }
        self.headset = value;
        let Some(metres) = now else {
            (self.told, self.jumped, self.moved) = (None, None, None);
            return None;
        };
        self.moved = Some(at);
        let Some(told) = self.told else {
            // The first one isn't a move.
            self.told = Some(metres);
            return None;
        };
        if (metres - told).abs() > JUMP {
            // It counts from the first time, or somebody who turns fast would
            // see nothing until the end.
            self.jumped.get_or_insert(at);
            return None;
        }
        self.jumped = None;
        self.told = Some(metres);
        // It may be back from a jump that nobody was told of.
        (!is_noise(metres - told, STEP)).then_some(metres)
    }
}

impl IpdOverride {
    /// The distance to draw the eyes at, in metres, while the override is
    /// on.
    pub fn wanted(&self) -> Option<f32> {
        lock(&self.0).wanted
    }

    /// The headset's own distance in metres, as its driver last wrote it,
    /// apart from noise.
    pub fn headset(&self) -> Option<f32> {
        lock(&self.0).metres()
    }

    /// The headset's driver writes the IPD property at the moment `at`:
    /// `publish` gets what is to be in the registry, which is the same as
    /// before when it was only noise.  The lock is held meanwhile, so that a
    /// change of the override can't come in between.
    ///
    /// Returns what `publish` returned, and the new distance when the
    /// headset's own one moved from a value it had reported before.  The first
    /// value isn't a move.  Neither is a jump, until it has lasted:
    /// [`look_after`](Self::look_after) tells of that.
    pub fn headset_writes<R>(
        &self,
        value: Option<PropertyValue>,
        at: Instant,
        publish: impl FnOnce(Option<PropertyValue>) -> R,
    ) -> (R, Option<f32>) {
        let mut state = lock(&self.0);
        let moved = state.take(value, at);
        (publish(state.wanted.map(PropertyValue::float).or_else(|| state.headset.clone())), moved)
    }

    /// To be called again and again while there is a headset.  Returns the
    /// distance it has jumped to, once that has lasted.
    pub fn look_after(&self, at: Instant) -> Option<f32> {
        let mut state = lock(&self.0);
        if state.moved.is_some_and(|moved| at.saturating_duration_since(moved) >= RESTING) {
            state.moved = None;
            if let Some(metres) = state.metres() {
                tracing::info!(millimetres = metres * 1000.0, "the headset reports its IPD");
            }
        }
        state.jumped.filter(|jumped| at.saturating_duration_since(*jumped) >= LASTING)?;
        state.jumped = None;
        state.told = state.metres();
        state.told
    }

    /// Turn the override on at `wanted` metres, or off with `None`.  The
    /// headset, if there is one, is redrawn at once.
    pub fn set(&self, shared: &Shared, wanted: Option<f32>) {
        let wanted = wanted.filter(|metres| metres.is_finite() && *metres > 0.0);
        let mut state = lock(&self.0);
        if state.wanted == wanted {
            return;
        }
        state.wanted = wanted;
        match wanted {
            Some(metres) => tracing::info!(millimetres = metres * 1000.0, "the eyes are drawn at the user's IPD"),
            None => tracing::info!("the eyes are drawn at the headset's own IPD"),
        }
        let Some((_, run, headset)) = shared.device(HEADSET).filter(|(_, _, device)| device.class == DeviceClass::HeadMountedDisplay) else {
            return;
        };
        let value = wanted.map(PropertyValue::float).or_else(|| state.headset.clone());
        let entry = &headset.entry;
        if entry.with_properties(|properties| properties.get(prop::USER_IPD_METERS) == value.as_ref()) {
            headset.screen.look_again(dirty::GEOMETRY);
            return;
        }
        match value {
            Some(value) => entry.set_property(prop::USER_IPD_METERS, value, run.context.events()),
            None => entry.erase_property(prop::USER_IPD_METERS, run.context.events()),
        }
        drop(state);
        // Redraws the headset as well.
        property_changed(shared, &run, entry, HEADSET, prop::USER_IPD_METERS);
    }
}

/// A distance between the eyes that can be one.
fn is_distance(metres: f32) -> bool {
    metres.is_finite() && metres > 0.0
}

/// Whether a difference is less than a step.  A whole one may come out a
/// little smaller, because an `f32` can't hold every distance.
fn is_noise(difference: f32, step: f32) -> bool {
    difference.abs() < step * 0.999
}

/// Whether the eyes are where they were, apart from noise: how they are turned
/// is the same, and neither has moved by its half of a [`STEP`].
pub(crate) fn eyes_rest(before: &[Matrix34; 2], now: &[Matrix34; 2]) -> bool {
    before.iter().flatten().zip(now.iter().flatten()).all(|(row, new)| {
        row[..3] == new[..3] && is_noise(new[3] - row[3], STEP / 2.0)
    })
}

/// Put the eyes `ipd` metres apart about their midpoint.  Their turn and
/// their height and depth stay; each stays on its own side.
pub(crate) fn spread_eyes(eyes: [Matrix34; 2], ipd: f32) -> [Matrix34; 2] {
    let [mut left, mut right] = eyes;
    let middle = (left[0][3] + right[0][3]) / 2.0;
    let half = if left[0][3] > right[0][3] { -ipd / 2.0 } else { ipd / 2.0 };
    left[0][3] = middle - half;
    right[0][3] = middle + half;
    [left, right]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Matrix34 {
        [[0.99, 0.0, 0.14, x], [0.0, 1.0, 0.0, 0.01], [-0.14, 0.0, 0.99, 0.02]]
    }

    #[test]
    fn only_the_sideways_places_of_the_eyes_move() {
        let [left, right] = spread_eyes([at(-0.031), at(0.033)], 0.08);
        assert!((right[0][3] - left[0][3] - 0.08).abs() < 1e-6);
        assert!(((left[0][3] + right[0][3]) / 2.0 - 0.001).abs() < 1e-6, "about the old midpoint");
        let unchanged = |m: Matrix34, n: Matrix34| (0..3).all(|r| (0..3).all(|c| m[r][c] == n[r][c])) && m[1][3] == n[1][3] && m[2][3] == n[2][3];
        assert!(unchanged(left, at(-0.031)) && unchanged(right, at(0.033)), "turn, height and depth stay");
        let [left, right] = spread_eyes([at(0.03), at(-0.03)], 0.07);
        assert!(left[0][3] > right[0][3], "a driver with the eyes the other way round keeps them so");
    }

    #[test]
    fn the_headsets_value_is_kept_while_the_override_stands_in() {
        let ipd = IpdOverride::default();
        lock(&ipd.0).wanted = Some(0.08);
        let (published, _) = ipd.headset_writes(Some(PropertyValue::float(0.0629)), Instant::now(), |value| value);
        assert_eq!(published.and_then(|v| v.as_float()), Some(0.08));
        lock(&ipd.0).wanted = None;
        let (published, _) = ipd.headset_writes(Some(PropertyValue::float(0.064)), Instant::now(), |value| value);
        assert_eq!(published.and_then(|v| v.as_float()), Some(0.064));
        assert_eq!(ipd.headset(), Some(0.064));
    }

    /// A headset whose driver writes at moments the test chooses.
    struct Knob {
        ipd: IpdOverride,
        at: Instant,
        /// What went into the registry, each time it was another value.
        published: Vec<f32>,
        /// What the user was told.
        told: Vec<f32>,
    }

    impl Knob {
        fn new() -> Self {
            Self { ipd: IpdOverride::default(), at: Instant::now(), published: Vec::new(), told: Vec::new() }
        }

        /// The driver writes this many millimetres, `ms` after the last time.
        /// Returns what the user is told.
        fn write(&mut self, millimetres: f32, ms: u64) -> Option<f32> {
            self.at += Duration::from_millis(ms);
            let lasted = self.ipd.look_after(self.at);
            let (published, moved) = self.ipd.headset_writes(Some(PropertyValue::float(millimetres / 1000.0)), self.at, |value| value);
            let published = published.and_then(|value| value.as_float()).unwrap() * 1000.0;
            if self.published.last() != Some(&published) {
                self.published.push(published);
            }
            let told = moved.or(lasted).map(|metres| metres * 1000.0);
            self.told.extend(told);
            told
        }
    }

    /// Numbers around 0 that look like noise and are the same every time.
    fn noise(n: u32) -> f32 {
        (n.wrapping_mul(2_654_435_761) >> 16) as f32 / 65_536.0 - 0.5
    }

    #[test]
    fn a_resting_knob_is_one_distance_wherever_it_rests() {
        // As the reports of an Index: 0.03 mm from the least to the most.
        for place in 0..40 {
            let mut knob = Knob::new();
            let rests_at = 61.4 + place as f32 * 0.005;
            for n in 0..500 {
                knob.write(rests_at + noise(n) * 0.03, 10);
            }
            assert_eq!(knob.published.len(), 1, "{:?}", knob.published);
            assert!(knob.told.is_empty(), "nothing shows up in the headset");
        }
    }

    #[test]
    fn a_turned_knob_is_followed_closely_and_rests_where_it_is() {
        for rests_at in [58.0f32, 61.93, 67.777] {
            let mut knob = Knob::new();
            // A second for the way, with a report every ten milliseconds.
            for n in 0..=100 {
                let at = 64.0 + (rests_at - 64.0) * n as f32 / 100.0;
                knob.write(at + noise(n) * 0.03, 10);
                assert!((knob.published.last().unwrap() - at).abs() <= 0.12, "it is behind at {at}");
            }
            let moves = knob.published.len();
            assert!(moves > 15, "in {moves} steps");
            for n in 0..200 {
                knob.write(rests_at + noise(n) * 0.03, 10);
            }
            assert!(knob.published.len() <= moves + 1, "it rests");
            assert!((knob.published.last().unwrap() - rests_at).abs() < 0.115, "{:?} instead of {rests_at}", knob.published.last());
            assert_eq!(knob.published[1..], knob.told, "the headset shows each step");
        }
    }

    #[test]
    fn a_knob_that_is_turned_very_slowly_is_followed_too() {
        // Each report is far less than a step away from the one before.
        let mut knob = Knob::new();
        let eyes = |millimetres: f32| [at(-millimetres / 2000.0), at(millimetres / 2000.0)];
        let mut placed = eyes(60.0);
        for n in 0..=1000 {
            let millimetres = 60.0 + n as f32 * 0.002;
            knob.write(millimetres, 10);
            let now = eyes(millimetres);
            if !eyes_rest(&placed, &now) {
                placed = now;
            }
            assert!((knob.published.last().unwrap() - millimetres).abs() < 0.101, "it is behind at {millimetres}");
            assert!(((placed[1][0][3] - placed[0][0][3]) * 1000.0 - millimetres).abs() < 0.101, "the eyes are behind at {millimetres}");
        }
        assert!((18..=21).contains(&knob.told.len()), "{:?}", knob.told);
    }

    #[test]
    fn a_distance_that_shows_up_once_is_not_shown_to_the_user() {
        // The start of an Index's driver.
        let mut knob = Knob::new();
        let start = [(61.418, 0), (61.410, 9), (61.437, 20), (61.426, 20), (63.0, 5), (61.422, 11), (61.426, 5), (61.418, 100)];
        for (millimetres, ms) in start {
            assert_eq!(knob.write(millimetres, ms), None, "{millimetres}");
        }
        let published: Vec<_> = knob.published.iter().map(|millimetres| format!("{millimetres:.3}")).collect();
        assert_eq!(published, ["61.418", "63.000", "61.422"], "programs may read each of them");
        // One that stays is shown, although the driver writes nothing more.
        assert_eq!(knob.write(63.0, 10), None);
        assert_eq!(knob.ipd.look_after(knob.at + LASTING / 2), None);
        assert_eq!(knob.ipd.look_after(knob.at + LASTING), Some(0.063));
        assert_eq!(knob.ipd.look_after(knob.at + LASTING * 2), None, "once");
    }

    #[test]
    fn a_knob_that_is_turned_very_fast_is_shown_on_its_way() {
        let mut knob = Knob::new();
        for n in 0..20 {
            knob.write(56.0 + n as f32 * 1.2, 20);
        }
        assert!(knob.told.len() >= 4, "{:?}", knob.told);
    }

    #[test]
    fn the_log_says_where_the_knob_rests() {
        let mut knob = Knob::new();
        knob.write(61.0, 0);
        assert!(lock(&knob.ipd.0).moved.is_some());
        for n in 0..100 {
            knob.write(61.0 + n as f32 * 0.02, 10);
            assert!(lock(&knob.ipd.0).moved.is_some(), "not on its way");
        }
        for n in 0..100 {
            knob.write(62.98 + noise(n) * 0.03, 10);
        }
        assert!(lock(&knob.ipd.0).moved.is_none(), "noise doesn't put it off");
    }

    #[test]
    fn the_places_of_the_eyes_follow_in_the_same_steps() {
        let eyes = |ipd: f32| [at(-ipd / 2000.0), at(ipd / 2000.0)];
        assert!(eyes_rest(&eyes(61.41), &eyes(61.44)) && eyes_rest(&eyes(61.44), &eyes(61.41)));
        assert!(!eyes_rest(&eyes(61.41), &eyes(61.52)));
        let [left, mut right] = eyes(61.41);
        right[1][3] += 0.001;
        assert!(!eyes_rest(&eyes(61.41), &[left, right]), "one of them is higher");
        right = eyes(61.41)[1];
        right[0][2] += 1e-5;
        assert!(!eyes_rest(&eyes(61.41), &[left, right]), "one of them is turned");
    }

    #[test]
    fn only_moves_of_the_headsets_own_ipd_count() {
        let ipd = IpdOverride::default();
        let at = Instant::now();
        let write = |metres: f32| ipd.headset_writes(Some(PropertyValue::float(metres)), at, |_| ()).1;
        assert_eq!(write(0.0635), None, "the first value is no move");
        assert_eq!(write(0.0635), None, "nor is the same one again");
        assert_eq!(write(0.06352), None, "less than a tenth of a millimetre is noise");
        assert_eq!(write(0.0641), Some(0.0641));
        lock(&ipd.0).wanted = Some(0.07);
        assert_eq!(write(0.065), Some(0.065), "the knob counts while the override stands in");
        assert_eq!(write(f32::NAN), None, "nonsense is no move");
        assert_eq!(ipd.headset(), None);
        assert_eq!(write(0.066), None, "nor is what comes after it");
        assert_eq!(ipd.headset_writes(None, at, |_| ()).1, None);
    }
}
