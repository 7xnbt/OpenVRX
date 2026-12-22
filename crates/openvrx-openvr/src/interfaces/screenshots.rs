//! `IVRScreenshots`: pictures of what the user sees, as files.
//!
//! OpenVRX takes pictures of both eyes, from the textures that always show
//! what the display does.  Nobody but the program itself asks it for one:
//! there is no button on the controllers for that.

use std::collections::BTreeMap;
use std::ffi::c_char;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use openvrx_assets::Rgba;
use openvrx_client::handles;
use openvrx_ipc::session::{AppRequest, AppResponse};
use openvrx_ipc::shared::RUNTIME_DASHBOARD_OPEN;

use super::overlay::workshop::{Pixels, Workshop};
use crate::abi::{error_codes, method, In, Method, Out, Text};
use crate::program::{lock, Program};
use crate::types::NO_DEVICE;

error_codes! {
    /// Why there is no picture (`EVRScreenshotError`).
    pub struct ScreenshotError, failed = REQUEST_FAILED {
        /// There is.
        NONE = 0,
        /// It didn't work, or OpenVRX can't do it; the log says why.
        REQUEST_FAILED = 1,
        /// There is none with this number.
        NOT_FOUND = 101,
        /// The text is longer than that.
        BUFFER_TOO_SMALL = 102,
        /// One after the other.
        ALREADY_IN_PROGRESS = 108,
    }
}

/// The methods.
pub const METHODS: &[Method] = &[
    method("RequestScreenshot", request_screenshot),
    method("HookScreenshot", hook_screenshot),
    method("GetScreenshotPropertyType", get_screenshot_property_type),
    method("GetScreenshotPropertyFilename", get_screenshot_property_filename),
    method("UpdateScreenshotProgress", update_screenshot_progress),
    method("TakeStereoScreenshot", take_stereo_screenshot),
    method("SubmitScreenshot", submit_screenshot),
];

/// `EVREventType`: the program is to take a picture; one was taken; it
/// didn't work.
const REQUESTED: u32 = 520;
const TAKEN: u32 = 521;
const FAILED: u32 = 522;

/// `VRScreenshotType_Stereo`: both eyes next to each other.
const STEREO: i32 = 2;
/// Kinds of pictures there are (`EVRScreenshotType`).
const KINDS: std::ops::RangeInclusive<i32> = 1..=5;
/// Pictures that are remembered.
const MOST: usize = 64;
/// The textures are empty until the compositor has drawn into them once.
const FIRST_PICTURE: Duration = Duration::from_millis(150);

/// A picture that was asked for.
#[derive(Debug, Clone)]
struct Shot {
    kind: i32,
    preview: PathBuf,
    both_eyes: PathBuf,
    /// It isn't there yet.
    open: bool,
}

#[derive(Default)]
struct Shots {
    last: u32,
    shots: BTreeMap<u32, Shot>,
    /// Kinds that the program takes itself.
    hooked: Vec<i32>,
}

impl Shots {
    fn add(&mut self, shot: Shot) -> u32 {
        if self.shots.len() >= MOST {
            self.shots.pop_first();
        }
        self.last += 1;
        self.shots.insert(self.last, shot);
        self.last
    }
}

/// What has to be remembered.
#[derive(Default)]
pub struct State {
    shots: Mutex<Shots>,
}

/// Where a picture goes: the names that programs pass have any ending.
fn file(name: &Text) -> Option<PathBuf> {
    name.get().filter(|name| !name.is_empty()).map(|name| Path::new(name).with_extension("png"))
}

/// `VREvent_Screenshot_t`: the number and the kind.
fn tell(program: &Program, event: u32, number: u32, kind: i32) {
    program.events.add(event, NO_DEVICE, 0, [u64::from(number) | u64::from(kind as u32) << 32, 0, 0, 0, 0, 0]);
}

fn request_screenshot(program: &Program, number: Out<u32>, kind: i32, preview: Text, both_eyes: Text) -> ScreenshotError {
    number.write(0);
    if !lock(&program.states.screenshots.shots).hooked.contains(&kind) {
        if kind == STEREO {
            return take_stereo_screenshot(program, number, preview, both_eyes);
        }
        tracing::warn!(kind, "OpenVRX only takes pictures of both eyes next to each other");
        return ScreenshotError::REQUEST_FAILED;
    }
    let Some(preview) = file(&preview) else { return ScreenshotError::REQUEST_FAILED };
    let shot = Shot { kind, both_eyes: file(&both_eyes).unwrap_or_default(), preview, open: true };
    let added = lock(&program.states.screenshots.shots).add(shot);
    number.write(added);
    tell(program, REQUESTED, added, kind);
    ScreenshotError::NONE
}

/// The program takes pictures of these kinds itself.  Unity does this in
/// every game.
fn hook_screenshot(program: &Program, kinds: In<i32>, count: i32) -> ScreenshotError {
    let kinds = kinds.read_all(usize::try_from(count).unwrap_or(0).min(16));
    lock(&program.states.screenshots.shots).hooked = kinds.into_iter().filter(|kind| KINDS.contains(kind)).collect();
    ScreenshotError::NONE
}

fn find(program: &Program, number: u32) -> Result<Shot, ScreenshotError> {
    lock(&program.states.screenshots.shots).shots.get(&number).cloned().ok_or(ScreenshotError::NOT_FOUND)
}

fn get_screenshot_property_type(program: &Program, number: u32, error: Out<ScreenshotError>) -> i32 {
    let shot = find(program, number);
    error.write(shot.as_ref().err().copied().unwrap_or(ScreenshotError::NONE));
    shot.map_or(0, |shot| shot.kind)
}

fn get_screenshot_property_filename(
    program: &Program,
    number: u32,
    which: i32,
    name: Out<c_char>,
    room: u32,
    error: Out<ScreenshotError>,
) -> u32 {
    match find(program, number) {
        Ok(shot) => {
            let path = if which == 0 { &shot.preview } else { &shot.both_eyes };
            let needed = name.write_text(&path.to_string_lossy(), room);
            error.write(if needed > room { ScreenshotError::BUFFER_TOO_SMALL } else { ScreenshotError::NONE });
            needed
        }
        Err(code) => {
            error.write(code);
            0
        }
    }
}

/// There is nothing that would show it.
fn update_screenshot_progress(program: &Program, number: u32, _progress: f32) -> ScreenshotError {
    find(program, number).map_or_else(|code| code, |_| ScreenshotError::REQUEST_FAILED)
}

fn take_stereo_screenshot(program: &Program, number: Out<u32>, preview: Text, both_eyes: Text) -> ScreenshotError {
    number.write(0);
    let (Some(preview), Some(both_eyes)) = (file(&preview), file(&both_eyes)) else {
        tracing::warn!("the program wants a picture taken, but doesn't say where to put it");
        return ScreenshotError::REQUEST_FAILED;
    };
    let Ok(workshop) = program.states.overlay.workshop(program) else { return ScreenshotError::REQUEST_FAILED };
    let Some(shared) = crate::program::current().filter(|current| std::ptr::eq(Arc::as_ptr(current), program)) else {
        return ScreenshotError::REQUEST_FAILED;
    };
    let shot = Shot { kind: STEREO, preview, both_eyes, open: true };
    let added = {
        let mut shots = lock(&program.states.screenshots.shots);
        if shots.shots.values().any(|shot| shot.open && shot.kind == STEREO) && !shots.hooked.contains(&STEREO) {
            return ScreenshotError::ALREADY_IN_PROGRESS;
        }
        shots.add(shot.clone())
    };
    // Files take a while, and the program has pictures to draw.
    let program = Arc::downgrade(&shared);
    let thread = std::thread::Builder::new().name("openvrx screenshot".into()).spawn(move || {
        let taken = take(&program, &workshop, &shot);
        if let Err(error) = &taken {
            tracing::error!("the picture can't be taken: {error}");
        }
        let Some(program) = program.upgrade() else { return };
        close(&program, added);
        tell(&program, if taken.is_ok() { TAKEN } else { FAILED }, added, STEREO);
    });
    if let Err(error) = thread {
        tracing::error!("the picture can't be taken: {error}");
        close(&shared, added);
        return ScreenshotError::REQUEST_FAILED;
    }
    number.write(added);
    ScreenshotError::NONE
}

fn close(program: &Program, number: u32) {
    if let Some(shot) = lock(&program.states.screenshots.shots).shots.get_mut(&number) {
        shot.open = false;
    }
}

/// Take it, and write both files.
fn take(program: &Weak<Program>, workshop: &Workshop, shot: &Shot) -> Result<(), String> {
    let text = |error: &dyn std::fmt::Display| error.to_string();
    let mut textures = Vec::new();
    for eye in [0, 1] {
        let program = program.upgrade().ok_or("the program leaves VR")?;
        let mirror = program.link().app(AppRequest::OpenMirror { eye }).map_err(|error| text(&error))?;
        let AppResponse::Mirror { image, .. } = mirror else { return Err(format!("the runtime answered with {mirror:?}")) };
        let image = handles::take(image).map_err(|error| text(&error))?;
        textures.push(workshop.open_from_runtime(&image).map_err(|error| text(&error))?);
    }
    std::thread::sleep(FIRST_PICTURE);
    let mut eyes = Vec::new();
    {
        let _ours = workshop.reserve();
        for texture in &textures {
            eyes.push(workshop.read(texture).map_err(|error| text(&error))?);
        }
    }
    write(&shot.preview, eyes[0].clone())?;
    write(&shot.both_eyes, side_by_side(&eyes[0], &eyes[1])?)
}

/// One picture with the left eye on the left.
fn side_by_side(left: &Pixels, right: &Pixels) -> Result<Pixels, String> {
    if left.size != right.size {
        return Err("the eyes have pictures of different sizes".into());
    }
    let row = left.size[0] as usize * 4;
    let rows = left.bytes.chunks_exact(row).zip(right.bytes.chunks_exact(row));
    Ok(Pixels { size: [left.size[0] * 2, left.size[1]], bytes: rows.flat_map(|(left, right)| [left, right]).flatten().copied().collect() })
}

fn write(path: &Path, mut pixels: Pixels) -> Result<(), String> {
    // What the display shows is never transparent.
    pixels.bytes.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
    let image = Rgba { width: pixels.size[0], height: pixels.size[1], pixels: pixels.bytes };
    let png = image.to_png().map_err(|error| error.to_string())?;
    std::fs::write(path, png).map_err(|error| format!("{}: {error}", path.display()))
}

/// The program has put a picture into files.  Steam's library takes none
/// from OpenVRX, so the user is told where it is.
fn submit_screenshot(program: &Program, number: u32, kind: i32, preview: Text, both_eyes: Text) -> ScreenshotError {
    // 0 stands for one that nobody asked for.
    if number != 0 {
        if let Err(code) = find(program, number) {
            return code;
        }
    }
    let files = [preview.or_empty(), both_eyes.or_empty()];
    let Some(there) = files.into_iter().find(|file| !file.is_empty() && Path::new(file).is_file()) else {
        tracing::warn!(?files, "the program says that there is a picture, but there is none");
        return ScreenshotError::REQUEST_FAILED;
    };
    if number != 0 {
        close(program, number);
        tell(program, TAKEN, number, kind);
    }
    let text = format!("Screenshot saved: {there}");
    let notice = program.link().app(AppRequest::Notify { text, overlay: None, lasting: false, user_value: 0 });
    if let Err(error) = notice {
        tracing::info!(file = there, dashboard = program.has_flag(RUNTIME_DASHBOARD_OPEN), "the user isn't told of the picture: {error}");
    }
    ScreenshotError::NONE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_left_eye_is_on_the_left() {
        let eye = |color: u8| Pixels { size: [1, 2], bytes: vec![color; 8] };
        let both = side_by_side(&eye(1), &eye(2)).unwrap();
        assert_eq!(both, Pixels { size: [2, 2], bytes: vec![1, 1, 1, 1, 2, 2, 2, 2, 1, 1, 1, 1, 2, 2, 2, 2] });
        assert!(side_by_side(&eye(1), &Pixels { size: [2, 1], bytes: vec![0; 8] }).is_err());
    }

    #[test]
    fn files_get_the_right_ending() {
        assert_eq!(file(&Text::from("C:\\shots\\one")), Some(PathBuf::from("C:\\shots\\one.png")));
        assert_eq!(file(&Text::from("one.jpg")), Some(PathBuf::from("one.png")));
        assert_eq!(file(&Text::default()), None);
    }
}
