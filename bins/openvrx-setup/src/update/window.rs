//! The window of an update that takes longer than a moment: what is going on.
//! It closes by itself.  Closing it earlier stops nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::{self, vec2, RichText, Sense, Ui, ViewportCommand};
use openvrx_brand::color::{IconColors, Mode, Swatches};
use openvrx_brand::logo::sequence;
use openvrx_brand::mark;
use openvrx_brand::theme::{self, c, font, palette, ThemeOptions};

use crate::setup::VERSION;

const SIZE: egui::Vec2 = vec2(400.0, 104.0);

/// How far the update is.
#[derive(Default)]
pub struct Progress {
    step: Mutex<&'static str>,
    done: AtomicBool,
}

impl Progress {
    pub fn now(&self, step: &'static str) {
        *self.step.lock().unwrap_or_else(PoisonError::into_inner) = step;
    }

    pub fn finish(&self) {
        self.done.store(true, Ordering::Release);
    }
}

struct Window {
    progress: Arc<Progress>,
}

/// Open the window, until the update is done or the user closes it.
pub fn show(progress: Arc<Progress>) -> Result<(), String> {
    let title = "Updating OpenVRX";
    let icon = mark::window_icon(256, &IconColors::from_swatches(&Swatches::COASTAL));
    let viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(SIZE)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_icon(Arc::new(icon));
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            install_look(&cc.egui_ctx);
            Ok(Box::new(Window { progress }))
        }),
    )
    .map_err(|e| e.to_string())
}

/// The same as the installer's.
fn install_look(ctx: &egui::Context) {
    theme::install(ctx, &ThemeOptions { swatches: Swatches::COASTAL, mode: Mode::Light, reduce_motion: false, text_scale: 1.0 });
}

fn contents(ui: &mut Ui, step: &str) {
    let p = palette();
    let t = ui.input(|i| i.time) as f32;
    ui.horizontal_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
        let s = p.swatches;
        mark::paint_logo_flat(ui.painter(), rect, &sequence::busy(t), c(s.slate), c(s.sand), c(s.sky));
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add_space((ui.available_height() - 44.0).max(0.0) * 0.5);
            ui.label(RichText::new(format!("Updating OpenVRX to {VERSION}")).font(font::semibold(16.0)).color(p.text_strong));
            ui.label(RichText::new(step).color(p.text_dim));
        });
    });
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.progress.done.load(Ordering::Acquire) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        let step = *self.progress.step.lock().unwrap_or_else(PoisonError::into_inner);
        let frame = egui::Frame::new().fill(palette().bg0).inner_margin(egui::Margin::symmetric(22, 0));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| contents(ui, step));
        ctx.request_repaint();
    }
}
