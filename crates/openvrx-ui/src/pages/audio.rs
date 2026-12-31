//! Audio: headset output and microphone selection.

use std::sync::{Arc, Mutex};

use egui::{vec2, Align2, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_audio::{AudioDevice, AudioDirection, AudioSubsystem};
use openvrx_brand::motion;
use openvrx_brand::theme::{font, mix, palette, Tone};
use openvrx_brand::widgets;
use openvrx_brand::{icons, metrics};

use super::{runtime_required, two_columns, PageCtx};

type Scan = Arc<Mutex<Option<Result<Vec<AudioDevice>, String>>>>;

/// The setting that is about the devices of before OpenVRX.
pub(super) const GIVE_BACK: &str = if cfg!(windows) { "Give Windows its devices back" } else { "Give the desktop its devices back" };

/// Audio page state.
#[derive(Default)]
pub struct State {
    scan: Option<Scan>,
    scanning: bool,
}

impl State {
    fn rescan(&mut self) {
        let slot: Scan = Arc::new(Mutex::new(None));
        let out = slot.clone();
        self.scanning = true;
        let spawned = std::thread::Builder::new().name("openvrx-audio-scan".into()).spawn(move || {
            let mut audio = AudioSubsystem::new();
            let found = audio.enumerate().map_err(|e| e.to_string());
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
        });
        if let Err(e) = spawned {
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(format!("couldn't start looking for devices: {e}")));
        }
        self.scan = Some(slot);
    }

    fn result(&mut self) -> Option<Result<Vec<AudioDevice>, String>> {
        let r = self.scan.as_ref()?.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if r.is_some() {
            self.scanning = false;
        }
        r
    }
}

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    if ctx.state.audio.scan.is_none() {
        ctx.state.audio.rescan();
    }
    if runtime_required(ui, ctx, "audio settings") {
        return;
    }
    let Some(mut config) = ctx.config() else { return };
    let before = config.clone();
    let scan = ctx.state.audio.result();

    widgets::callout(
        ui,
        icons::INFO,
        Tone::Info,
        if cfg!(windows) {
            "While a headset is connected, OpenVRX makes the chosen devices Windows' default speakers and microphone, so that games \
            use them. Automatic uses the devices the headset's driver names. A default you pick in Windows meanwhile is left alone."
        } else if crate::platform::PREVIEW {
            "OpenVRX doesn't switch the default speakers and microphone on macOS. The settings here are kept, but nothing uses them."
        } else {
            "While a headset is connected, OpenVRX makes the chosen devices the default speakers and microphone, so that games \
            use them. Automatic uses the devices the headset's driver names. A default you pick in the desktop's settings meanwhile is left alone."
        },
    );
    ui.add_space(14.0);

    let devices = match &scan {
        Some(Ok(d)) => d.clone(),
        _ => Vec::new(),
    };
    two_columns(
        ui,
        0.5,
        &mut (&mut *ctx, &mut config),
        |ui, (ctx, config)| {
            device_card(ui, ctx, "Speakers", icons::SPEAKER_HIGH, AudioDirection::Output, &devices, &scan, &mut config.audio.output_device);
        },
        |ui, (ctx, config)| {
            device_card(ui, ctx, "Microphone", icons::MICROPHONE, AudioDirection::Input, &devices, &scan, &mut config.audio.input_device);
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::SLIDERS_HORIZONTAL, "Behavior", None, |_| {});
                ui.add_space(8.0);
                widgets::setting_row(
                    ui,
                    "Follow the headset",
                    "Switch to the headset's audio when it connects and back when it disconnects.",
                    |ui| {
                        widgets::toggle(ui, &mut config.audio.auto_switch);
                    },
                );
                widgets::setting_row(
                    ui,
                    GIVE_BACK,
                    "When OpenVRX ends or the headset goes, unless you changed them meanwhile.",
                    |ui| {
                        widgets::toggle(ui, &mut config.audio.restore_on_exit);
                    },
                );
                widgets::setting_row(ui, "Mirror to desktop", "Also play headset audio on another device.", |ui| {
                    widgets::toggle(ui, &mut config.audio.mirror_to_desktop);
                });
                if config.audio.mirror_to_desktop {
                    mirror_choice(ui, &devices, &mut config.audio.mirror_device);
                }
            });
        },
    );
    if config != before {
        ctx.set_config(config);
    }
}

/// Where the mirror plays.
fn mirror_choice(ui: &mut Ui, devices: &[AudioDevice], selected: &mut String) {
    let outputs: Vec<&AudioDevice> = devices.iter().filter(|d| d.direction == AudioDirection::Output).collect();
    let shown = outputs.iter().find(|d| d.id == *selected).map_or("The default before the headset", |d| d.name.as_str());
    widgets::setting_row(ui, "Mirror on", "", |ui| {
        egui::ComboBox::from_id_salt("audio-mirror-device").selected_text(shown).width(220.0).show_ui(ui, |ui| {
            if ui.selectable_label(selected.is_empty(), "The default before the headset").clicked() {
                selected.clear();
            }
            for device in &outputs {
                if ui.selectable_label(device.id == *selected, &device.name).clicked() {
                    *selected = device.id.clone();
                }
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn device_card(
    ui: &mut Ui,
    ctx: &mut PageCtx<'_>,
    title: &str,
    icon: &str,
    direction: AudioDirection,
    devices: &[AudioDevice],
    scan: &Option<Result<Vec<AudioDevice>, String>>,
    selected: &mut String,
) {
    let p = palette();
    widgets::card(ui, |ui| {
        let list: Vec<&AudioDevice> = devices.iter().filter(|d| d.direction == direction).collect();
        let sub = match scan {
            None => "Scanning…".to_owned(),
            Some(Err(_)) => "Couldn't list devices".to_owned(),
            Some(Ok(_)) => format!("{} device{}", list.len(), if list.len() == 1 { "" } else { "s" }),
        };
        widgets::card_header(ui, icon, title, Some(&sub), |ui| {
            if ctx.state.audio.scanning {
                widgets::spinner(ui, 18.0);
            } else if widgets::icon_button(ui, icons::ARROWS_CLOCKWISE, "Scan again").clicked() {
                ctx.state.audio.rescan();
            }
        });
        ui.add_space(10.0);
        if let Some(Err(e)) = scan {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, e);
            return;
        }
        if choice(ui, "Automatic", "Use the headset's device, else the system default", selected.is_empty()) {
            selected.clear();
        }
        for d in list {
            let detail = if d.connected { "Connected" } else { "Not connected" };
            if choice(ui, &d.name, detail, *selected == d.id) {
                *selected = d.id.clone();
            }
        }
        if !selected.is_empty() && !devices.iter().any(|d| &d.id == selected) && scan.is_some() {
            ui.label(RichText::new(format!("Saved choice “{selected}” isn't connected.")).font(font::regular(12.5)).color(p.warn));
        }
    });
}

/// A radio-style row; returns true when clicked.
fn choice(ui: &mut Ui, title: &str, detail: &str, selected: bool) -> bool {
    let p = palette();
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), metrics::height(46.0)), Sense::click());
    let hover = motion::bool(ui.ctx(), resp.id.with("h"), resp.hovered(), motion::FAST);
    let sel = motion::bool(ui.ctx(), resp.id.with("s"), selected, motion::NORMAL);
    let painter = ui.painter();
    painter.rect_filled(rect, metrics::corner(10), mix(mix(p.surface, p.surface_hi, hover), p.accent_soft, sel));
    if sel > 0.0 {
        painter.rect_stroke(rect, metrics::corner(10), Stroke::new(1.0, mix(p.stroke, p.accent, sel * 0.6)), StrokeKind::Inside);
    }
    let c = rect.left_center() + vec2(20.0, 0.0);
    painter.circle_stroke(c, 7.0, Stroke::new(1.5, mix(p.stroke_hi, p.accent, sel)));
    painter.circle_filled(c, 3.8 * sel, p.accent);
    let name = widgets::elided(ui, title, font::semibold(13.5), p.text, rect.width() - 38.0 - 10.0);
    let cut = name.elided;
    let middle = rect.left_center() + vec2(38.0, 0.0);
    painter.galley(middle - vec2(0.0, name.size().y - 1.0), name, p.text);
    painter.text(middle + vec2(0.0, 2.0), Align2::LEFT_TOP, detail, font::regular(12.0), p.text_dim);
    ui.add_space(2.0);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = if cut { resp.on_hover_text(title) } else { resp };
    resp.clicked()
}
