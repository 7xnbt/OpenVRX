//! Answering the requests of programs.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use openvrx_compositor::api::{CompositorApi, OverlayImage};
use openvrx_core::components::HapticEvent;
use openvrx_ipc::events;
use openvrx_ipc::protocol::ClientKind;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppKind, AppRequest, AppResponse, DeviceDetail, DisplayDetail, RegisteredApplication};
use openvrx_ipc::setting::changed_event;
use openvrx_ipc::shared::SessionState;

use super::{refuse, sessions, Answer, ApiError, SessionManager};
use crate::lock;
use crate::process::program_of;

impl SessionManager {
    /// Answer a request of a program.
    pub fn handle(&self, client: &ClientIdentity, request: AppRequest) -> AppResponse {
        let what = request_name(&request);
        // Programs ask these again and again until there is something.
        let is_search = matches!(request, AppRequest::FindOverlay { .. } | AppRequest::GetOverlay { .. });
        let placed = overlay_of_dashboard(client, &request);
        match self.answer(client, request) {
            Ok(response) => response,
            Err(error) => {
                if is_search {
                    tracing::trace!(client = client.connection, app = client.app_key, request = what, %error, "nothing was found");
                } else if placed.is_some_and(|overlay| self.is_gone(overlay)) {
                    // Its program may take a page away at any moment, and the
                    // dashboard hears of it a frame later.  Nothing is wrong.
                    tracing::debug!(client = client.connection, app = client.app_key, request = what, %error, "an overlay was gone already");
                } else {
                    tracing::warn!(client = client.connection, app = client.app_key, request = what, %error, "a program's request was refused");
                }
                AppResponse::failed(error.code, error.message)
            }
        }
    }

    fn answer(&self, client: &ClientIdentity, request: AppRequest) -> Answer {
        match request {
            AppRequest::OpenSession(request) => self.open_session(client, request),
            AppRequest::CloseSession => {
                self.session_of(client)?;
                self.close_session(client.connection);
                Ok(AppResponse::Done)
            }
            AppRequest::CreateSwapchain(request) => self.create_swapchain(client, request),
            AppRequest::DestroySwapchain { swapchain } => self.destroy_swapchain(client, swapchain),
            AppRequest::GetDevice { index } => Ok(AppResponse::Device { device: self.device(index) }),
            AppRequest::GetDisplay => Ok(AppResponse::Display { display: self.display() }),
            AppRequest::GetLimits => Ok(AppResponse::Limits(self.limits_of(client))),
            AppRequest::TriggerHaptic { index, component, event } => self.haptic(client, index, component, event),
            AppRequest::DebugRequest { index, request } => self.ask_driver(index, &request),
            AppRequest::GetDrivers => Ok(AppResponse::Drivers { drivers: self.host.drivers()? }),

            AppRequest::SetFade { color, seconds } => self.set_fade(client, color, seconds),
            AppRequest::ShowSurroundings { visible, seconds } => self.show_surroundings(client, visible, seconds),
            AppRequest::SetSky { sky } => self.set_sky(client, sky),
            AppRequest::OpenMirror { eye } => self.open_mirror(client, eye),

            AppRequest::ResetSeatedOrigin => self.reset_seated_origin().map(|()| AppResponse::Done),
            AppRequest::ResetStandingOrigin => self.reset_standing_origin().map(|()| AppResponse::Done),
            AppRequest::GetBoundary => Ok(AppResponse::Boundary { corners: lock(&self.inner).corners.clone() }),
            AppRequest::GetRoom => Ok(AppResponse::Room { room: self.describe_room() }),
            AppRequest::SetRoom { room, keep } => self.change_room(&room, keep),

            AppRequest::CreateOverlay { key, name, purpose } => self.create_overlay(client, key, name, purpose),
            AppRequest::DestroyOverlay { overlay } => self.destroy_overlay(client, overlay),
            AppRequest::RenameOverlay { overlay, name } => self.rename_overlay(client, overlay, name),
            AppRequest::SetOverlay { overlay, state } => self.set_overlay(client, overlay, state),
            AppRequest::SetOverlayImage { overlay, swapchain, image, slice, fence_value, update } => {
                self.set_overlay_image(client, overlay, OverlayImage { swapchain, image, slice, fence_value, update })
            }
            AppRequest::SetOverlayMouseScale { overlay, scale } => self.set_overlay_mouse_scale(client, overlay, scale),
            AppRequest::SetOverlayInput { overlay, input } => self.set_overlay_input(client, overlay, input),
            AppRequest::SetPageOptions { overlay, options } => self.set_page_options(client, overlay, options),
            AppRequest::FindOverlay { key } => self.find_overlay(&key),
            AppRequest::GetOverlay { overlay } => self.describe_overlay(overlay),
            AppRequest::GetPointerTargets => {
                self.only_ours(client)?;
                Ok(AppResponse::PointerTargets { overlays: self.pointer_targets() })
            }
            AppRequest::SendOverlayEvent { overlay, kind, data } => self.send_overlay_event(client, overlay, kind, data),

            AppRequest::GetDashboardPages => Ok(AppResponse::DashboardPages { pages: self.dashboard_pages() }),
            AppRequest::ShowDashboard { visible, page } => {
                self.show_dashboard(visible).map_err(|reason| refuse(AppErrorCode::NotFound, reason))?;
                if let (true, Some(page)) = (visible, page) {
                    self.announce_overlay(events::DASHBOARD_REQUESTED, 0, page);
                }
                Ok(AppResponse::Done)
            }
            AppRequest::CaptureInput { captured } => {
                self.only_ours(client)?;
                lock(&self.inner).input_captured = captured;
                self.update_states();
                Ok(AppResponse::Done)
            }
            AppRequest::TakeInputs { taken } => self.take_inputs(client, &taken),
            AppRequest::ShowKeyboard(request) => self.show_keyboard(client, request),
            AppRequest::PlaceKeyboard { transform } => self.place_keyboard(client, transform),
            AppRequest::HideKeyboard => self.hide_keyboard(client),
            AppRequest::GetKeyboardText => self.keyboard_text(client),
            AppRequest::GetKeyboard => {
                self.only_ours(client)?;
                Ok(AppResponse::Keyboard { keyboard: self.open_keyboard() })
            }
            AppRequest::TypeOnKeyboard { typed, text } => self.type_on_keyboard(client, &typed, &text),
            AppRequest::CloseKeyboard { done } => self.close_keyboard(client, done),
            AppRequest::Notify { text, overlay, lasting, user_value } => self.notify(client, text, overlay, lasting, user_value),
            AppRequest::RemoveNotice { notice } => self.remove_notice(client, notice),
            AppRequest::GetNotices => {
                self.only_ours(client)?;
                Ok(AppResponse::Notices { notices: self.notices() })
            }

            AppRequest::GetSetting { section, key } => Ok(AppResponse::Setting { value: self.host.setting(&section, &key)? }),
            AppRequest::SetSetting { section, key, value } => {
                tracing::info!(app = client.app_key, section, key, ?value, "a program changes a setting");
                if self.host.set_setting(&section, &key, value)? {
                    self.settings_changed(&section);
                }
                Ok(AppResponse::Done)
            }
            AppRequest::RemoveSetting { section, key } => {
                tracing::info!(app = client.app_key, section, key, "a program removes a setting");
                if self.host.remove_setting(&section, key.as_deref())? {
                    self.settings_changed(&section);
                }
                Ok(AppResponse::Done)
            }

            AppRequest::GetRegisteredApplications => Ok(AppResponse::RegisteredApplications { applications: self.applications()? }),
            AppRequest::AddManifest { path, temporary } => {
                self.host.add_manifest(Path::new(&path), temporary)?;
                self.applications_changed();
                Ok(AppResponse::Done)
            }
            AppRequest::RemoveManifest { path } => {
                self.host.remove_manifest(Path::new(&path))?;
                self.applications_changed();
                Ok(AppResponse::Done)
            }
            AppRequest::IdentifyApplication { pid, key } => self.identify(pid, &key),
            AppRequest::SetAutoLaunch { key, enabled } => {
                self.host.set_auto_launch(&key, enabled)?;
                self.applications_changed();
                Ok(AppResponse::Done)
            }
            AppRequest::LaunchRegistered { key, instance, overrides, arguments } => {
                tracing::info!(app = client.app_key, key, instance, arguments, "a program starts an application");
                let pid = self.host.launch(&key, instance.as_deref(), &overrides, &arguments)?;
                if let Some(pid) = pid {
                    self.identify(pid, instance.as_deref().unwrap_or(&key))?;
                }
                Ok(AppResponse::Launched { pid })
            }
            AppRequest::QuitAcknowledged { asks_user } => self.quit_acknowledged(client, asks_user),
            AppRequest::GetSceneApplication => Ok(AppResponse::SceneApplication(sessions::scene_application(&lock(&self.inner)))),
        }
    }

    pub(super) fn only_ours(&self, client: &ClientIdentity) -> Result<(), ApiError> {
        if client.kind == ClientKind::Application {
            return Err(refuse(AppErrorCode::NotAllowed, "only OpenVRX's own programs may do that"));
        }
        Ok(())
    }

    pub(super) fn drawing_compositor(&self) -> Result<Arc<dyn CompositorApi>, ApiError> {
        self.compositor().ok_or_else(|| refuse(AppErrorCode::NoCompositor, "the compositor isn't running"))
    }

    /// Tell programs that a setting in a section has changed, whoever did
    /// it.
    pub fn settings_changed(&self, section: &str) {
        self.publisher.announce_kind(changed_event(section));
    }

    /// Tell programs that other applications are registered now.
    pub fn applications_changed(&self) {
        self.publisher.announce_kind(events::APPLICATION_LIST_UPDATED);
    }

    /// The applications that are registered, with the processes of those
    /// that run, and after them the programs that run without being
    /// registered.  Tools look up the name of the game that runs here.
    fn applications(&self) -> Result<Vec<RegisteredApplication>, ApiError> {
        let mut applications = match self.host.applications() {
            Err(error) if error.code == AppErrorCode::NotImplemented => Vec::new(),
            other => other?,
        };
        let mut unregistered: Vec<(String, String, u32)> = Vec::new();
        for session in lock(&self.inner).sessions.values().rev().filter(|session| !session.trusted) {
            let key = &session.request.app_key;
            if let Some(application) = applications.iter_mut().find(|application| application.key == *key) {
                application.pid = Some(session.pid);
            } else if !unregistered.iter().any(|(known, ..)| known == key) {
                unregistered.push((key.clone(), session.request.name.clone(), session.pid));
            }
        }
        applications.extend(unregistered.into_iter().map(|(key, name, pid)| {
            let binary = program_of(pid).unwrap_or_default();
            RegisteredApplication {
                key,
                name,
                working_directory: binary.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned(),
                binary: binary.to_string_lossy().into_owned(),
                pid: Some(pid),
                ..Default::default()
            }
        }));
        Ok(applications)
    }

    fn ask_driver(&self, index: u32, request: &str) -> Answer {
        let entry = self
            .runtime
            .registry()
            .get_by_index(index)
            .ok_or_else(|| refuse(AppErrorCode::NotFound, format!("there is no device {index}")))?;
        let provider = entry.descriptor().provider;
        let answer = self.runtime.providers().iter().filter(|p| p.provider_id() == provider).find_map(|p| p.debug_request(entry.id(), request));
        match answer {
            Some(text) => Ok(AppResponse::Text { text }),
            None => Err(refuse(AppErrorCode::NotFound, format!("the driver of device {index} can't be asked"))),
        }
    }

    fn device(&self, index: u32) -> Option<DeviceDetail> {
        let entry = self.runtime.registry().get_by_index(index)?;
        Some(DeviceDetail {
            index,
            property_generation: entry.property_generation(),
            properties: entry.properties(),
            components: entry.components().describe(),
        })
    }

    fn display(&self) -> Option<DisplayDetail> {
        let entry = self.runtime.registry().get_by_index(0).filter(|e| e.connected())?;
        let geometry = entry.display()?.geometry();
        geometry.validate().ok()?;
        let compositor = self.compositor();
        Some(DisplayDetail {
            index: 0,
            geometry: (*geometry).clone(),
            adapter_luid: compositor.as_ref().and_then(|c| c.adapter_luid()),
            formats: compositor.map(|c| c.shareable_formats()).unwrap_or_default(),
        })
    }

    fn haptic(&self, client: &ClientIdentity, index: u32, component: Option<u32>, event: HapticEvent) -> Answer {
        let usable = |v: f32| v.is_finite() && v >= 0.0;
        if !(usable(event.duration_secs) && usable(event.frequency_hz) && usable(event.amplitude)) {
            return Err(refuse(AppErrorCode::Invalid, format!("an impossible vibration: {event:?}")));
        }
        let (unfocused_scene, haptics) = {
            let inner = lock(&self.inner);
            let session = inner.by_connection.get(&client.connection).and_then(|id| inner.sessions.get(id));
            let unfocused =
                session.is_some_and(|s| s.request.kind == AppKind::Scene && s.block.state.load(Ordering::Acquire) != SessionState::Focused as u32);
            (unfocused, inner.config.controllers.haptics)
        };
        // A game that rumbles on while the user is in the dashboard is no
        // error of the game; nor is one whose user turned vibration off.
        if unfocused_scene || !haptics {
            return Ok(AppResponse::Done);
        }
        let entry = self
            .runtime
            .registry()
            .get_by_index(index)
            .ok_or_else(|| refuse(AppErrorCode::NotFound, format!("there is no device {index}")))?;
        let provider = entry.descriptor().provider;
        let passed_on = self.runtime.providers().iter().any(|p| p.provider_id() == provider && p.trigger_haptic(entry.id(), component, event));
        if passed_on {
            Ok(AppResponse::Done)
        } else {
            Err(refuse(AppErrorCode::NotFound, format!("device {index} cannot vibrate")))
        }
    }
}

/// The overlay that the dashboard shows, hides or passes the pointer on to
/// with a request.
fn overlay_of_dashboard(client: &ClientIdentity, request: &AppRequest) -> Option<u32> {
    match request {
        AppRequest::SetOverlay { overlay, .. } | AppRequest::SendOverlayEvent { overlay, .. } => Some(*overlay),
        _ => None,
    }
    .filter(|_| client.kind != ClientKind::Application)
}

/// What a request is called in the log.
fn request_name(request: &AppRequest) -> &'static str {
    match request {
        AppRequest::OpenSession(_) => "open a session",
        AppRequest::CloseSession => "close its session",
        AppRequest::CreateSwapchain(_) => "create a swapchain",
        AppRequest::DestroySwapchain { .. } => "destroy a swapchain",
        AppRequest::GetDevice { .. } => "describe a device",
        AppRequest::GetDisplay => "describe the display",
        AppRequest::GetLimits => "read its limits",
        AppRequest::TriggerHaptic { .. } => "vibrate",
        AppRequest::DebugRequest { .. } => "ask a driver",
        AppRequest::GetDrivers => "list the drivers",
        AppRequest::SetFade { .. } => "fade the picture",
        AppRequest::ShowSurroundings { .. } => "show the surroundings",
        AppRequest::SetSky { .. } => "change the surroundings",
        AppRequest::OpenMirror { .. } => "see the picture",
        AppRequest::ResetSeatedOrigin => "reset the seated origin",
        AppRequest::ResetStandingOrigin => "reset the standing origin",
        AppRequest::GetBoundary => "read the boundary",
        AppRequest::GetRoom => "read the room",
        AppRequest::SetRoom { .. } => "change the room",
        AppRequest::CreateOverlay { .. } => "create an overlay",
        AppRequest::DestroyOverlay { .. } => "destroy an overlay",
        AppRequest::RenameOverlay { .. } => "rename an overlay",
        AppRequest::SetOverlay { .. } => "change an overlay",
        AppRequest::SetOverlayImage { .. } => "change an overlay's picture",
        AppRequest::SetOverlayMouseScale { .. } => "change an overlay's mouse scale",
        AppRequest::SetOverlayInput { .. } => "change how an overlay is used",
        AppRequest::SetPageOptions { .. } => "change what is around a page",
        AppRequest::FindOverlay { .. } => "find an overlay",
        AppRequest::GetOverlay { .. } => "describe an overlay",
        AppRequest::GetPointerTargets => "list what can be pointed at",
        AppRequest::SendOverlayEvent { .. } => "send an event to an overlay",
        AppRequest::GetDashboardPages => "list the dashboard's pages",
        AppRequest::ShowDashboard { .. } => "show the dashboard",
        AppRequest::CaptureInput { .. } => "capture the controllers",
        AppRequest::TakeInputs { .. } => "take inputs of the controllers",
        AppRequest::ShowKeyboard(_) => "show the keyboard",
        AppRequest::PlaceKeyboard { .. } => "place the keyboard",
        AppRequest::HideKeyboard => "hide the keyboard",
        AppRequest::GetKeyboardText => "read what was typed",
        AppRequest::GetKeyboard => "describe the keyboard",
        AppRequest::TypeOnKeyboard { .. } => "type",
        AppRequest::CloseKeyboard { .. } => "close the keyboard",
        AppRequest::Notify { .. } => "show a notice",
        AppRequest::RemoveNotice { .. } => "remove a notice",
        AppRequest::GetNotices => "list the notices",
        AppRequest::GetSetting { .. } => "read a setting",
        AppRequest::SetSetting { .. } => "change a setting",
        AppRequest::RemoveSetting { .. } => "remove a setting",
        AppRequest::GetRegisteredApplications => "list the applications",
        AppRequest::AddManifest { .. } => "register a manifest",
        AppRequest::RemoveManifest { .. } => "forget a manifest",
        AppRequest::IdentifyApplication { .. } => "identify a program",
        AppRequest::SetAutoLaunch { .. } => "change what starts by itself",
        AppRequest::LaunchRegistered { .. } => "start an application",
        AppRequest::GetSceneApplication => "ask what is running",
        AppRequest::QuitAcknowledged { .. } => "say that it is quitting",
    }
}
