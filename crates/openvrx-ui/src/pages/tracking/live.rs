//! What the filters do, as the runtime measures it: it compares every pose a
//! driver reports with the one that is published for it.  Nothing here is
//! worked out from the settings.

use std::collections::VecDeque;

use egui::{vec2, Align, Color32, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Series};
use openvrx_core::device::{FilterEffect, JitterChange};
use openvrx_core::DeviceSnapshot;
use openvrx_tracking::filters::FilterTarget;

use super::targets::Entry;
use super::PageCtx;
use crate::model::device_color;

/// The chart shows this many seconds, at so many places.
const SHOWN: f64 = 30.0;
const PLACES: usize = 121;

/// The jitter of the chosen device while the page was open.
#[derive(Default)]
pub(super) struct Live {
    serial: String,
    /// When, and the jitter then; `None` where nothing could be measured.
    samples: VecDeque<(f64, Option<JitterChange>)>,
}

impl Live {
    fn keep(&mut self, serial: &str, now: f64, effect: Option<&FilterEffect>) {
        if self.serial != serial {
            *self = Self { serial: serial.to_owned(), samples: VecDeque::new() };
        }
        // Only what was measured now: while it moves there is no jitter.
        let jitter = effect.filter(|effect| effect.still).and_then(|effect| effect.jitter);
        if self.samples.back().is_none_or(|(at, _)| now - at >= SHOWN / PLACES as f64 / 2.0) {
            self.samples.push_back((now, jitter));
        }
        while self.samples.front().is_some_and(|(at, _)| now - at > SHOWN) {
            self.samples.pop_front();
        }
    }

    /// One of its numbers at even steps up to now, `NaN` where there is none.
    fn series(&self, now: f64, number: impl Fn(&JitterChange) -> f32) -> Vec<f32> {
        let mut values = vec![f32::NAN; PLACES];
        for (at, jitter) in &self.samples {
            let place = (1.0 - (now - at) / SHOWN) * (PLACES - 1) as f64;
            if let (Some(jitter), true) = (jitter, place >= 0.0) {
                values[(place.round() as usize).min(PLACES - 1)] = number(jitter);
            }
        }
        values
    }
}

pub(super) fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>, list: &[Entry<'_>]) {
    let p = palette();
    let target = &ctx.state.tracking.target;
    let shown: Vec<(&Entry<'_>, &DeviceSnapshot)> = list
        .iter()
        .filter(|entry| match target {
            FilterTarget::All => true,
            FilterTarget::Kind(kind) => entry.kind == Some(*kind),
            FilterTarget::Device(_) => entry.target == *target,
        })
        .filter_map(|entry| entry.device.map(|device| (entry, device)))
        .collect();
    let single = matches!(target, FilterTarget::Device(_));
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::GAUGE, "Live quality", None, |_| {});
        ui.add_space(8.0);
        if shown.is_empty() {
            let why = if single { "It is switched off. Its settings are used as soon as it is there." } else { "No tracked devices." };
            ui.label(RichText::new(why).color(p.text_dim));
            return;
        }
        for (n, (entry, device)) in shown.iter().enumerate() {
            if n > 0 {
                ui.separator();
            }
            let effect = device.quality.as_ref().and_then(|quality| quality.filter.as_ref());
            title(ui, entry, device, effect);
            match effect {
                Some(effect) if entry.filtered() => {
                    numbers(ui, effect, single);
                    if single {
                        ctx.state.tracking.live.keep(&device.descriptor.serial, ctx.now, Some(effect));
                        chart(ui, &ctx.state.tracking.live, ctx.now);
                        counts(ui, effect);
                    }
                }
                _ => {
                    if let Some(why) = why_not(entry, device) {
                        note(ui, why);
                    }
                }
            }
        }
    });
}

/// Why there are no measurements, unless its filter is off, which its title
/// says.
fn why_not(entry: &Entry<'_>, device: &DeviceSnapshot) -> Option<&'static str> {
    if entry.simulated {
        Some("Simulated devices aren't filtered")
    } else if !entry.filtered() {
        None
    } else if !device.connected {
        Some("Switched off")
    } else {
        Some("Waiting for measurements")
    }
}

/// The device, and what the filter does to it now.
fn title(ui: &mut Ui, entry: &Entry<'_>, device: &DeviceSnapshot, effect: Option<&FilterEffect>) {
    let p = palette();
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.0, device_color(&p, device));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match effect.filter(|_| entry.filtered()) {
                Some(effect) if effect.bridging => widgets::pill(ui, "Bridging a loss", Tone::Warn),
                Some(effect) if effect.holding => widgets::pill(ui, "Held still", Tone::Accent),
                _ => widgets::pill(ui, entry.filter.numbers().map_or("Off", |_| entry.filter.settings.preset.name()), Tone::Neutral),
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&entry.name).font(font::semibold(14.0)).color(p.text)).truncate());
            });
        });
    });
}

/// Jitter before and after, and the delay; only of the position among
/// several devices.
fn numbers(ui: &mut Ui, effect: &FilterEffect, all: bool) {
    match &effect.jitter {
        Some(jitter) => {
            change(ui, "Position jitter", jitter.position_before_mm, jitter.position_after_mm, "mm", 2);
            if all {
                change(ui, "Rotation jitter", jitter.rotation_before_deg, jitter.rotation_after_deg, "°", 3);
            }
        }
        None => note(ui, "Hold it still for a moment to measure its jitter."),
    }
    let ms = |delay: Option<f32>| delay.map(|ms| format!("{:.1} ms", no_minus(ms, 1)));
    match (ms(effect.position_delay_ms), ms(effect.rotation_delay_ms)) {
        (None, None) => note(ui, "Move it quickly to measure the delay."),
        (moving, turning) => {
            let unknown = || "not measured".to_owned();
            widgets::kv(ui, "Added delay, moving", moving.unwrap_or_else(unknown));
            if all {
                widgets::kv(ui, "Added delay, turning", turning.unwrap_or_else(unknown));
            }
        }
    }
    if all && effect.ahead_ms > 0.0 {
        widgets::kv(ui, "Predicted ahead", format!("{:.1} ms", effect.ahead_ms));
    }
}

/// No "-0.0".
fn no_minus(value: f32, decimals: i32) -> f32 {
    let unit = 10f32.powi(decimals);
    let rounded = (value * unit).round() / unit;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

fn change(ui: &mut Ui, what: &str, before: f32, after: f32, unit: &str, decimals: usize) {
    let space = if unit == "°" { "" } else { " " };
    widgets::kv(ui, what, format!("{before:.decimals$} → {after:.decimals$}{space}{unit}"));
}

/// The jitter of the last half minute.
fn chart(ui: &mut Ui, live: &Live, now: f64) {
    let p = palette();
    let before = live.series(now, |jitter| jitter.position_before_mm);
    let after = live.series(now, |jitter| jitter.position_after_mm);
    let most = before.iter().chain(&after).copied().filter(|v| v.is_finite()).fold(0.0f32, f32::max);
    if most <= 0.0 {
        return;
    }
    ui.add_space(4.0);
    let key = |ui: &mut Ui, color: Color32, text: &str| {
        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.0, color);
        ui.label(RichText::new(text).font(font::regular(12.0)).color(p.text_dim));
    };
    ui.horizontal(|ui| {
        key(ui, p.text_faint, "From the driver");
        key(ui, p.accent, "Filtered");
    });
    let lines = [Series { values: &after, color: p.accent }, Series { values: &before, color: p.text_faint }];
    widgets::plot(ui, &lines, (0.0, most * 1.15), vec2(ui.available_width(), 110.0), " mm");
    note(ui, "Position jitter while it was still, over the last 30 seconds.");
}

/// What was bridged and left out.
fn counts(ui: &mut Ui, effect: &FilterEffect) {
    if effect.bridged > 0 {
        widgets::kv(ui, "Losses bridged", effect.bridged.to_string());
    }
    if effect.jumps > 0 {
        widgets::kv(ui, "Poses left out as jumps", effect.jumps.to_string());
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(font::regular(12.5)).color(palette().text_dim)).wrap());
}
