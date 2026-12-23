//! The first start: OpenVRX asks for a play area until there is one, but
//! only people whose headset is tracked by base stations.
//!
//! Base stations know nothing about the floor or the walls, so without a
//! room setup games have neither.  Headsets that track themselves bring both:
//! their own setup found the floor, and their own boundary guards the user.
//! They are never asked; the setup is there for those who want it.
//!
//! Whether a play area exists is read from the saved room, not from a flag
//! of its own: a room whose file is missing, or can't be read, has neither a
//! floor nor a boundary, and is asked for again.  The PC app and the
//! dashboard in the headset both use [`Asking`] to decide when to show the
//! room setup.

use openvrx_core::device::{DeviceClass, DeviceSnapshot};
use openvrx_core::pose::Pose;

use crate::{RoomSetup, SeatedOrigin};

/// What drivers call tracking by base stations
/// (`Prop_TrackingSystemName_String`).
const BASE_STATIONS: &str = "lighthouse";
/// Nothing is asked before everything has looked the same for this long, in
/// seconds: a headset that was just connected may not have said yet how it
/// is tracked, and the runtime takes three seconds to change to its room.
const SETTLED: f64 = 4.0;

impl RoomSetup {
    /// Whether a play area was ever set up: the floor was found, or a
    /// boundary was drawn.
    pub fn has_play_area(&self) -> bool {
        self.floor_height.is_some() || self.chaperone.len() >= 3
    }
}

/// The way a tracked head faces, as a play area's yaw (0 faces -z).
pub fn heading_of(head: &Pose) -> f32 {
    SeatedOrigin::from_head(head).yaw
}

/// Whether there is no play area.  `None` while the room isn't known (the
/// runtime doesn't run, or hasn't told yet): then nobody can tell, and it
/// doesn't count as missing.
pub fn needs_setup(room: Option<&RoomSetup>) -> bool {
    room.is_some_and(|room| !room.has_play_area())
}

/// How the headset that is there finds its place in the room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HeadsetTracking {
    /// There is no headset, or its driver hasn't said yet.
    #[default]
    Unknown,
    /// With base stations, which know nothing about floor and walls.
    BaseStations,
    /// In a way of its own, with a floor and a boundary of its own.
    Itself,
}

/// How the connected headset is tracked, from what the drivers say and not
/// from a list of products.
///
/// The name of the headset's tracking system decides.  A driver may have a
/// name of its own for base stations; then the ones it brought along do.
/// Base stations of another driver mean nothing: people have them for their
/// trackers next to a headset that tracks itself.
pub fn headset_tracking<'a>(devices: impl IntoIterator<Item = &'a DeviceSnapshot> + Clone) -> HeadsetTracking {
    let connected =
        |class: DeviceClass| devices.clone().into_iter().filter(move |d| d.connected && d.descriptor.class == class).map(|d| &d.descriptor);
    let by_stations = |system: &str| system.trim().eq_ignore_ascii_case(BASE_STATIONS);
    let Some(headset) = connected(DeviceClass::HeadMountedDisplay).next() else { return HeadsetTracking::Unknown };
    let own_stations = || connected(DeviceClass::TrackingReference).any(|s| s.provider == headset.provider && by_stations(&s.tracking_system));
    if by_stations(&headset.tracking_system) || own_stations() {
        HeadsetTracking::BaseStations
    } else if headset.tracking_system.trim().is_empty() {
        HeadsetTracking::Unknown
    } else {
        HeadsetTracking::Itself
    }
}

/// What [`Asking::step`] wants done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Nothing.
    Nothing,
    /// Show the room setup (or bring it to the front).
    Show,
    /// The room setup was closed and there is still no play area: tell the
    /// user that it is missing and that they will be asked again.
    Closed,
}

/// Decides when to show the room setup by itself.
///
/// It is shown once a headset that needs base stations is there and its room
/// has no play area: when OpenVRX or the headset starts, and when the play
/// area is gone because the base stations are other ones.  Closing it without
/// a play area is reported, never ignored, but only the first time, and the
/// user is asked again when the headset comes back.  While somebody sets the
/// room up in the other app, nothing is asked or reported.
#[derive(Debug, Clone, Default)]
pub struct Asking {
    /// Since when a play area is missing.
    missing: Option<f64>,
    /// The user was asked since then.
    asked: bool,
    /// They closed it since then and were told what that means.
    told: bool,
    /// The room setup was shown at the last step.
    showing: bool,
}

impl Asking {
    /// Look at the room now.  `present`: the user can see it (the headset is
    /// connected, or worn).  `showing`: the room setup is shown.
    /// `elsewhere`: the room is being set up in the other app.  `now` is in
    /// seconds.
    pub fn step(&mut self, room: Option<&RoomSetup>, tracking: HeadsetTracking, present: bool, showing: bool, elsewhere: bool, now: f64) -> Ask {
        let closed = std::mem::replace(&mut self.showing, showing) && !showing;
        if !needs_setup(room) || tracking != HeadsetTracking::BaseStations || !present {
            (self.missing, self.asked, self.told) = (None, false, false);
            return Ask::Nothing;
        }
        if elsewhere {
            // If they give up there, it counts from then on.
            self.missing = None;
            return Ask::Nothing;
        }
        let since = *self.missing.get_or_insert(now);
        if self.asked {
            let tell = closed && !self.told;
            self.told |= closed;
            return if tell { Ask::Closed } else { Ask::Nothing };
        }
        if now - since < SETTLED {
            return Ask::Nothing;
        }
        self.asked = true;
        Ask::Show
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;
    use openvrx_core::device::{DeviceAppearance, DeviceDescriptor, DeviceId, InputState};
    use openvrx_core::time::Timestamp;

    use super::HeadsetTracking::{BaseStations, Itself, Unknown};
    use super::*;

    fn set_up() -> RoomSetup {
        RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() }
    }

    fn device(class: DeviceClass, system: &str, provider: &str) -> DeviceSnapshot {
        let descriptor = DeviceDescriptor {
            id: DeviceId(0),
            class,
            serial: "SAMPLE".into(),
            model: String::new(),
            manufacturer: String::new(),
            tracking_system: system.into(),
            provider: provider.into(),
            firmware: String::new(),
            interfaces: Vec::new(),
            autospawn: false,
            handedness: None,
            appearance: DeviceAppearance::default(),
        };
        DeviceSnapshot {
            descriptor,
            connected: true,
            pose: Pose::identity_valid(),
            input: InputState::default(),
            battery: None,
            first_seen: Timestamp::ZERO,
            last_update: Timestamp::ZERO,
            activated: true,
            pose_updates: 0,
            display_modes: Vec::new(),
            quality: None,
            can_power_off: false,
            ipd: None,
        }
    }

    #[test]
    fn a_room_that_was_never_set_up_has_no_play_area() {
        assert!(!RoomSetup::default().has_play_area());
        assert!(needs_setup(Some(&RoomSetup::default())));
        assert!(!needs_setup(None), "unknown is not missing");
        // Only moving the rectangle around doesn't make one.
        let moved = RoomSetup { play_area_size: Vec2::new(3.0, 3.0), play_area_yaw: 1.0, ..RoomSetup::default() };
        assert!(needs_setup(Some(&moved)));
        // A floor, or drawn walls, do.
        assert!(!needs_setup(Some(&set_up())));
        let walls = RoomSetup { chaperone: vec![Vec2::ZERO, Vec2::X, Vec2::ONE], ..RoomSetup::default() };
        assert!(walls.has_play_area());
        let two = RoomSetup { chaperone: vec![Vec2::ZERO, Vec2::X], ..RoomSetup::default() };
        assert!(!two.has_play_area(), "two points are no boundary");
    }

    #[test]
    fn the_driver_says_how_the_headset_is_tracked() {
        let headset = |system: &str, provider: &str| device(DeviceClass::HeadMountedDisplay, system, provider);
        let station = |system: &str, provider: &str| device(DeviceClass::TrackingReference, system, provider);
        assert_eq!(headset_tracking(&[headset("lighthouse", "lighthouse")]), BaseStations, "even before one is seen");
        assert_eq!(headset_tracking(&[headset("Lighthouse", "another driver for them")]), BaseStations);
        for system in ["oculus", "holographic", "vrlink", "playstation_vr2", "anything new"] {
            assert_eq!(headset_tracking(&[headset(system, system)]), Itself, "{system}");
        }
        // Somebody's base stations for trackers, next to a headset that
        // doesn't use them.
        assert_eq!(headset_tracking(&[headset("oculus", "alvr"), station("lighthouse", "lighthouse")]), Itself);
        // Cameras on the desk are references as well.
        assert_eq!(headset_tracking(&[headset("oculus", "oculus"), station("oculus", "oculus")]), Itself);
        // A name of its own, but its own driver brings base stations.
        let mut own = [station("lighthouse", "maker"), headset("maker", "maker")];
        assert_eq!(headset_tracking(&own), BaseStations);
        own[0].connected = false;
        assert_eq!(headset_tracking(&own), Itself);
    }

    #[test]
    fn nobody_can_tell_without_a_headset_or_before_its_driver_has_spoken() {
        assert_eq!(headset_tracking(&[]), Unknown);
        assert_eq!(headset_tracking(&[device(DeviceClass::TrackingReference, "lighthouse", "lighthouse")]), Unknown);
        let mut headset = device(DeviceClass::HeadMountedDisplay, "", "somebody");
        assert_eq!(headset_tracking([&headset]), Unknown);
        headset.descriptor.tracking_system = "lighthouse".into();
        headset.connected = false;
        assert_eq!(headset_tracking([&headset]), Unknown);
    }

    /// The first step at which something is wanted within this many seconds,
    /// ten steps to a second.
    fn wait(asking: &mut Asking, room: Option<&RoomSetup>, tracking: HeadsetTracking, seen: (bool, bool), now: &mut f64, seconds: f64) -> Ask {
        for _ in 0..(seconds * 10.0) as usize {
            *now += 0.1;
            match asking.step(room, tracking, seen.0, seen.1, false, *now) {
                Ask::Nothing => {}
                ask => return ask,
            }
        }
        Ask::Nothing
    }

    #[test]
    fn headsets_that_track_themselves_are_never_asked() {
        let empty = RoomSetup::default();
        for tracking in [Itself, Unknown] {
            let (mut asking, mut now) = (Asking::default(), 0.0);
            assert_eq!(wait(&mut asking, Some(&empty), tracking, (true, false), &mut now, 60.0), Ask::Nothing, "{tracking:?}");
            // Opened by hand and closed without a play area: that's fine.
            assert_eq!(wait(&mut asking, Some(&empty), tracking, (true, true), &mut now, 5.0), Ask::Nothing);
            assert_eq!(wait(&mut asking, Some(&empty), tracking, (true, false), &mut now, 5.0), Ask::Nothing, "and nobody nags");
        }
    }

    #[test]
    fn a_headset_with_base_stations_is_asked_until_there_is_a_play_area() {
        let empty = RoomSetup::default();
        let (mut asking, mut now) = (Asking::default(), 0.0);
        assert_eq!(wait(&mut asking, None, BaseStations, (true, false), &mut now, 10.0), Ask::Nothing, "the room isn't known");
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 10.0), Ask::Show);
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, true), &mut now, 10.0), Ask::Nothing, "it is shown");
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 10.0), Ask::Closed);
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 60.0), Ask::Nothing, "not over and over");
        // Taken off or switched off, and back.
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (false, false), &mut now, 10.0), Ask::Nothing, "nobody would see it");
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 10.0), Ask::Show);
        // Set up while it is shown, then closed: nothing to tell.
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, true), &mut now, 1.0), Ask::Nothing);
        assert_eq!(wait(&mut asking, Some(&set_up()), BaseStations, (true, true), &mut now, 1.0), Ask::Nothing);
        assert_eq!(wait(&mut asking, Some(&set_up()), BaseStations, (true, false), &mut now, 60.0), Ask::Nothing);
        // Other base stations, where nothing is set up.
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 10.0), Ask::Show);
    }

    #[test]
    fn opening_and_closing_the_dashboard_isnt_reported_again_and_again() {
        let empty = RoomSetup::default();
        let (mut asking, mut now) = (Asking::default(), 0.0);
        for round in 0..2 {
            assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 10.0), Ask::Show, "round {round}");
            assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, true), &mut now, 5.0), Ask::Nothing);
            assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 5.0), Ask::Closed);
            for _ in 0..5 {
                assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, true), &mut now, 5.0), Ask::Nothing);
                assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 5.0), Ask::Nothing);
            }
            // Taken off: they are asked, and told, again.
            assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (false, false), &mut now, 5.0), Ask::Nothing);
        }
    }

    #[test]
    fn nobody_is_asked_while_the_room_is_set_up_in_the_other_app() {
        let empty = RoomSetup::default();
        let mut asking = Asking::default();
        let mut step = |showing: bool, elsewhere: bool, now: f64| asking.step(Some(&empty), BaseStations, true, showing, elsewhere, now);
        assert!((0..60).all(|now| step(false, true, f64::from(now)) == Ask::Nothing));
        // Given up there: it isn't asked in the same moment.
        assert_eq!((step(false, false, 60.0), step(false, false, 62.0), step(false, false, 64.5)), (Ask::Nothing, Ask::Nothing, Ask::Show));
        // The user goes on in the other app, and closes this one.
        assert_eq!((step(true, false, 65.0), step(true, true, 70.0), step(false, true, 71.0)), (Ask::Nothing, Ask::Nothing, Ask::Nothing));
    }

    #[test]
    fn nothing_is_asked_while_the_headset_and_its_room_are_still_coming() {
        let empty = RoomSetup::default();
        let (mut asking, mut now) = (Asking::default(), 0.0);
        // The driver's first word is taken back a moment later.
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 2.0), Ask::Nothing);
        assert_eq!(wait(&mut asking, Some(&empty), Itself, (true, false), &mut now, 30.0), Ask::Nothing);
        // The room of the headset before is there until the runtime has
        // changed to this one's.
        let mut asking = Asking::default();
        assert_eq!(wait(&mut asking, Some(&empty), BaseStations, (true, false), &mut now, 3.5), Ask::Nothing);
        assert_eq!(wait(&mut asking, Some(&set_up()), BaseStations, (true, false), &mut now, 30.0), Ask::Nothing);
    }
}
