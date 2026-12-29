//! What the user allows each program.

use openvrx_config::RuntimeConfig;
use openvrx_core::camera::StreamRequest;
use openvrx_ipc::server::ClientIdentity;
use openvrx_ipc::session::AppLimits;
use openvrx_ipc::shared::{SharedLimits, LIMIT_MOTION_SMOOTHING};

use super::{Host, Inner, SessionManager};
use crate::lock;

/// The limits for a program from the settings.
pub fn limits_for(config: &RuntimeConfig, app_key: &str) -> AppLimits {
    let effective = config.effective_for(app_key);
    AppLimits {
        render_scale: effective.render_scale,
        world_scale: effective.world_scale,
        field_of_view: effective.field_of_view,
        frame_rate_cap: effective.frame_rate_cap,
        motion_smoothing: effective.motion_smoothing,
        smoothing_half_rate: effective.motion_smoothing_half_rate,
        asynchronous_reprojection: effective.asynchronous_reprojection,
        fixed_foveated: effective.fixed_foveated,
    }
}

/// The limits for a program, whatever it calls itself.
pub(super) fn limits_by_any_key(host: &dyn Host, config: &RuntimeConfig, app_key: &str) -> AppLimits {
    limits_for(config, host.settings_key(app_key).as_deref().unwrap_or(app_key))
}

pub(super) fn shared_limits(limits: &AppLimits, generation: u32) -> SharedLimits {
    SharedLimits {
        generation,
        render_scale: limits.render_scale,
        world_scale: limits.world_scale,
        field_of_view: limits.field_of_view,
        frame_rate_cap: limits.frame_rate_cap,
        flags: u32::from(limits.motion_smoothing) * LIMIT_MOTION_SMOOTHING
            | u32::from(limits.asynchronous_reprojection) << 1
            | u32::from(limits.motion_smoothing && limits.smoothing_half_rate) << 2,
        fixed_foveated: limits.fixed_foveated,
    }
}

/// Let the headset's camera be used as the settings say.
pub(super) fn allow_camera(runtime: &openvrx_core::runtime::Runtime, config: &RuntimeConfig) {
    let camera = &config.camera;
    let request = StreamRequest { frame_rate: camera.frame_rate, auto_exposure: camera.auto_exposure };
    runtime.registry().camera().set_allowed(camera.enabled, request);
}

impl SessionManager {
    /// Apply the settings, also to programs that are running.
    pub fn set_config(&self, config: &RuntimeConfig) {
        let changed = {
            let mut inner = lock(&self.inner);
            inner.config = config.clone();
            if !config.games.close_running {
                super::closing::leave_all_alone(&mut inner);
            }
            renew_limits(&*self.host, &inner)
        };
        allow_camera(&self.runtime, config);
        self.apply_limits(changed);
        if let Some(compositor) = self.compositor() {
            compositor.configure(config);
        }
    }

    /// Look again under which keys the limits of the running programs are
    /// kept: the host knows more applications now.
    pub fn renew_limits(&self) {
        let changed = renew_limits(&*self.host, &lock(&self.inner));
        self.apply_limits(changed);
    }

    /// The limits a session of the client has or would have.
    pub(super) fn limits_of(&self, client: &ClientIdentity) -> AppLimits {
        let inner = lock(&self.inner);
        let given = client.pid.and_then(|pid| inner.identified.get(&pid));
        limits_by_any_key(&*self.host, &inner.config, given.unwrap_or(&client.app_key))
    }

    /// Pass on what [`renew_limits`] returned.
    pub(super) fn apply_limits(&self, changed: Vec<(u32, AppLimits)>) {
        if let Some(compositor) = self.compositor() {
            for (id, limits) in changed {
                compositor.set_limits(id, limits);
            }
        }
    }
}

/// Write down the limits of every program that has others now.  Returns
/// those, for the compositor.
pub(super) fn renew_limits(host: &dyn Host, inner: &Inner) -> Vec<(u32, AppLimits)> {
    let mut changed = Vec::new();
    for (id, session) in &inner.sessions {
        let limits = limits_by_any_key(host, &inner.config, &session.request.app_key);
        let old = session.block.limits.load();
        let new = shared_limits(&limits, old.generation);
        if new != old {
            session.block.limits.store(SharedLimits { generation: old.generation.wrapping_add(1), ..new });
            tracing::info!(session = id, app = session.request.app_key, ?limits, "the limits changed");
            changed.push((*id, limits));
        }
    }
    changed
}
