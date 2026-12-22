//! Starts what draws: the compositor, which puts the pictures of all programs
//! together and shows them in the headset.

use std::sync::Arc;

use openvrx_assets::library::AssetLibrary;
use openvrx_assets::source::installed_art;
use openvrx_compositor::api::CompositorApi;
use openvrx_compositor::gpu::{self, AdapterChoice};
use openvrx_compositor::renderer::{self, RendererOptions, StartError};
use openvrx_ipc::shared::{mirror_block_name, MirrorBlock, SharedBlock};
use openvrx_sessions::SessionManager;

/// What the user is told while the processor draws.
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
            let compositor = start(AdapterChoice::Software).map_err(|e| format!("Nothing can be drawn: {e}."))?;
            (compositor, Some(NO_CARD.to_owned()))
        }
        Err(error) => return Err(format!("Nothing can be drawn: {error}.")),
    };
    sessions.set_compositor(Some(compositor));
    Ok(problem)
}
