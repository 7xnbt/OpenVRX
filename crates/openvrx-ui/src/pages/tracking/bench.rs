//! The benchmarks of the tracking code, run by the runtime.

use egui::{vec2, Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};

use super::PageCtx;
use crate::backend::Command;

pub(super) fn card(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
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
