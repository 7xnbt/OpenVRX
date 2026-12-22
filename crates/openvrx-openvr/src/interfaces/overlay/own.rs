//! The overlays of this program, and what can be learned about those of
//! others.

use std::sync::{Arc, Mutex};

use openvrx_client::{ClientError, Overlay};
use openvrx_ipc::session::{
    AppErrorCode, AppRequest, AppResponse, OverlayDetail, OverlayInput, OverlayPurpose, OverlayState, PageOptions,
};

use super::looks::Looks;
use super::pictures::Picture;
use super::placing::{self, Place};
use super::OverlayError;
use crate::abi::{Out, Text};
use crate::handles;
use crate::program::{lock, Program};

/// Keys and names have one byte less than this at most.
const LONGEST: usize = 128;

/// An overlay of this program.
pub struct Own {
    client: Overlay,
    looks: Mutex<Looks>,
    /// What the runtime knows.  Whoever tells it something holds this lock,
    /// so that the last one tells the latest.
    told: Mutex<Option<Told>>,
    /// What is on it.
    pub picture: Mutex<Picture>,
}

/// What the runtime is told about an overlay.
#[derive(Debug, Clone, PartialEq)]
struct Told {
    state: OverlayState,
    input: OverlayInput,
    mouse_scale: Option<[f32; 2]>,
    page_options: Option<PageOptions>,
}

impl Own {
    /// Its number.
    pub fn id(&self) -> u32 {
        self.client.id()
    }

    /// The runtime's side of it.
    pub fn client(&self) -> &Overlay {
        &self.client
    }

    /// All its properties, as they are now.
    pub fn looks(&self) -> Looks {
        lock(&self.looks).clone()
    }

    /// Change some.  [`apply`] makes it happen.
    pub fn with_looks<T>(&self, change: impl FnOnce(&mut Looks) -> T) -> T {
        change(&mut lock(&self.looks))
    }

    /// Tell the runtime what is different.  Says whether anything was that
    /// matters to overlays that are placed on this one.
    fn tell(&self, program: &Program) -> Result<bool, ClientError> {
        let mut told = lock(&self.told);
        let looks = self.looks();
        let scene = if looks.scene_process == 0 { 0 } else { program.scene_application().pid };
        let panel = placing::panel(program, &looks);
        let usable = looks.mouse_scale.0.iter().all(|side| side.is_finite() && *side > 0.0);
        let new = Told {
            state: looks.state(panel.as_ref()),
            input: looks.input(),
            mouse_scale: usable.then_some(looks.mouse_scale.0),
            page_options: (looks.purpose == OverlayPurpose::DashboardPage).then(|| looks.page_options(scene)),
        };
        let old = told.take();
        let differs = |same: fn(&Told, &Told) -> bool| old.as_ref().is_none_or(|old| !same(old, &new));
        let moved = differs(|old, new| old.state == new.state);
        if moved {
            self.client.set_state(&new.state)?;
        }
        if differs(|old, new| old.input == new.input) {
            self.client.set_input(new.input)?;
        }
        if let Some(scale) = new.mouse_scale.filter(|_| differs(|old, new| old.mouse_scale == new.mouse_scale)) {
            self.client.set_mouse_scale(scale)?;
        }
        if let Some(options) = new.page_options.filter(|_| differs(|old, new| old.page_options == new.page_options)) {
            self.client.set_page_options(options)?;
        }
        // Only now: after a failure everything is told again.
        *told = Some(new);
        Ok(moved)
    }
}

/// What a refusal of the runtime means.
pub fn code_of(error: &ClientError) -> OverlayError {
    match error.code() {
        Some(AppErrorCode::NotFound) => OverlayError::INVALID_HANDLE,
        Some(AppErrorCode::AlreadyExists) => OverlayError::KEY_IN_USE,
        Some(AppErrorCode::NotAllowed) => OverlayError::PERMISSION_DENIED,
        _ => OverlayError::REQUEST_FAILED,
    }
}

/// Tell the runtime what has changed about an overlay, and about those that
/// are placed on it.
pub fn apply(program: &Program, own: &Own) -> Result<(), OverlayError> {
    apply_to(program, own, 0)
}

fn apply_to(program: &Program, own: &Own, depth: u32) -> Result<(), OverlayError> {
    let moved = own.tell(program).map_err(|error| {
        tracing::warn!(overlay = own.id(), "the runtime refuses a change of an overlay: {error}");
        code_of(&error)
    })?;
    if moved && depth < placing::DEEPEST {
        for other in program.states.overlay.all_own() {
            let looks = other.looks();
            let on_it = matches!(looks.place, Place::Part { parent, .. } if parent == own.id()) || looks.on.is_some_and(|(on, _)| on == own.id());
            if on_it && other.id() != own.id() {
                apply_to(program, &other, depth + 1)?;
            }
        }
    }
    Ok(())
}

/// What the runtime knows about any overlay.
pub fn detail(program: &Program, id: u32) -> Result<OverlayDetail, OverlayError> {
    match program.link().app(AppRequest::GetOverlay { overlay: id }) {
        Ok(AppResponse::OverlayDetail(detail)) => Ok(detail),
        Ok(other) => {
            tracing::warn!(?other, "the runtime answered something else than was asked");
            Err(OverlayError::REQUEST_FAILED)
        }
        Err(error) => Err(code_of(&error)),
    }
}

/// The program's overlay with this handle.
pub fn find(program: &Program, handle: u64) -> Result<Arc<Own>, OverlayError> {
    let id = handles::overlay_id(handle).ok_or(OverlayError::INVALID_HANDLE)?;
    match program.states.overlay.own(id) {
        Some(own) => Ok(own),
        // Only its program may change one.
        None => Err(detail(program, id).err().unwrap_or(OverlayError::PERMISSION_DENIED)),
    }
}

/// The properties of any overlay.
pub fn looks_of(program: &Program, handle: u64) -> Result<Looks, OverlayError> {
    let id = handles::overlay_id(handle).ok_or(OverlayError::INVALID_HANDLE)?;
    match program.states.overlay.own(id) {
        Some(own) => Ok(own.looks()),
        None => detail(program, id).map(|detail| Looks::of_other(&detail)),
    }
}

/// How any overlay is drawn at this moment.
pub fn drawn(program: &Program, handle: u64) -> Result<(OverlayState, Looks), OverlayError> {
    let id = handles::overlay_id(handle).ok_or(OverlayError::INVALID_HANDLE)?;
    let own = program.states.overlay.own(id).map(|own| own.looks());
    if let Some(looks) = own.as_ref().filter(|looks| !looks.in_dashboard()) {
        let panel = placing::panel(program, looks).filter(|panel| panel.is_usable());
        return Ok((looks.state(Some(&panel.ok_or(OverlayError::REQUEST_FAILED)?)), looks.clone()));
    }
    // The dashboard places its pages.
    let detail = detail(program, id)?;
    let looks = own.unwrap_or_else(|| Looks::of_other(&detail));
    Ok((detail.state, looks))
}

/// Ask something about an overlay.
pub fn look(program: &Program, handle: u64, ask: impl FnOnce(&Looks) -> OverlayError) -> OverlayError {
    match looks_of(program, handle) {
        Ok(looks) => ask(&looks),
        Err(code) => code,
    }
}

/// Write one of its properties where the program wants it.
pub fn read<T>(program: &Program, handle: u64, out: Out<T>, ask: impl FnOnce(&Looks) -> Result<T, OverlayError>) -> OverlayError {
    look(program, handle, |looks| match ask(looks) {
        Ok(_) if !out.is_wanted() => OverlayError::INVALID_PARAMETER,
        Ok(value) => {
            out.write(value);
            OverlayError::NONE
        }
        Err(code) => code,
    })
}

/// Change an overlay of the program.  Nothing happens when `change` says
/// anything but `NONE`.
pub fn change(program: &Program, handle: u64, change: impl FnOnce(&mut Looks) -> OverlayError) -> OverlayError {
    let own = match find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let code = own.with_looks(|looks| {
        let mut new = looks.clone();
        let code = change(&mut new);
        if code == OverlayError::NONE {
            *looks = new;
        }
        code
    });
    if code != OverlayError::NONE {
        return code;
    }
    apply(program, &own).err().unwrap_or(OverlayError::NONE)
}

/// Check a key or a name.
pub fn checked(text: &Text, too_long: OverlayError) -> Result<&str, OverlayError> {
    let text = text.get().ok_or(OverlayError::INVALID_PARAMETER)?;
    if text.len() >= LONGEST {
        return Err(too_long);
    }
    Ok(text)
}

/// Make an overlay with these properties.
pub fn make(program: &Program, looks: Looks) -> Result<Arc<Own>, OverlayError> {
    static NAMELESS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let session = program.drawing_session().map_err(|error| {
        tracing::warn!("the program can't show overlays: {error}");
        OverlayError::REQUEST_FAILED
    })?;
    // SteamVR allows an overlay without a key; here it gets one, which the
    // program doesn't see.
    let key = if looks.key.is_empty() {
        let number = NAMELESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("openvrx.nameless.{}.{number}", std::process::id())
    } else {
        looks.key.clone()
    };
    let client = session.create_overlay(&key, &looks.name, looks.purpose).map_err(|error| match error.code() {
        // Everything else was checked before.
        Some(AppErrorCode::Invalid) => OverlayError::OVERLAY_LIMIT_EXCEEDED,
        _ => code_of(&error),
    })?;
    let own = Arc::new(Own { client, looks: Mutex::new(looks), told: Mutex::new(None), picture: Mutex::default() });
    program.states.overlay.add(&own);
    program.events.watch_overlay(own.id());
    // From now on changes of the room matter.
    super::follow(program, None);
    if let Err(code) = apply(program, &own) {
        remove(program, own.id());
        return Err(code);
    }
    Ok(own)
}

/// Take an overlay away, with everything that belongs to it.
fn remove(program: &Program, id: u32) {
    let Some(own) = program.states.overlay.remove(id) else { return };
    program.events.forget_overlay(id);
    program.states.overlay.forget_pointing(id);
    drop(own);
}

/// The overlay with this key, whoever made it.
pub fn with_key(program: &Program, key: &str) -> Result<u32, OverlayError> {
    let same = |own: &Arc<Own>| own.looks().key.eq_ignore_ascii_case(key);
    if let Some(own) = program.states.overlay.all_own().into_iter().find(same) {
        return Ok(own.id());
    }
    if key.is_empty() || key.len() >= LONGEST {
        return Err(OverlayError::UNKNOWN_OVERLAY);
    }
    match program.link().app(AppRequest::FindOverlay { key: key.to_owned() }) {
        Ok(AppResponse::Overlay { overlay }) => Ok(overlay),
        Ok(other) => {
            tracing::warn!(?other, "the runtime answered something else than was asked");
            Err(OverlayError::REQUEST_FAILED)
        }
        Err(error) if error.code() == Some(AppErrorCode::NotFound) => Err(OverlayError::UNKNOWN_OVERLAY),
        Err(error) => Err(code_of(&error)),
    }
}

/// Create one, and tell the handle.  When the key is in use already, the
/// program gets the handle of that overlay along with the error.
fn create(
    program: &Program,
    key: &Text,
    name: &Text,
    handle: Out<u64>,
    looks: impl FnOnce(&str, &str) -> Result<Looks, OverlayError>,
) -> OverlayError {
    if !handle.is_wanted() {
        return OverlayError::INVALID_PARAMETER;
    }
    let made = checked(key, OverlayError::KEY_TOO_LONG).and_then(|key| {
        let name = checked(name, OverlayError::NAME_TOO_LONG)?;
        if let Ok(id) = with_key(program, key) {
            handle.write(handles::overlay(id));
            return Err(OverlayError::KEY_IN_USE);
        }
        make(program, looks(key, name)?)
    });
    match made {
        Ok(own) => {
            handle.write(handles::overlay(own.id()));
            OverlayError::NONE
        }
        Err(code) => {
            if code != OverlayError::KEY_IN_USE {
                handle.write(0);
            }
            code
        }
    }
}

pub(super) fn find_overlay(program: &Program, key: Text, handle: Out<u64>) -> OverlayError {
    let Some(key) = key.get().filter(|_| handle.is_wanted()) else { return OverlayError::INVALID_PARAMETER };
    match with_key(program, key) {
        Ok(id) => {
            handle.write(handles::overlay(id));
            OverlayError::NONE
        }
        Err(code) => {
            handle.write(0);
            code
        }
    }
}

pub(super) fn create_overlay(program: &Program, key: Text, name: Text, handle: Out<u64>) -> OverlayError {
    create(program, &key, &name, handle, |key, name| Ok(Looks::new(key, name, OverlayPurpose::World)))
}

pub(super) fn create_subview_overlay(program: &Program, parent: u64, key: Text, name: Text, handle: Out<u64>) -> OverlayError {
    let parent = match find(program, parent) {
        Ok(parent) => parent.id(),
        Err(code) => {
            handle.write(0);
            return code;
        }
    };
    create(program, &key, &name, handle, |key, name| {
        let mut looks = Looks::new(key, name, OverlayPurpose::World);
        looks.place = Place::Part { parent, position: [0.0; 2] };
        Ok(looks)
    })
}

/// Pages of the dashboard have an icon, which is an overlay of its own.
pub(super) fn create_dashboard_overlay(program: &Program, key: Text, name: Text, page: Out<u64>, icon: Out<u64>) -> OverlayError {
    const ENDING: &str = ".thumbnail";
    icon.write(0);
    let mut made = None;
    let code = create(program, &key, &name, page, |key, name| {
        let mut looks = Looks::new(key, name, OverlayPurpose::DashboardPage);
        looks.place = Place::DashboardTab;
        made = Some((key.to_owned(), name.to_owned()));
        Ok(looks)
    });
    let Some((key, name)) = made.filter(|_| code == OverlayError::NONE) else { return code };
    let Some(id) = page.read().and_then(handles::overlay_id) else { return OverlayError::REQUEST_FAILED };
    // A long key loses its end rather than the icon.
    let mut end = key.len().min(LONGEST - 1 - ENDING.len());
    while !key.is_char_boundary(end) {
        end -= 1;
    }
    let mut looks = Looks::new(&format!("{}{ENDING}", &key[..end]), &name, OverlayPurpose::DashboardIcon { page: id });
    looks.place = Place::DashboardThumb;
    match make(program, looks) {
        Ok(own) => {
            icon.write(handles::overlay(own.id()));
            OverlayError::NONE
        }
        Err(code) => {
            remove(program, id);
            page.write(0);
            code
        }
    }
}

pub(super) fn destroy_overlay(program: &Program, handle: u64) -> OverlayError {
    let own = match find(program, handle) {
        Ok(own) => own,
        Err(code) => return code,
    };
    if matches!(own.looks().purpose, OverlayPurpose::DashboardIcon { .. }) {
        return OverlayError::THUMBNAIL_CANT_BE_DESTROYED;
    }
    let id = own.id();
    drop(own);
    for other in program.states.overlay.all_own() {
        let looks = other.looks();
        if matches!(looks.purpose, OverlayPurpose::DashboardIcon { page } if page == id) {
            remove(program, other.id());
        }
    }
    remove(program, id);
    for other in program.states.overlay.all_own() {
        let was_on_it = other.with_looks(|looks| {
            if looks.cursor == id {
                looks.cursor = 0;
            }
            let on = looks.on.take_if(|(on, _)| *on == id).is_some();
            on || matches!(looks.place, Place::Part { parent, .. } if parent == id)
        });
        if was_on_it {
            if let Err(code) = apply(program, &other) {
                tracing::warn!(overlay = other.id(), code = code.0, "an overlay stays although the one it was on is gone");
            }
        }
    }
    OverlayError::NONE
}
