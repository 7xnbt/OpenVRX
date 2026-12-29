//! Tracking: the tracker on the headset, filter tuning (applied live),
//! per-device quality and benchmarks.

use egui::{vec2, Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_core::device::DeviceClass;
use openvrx_tracking::TrackingConfig;

use super::{runtime_required, two_columns, PageCtx};
use crate::backend::Command;
use crate::model::{device_color, display_name};

pub mod headset;

/// Tracking page state.
#[derive(Default)]
pub struct State {
    pub advanced: bool,
    /// The tracker on the headset.
    pub headset: headset::HeadsetTracker,
}

pub fn header(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let Some(config) = ctx.config() else { return };
    let defaults = TrackingConfig::default();
    if ui.add_enabled(config.tracking != defaults, Btn::ghost("Reset to defaults").icon(icons::ARROW_COUNTER_CLOCKWISE)).clicked() {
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
    two_columns(
        ui,
        0.55,
        &mut (&mut *ctx, &mut config),
        |ui, (ctx, config)| {
            filter_card(ui, &mut config.tracking, &mut ctx.state.tracking.advanced);
        },
        |ui, (ctx, _)| {
            quality_card(ui, ctx);
            bench_card(ui, ctx);
        },
    );
    if config != before {
        ctx.set_config(config);
    }
}

fn filter_card(ui: &mut Ui, t: &mut TrackingConfig, advanced: &mut bool) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::SLIDERS_HORIZONTAL, "Filtering", Some("Jitter, outliers and prediction"), |_| {});
        ui.add_space(8.0);
        widgets::setting_row(
            ui,
            "Filter tracking",
            "Your headset, controllers and trackers go through the filters below. Off: they are used exactly as their drivers report them, as in SteamVR.",
            |ui| {
                widgets::toggle(ui, &mut t.driver_devices);
            },
        );
        if !t.driver_devices {
            return;
        }
        widgets::setting_row(
            ui,
            "Smoothing",
            "Removes more jitter at rest, stays responsive in motion.",
            |ui| {
                widgets::toggle(ui, &mut t.smoothing.enabled);
            },
        );
        if t.smoothing.enabled {
            labeled_slider(ui, "Minimum cutoff", "Lower is smoother at rest", &mut t.smoothing.min_cutoff, 0.05..=5.0, " Hz", 2, false);
            labeled_slider(ui, "Speed coefficient", "Higher reacts faster to motion", &mut t.smoothing.beta, 0.0..=0.2, "", 3, false);
        }
        let mut ms = t.driver_lookahead_secs * 1000.0;
        let hint = "Predicts movement this much farther ahead than each game asks for. More hides delay, but overshoots when you stop.";
        if labeled_slider(ui, "Extra prediction", hint, &mut ms, 0.0..=40.0, " ms", 1, false) {
            t.driver_lookahead_secs = (ms / 1000.0).clamp(0.0, 0.1);
        }
        let label = if *advanced { "Hide advanced" } else { "Show advanced" };
        if ui.add(Btn::ghost(label).icon(if *advanced { icons::CARET_DOWN } else { icons::CARET_RIGHT }).small()).clicked() {
            *advanced = !*advanced;
        }
        if *advanced {
            ui.add_space(4.0);
            labeled_slider(
                ui,
                "Process noise",
                "How much the filter expects motion to change",
                &mut t.process_spectral_density,
                0.0001..=10.0,
                "",
                4,
                true,
            );
            labeled_slider(
                ui,
                "Measurement noise",
                "Variance of a single measured position (m²)",
                &mut t.measurement_variance,
                1e-8..=1e-2,
                "",
                8,
                true,
            );
            labeled_slider(
                ui,
                "Max position jump",
                "Larger jumps are rejected as outliers",
                &mut t.gate.max_position_delta,
                0.05..=10.0,
                " m",
                2,
                false,
            );
            let mut deg = t.gate.max_rotation_delta.to_degrees();
            if labeled_slider(ui, "Max rotation jump", "Larger rotations between samples are rejected", &mut deg, 5.0..=180.0, "°", 0, false) {
                t.gate.max_rotation_delta = deg.to_radians();
            }
            labeled_slider(
                ui,
                "Outlier threshold",
                "Mahalanobis distance beyond which samples are dropped",
                &mut t.gate.max_mahalanobis,
                1.0..=50.0,
                "",
                1,
                false,
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn labeled_slider(
    ui: &mut Ui,
    title: &str,
    hint: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
    decimals: usize,
    log: bool,
) -> bool {
    widgets::setting_row(ui, title, hint, |ui| {
        let mut slider = widgets::slider(value, range).suffix(suffix).decimals(decimals);
        if log {
            slider = slider.logarithmic();
        }
        ui.add(slider).changed()
    })
}

fn quality_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::GAUGE, "Live quality", Some("Measured by each device's tracking pipeline"), |_| {});
        ui.add_space(10.0);
        let mut devices: Vec<_> = ctx.model.devices.iter().filter(|d| d.descriptor.class != DeviceClass::TrackingReference).collect();
        devices.sort_by_key(|d| crate::model::device_order(d));
        if devices.is_empty() {
            ui.label(RichText::new("No tracked devices.").color(p.text_dim));
            return;
        }
        // One compact block per device, so the card fits a narrow column:
        // name and confidence on the first line, the measurements below.
        ui.spacing_mut().interact_size.y = font::grown(20.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, d) in devices.iter().enumerate() {
            if i > 0 {
                ui.add_space(14.0);
            }
            let c = d.pose.confidence;
            let color = if c >= 0.9 {
                p.ok
            } else if c >= 0.6 {
                p.warn
            } else {
                p.bad
            };
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, device_color(&p, d));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{:>3.0}%", c * 100.0)).font(font::mono(12.5)).color(p.text_dim));
                    widgets::meter(ui, c, color, vec2(64.0, 6.0));
                    ui.add_space(8.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(display_name(d)).color(p.text)).truncate());
                    });
                });
            });
            let (detail, warn) = match d.quality {
                Some(q) => {
                    let rej = q.rejection_rate * 100.0;
                    (format!("jitter {:.2} mm · latency {:.1} ms · rejected {rej:.1}%", q.position_jitter_mm, q.latency_ms), rej > 5.0)
                }
                None => ("no measurements yet".to_owned(), false),
            };
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.add(egui::Label::new(RichText::new(detail).font(font::regular(12.0)).color(if warn { p.warn } else { p.text_faint })).wrap());
            });
        }
    });
}

fn bench_card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let p = palette();
    widgets::card(ui, |ui| {
        let running = ctx.model.bench_running;
        widgets::card_header(ui, icons::TIMER, "Benchmarks", Some("Filter accuracy and latency on recorded motion"), |ui| {
            if running {
                widgets::spinner(ui, 20.0);
            } else if ui.add(Btn::secondary("Run").icon(icons::PLAY).small()).clicked() {
                ctx.send(Command::Benchmarks);
            }
        });
        ui.add_space(10.0);
        match &ctx.model.benchmarks {
            None => {
                ui.label(RichText::new("Run the suite to compare the current build against its thresholds.").color(p.text_dim));
            }
            Some(Err(e)) => widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, e),
            Some(Ok(lines)) => {
                let w = ui.available_width();
                for l in lines {
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(w * 0.42, font::grown(18.0)), egui::Label::new(RichText::new(&l.name).color(p.text)).truncate());
                        let ratio = if l.threshold > 0.0 { (l.value / l.threshold) as f32 } else { 0.0 };
                        let color = if l.passed { p.ok } else { p.bad };
                        widgets::meter(ui, ratio.min(1.0), color, vec2((w * 0.3).max(60.0), 6.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            widgets::pill(ui, if l.passed { "Pass" } else { "Fail" }, if l.passed { Tone::Ok } else { Tone::Bad });
                        });
                    });
                    ui.label(
                        RichText::new(format!("{} {:.4} (limit {:.4})", l.metric, l.value, l.threshold)).font(font::mono(11.5)).color(p.text_faint),
                    );
                    ui.add_space(2.0);
                }
            }
        }
    });
}
