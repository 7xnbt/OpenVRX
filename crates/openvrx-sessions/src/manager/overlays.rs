//! Overlays: who owns them, what they look like, and what the dashboard gets
//! to know about them.

use openvrx_compositor::api::{OverlayImage, OverlayLayer, OverlaySetup};
use openvrx_ipc::events;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{
    AppErrorCode, AppResponse, DashboardPage, OverlayAnchor, OverlayDetail, OverlayInput, OverlayPurpose, OverlayState, PageOptions,
};
use openvrx_ipc::shared::{AppEvent, MAX_DEVICES};

use super::sessions::no_swapchain;
use super::{are_numbers, refuse, Answer, ApiError, Inner, SessionManager};
use crate::lock;

/// Overlays there can be at once, as in SteamVR.
const MAX_OVERLAYS: usize = 128;
/// Longest key and name of an overlay with its end, as in SteamVR.
const MAX_OVERLAY_TEXT: usize = 128;

pub(super) struct Overlay {
    pub(super) session: u32,
    key: String,
    pub(super) name: String,
    pub(super) purpose: OverlayPurpose,
    /// What its program wants.
    wanted: OverlayState,
    /// Where the dashboard put it, for its pages and their icons.
    placed: Option<OverlayState>,
    mouse_scale: [f32; 2],
    pub(super) input: OverlayInput,
    options: PageOptions,
    /// Size of its picture in pixels, 0 while it has none.
    image_size: [u32; 2],
}

impl Overlay {
    fn in_dashboard(&self) -> bool {
        matches!(self.purpose, OverlayPurpose::DashboardPage | OverlayPurpose::DashboardIcon { .. })
    }

    /// How it is drawn.  A program decides what its page looks like, the
    /// dashboard where and when it is shown.
    pub(super) fn effective(&self, dashboard_open: bool) -> OverlayState {
        if !self.in_dashboard() {
            let visible = self.wanted.visible && !(dashboard_open && self.wanted.hidden_by_dashboard);
            return OverlayState { visible, ..self.wanted.clone() };
        }
        let Some(placed) = &self.placed else {
            return OverlayState { visible: false, ..self.wanted.clone() };
        };
        let mut color = self.wanted.color;
        for (c, p) in color.iter_mut().zip(placed.color) {
            *c *= p;
        }
        OverlayState {
            visible: placed.visible,
            anchor: placed.anchor,
            width_m: placed.width_m,
            curvature: placed.curvature,
            pre_curve_pitch: placed.pre_curve_pitch,
            sort_order: placed.sort_order,
            color,
            bounds: self.wanted.bounds,
            texel_aspect: self.wanted.texel_aspect,
            stereo: self.wanted.stereo,
            premultiplied: self.wanted.premultiplied,
            ignore_alpha: self.wanted.ignore_alpha,
            hidden_by_dashboard: false,
        }
    }

    /// The pointer may be used on it in the world.
    fn is_target(&self, dashboard_open: bool) -> bool {
        self.purpose == OverlayPurpose::World && self.input.mouse && self.effective(dashboard_open).visible
    }

    fn describe(&self, id: u32, dashboard_open: bool) -> OverlayDetail {
        OverlayDetail {
            overlay: id,
            session: self.session,
            key: self.key.clone(),
            name: self.name.clone(),
            purpose: self.purpose,
            state: self.effective(dashboard_open),
            image_size: self.image_size,
            input: self.input,
            mouse_scale: self.mouse_scale,
        }
    }
}

/// Check an appearance a program sent.
fn check(state: &OverlayState) -> Result<(), ApiError> {
    let transform = match &state.anchor {
        OverlayAnchor::Room { transform, .. } => transform,
        OverlayAnchor::Device { index, transform } => {
            if *index as usize >= MAX_DEVICES {
                return Err(refuse(AppErrorCode::Invalid, format!("there is no device {index}")));
            }
            transform
        }
    };
    let numbers = transform.iter().flatten().chain(&state.color).chain(&state.bounds).chain([
        &state.width_m,
        &state.curvature,
        &state.pre_curve_pitch,
        &state.texel_aspect,
    ]);
    if !are_numbers(numbers) {
        return Err(refuse(AppErrorCode::Invalid, "an overlay's appearance contains something that isn't a number"));
    }
    if state.width_m <= 0.0 || state.texel_aspect <= 0.0 {
        return Err(refuse(AppErrorCode::Invalid, format!("an overlay can't be {} m wide", state.width_m)));
    }
    Ok(())
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if name.len() >= MAX_OVERLAY_TEXT {
        return Err(refuse(AppErrorCode::Invalid, "the name of an overlay may not be longer than 127 bytes"));
    }
    Ok(())
}

/// Upper and lower case are the same in a key, as in SteamVR.
fn is_key(overlay: &Overlay, key: &str) -> bool {
    overlay.key.eq_ignore_ascii_case(key)
}

fn no_overlay(overlay: u32) -> ApiError {
    refuse(AppErrorCode::NotFound, format!("the program has no overlay {overlay}"))
}

impl SessionManager {
    pub(super) fn announce_overlay(&self, kind: u32, session: u32, overlay: u32) {
        self.publisher.announce(AppEvent { kind, device: u32::MAX, session, overlay, ..Default::default() });
    }

    /// Whether there was an overlay with this number, and is none any more.
    pub(super) fn is_gone(&self, overlay: u32) -> bool {
        let inner = lock(&self.inner);
        (1..=inner.last_overlay).contains(&overlay) && !inner.overlays.contains_key(&overlay)
    }

    /// The session of the client, if the overlay belongs to it.
    pub(super) fn own_overlay(&self, client: &ClientIdentity, overlay: u32) -> Result<u32, ApiError> {
        let session = self.session_of(client)?;
        match lock(&self.inner).overlays.get(&overlay) {
            Some(o) if o.session == session => Ok(session),
            _ => Err(no_overlay(overlay)),
        }
    }

    /// Tell the compositor what overlays look like now.
    pub(super) fn apply_overlays(&self, changed: Vec<(u32, OverlayState)>) {
        if changed.is_empty() {
            return;
        }
        if let Some(compositor) = self.compositor() {
            for (id, state) in changed {
                compositor.set_overlay(id, state);
            }
        }
    }

    pub(super) fn create_overlay(&self, client: &ClientIdentity, key: String, name: String, purpose: OverlayPurpose) -> Answer {
        let session = self.session_of(client)?;
        let compositor = self.drawing_compositor()?;
        if key.is_empty() || key.len() >= MAX_OVERLAY_TEXT {
            return Err(refuse(AppErrorCode::Invalid, "an overlay needs a key, which may not be longer than 127 bytes"));
        }
        check_name(&name)?;
        if purpose == OverlayPurpose::Dashboard {
            self.only_ours(client)?;
        }
        let layer = if purpose == OverlayPurpose::World { OverlayLayer::Application } else { OverlayLayer::Dashboard };
        let (id, in_dashboard) = {
            let mut inner = lock(&self.inner);
            if inner.overlays.values().any(|o| is_key(o, &key)) {
                return Err(refuse(AppErrorCode::AlreadyExists, format!("there already is an overlay {key}")));
            }
            if inner.overlays.len() >= MAX_OVERLAYS {
                return Err(refuse(AppErrorCode::Invalid, format!("there already are {MAX_OVERLAYS} overlays")));
            }
            if let OverlayPurpose::DashboardIcon { page } = purpose {
                let fits = inner.overlays.get(&page).is_some_and(|p| p.session == session && p.purpose == OverlayPurpose::DashboardPage);
                if !fits {
                    return Err(refuse(AppErrorCode::NotFound, format!("the program has no page {page}")));
                }
            }
            inner.last_overlay += 1;
            let id = inner.last_overlay;
            let overlay = Overlay {
                session,
                key: key.clone(),
                name: name.clone(),
                purpose,
                wanted: OverlayState::default(),
                placed: None,
                mouse_scale: [1.0; 2],
                input: OverlayInput::default(),
                options: PageOptions::default(),
                image_size: [0; 2],
            };
            let in_dashboard = overlay.in_dashboard();
            inner.overlays.insert(id, overlay);
            (id, in_dashboard)
        };
        compositor.create_overlay(OverlaySetup { id, session, key, name, layer });
        self.announce_overlay(events::OVERLAY_CREATED, 0, id);
        if in_dashboard {
            self.announce_overlay(events::DASHBOARD_PAGES_CHANGED, 0, id);
        }
        Ok(AppResponse::Overlay { overlay: id })
    }

    pub(super) fn destroy_overlay(&self, client: &ClientIdentity, overlay: u32) -> Answer {
        self.own_overlay(client, overlay)?;
        let removed = self.remove_overlays(&mut lock(&self.inner), |id, _| *id == overlay);
        self.forget_overlays(&removed);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_overlay(&self, client: &ClientIdentity, overlay: u32, state: OverlayState) -> Answer {
        check(&state)?;
        let session = self.session_of(client)?;
        self.drawing_compositor()?;
        let changed = {
            let mut guard = lock(&self.inner);
            let inner = &mut *guard;
            let trusted = inner.sessions.get(&session).is_some_and(|s| s.trusted);
            let record = inner.overlays.get_mut(&overlay).ok_or_else(|| no_overlay(overlay))?;
            let (before, was_target) = (record.effective(inner.dashboard_open), record.is_target(inner.dashboard_open));
            let shape = record.wanted.aspect(record.image_size);
            if record.session == session {
                record.wanted = state;
            } else if trusted && record.in_dashboard() {
                record.placed = Some(state);
            } else {
                return Err(no_overlay(overlay));
            }
            if record.in_dashboard() && record.wanted.aspect(record.image_size) != shape {
                self.announce_overlay(events::DASHBOARD_PAGES_CHANGED, 0, overlay);
            }
            let after = record.effective(inner.dashboard_open);
            if before == after {
                return Ok(AppResponse::Done);
            }
            if before.visible != after.visible {
                self.announce_overlay(if after.visible { events::OVERLAY_SHOWN } else { events::OVERLAY_HIDDEN }, record.session, overlay);
            }
            inner.targets_changed |= was_target || record.is_target(inner.dashboard_open);
            after
        };
        self.apply_overlays(vec![(overlay, changed)]);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_overlay_image(&self, client: &ClientIdentity, overlay: u32, image: OverlayImage) -> Answer {
        let session = self.own_overlay(client, overlay)?;
        let size = {
            let inner = lock(&self.inner);
            let size = inner.sessions.get(&session).and_then(|s| s.swapchains.get(&image.swapchain)).copied();
            size.ok_or_else(|| no_swapchain(image.swapchain))?
        };
        self.drawing_compositor()?.set_overlay_image(overlay, image)?;
        self.change_overlay(overlay, |o| o.image_size = size);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_overlay_mouse_scale(&self, client: &ClientIdentity, overlay: u32, scale: [f32; 2]) -> Answer {
        self.own_overlay(client, overlay)?;
        if !scale.iter().all(|s| s.is_finite() && *s > 0.0) {
            return Err(refuse(AppErrorCode::Invalid, format!("a mouse scale of {scale:?}")));
        }
        self.change_overlay(overlay, |o| o.mouse_scale = scale);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_overlay_input(&self, client: &ClientIdentity, overlay: u32, input: OverlayInput) -> Answer {
        self.own_overlay(client, overlay)?;
        self.change_overlay(overlay, |o| o.input = input);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_page_options(&self, client: &ClientIdentity, overlay: u32, options: PageOptions) -> Answer {
        self.own_overlay(client, overlay)?;
        self.change_overlay(overlay, |o| o.options = options);
        Ok(AppResponse::Done)
    }

    pub(super) fn rename_overlay(&self, client: &ClientIdentity, overlay: u32, name: String) -> Answer {
        self.own_overlay(client, overlay)?;
        check_name(&name)?;
        self.change_overlay(overlay, |o| o.name = name);
        self.announce_overlay(events::OVERLAY_NAME_CHANGED, 0, overlay);
        Ok(AppResponse::Done)
    }

    /// Change something about an overlay that the dashboard reads, and have
    /// it look again if it is any different.
    fn change_overlay(&self, overlay: u32, change: impl FnOnce(&mut Overlay)) {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let Some(record) = inner.overlays.get_mut(&overlay) else { return };
        let seen = |o: &Overlay| (o.describe(overlay, inner.dashboard_open), o.options, o.is_target(inner.dashboard_open));
        let before = seen(record);
        change(record);
        let after = seen(record);
        if before == after {
            return;
        }
        if record.in_dashboard() {
            self.announce_overlay(events::DASHBOARD_PAGES_CHANGED, 0, overlay);
        }
        inner.targets_changed |= before.2 || after.2;
    }

    /// Take overlays off the list, along with the icons of pages among them.
    pub(super) fn remove_overlays(&self, inner: &mut Inner, which: impl Fn(&u32, &Overlay) -> bool) -> Vec<(u32, bool)> {
        let chosen: Vec<u32> = inner.overlays.iter().filter(|(id, o)| which(id, o)).map(|(id, _)| *id).collect();
        // An icon without its page is of no use to anybody.
        let with_icons: Vec<u32> = inner
            .overlays
            .iter()
            .filter(|(id, o)| chosen.contains(id) || matches!(o.purpose, OverlayPurpose::DashboardIcon { page } if chosen.contains(&page)))
            .map(|(id, _)| *id)
            .collect();
        if inner.keyboard.as_ref().and_then(|k| k.request.overlay).is_some_and(|o| with_icons.contains(&o)) {
            self.end_keyboard(inner, false);
        }
        let mut removed = Vec::new();
        for id in with_icons {
            if let Some(overlay) = inner.overlays.remove(&id) {
                inner.targets_changed |= overlay.is_target(inner.dashboard_open);
                removed.push((id, overlay.in_dashboard()));
            }
        }
        removed
    }

    /// Tell everybody else that overlays are gone.
    pub(super) fn forget_overlays(&self, removed: &[(u32, bool)]) {
        let compositor = self.compositor();
        for (id, in_dashboard) in removed {
            if let Some(compositor) = &compositor {
                compositor.destroy_overlay(*id);
            }
            self.announce_overlay(events::OVERLAY_DESTROYED, 0, *id);
            if *in_dashboard {
                self.announce_overlay(events::DASHBOARD_PAGES_CHANGED, 0, *id);
            }
        }
    }

    pub(super) fn find_overlay(&self, key: &str) -> Answer {
        let inner = lock(&self.inner);
        let found = inner.overlays.iter().find(|(_, o)| is_key(o, key)).map(|(id, _)| *id);
        found.map(|overlay| AppResponse::Overlay { overlay }).ok_or_else(|| refuse(AppErrorCode::NotFound, format!("there is no overlay {key}")))
    }

    pub(super) fn describe_overlay(&self, overlay: u32) -> Answer {
        let inner = lock(&self.inner);
        let record = inner.overlays.get(&overlay).ok_or_else(|| refuse(AppErrorCode::NotFound, format!("there is no overlay {overlay}")))?;
        Ok(AppResponse::OverlayDetail(record.describe(overlay, inner.dashboard_open)))
    }

    pub(super) fn pointer_targets(&self) -> Vec<OverlayDetail> {
        let inner = lock(&self.inner);
        let open = inner.dashboard_open;
        let mut targets: Vec<_> = inner.overlays.iter().filter(|(_, o)| o.is_target(open)).map(|(id, o)| o.describe(*id, open)).collect();
        targets.sort_by_key(|o| (o.state.sort_order, o.overlay));
        targets
    }

    pub(super) fn dashboard_pages(&self) -> Vec<DashboardPage> {
        let inner = lock(&self.inner);
        let icon_of = |page: u32| {
            let icon = inner.overlays.iter().find(|(_, o)| o.image_size != [0; 2] && o.purpose == OverlayPurpose::DashboardIcon { page });
            icon.map(|(id, _)| *id)
        };
        inner
            .overlays
            .iter()
            .filter(|(_, o)| o.purpose == OverlayPurpose::DashboardPage)
            .map(|(id, o)| DashboardPage {
                overlay: *id,
                icon: icon_of(*id),
                key: o.key.clone(),
                name: o.name.clone(),
                session: o.session,
                mouse_scale: o.mouse_scale,
                aspect: o.wanted.aspect(o.image_size),
                input: o.input,
                options: o.options,
            })
            .collect()
    }

    pub(super) fn send_overlay_event(&self, client: &ClientIdentity, overlay: u32, kind: u32, data: [u32; 8]) -> Answer {
        self.only_ours(client)?;
        let session = lock(&self.inner).overlays.get(&overlay).ok_or_else(|| no_overlay(overlay))?.session;
        self.publisher.announce(AppEvent { kind, device: u32::MAX, session, overlay, data, ..Default::default() });
        Ok(AppResponse::Done)
    }
}
