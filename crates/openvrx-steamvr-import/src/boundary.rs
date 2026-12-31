//! The play areas in SteamVR's `chaperone_info.vrchap`.
//!
//! There is one for each tracking space ("universe") that a headset was set
//! up in.  An origin in it is a heading and the position *with the sign
//! turned round*; the origin for people who stand lies on the floor in the
//! middle of the play area.  The walls are in metres from there and turned
//! with it: rectangles of four corners each, one after the other around the
//! room.  OpenVRX keeps everything in the space that the headset is tracked
//! in, so all of it is turned and moved.

use std::cmp::Reverse;
use std::path::Path;

use glam::{Quat, Vec2, Vec3};
use openvrx_input::parse_json;
use openvrx_room_setup::{number_of_space, CalibrationQuality, RoomSetup, SeatedOrigin, TrackingOriginMode, MOST_CORNERS};
use serde_json::Value;

use crate::files;

/// Ends of walls this close to each other meet, in metres.
const MEET_M: f32 = 0.02;
/// A boundary around less than this is none, in square metres.
const LEAST_M2: f32 = 0.05;
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// A play area that SteamVR has.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayArea {
    /// The number of the tracking space it was set up in.
    pub universe: u64,
    /// When SteamVR saved it, for people; empty when the file doesn't say.
    pub saved: String,
    /// The same to put them in order.
    when: [u32; 6],
    /// The room as OpenVRX has it, or why it can't be used.
    pub room: Result<RoomSetup, String>,
    /// What isn't as in SteamVR, in words.
    pub notes: Vec<String>,
}

/// Whether a play area belongs where the headset is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// It was set up in the same tracking space.
    Same,
    /// It was set up in another one: its walls would be anywhere.
    Other,
    /// Nobody can tell: the runtime doesn't know its space yet.
    Unknown,
}

impl PlayArea {
    /// Whether it belongs into `space`, the tracking space the runtime says
    /// it is in ([`openvrx_room_setup::Rooms::space`]).
    pub fn fit(&self, space: Option<&str>) -> Fit {
        match space.and_then(number_of_space) {
            Some(here) if here == self.universe => Fit::Same,
            Some(_) => Fit::Other,
            None => Fit::Unknown,
        }
    }

    /// Whether it has walls or at least a play area.  Without either, only
    /// the floor and the seated position come along.
    pub fn has_boundary(&self) -> bool {
        self.room.as_ref().is_ok_and(|room| !room.shown_boundary().is_empty())
    }
}

/// Read SteamVR's file.  The last one that was saved is the first.
pub fn read(file: &Path) -> Result<Vec<PlayArea>, String> {
    parse(&files::text(file)?).map_err(|why| format!("SteamVR's file with the play areas can't be understood: {why}."))
}

/// The same for the file's text.
fn parse(text: &str) -> Result<Vec<PlayArea>, String> {
    let file = parse_json(text).map_err(|e| e.to_string())?;
    let universes = file.get("universes").and_then(Value::as_array).ok_or("it has no list of tracking spaces")?;
    let mut areas: Vec<PlayArea> = universes.iter().filter_map(play_area).collect();
    areas.sort_by_key(|area| Reverse(area.when));
    Ok(areas)
}

fn play_area(universe: &Value) -> Option<PlayArea> {
    let id = universe.get("universeID")?;
    let id = id.as_u64().or_else(|| id.as_str()?.trim().parse().ok())?;
    let time = universe.get("time").and_then(Value::as_str).unwrap_or_default();
    let (saved, when) = date(time);
    let mut notes = Vec::new();
    let room = room(universe, &mut notes).map(|room| RoomSetup { measured_in: Some(id), ..room });
    Some(PlayArea { universe: id, saved, when, room, notes })
}

/// Numbers in a list of exactly this many.
fn numbers<const N: usize>(value: Option<&Value>) -> Option<[f32; N]> {
    let list = value?.as_array().filter(|list| list.len() == N)?;
    let mut numbers = [0.0; N];
    for (number, value) in numbers.iter_mut().zip(list) {
        *number = value.as_f64().map(|v| v as f32).filter(|v| v.is_finite())?;
    }
    Some(numbers)
}

/// An origin: where it is in the tracking space, and its heading.
fn origin(value: Option<&Value>) -> Option<(Vec3, f32)> {
    let value = value?;
    let yaw = value.get("yaw").and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite())?;
    // Without a minus in front of zeros.
    let position = numbers::<3>(value.get("translation"))?.map(|v| 0.0 - v);
    Some((position.into(), yaw))
}

fn room(universe: &Value, notes: &mut Vec<String>) -> Result<RoomSetup, String> {
    let (standing, yaw) = origin(universe.get("standing")).ok_or("SteamVR has no floor for it")?;
    let walls = match universe.get("collision_bounds") {
        None | Some(Value::Null) => Vec::new(),
        // Before anything is calculated, which would take very long.
        Some(Value::Array(walls)) if walls.len() > MOST_CORNERS => return Err(format!("it has {} walls", walls.len())),
        Some(walls) => walls.as_array().and_then(|walls| walls.iter().map(wall).collect::<Option<Vec<_>>>()).ok_or("its walls can't be read")?,
    };
    let (corners, exact) = corners(&walls);
    if !exact {
        notes.push("Its walls don't meet in SteamVR's file, so the boundary goes around all of them.".to_owned());
    }
    // From the middle of the play area to the tracking space.
    let turn = Quat::from_rotation_y(yaw);
    let place = |corner: &Vec2| {
        let turned = turn * Vec3::new(corner.x, 0.0, corner.y);
        Vec2::new(standing.x + turned.x, standing.z + turned.z)
    };
    let chaperone: Vec<Vec2> = corners.iter().map(place).collect();
    // SteamVR leaves the origin for people who sit at zero until somebody
    // sets it.
    let seated = origin(universe.get("seated")).filter(|(position, yaw)| *position != Vec3::ZERO || *yaw != 0.0);
    let size = numbers::<2>(universe.get("play_area")).map(Vec2::from).filter(|size| size.min_element() > 0.0);
    let mut room = RoomSetup {
        play_area_center: Vec3::new(standing.x, 0.0, standing.z),
        play_area_size: size.unwrap_or(Vec2::ZERO),
        play_area_yaw: yaw,
        floor_height: Some(standing.y),
        calibration_quality: if chaperone.is_empty() { CalibrationQuality::Rough } else { CalibrationQuality::RoomScale },
        chaperone,
        origin_mode: TrackingOriginMode::Standing,
        seated_origin: seated.map(|(position, yaw)| SeatedOrigin { position, yaw }),
        measured_in: None,
    };
    if size.is_none() && !room.chaperone.is_empty() {
        room.move_standing_origin(standing, yaw);
    }
    if room.chaperone.is_empty() {
        notes.push(match size {
            Some(_) => "SteamVR has no walls for it, so the boundary is the play area.".to_owned(),
            None => "SteamVR has no boundary for it. Only the floor and the seated position come along.".to_owned(),
        });
    }
    room.check()?;
    Ok(room)
}

fn wall(value: &Value) -> Option<[[f32; 3]; 4]> {
    let list = value.as_array().filter(|list| list.len() == 4)?;
    let mut corners = [[0.0; 3]; 4];
    for (corner, value) in corners.iter_mut().zip(list) {
        *corner = numbers(Some(value))?;
    }
    Some(corners)
}

/// The corners of the room, and whether its walls really go around it.  How
/// high they are doesn't count: OpenVRX's boundary is as high as the user
/// wants it.
fn corners(walls: &[[[f32; 3]; 4]]) -> (Vec<Vec2>, bool) {
    if walls.is_empty() {
        return (Vec::new(), true);
    }
    // The lower edge of each, in the direction the file has it.
    let edges: Vec<[Vec2; 2]> = walls
        .iter()
        .map(|wall| {
            let mut order = [0, 1, 2, 3];
            order.sort_by(|a, b| wall[*a][1].total_cmp(&wall[*b][1]));
            let mut ends = [order[0], order[1]];
            ends.sort_unstable();
            ends.map(|i| Vec2::new(wall[i][0], wall[i][2]))
        })
        .collect();
    let next = edges.iter().cycle().skip(1);
    let meet = edges.len() >= 3 && edges.iter().zip(next).all(|(wall, next)| wall[1].distance(next[0]) < MEET_M);
    let around: Vec<Vec2> = edges.iter().map(|edge| edge[0]).collect();
    if meet && area(&around) >= LEAST_M2 {
        return (around, true);
    }
    let hull = hull(walls.iter().flatten().map(|corner| Vec2::new(corner[0], corner[2])).collect());
    if area(&hull) >= LEAST_M2 {
        (hull, false)
    } else {
        // Walls around nothing.
        (Vec::new(), true)
    }
}

fn area(corners: &[Vec2]) -> f32 {
    let next = corners.iter().cycle().skip(1);
    corners.iter().zip(next).map(|(a, b)| a.perp_dot(*b)).sum::<f32>().abs() / 2.0
}

/// The smallest shape without dents around all points.
fn hull(mut points: Vec<Vec2>) -> Vec<Vec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    let half = |points: &mut dyn Iterator<Item = Vec2>| {
        let mut side: Vec<Vec2> = Vec::new();
        for point in points {
            while let [.., a, b] = side[..] {
                if (b - a).perp_dot(point - b) > 0.0 {
                    break;
                }
                side.pop();
            }
            side.push(point);
        }
        side.pop();
        side
    };
    let mut around = half(&mut points.iter().copied());
    around.extend(half(&mut points.iter().rev().copied()));
    around
}

/// A date as programs write it ("Sat Jan 01 12:00:00 2022", or with the year
/// before the time), for people and to compare.  Something else stays as it
/// is.
fn date(text: &str) -> (String, [u32; 6]) {
    let words: Vec<&str> = text.split_whitespace().take(5).collect();
    let read = || {
        let month = MONTHS.iter().position(|month| words.get(1).is_some_and(|word| word.eq_ignore_ascii_case(month)))?;
        let day = words.get(2)?.parse().ok().filter(|day| (1..=31).contains(day))?;
        let clock = words[3..].iter().find(|word| word.contains(':'))?;
        let year = words[3..].iter().find(|word| word.len() == 4)?.parse().ok()?;
        let clock: Vec<u32> = clock.split(':').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        let [hour, minute, second] = clock[..] else { return None };
        Some((format!("{day} {} {year}, {hour}:{minute:02}", MONTHS[month]), [year, month as u32, day, hour, minute, second]))
    };
    read().unwrap_or_else(|| (text.trim().chars().take(40).collect(), [0; 6]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    /// The walls around these corners, as SteamVR writes them.
    fn walls(corners: &[[f32; 2]]) -> String {
        let next = corners.iter().cycle().skip(1);
        let walls: Vec<String> = corners
            .iter()
            .zip(next)
            .map(|([x, z], [next_x, next_z])| format!("[[{x}, 0, {z}], [{x}, 2.43, {z}], [{next_x}, 2.43, {next_z}], [{next_x}, 0, {next_z}]]"))
            .collect();
        format!("[{}]", walls.join(", "))
    }

    fn file(universes: &[&str]) -> String {
        format!(r#"{{ "jsonid" : "chaperone_info", "universes" : [ {} ], "version" : 5 }}"#, universes.join(", "))
    }

    fn universe(id: &str, more: &str) -> String {
        format!(r#"{{ {more}, "time" : "Sat Jan 01 12:00:00 2022", "universeID" : "{id}" }}"#)
    }

    fn only(more: &str) -> PlayArea {
        parse(&file(&[&universe("7", more)])).unwrap().remove(0)
    }

    fn close(a: Vec3, b: Vec3) {
        assert!(a.distance(b) < 1e-5, "{a} is not {b}");
    }

    /// From the tracking space to SteamVR's standing one, written down
    /// without anything of OpenVRX's: move by the translation, then turn back
    /// by the yaw.
    fn as_steamvr_sees_it(raw: Vec3, translation: [f32; 3], yaw: f32) -> Vec3 {
        let [x, y, z] = [raw.x + translation[0], raw.y + translation[1], raw.z + translation[2]];
        Vec3::new(yaw.cos() * x - yaw.sin() * z, y, yaw.sin() * x + yaw.cos() * z)
    }

    const L_SHAPE: [[f32; 2]; 6] = [[-1.5, -1.0], [-1.5, 1.0], [0.5, 1.0], [0.5, 0.25], [1.5, 0.25], [1.5, -1.0]];

    #[test]
    fn a_room_is_the_same_in_both_directions() {
        for (translation, yaw) in [([1.25, 1.5, -2.0], -2.0), ([0.0, 0.0, 0.0], 0.0), ([-0.5, 0.25, 3.0], 0.75), ([4.0, 1.0, 0.5], std::f32::consts::PI)] {
            let standing = format!(r#""standing" : {{ "translation" : {translation:?}, "yaw" : {yaw} }}"#);
            let seated = r#""seated" : { "translation" : [0.5, -0.25, 1], "yaw" : 0.5 }"#;
            let area = only(&format!(r#""collision_bounds" : {}, "play_area" : [2, 1.25], {seated}, {standing}"#, walls(&L_SHAPE)));
            let room = area.room.clone().unwrap();
            assert!(area.notes.is_empty() && area.has_boundary());

            // What OpenVRX tells programs about the room...
            let (place, rotation) = room.standing_origin();
            close(place, -Vec3::from(translation));
            assert_eq!((room.floor_height, room.play_area_yaw), (Some(0.0 - translation[1]), yaw));
            // ...is where SteamVR has it, and so is every place around it.
            for seen in [Vec3::ZERO, Vec3::X, Vec3::new(-0.3, 1.6, 0.8), Vec3::NEG_Z] {
                close(as_steamvr_sees_it(place + rotation * seen, translation, yaw), seen);
            }
            // The walls stand where they stood.
            let floor = room.floor_height.unwrap();
            assert_eq!(room.chaperone.len(), L_SHAPE.len());
            for (corner, [x, z]) in room.chaperone.iter().zip(L_SHAPE) {
                close(as_steamvr_sees_it(Vec3::new(corner.x, floor, corner.y), translation, yaw), Vec3::new(x, 0.0, z));
            }
            for (corner, [x, z]) in room.play_area_corners().iter().zip([[-1.0, -0.625], [1.0, -0.625], [1.0, 0.625], [-1.0, 0.625]]) {
                close(as_steamvr_sees_it(Vec3::new(corner.x, floor, corner.y), translation, yaw), Vec3::new(x, 0.0, z));
            }
            let (seat, rotation) = room.seated_origin_pose();
            close(seat, Vec3::new(-0.5, 0.25, -1.0));
            assert!(rotation.abs_diff_eq(Quat::from_rotation_y(0.5), 1e-5));
        }
    }

    #[test]
    fn a_turned_room_has_its_front_where_steamvr_has_it() {
        // A quarter to the left: what is ahead in the room is -x in the
        // tracking space.
        let yaw = std::f32::consts::FRAC_PI_2;
        let area = only(&format!(r#""collision_bounds" : {}, "play_area" : [1, 1], "standing" : {{ "translation" : [0, 1, 0], "yaw" : {yaw} }}"#, walls(&[[-1.0, -2.0], [1.0, -2.0], [1.0, 2.0], [-1.0, 2.0]])));
        let room = area.room.unwrap();
        assert!(room.chaperone[0].distance(Vec2::new(-2.0, 1.0)) < 1e-5, "{}", room.chaperone[0]);
        assert_eq!(room.floor_height, Some(-1.0));
    }

    #[test]
    fn several_rooms_come_the_last_one_first() {
        let standing = r#""standing" : { "translation" : [0, 0, 0], "yaw" : 0 }, "play_area" : [2, 2]"#;
        let at = |id: &str, time: &str| format!(r#"{{ {standing}, "time" : "{time}", "universeID" : {id} }}"#);
        let areas = parse(&file(&[
            &at("\"12345678901234567890\"", "Sat Jan 01 12:00:00 2022"),
            &at("2", "Sun Aug 02 2026 01:27:37 GMT+0200 (Somewhere)"),
            &at("\"3\"", "Mon Feb 28 08:05:09 2022"),
            &at("\"4\"", "yesterday"),
            r#"{ "universeID" : "none" }"#,
            "7",
        ]))
        .unwrap();
        let shown: Vec<(u64, &str)> = areas.iter().map(|area| (area.universe, area.saved.as_str())).collect();
        assert_eq!(shown, [(2, "2 Aug 2026, 1:27"), (3, "28 Feb 2022, 8:05"), (12345678901234567890, "1 Jan 2022, 12:00"), (4, "yesterday")]);
    }

    #[test]
    fn a_room_belongs_to_its_tracking_space() {
        let area = only(r#""standing" : { "translation" : [0, 0, 0], "yaw" : 0 }"#);
        assert_eq!(area.fit(Some("lighthouse:7")), Fit::Same);
        assert_eq!(area.fit(Some("lighthouse:8")), Fit::Other);
        assert_eq!((area.fit(Some("lighthouse")), area.fit(None)), (Fit::Unknown, Fit::Unknown));
        // OpenVRX writes the number in another way than SteamVR.
        assert_eq!(area.room.as_ref().unwrap().measured_in, Some(7), "the runtime has to know it too");
        assert_eq!(PlayArea { universe: 26, ..area }.fit(Some("Some headset:1a")), Fit::Same);
    }

    #[test]
    fn rooms_without_walls_say_what_comes_along() {
        let standing = r#""standing" : { "translation" : [0, 1.5, 0], "yaw" : 0 }, "seated" : { "translation" : [0, 0, 0], "yaw" : 0 }"#;
        // Only a rectangle.
        for walls in ["", r#""collision_bounds" : null, "#, r#""collision_bounds" : [], "#] {
            let area = only(&format!(r#"{walls}"play_area" : [2, 1], {standing}"#));
            let room = area.room.clone().unwrap();
            assert!(area.has_boundary() && room.chaperone.is_empty());
            assert_eq!((room.shown_boundary().len(), room.seated_origin), (4, None));
            assert_eq!(area.notes.len(), 1);
        }
        // Somebody who sits: nothing but the floor.
        let area = only(&format!(r#""collision_bounds" : null, "play_area" : [0, 0], {standing}"#));
        assert!(!area.has_boundary() && area.room.as_ref().unwrap().floor_height == Some(-1.5));
        assert!(area.notes[0].contains("no boundary"));
        // Walls without a play area: the largest one that fits.
        let square = walls(&[[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]]);
        let room = only(&format!(r#""collision_bounds" : {square}, {standing}"#)).room.unwrap();
        assert!(room.play_area_size.distance(Vec2::splat(2.0)) < 0.1, "{}", room.play_area_size);
    }

    #[test]
    fn walls_that_do_not_meet_get_a_boundary_around_them() {
        let standing = r#""standing" : { "translation" : [0, 0, 0], "yaw" : 0 }, "play_area" : [1, 1]"#;
        // As another program wrote them: the edges cross the room.
        let odd = "[[[-3,0,-3],[-3,2.5,3],[3,2.5,3],[3,0,3]], [[-3,0,3],[3,2.5,3],[3,2.5,-3],[-3,0,3]]]";
        let area = only(&format!(r#""collision_bounds" : {odd}, {standing}"#));
        let mut corners = area.room.unwrap().chaperone;
        corners.sort_by(|a, b| (a.x, a.y).partial_cmp(&(b.x, b.y)).unwrap());
        assert_eq!(corners, [Vec2::new(-3.0, -3.0), Vec2::new(-3.0, 3.0), Vec2::new(3.0, -3.0), Vec2::new(3.0, 3.0)]);
        assert_eq!(area.notes.len(), 1);
        // All in one place.
        let nothing = walls(&[[0.0, 0.0], [0.0, 0.01], [0.01, 0.0]]);
        assert!(only(&format!(r#""collision_bounds" : {nothing}, {standing}"#)).room.unwrap().chaperone.is_empty());
    }

    #[test]
    fn far_too_many_walls_are_refused_before_anything_is_calculated() {
        let round = |count: usize| {
            let corners: Vec<[f32; 2]> = (0..count).map(|i| (i as f32 / count as f32 * std::f32::consts::TAU).sin_cos()).map(|(x, z)| [x * 9.0, z * 9.0]).collect();
            only(&format!(r#""collision_bounds" : {}, "standing" : {{ "translation" : [0, 0, 0], "yaw" : 0 }}"#, walls(&corners))).room
        };
        assert_eq!(round(MOST_CORNERS).unwrap().chaperone.len(), MOST_CORNERS);
        // Looking for the largest play area in it would take minutes.
        let begun = std::time::Instant::now();
        assert_eq!(round(40_000), Err("it has 40000 walls".to_owned()));
        assert!(begun.elapsed() < std::time::Duration::from_secs(20), "{:?}", begun.elapsed());
    }

    #[test]
    fn what_is_broken_is_told_and_costs_only_itself() {
        let good = universe("1", r#""standing" : { "translation" : [0, 0, 0], "yaw" : 0 }, "play_area" : [2, 2]"#);
        let broken = [
            r#""play_area" : [2, 2]"#,
            r#""standing" : { "translation" : [0, 0], "yaw" : 0 }"#,
            r#""standing" : { "translation" : [0, 1e30, 0], "yaw" : 0 }"#,
            r#""standing" : { "translation" : [0, 0, 0], "yaw" : 0 }, "collision_bounds" : [[1, 2]]"#,
        ];
        for broken in broken {
            let areas = parse(&file(&[&good, &universe("2", broken)])).unwrap();
            assert_eq!(areas.iter().filter(|area| area.room.is_ok()).count(), 1, "{broken}");
            assert!(areas.iter().any(|area| area.universe == 2 && area.room.is_err()));
        }
        assert!(parse("{").is_err() && parse("{}").is_err() && parse("").is_err());
        assert_eq!(parse(&file(&[])), Ok(Vec::new()));
        let folder = Folder::new("boundary");
        assert!(read(&folder.path().join("chaperone_info.vrchap")).unwrap_err().starts_with("There is no file"));
        assert!(read(&folder.write("broken.vrchap", "[")).unwrap_err().contains("can't be understood"));
        assert_eq!(read(&folder.write("good.vrchap", file(&[&good]))).unwrap().len(), 1);
    }
}
