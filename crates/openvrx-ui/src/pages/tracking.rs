//! Tracking: the tracker on the headset, the filters of every device
//! (applied live) with what they do to it, and benchmarks.

use egui::Ui;
use openvrx_brand::icons;
use openvrx_brand::widgets::{self, Btn};
use openvrx_tracking::filters::FilterTarget;
use openvrx_tracking::TrackingConfig;

use super::{runtime_required, two_columns, PageCtx};

mod bench;
mod filter;
pub mod headset;
mod live;
pub(crate) mod targets;

/// Tracking page state.
#[derive(Default)]
pub struct State {
    /// Whose filter is shown.
    pub target: FilterTarget,
    /// The filter's raw numbers are unfolded.
    pub advanced: bool,
    live: live::Live,
    /// The tracker on the headset.
    pub headset: headset::HeadsetTracker,
}

pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(config) = ctx.config() else { return };
    let defaults = TrackingConfig::default();
    let reset = ui.add_enabled(config.tracking != defaults, Btn::ghost("Reset to defaults").icon(icons::ARROW_COUNTER_CLOCKWISE));
    if reset.on_hover_text("Turns every tracking filter off, also those of single devices").clicked() {
        let mut c = config;
        c.tracking = defaults;
        ctx.set_config(c);
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    ctx.state.tracking.headset.poll(ctx.backend, ctx.model.connected(), ctx.now);
    if runtime_required(ui, ctx, "tracking") {
        return;
    }
    headset::card(ui, ctx);
    ui.add_space(8.0);
    let Some(mut config) = ctx.config() else {
        let why = ctx.model.config_error.as_deref().unwrap_or("Waiting for the runtime…");
        widgets::card(ui, |ui| widgets::empty_state(ui, icons::SLIDERS, "Settings unavailable", why));
        return;
    };
    let before = config.clone();
    let list = targets::list(ctx.model, &config.tracking.filters);
    // The device that was shown may be gone, and its settings with it.
    if !list.iter().any(|entry| entry.target == ctx.state.tracking.target) {
        ctx.state.tracking.target = FilterTarget::All;
    }
    two_columns(
        ui,
        0.58,
        &mut (&mut *ctx, &mut config),
        |ui, (ctx, config)| filter::card(ui, ctx, &mut config.tracking.filters, &list),
        |ui, (ctx, _)| {
            live::card(ui, ctx, &list);
            bench::card(ui, ctx);
        },
    );
    if config != before {
        ctx.set_config(config);
    }
}

#[cfg(test)]
mod tests;
