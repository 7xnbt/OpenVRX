//! What the setup says, the same on the PC and in the headset.

use std::borrow::Cow;

use glam::Vec2;

use super::{Here, Method, Seen, SpaceKind, Stage, Warning, Wizard};
use crate::{length_text, size_text, Flaw, HeadsetTracking, RoomSetup, SetupPlace, ROOM_SCALE_M, SMALLEST_SIDE_M};

/// The rectangle programs get, when there are walls around it.
pub(crate) const AREA_FOR_GAMES: &str = "Area for games";

/// Something that is needed before the setup can begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// What it is.
    pub name: &'static str,
    /// It is there and works.
    pub ready: bool,
    /// The setup can go on without it.
    pub optional: bool,
    /// How it is, or what to do.
    pub text: String,
}

/// Something the setup says, and whether something is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// It has to be put right first.
    pub wrong: bool,
    /// What to do.
    pub text: String,
}

impl SpaceKind {
    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            SpaceKind::RoomScale => "Room scale",
            SpaceKind::Stationary => "Stationary",
        }
    }

    /// What it is for.
    pub fn text(self) -> &'static str {
        match self {
            SpaceKind::RoomScale => "Walk around inside a boundary that follows your room.",
            SpaceKind::Stationary => "Stand or sit on one spot, with a circle around you.",
        }
    }

    /// How much room it takes.
    pub fn room(self) -> &'static str {
        match self {
            SpaceKind::RoomScale => "At least 2 × 1.5 m (6.5 × 5 ft) of free floor",
            SpaceKind::Stationary => "Enough room to stretch out your arms",
        }
    }
}

impl Method {
    /// All of them, in the order to show them.
    pub const ALL: [Method; 3] = [Method::Draw, Method::Corners, Method::Size];

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Method::Draw => "Draw it",
            Method::Corners => "Mark corners",
            Method::Size => "Pick a size",
        }
    }
}

impl Here {
    /// What to expect of the boundary once there is a play area.  Nothing
    /// is said when its line always shows and that is all there is to it.
    fn warning_text(&self) -> Option<Cow<'static, str>> {
        match self.boundary {
            Warning::Unknown | Warning::StaysAway(None) => None,
            Warning::Appears { .. } => Some("The boundary appears when you come close to it.".into()),
            Warning::Off => Some("The boundary is switched off, so nothing warns you.".into()),
            Warning::StaysAway(Some(why)) => {
                // On the PC a note on the same page says where that is.
                let place = if self.place == SetupPlace::Headset { " under Settings, Boundary" } else { "" };
                Some(format!("The boundary is switched on. {why}{place}.").into())
            }
        }
    }
}

impl Wizard {
    /// The heading of the page.
    pub fn title(&self) -> &'static str {
        match (self.stage, self.kind) {
            (Stage::Welcome, _) => "Set up your play area",
            (Stage::Space, _) => "How do you want to play?",
            (Stage::Floor, _) => "Find the floor",
            (Stage::Area, Some(SpaceKind::Stationary)) => "Pick your spot",
            (Stage::Area, _) => "Mark your space",
            (Stage::Check, _) => "Check your space",
            (Stage::Done, _) => "Your play area is ready",
        }
    }

    /// The sentence below it, if there is anything to say.
    pub fn lead(&self, seen: &Seen, here: &Here) -> Option<Cow<'static, str>> {
        if self.stage == Stage::Done {
            return here.warning_text();
        }
        let text = match (self.stage, self.kind) {
            (Stage::Welcome, _) if seen.tracking == HeadsetTracking::Itself => {
                "You don't have to: your headset has a floor and a boundary of its own. Do this if games get your height wrong, or if you want OpenVRX's boundary."
            }
            (Stage::Welcome, _) => "Games need to know where your floor is and how much room you have. This takes a few short steps.",
            (Stage::Space, _) => "You can change this at any time.",
            (Stage::Floor, _) if self.floor.is_some() => "This is where games will put the ground.",
            (Stage::Floor, _) if here.headset_lies => "The headset finds the floor by itself.",
            (Stage::Floor, _) => "Lay a controller flat on the floor and leave it there until this is done.",
            (Stage::Area, Some(SpaceKind::Stationary)) => "Make a circle around the spot where you play. The arrow points to the front.",
            (Stage::Area, _) => "Stay clear of walls and furniture. The boundary will be exactly where you put it.",
            (Stage::Check | Stage::Done, _) => "This is what games will get. The arrow points to the front.",
        };
        Some(text.into())
    }

    /// What is needed, and whether it is there.  In the headset the buttons
    /// are pressed with a controller, so without one it only works on the PC.
    pub fn needs(&self, seen: &Seen, here: &Here) -> [Need; 2] {
        let headset = match (seen.headset, seen.head) {
            (false, _) => "Connect your headset and turn it on.",
            (true, None) if seen.tracking == HeadsetTracking::BaseStations => {
                "It isn't tracked. Check that the base stations are on and nothing is in their way."
            }
            (true, None) => "It isn't tracked. Put it on and look around the room.",
            (true, Some(_)) => "Connected and tracked",
        };
        let controllers = match (seen.controllers_on, seen.controllers) {
            (0, _) if here.place == SetupPlace::Headset => "Turn at least one on. Without any, set this up on the PC.".to_owned(),
            (0, _) => "Turn at least one on. Without any, you can still pick a size.".to_owned(),
            (_, 0) => "Not tracked. Hold it where it can be seen.".to_owned(),
            (_, 1) => "One is ready".to_owned(),
            (_, count) => format!("{count} are ready"),
        };
        [
            Need { name: "Headset", ready: seen.head.is_some(), optional: false, text: headset.into() },
            Need { name: "Controllers", ready: seen.controllers > 0, optional: here.place == SetupPlace::Pc, text: controllers },
        ]
    }

    /// What keeps the user from going on, and what to do about it.
    pub fn obstacle(&self, seen: &Seen) -> Option<&'static str> {
        match (self.stage, self.kind) {
            (Stage::Welcome, _) if !seen.headset => Some("Connect your headset first."),
            (Stage::Welcome, _) if seen.head.is_none() => Some("The headset has to be tracked first."),
            (Stage::Space, None) => Some("Pick one of the two."),
            (Stage::Floor, _) if self.floor.is_none() => Some("The floor isn't known yet."),
            (Stage::Area, _) if self.has_edge() => None,
            (Stage::Area, Some(SpaceKind::RoomScale)) => match self.method {
                Method::Draw if self.is_too_small() || self.drawing.crosses_itself() => Some("The line can't be used like this."),
                Method::Draw if !self.drawing.can_finish() => Some("Draw the edge first."),
                Method::Draw => None,
                Method::Corners => Some("Mark three corners first."),
                Method::Size => Some("The headset has to be tracked first."),
            },
            (Stage::Area, _) => Some("The headset has to be tracked first."),
            _ => None,
        }
    }

    /// Something isn't tracked that this page needs.  What was done stays.
    pub fn trouble(&self, seen: &Seen) -> Option<&'static str> {
        let hands = |text| (seen.controllers == 0).then_some(text);
        match self.stage {
            Stage::Floor if self.floor.is_none() => hands("No controller is tracked. Turn one on and hold it where it can be seen."),
            Stage::Area if self.wants_controller() => {
                hands("No controller is tracked. Turn one on, or pick a size instead. Nothing you have done is lost.")
            }
            Stage::Area if self.kind == Some(SpaceKind::RoomScale) && self.method != Method::Size => None,
            Stage::Area if seen.head.is_none() && self.spot.is_some() => {
                Some("The headset isn't tracked at the moment, so the area stays where it was last.")
            }
            Stage::Area if seen.head.is_none() => Some("The headset isn't tracked. Look around until it is."),
            _ => None,
        }
    }

    /// What to do on the page of the area.  In the headset controllers point
    /// at places on the floor; on the PC they have to be where the edge is.
    pub fn says(&self, seen: &Seen, here: &Here) -> Said {
        let pointing = here.place == SetupPlace::Headset;
        let to_do = |text: &str| Said { wrong: false, text: text.into() };
        let wrong = |text: String| Said { wrong: true, text };
        match (self.kind, self.method) {
            (Some(SpaceKind::RoomScale), Method::Draw) => {
                if let Some(flaw) = self.flaw {
                    wrong(self.drawing.advice(flaw))
                } else if self.drawing.crosses_itself() {
                    wrong(Flaw::CrossesItself.advice())
                } else if self.walls.is_some() {
                    to_do("The line is closed. Press Next, or Start again to draw a new one.")
                } else if self.drawing.is_growing() {
                    to_do("Go on until you are back where you began. Let go of the trigger to pause.")
                } else if !self.drawing.line().is_empty() {
                    to_do("Hold the trigger to go on from the end of the line. Next closes it with a straight line.")
                } else if pointing {
                    to_do("Point past this panel at the floor, where your space ends. Hold the trigger and go around once.")
                } else {
                    to_do("Hold a controller over the edge of your space. Pull the trigger and walk around once.")
                }
            }
            (Some(SpaceKind::RoomScale), Method::Corners) => {
                if let Some(apart) = self.too_close {
                    return wrong(format!(
                        "That is only {} from the others, and it has to be {} at least. Pick a place farther away.",
                        length_text(apart),
                        length_text(SMALLEST_SIDE_M)
                    ));
                }
                match (self.marks.len(), pointing) {
                    (0, true) => to_do("Point at the front left corner of your space and pull the trigger."),
                    (0, false) => to_do("Hold a controller over the front left corner of your space and pull the trigger."),
                    (1, _) => to_do("Now the front right corner."),
                    (2, _) => to_do("Now one of the corners at the back."),
                    _ => to_do("The rectangle is complete. Press Next, or take a corner back."),
                }
            }
            _ => to_do(match (self.is_fixed(), here.has_triggers(seen), here.place) {
                (true, true, _) => "Fixed here. Pull a trigger to let it follow you again.",
                (true, false, _) => "Fixed here. Press Next, or let it follow you again.",
                (false, true, _) => "Stand in the middle and look to the front. Pull a trigger to fix the spot and the front.",
                (false, false, SetupPlace::Pc) => {
                    "Stand in the middle and look to the front. If you have to walk there, let it be fixed in 5 seconds."
                }
                (false, false, SetupPlace::Headset) => "Stand in the middle and look to the front. It follows you until you press Next.",
            }),
        }
    }

    /// Why triggers do nothing at the moment on a page that wants them,
    /// though controllers are there.
    pub fn no_triggers(&self, seen: &Seen, here: &Here) -> Option<&'static str> {
        let ignored = seen.controllers > 0 && self.wants_trigger() && !here.has_triggers(seen);
        ignored.then_some("The dashboard is open in the headset, so triggers don't count here. Close it to use them.")
    }

    /// What to look out for while the edge is made by walking along it.
    pub fn care(&self, here: &Here) -> Option<&'static str> {
        let warned = here.boundary == Warning::Appears { by_headset: true } && !self.before.shown_boundary().is_empty();
        self.wants_controller().then_some(if warned {
            "Walk slowly. Until you are done, only your old boundary warns you, in grey."
        } else {
            "Walk slowly. Nothing in the headset warns you of walls and furniture until you are done."
        })
    }

    /// How to turn the front on the page where the result is looked at.
    pub fn front_help(&self, seen: &Seen, here: &Here) -> &'static str {
        match here.place {
            SetupPlace::Headset => "Is the front wrong? Look to where it should be and press this.",
            SetupPlace::Pc if here.has_triggers(seen) => "Is the front wrong? Put the headset on, look to where it should be, and pull a trigger.",
            SetupPlace::Pc => "Is the front wrong? Look to where it should be, with the headset on.",
        }
    }

    /// The sizes of what was made, for people, with their names.  Drawn walls
    /// have two: games get a rectangle inside of them.  None before there is
    /// an edge.
    pub fn sizes(&self) -> Vec<(&'static str, String)> {
        let room = self.preview();
        match (self.has_edge(), &self.walls, room.boundary_extent()) {
            (false, ..) => Vec::new(),
            (true, Some(_), Some(extent)) if self.kind == Some(SpaceKind::RoomScale) && self.method == Method::Draw => {
                vec![("Boundary", size_text(extent)), (AREA_FOR_GAMES, size_text(room.play_area_size))]
            }
            _ => vec![("Size", room.shape_text())],
        }
    }

    /// Something to think about before it is saved.
    pub fn remark(&self) -> Option<String> {
        let room = self.preview();
        let small = self.has_edge() && self.kind == Some(SpaceKind::RoomScale) && !crate::is_roomy(room.play_area_size);
        small.then(|| {
            format!(
                "The largest rectangle inside is {}. Some games for walking around ask for {} × {} m at least.",
                size_text(room.play_area_size),
                ROOM_SCALE_M.x,
                ROOM_SCALE_M.y
            )
        })
    }

    /// How high the floor is, in words that somebody who stands upright can
    /// check.
    pub fn floor_text(&self) -> Option<String> {
        let floor = self.floor()?;
        Some(match self.head.map(|(place, _)| place.y - floor).filter(|eyes| *eyes > 0.0) {
            Some(eyes) => format!("The headset is {} above it now.", length_text(eyes)),
            None => "The headset isn't tracked, so the height can't be compared.".into(),
        })
    }
}

impl RoomSetup {
    /// What kind of play area it is, for people.
    pub fn kind_name(&self) -> &'static str {
        match () {
            () if !self.has_play_area() => "Not set up",
            () if self.stationary_radius().is_some() => SpaceKind::Stationary.name(),
            () if crate::is_roomy(self.play_area_size) => SpaceKind::RoomScale.name(),
            () => "Room scale, small",
        }
    }

    /// Its size, for people: across for a circle, or width and depth.
    pub fn shape_text(&self) -> String {
        match (self.stationary_radius(), self.boundary_size()) {
            (Some(radius), _) => format!("{} across", length_text(radius * 2.0)),
            // The rectangle is what counts; drawn walls lie around it at
            // any angle.
            (None, Some(_)) => size_text(self.play_area_size),
            (None, None) => size_text(Vec2::ZERO),
        }
    }
}
