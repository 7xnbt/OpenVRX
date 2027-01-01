//! Starts what draws: the compositor, which puts the pictures of all programs
//! together and shows them in the headset.  It draws with Direct3D on Windows
//! and with Vulkan on Linux.

use std::sync::Arc;

use openvrx_assets::library::AssetLibrary;
use openvrx_assets::source::installed_art;
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::{self, AdapterChoice};
use openvrx_compositor::renderer::{self, RendererOptions, StartError};
use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, SharedBlock};
use openvrx_sessions::SessionManager;

/// How what the user is told begins while the processor draws.
pub const NO_CARD: &str = "No graphics card can be used, so the processor draws, which is too slow for most games.";

/// The compositor draws on a graphics card.  It moves to one by itself when
/// that can be used only later, such as after its driver was updated.
pub fn draws_on_a_card(sessions: &SessionManager) -> bool {
    let adapter = sessions.compositor().and_then(|compositor| compositor.adapter_luid());
    adapter.is_some_and(|luid| gpu::cards().is_ok_and(|cards| cards.iter().any(|card| card.luid == luid)))
}

/// Start it and let the sessions use it.  Takes about a second.
///
/// `Ok` can come with something the user should know.
pub fn start(sessions: &SessionManager) -> Result<Option<String>, String> {
    #[cfg(target_os = "linux")]
    for line in surroundings() {
        tracing::info!("{line}");
    }
    // Programs find the copy of the headset's picture through it.  They get
    // along without.
    let mirror = match SharedBlock::<MirrorBlock>::create_or_take_over(&mirror_block_name()) {
        Ok(block) => {
            block.publish();
            Some(Arc::new(block))
        }
        Err(error) => {
            tracing::warn!(%error, "programs can't copy the picture of the headset");
            None
        }
    };
    let art = Arc::new(AssetLibrary::new(installed_art(&openvrx_core::logging::runtime_dir(), None)));
    let start = |adapter| -> Result<Arc<dyn CompositorApi>, StartError> {
        let options = RendererOptions { adapter, assets: Some(Arc::clone(&art)), ..Default::default() };
        renderer::start(sessions.compositor_services(mirror.clone()), options)
    };
    // A laptop's graphics card rather than the processor's graphics.  The
    // compositor moves to the card the headset is connected to once it knows.
    let (compositor, problem) = match start(AdapterChoice::Fastest) {
        Ok(compositor) => (compositor, None),
        Err(StartError::Device(error)) => {
            tracing::warn!(%error, "no graphics card can be used");
            let compositor = start(AdapterChoice::Software).map_err(|software| nothing_draws(&error.to_string(), &software.to_string()))?;
            (compositor, Some(the_processor_draws(&error.to_string())))
        }
        Err(error) => return Err(format!("Nothing can be drawn: {error}.")),
    };
    sessions.set_compositor(Some(compositor));
    Ok(problem)
}

/// Windows brings what draws without a card, so that says why there is none.
#[cfg(windows)]
fn nothing_draws(_card: &str, software: &str) -> String {
    format!("Nothing can be drawn: {software}.")
}

/// Why there is no card is what helps: Mesa's software renderer isn't on every
/// PC, and isn't what the user is missing.
#[cfg(target_os = "linux")]
fn nothing_draws(card: &str, _software: &str) -> String {
    let why = card.trim_end_matches('.');
    format!("Nothing can be drawn, so the headset gets no picture. OpenVRX needs a graphics card with a driver for Vulkan. {why}.")
}

#[cfg(windows)]
fn the_processor_draws(_card: &str) -> String {
    NO_CARD.to_owned()
}

/// On Linux it can be the driver that lacks something, which the user can
/// change.
#[cfg(target_os = "linux")]
fn the_processor_draws(card: &str) -> String {
    format!("{NO_CARD} {}.", card.trim_end_matches('.'))
}

/// The desktop, the graphics cards with their drivers and the displays, in lines
/// for the log and for reports.
#[cfg(target_os = "linux")]
pub use openvrx_compositor::renderer::trial::surroundings;

/// What the compositor shows where, for a report.
#[cfg(target_os = "linux")]
pub fn shown(status: &openvrx_ipc::status::CompositorStatus) -> Vec<String> {
    let or_none = |text: &str| if text.is_empty() { "none".to_owned() } else { text.to_owned() };
    let mut lines = vec![format!("Drawing with: {}", or_none(&status.adapter)), format!("Showing on: {}", or_none(&status.output))];
    lines.extend(status.problem.as_ref().map(|problem| format!("Problem: {problem}")));
    lines
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// `Daemon::problems` finds it by its beginning when a card is there again.
    #[test]
    fn the_reason_why_no_card_can_be_used_is_told() {
        let told = the_processor_draws("the driver of Test Card lacks VK_KHR_dynamic_rendering. A newer one may have it");
        assert!(told.starts_with(NO_CARD) && told.ends_with("A newer one may have it."), "{told}");
        assert!(nothing_draws("Vulkan isn't installed", "nor this").ends_with("a driver for Vulkan. Vulkan isn't installed."));
    }
}
