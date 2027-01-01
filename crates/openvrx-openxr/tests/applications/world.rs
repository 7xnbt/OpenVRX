//! What surrounds a program: its user, the headset, the controllers and the
//! runtime.  The program says what should happen there, and the test process
//! ([`crate::host`]) sees to it.
//!
//! A wish is a line on the program's output, its answer a line on its input.

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use glam::{Quat, Vec3};
use openvrx_ipc::shared::{FrameSubmission, ImageRef, Plain};
use openvrx_openxr::sys::XrTime;
use serde_json::{json, Value};

pub use openvrx_sessions::testing::{HEADSET, LEFT, RIGHT};

/// Stands before a wish, because others write to the output too.
pub const MARK: &str = "@@wish ";

/// Where a device is and how it moves, in the room's real coordinates.
#[derive(Debug, Clone, Copy)]
pub struct Motion {
    /// Position in metres.
    pub position: Vec3,
    /// Orientation.
    pub rotation: Quat,
    /// Metres per second.
    pub velocity: Vec3,
    /// Radians per second, around the room's axes.
    pub spin: Vec3,
    /// It is not tracked at the moment.
    pub lost: bool,
}

impl Motion {
    /// Standing still there.
    pub fn at(position: [f32; 3]) -> Self {
        Self { position: position.into(), rotation: Quat::IDENTITY, velocity: Vec3::ZERO, spin: Vec3::ZERO, lost: false }
    }

    /// Turned like this.
    pub fn turned(self, rotation: Quat) -> Self {
        Self { rotation, ..self }
    }
}

/// How the room is set up.
#[derive(Debug, Clone, Copy)]
pub struct Room {
    /// Middle of the play area.
    pub center: [f32; 3],
    /// Its direction, in radians.
    pub yaw: f32,
    /// Its width and length.
    pub size: [f32; 2],
    /// Height of the floor.
    pub floor: f32,
    /// Where the head was when the user said "here".
    pub seat: [f32; 3],
    /// Where it looked to, in radians.
    pub seat_yaw: f32,
}

/// What the settings say about the program.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How large the user is in the program's world.
    pub world_scale: f32,
    /// Part of the field of view to draw.
    pub field_of_view: f32,
    /// Part of the headset's resolution.
    pub render_scale: f32,
    /// Frames per second at most; 0 for no limit.
    pub frame_rate_cap: f32,
}

/// A vibration that reached a controller.
#[derive(Debug, Clone, PartialEq)]
pub struct Vibration {
    /// The controller.
    pub device: u32,
    /// Its motor, if one was named.
    pub path: Option<String>,
    /// How long.
    pub seconds: f32,
    /// How fast; 0 for whatever suits the motor.
    pub hz: f32,
    /// How strong, up to 1.
    pub strength: f32,
}

/// Set in a program that another program started, which has no test to ask:
/// the answer to [`World::adapter`].
pub const ADAPTER: &str = "OPENVRX_TEST_ADAPTER";

/// The program's surroundings.
pub struct World;

impl World {
    fn tell(&self, what: &str, mut wish: Value) {
        wish["do"] = what.into();
        let mut output = std::io::stdout().lock();
        writeln!(output, "\n{MARK}{wish}").and_then(|()| output.flush()).expect("the test listens");
    }

    fn ask(&self, what: &str, wish: Value) -> Value {
        self.tell(what, wish);
        let mut answer = String::new();
        let read = std::io::stdin().lock().read_line(&mut answer).expect("the test answers");
        assert!(read > 0, "the test has ended");
        let answer: Value = serde_json::from_str(&answer).expect("an answer is written as JSON");
        assert!(answer.get("error").is_none(), "{what}: {}", answer["error"]);
        answer
    }

    /// Say that the program got to its end.
    pub fn done(&self) {
        self.ask("done", json!({}));
    }

    /// End the program: this PC has not got what the scene needs.
    pub fn skip(&self, reason: &str) -> ! {
        self.ask("skip", json!({ "reason": reason }));
        std::process::exit(0);
    }

    /// The LUID of the graphics card that the compositor uses.
    pub fn adapter(&self) -> u64 {
        if let Ok(adapter) = std::env::var(ADAPTER) {
            return adapter.parse().expect("a number");
        }
        self.ask("adapter", json!({}))["luid"].as_u64().expect("a graphics card")
    }

    /// Move a button or an axis of a controller.
    pub fn set_input(&self, device: u32, path: &str, value: f32) {
        self.ask("input", json!({ "device": device, "path": path, "value": value }));
    }

    /// Move a device.
    pub fn set_motion(&self, device: u32, motion: Motion) {
        let Motion { position, rotation, velocity, spin, lost } = motion;
        let wish = json!({
            "device": device, "position": position.to_array(), "rotation": rotation.to_array(),
            "velocity": velocity.to_array(), "spin": spin.to_array(), "lost": lost,
        });
        self.ask("pose", wish);
    }

    /// Plug a device in or out.
    pub fn set_connected(&self, device: u32, connected: bool) {
        self.ask("connect", json!({ "device": device, "connected": connected }));
    }

    /// Turn a device on that is of one of the kinds in [`crate::devices`].
    /// Returns its index.  `hand` is `left`, `right` or anything else for
    /// one that fits both; `skeleton` is whether it knows about fingers.
    pub fn add_device(&self, kind: &str, serial: &str, hand: &str, skeleton: bool) -> u32 {
        let answer = self.ask("add", json!({ "kind": kind, "serial": serial, "hand": hand, "skeleton": skeleton }));
        answer["index"].as_u64().expect("its index") as u32
    }

    /// Lay the Index controllers aside and take up two others.  Returns
    /// their indices.
    pub fn take(&self, kind: &str, skeleton: bool) -> [u32; 2] {
        for device in [LEFT, RIGHT] {
            self.set_connected(device, false);
        }
        ["left", "right"].map(|hand| {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let serial = format!("{kind}-{}", NUMBER.fetch_add(1, Ordering::Relaxed));
            self.add_device(kind, &serial, hand, skeleton)
        })
    }

    /// Say where a pose is on a device, as its driver does.
    pub fn set_offset(&self, device: u32, path: &str, position: [f32; 3], rotation: Quat) {
        let offset = [&position[..], &rotation.to_array()].concat();
        self.ask("offset", json!({ "device": device, "path": path, "offset": offset }));
    }

    /// Say where the bones of a hand are, each relative to its parent.
    pub fn set_bones(&self, device: u32, path: &str, with_controller: bool, bones: &[([f32; 3], Quat)]) {
        let bones: Vec<f32> = bones.iter().flat_map(|(position, rotation)| [&position[..], &rotation.to_array()].concat()).collect();
        self.ask("bones", json!({ "device": device, "path": path, "with_controller": with_controller, "bones": bones }));
    }

    /// Put the headset on or take it off.  Before the first time it has no
    /// sensor for that.
    pub fn set_worn(&self, worn: bool) {
        self.ask("worn", json!({ "device": HEADSET, "worn": worn }));
    }

    /// Say what the lenses never show of the image of each eye: triangles,
    /// three corners each, from 0, 0 at the upper left to 1, 1.
    pub fn hide(&self, corners: &[[f32; 2]]) {
        self.ask("hide", json!({ "points": corners.as_flattened() }));
    }

    /// Open or close the dashboard.
    pub fn show_dashboard(&self, visible: bool) {
        self.ask("dashboard", json!({ "visible": visible }));
    }

    /// Have the dashboard take these inputs from the program, and give back
    /// what it took before.
    pub fn take_inputs(&self, device: u32, paths: &[&str]) {
        self.ask("take", json!({ "device": device, "paths": paths }));
    }

    /// End the dashboard without a word.
    pub fn end_dashboard(&self) {
        self.ask("end_dashboard", json!({}));
    }

    /// Ask the program to quit, as the control panel does.
    pub fn quit(&self) {
        self.ask("quit", json!({}));
    }

    /// Change the settings for the program.
    pub fn set_limits(&self, limits: Limits) {
        let Limits { world_scale, field_of_view, render_scale, frame_rate_cap } = limits;
        let wish = json!({
            "world_scale": world_scale, "field_of_view": field_of_view,
            "render_scale": render_scale, "frame_rate_cap": frame_rate_cap,
        });
        self.ask("limits", wish);
    }

    /// Set the room up differently.
    pub fn set_room(&self, room: Room) {
        let Room { center, yaw, size, floor, seat, seat_yaw } = room;
        self.ask("room", json!({ "center": center, "yaw": yaw, "size": size, "floor": floor, "seat": seat, "seat_yaw": seat_yaw }));
    }

    /// Let the display run at another rate.
    pub fn set_refresh_rate(&self, hz: f32) {
        self.ask("refresh_rate", json!({ "hz": hz }));
    }

    /// How the compositor hands out tickets from now on: `steady`, `hurried`
    /// as to a program that loads, or `missing`.
    pub fn set_tickets(&self, how: &str) {
        self.ask("tickets", json!({ "how": how }));
    }

    /// End the runtime in an orderly way.
    pub fn end_runtime(&self) {
        self.ask("end", json!({}));
    }

    /// Have the runtime die without a word.  There is nobody left to ask
    /// for anything then, or to stop a program that hangs.
    pub fn kill_runtime(&self) {
        self.tell("die", json!({}));
        let mut answer = String::new();
        // A pipe whose other end has died gives nothing, or an error.
        if std::io::stdin().lock().read_line(&mut answer).is_ok_and(|read| read > 0) {
            panic!("the runtime is still there: {answer}");
        }
        // Windows closes the pipes of a process before it counts as dead.
        std::thread::sleep(Duration::from_millis(100));
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(20));
            eprintln!("the program takes too long");
            std::process::exit(1);
        });
    }

    /// Start another one.
    pub fn start_runtime(&self) {
        self.ask("start", json!({}));
    }

    /// Every vibration so far.
    pub fn vibrations(&self) -> Vec<Vibration> {
        let answer = self.ask("vibrations", json!({}));
        let list = answer["vibrations"].as_array().expect("a list");
        let number = |v: &Value| v.as_f64().expect("a number") as f32;
        let vibration = |v: &Value| Vibration {
            device: number(&v["device"]) as u32,
            path: v["path"].as_str().map(str::to_owned),
            seconds: number(&v["seconds"]),
            hz: number(&v["hz"]),
            strength: number(&v["strength"]),
        };
        list.iter().map(vibration).collect()
    }

    /// The frame that was drawn for this time, as the compositor got it.
    pub fn frame(&self, display_time: XrTime) -> FrameSubmission {
        frame_in(&self.ask("frame", json!({ "time": display_time }))).expect("the frame")
    }

    /// The last frame the compositor got, if there was any.
    pub fn newest_frame(&self) -> Option<FrameSubmission> {
        frame_in(&self.ask("newest", json!({})))
    }

    /// The bytes of a pixel of an image, as the compositor sees them.
    pub fn pixel(&self, image: ImageRef, x: u32, y: u32) -> Vec<u8> {
        self.try_pixel(image, x, y).expect("the pixel")
    }

    /// As [`World::pixel`]; `None` outside of the image.
    pub fn try_pixel(&self, image: ImageRef, x: u32, y: u32) -> Option<Vec<u8>> {
        let ImageRef { swapchain, image, slice, .. } = image;
        let answer = self.ask("pixel", json!({ "swapchain": swapchain, "image": image, "slice": slice, "x": x, "y": y }));
        Some(answer["bytes"].as_array()?.iter().map(|byte| byte.as_u64().expect("a byte") as u8).collect())
    }

    /// Name, settings key and state of every program the runtime has.
    pub fn sessions(&self) -> Vec<[String; 3]> {
        let answer = self.ask("sessions", json!({}));
        let text = |v: &Value| v.as_str().expect("a text").to_owned();
        answer["sessions"].as_array().expect("a list").iter().map(|s| ["name", "key", "state"].map(|part| text(&s[part]))).collect()
    }
}

/// The frame in an answer.
fn frame_in(answer: &Value) -> Option<FrameSubmission> {
    let text = answer["frame"].as_str()?;
    let bytes: Vec<u8> = (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hexadecimal digits")).collect();
    let mut frame = FrameSubmission::default();
    assert_eq!(bytes.len(), std::mem::size_of_val(&frame));
    // SAFETY: `Plain` types are valid for all bytes, and the sizes match.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (&raw mut frame).cast::<u8>(), bytes.len()) };
    Some(frame)
}

/// The bytes of a value that can be copied between processes.
pub fn bytes_of<T: Plain>(value: &T) -> &[u8] {
    // SAFETY: `Plain` types have no padding.
    unsafe { std::slice::from_raw_parts((&raw const *value).cast::<u8>(), std::mem::size_of::<T>()) }
}
