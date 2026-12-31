//! What programs ask of the compositor besides their frames: fades,
//! surroundings, skies and a look at the finished picture.

use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::{AppErrorCode, AppKind, AppResponse, Sky};

use super::sessions::no_swapchain;
use super::{are_numbers, refuse, Answer, ApiError, SessionManager};
use crate::lock;
use crate::process::ClientProcess;

/// Longest time a fade may take, in seconds.
const LONGEST_FADE_S: f32 = 600.0;

fn check_time(seconds: f32) -> Result<(), ApiError> {
    if (0.0..=LONGEST_FADE_S).contains(&seconds) {
        return Ok(());
    }
    Err(refuse(AppErrorCode::Invalid, format!("a fade can't take {seconds} seconds")))
}

impl SessionManager {
    /// The session of the client, if it draws the world.
    fn scene_session_of(&self, client: &ClientIdentity) -> Result<u32, ApiError> {
        let session = self.session_of(client)?;
        let kind = lock(&self.inner).sessions.get(&session).map(|s| s.request.kind);
        if kind != Some(AppKind::Scene) {
            return Err(refuse(AppErrorCode::NotAllowed, "only a program that draws the world may do that"));
        }
        Ok(session)
    }

    pub(super) fn set_fade(&self, client: &ClientIdentity, color: [f32; 4], seconds: f32) -> Answer {
        let session = self.session_of(client)?;
        check_time(seconds)?;
        if !are_numbers(&color) {
            return Err(refuse(AppErrorCode::Invalid, format!("there is no colour {color:?}")));
        }
        self.drawing_compositor()?.set_fade(session, color.map(|c| c.clamp(0.0, 1.0)), seconds);
        Ok(AppResponse::Done)
    }

    pub(super) fn show_surroundings(&self, client: &ClientIdentity, visible: bool, seconds: f32) -> Answer {
        let session = self.scene_session_of(client)?;
        check_time(seconds)?;
        self.drawing_compositor()?.show_surroundings(session, visible, seconds);
        Ok(AppResponse::Done)
    }

    pub(super) fn set_sky(&self, client: &ClientIdentity, sky: Option<Sky>) -> Answer {
        let session = self.scene_session_of(client)?;
        if let Some(sky) = &sky {
            if sky.images.len() != sky.layout.images() {
                let (has, needs) = (sky.images.len(), sky.layout.images());
                return Err(refuse(AppErrorCode::Invalid, format!("a sky of {has} images instead of {needs}")));
            }
            let inner = lock(&self.inner);
            let swapchains = inner.sessions.get(&session).map(|s| &s.swapchains);
            if let Some(image) = sky.images.iter().find(|i| !swapchains.is_some_and(|s| s.contains_key(&i.swapchain))) {
                return Err(no_swapchain(image.swapchain));
            }
        }
        self.drawing_compositor()?.set_sky(session, sky)?;
        Ok(AppResponse::Done)
    }

    pub(super) fn open_mirror(&self, client: &ClientIdentity, eye: u32) -> Answer {
        if eye > 1 {
            return Err(refuse(AppErrorCode::Invalid, format!("there is no eye {eye}")));
        }
        let mirror = self.drawing_compositor()?.open_mirror(eye)?;
        lock(&self.inner).mirrors.insert(client.connection);
        let process = ClientProcess::open(client.pid.unwrap_or_else(std::process::id));
        let image = process.pass(mirror.handle).map_err(|error| refuse(AppErrorCode::Internal, format!("cannot give the program the mirror: {error}")))?;
        Ok(AppResponse::Mirror { image, texture_format: mirror.texture_format, size: mirror.size })
    }
}
