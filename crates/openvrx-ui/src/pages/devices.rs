//! Devices: every device with live pose graphs, input state, battery,
//! display modes and properties, and what each tracker is worn for.  Devices
//! show their drivers' own icons, read where SteamVR's drivers keep them, in
//! the colors and with the movement the user chose for them in Personalize; a
//! glyph stands in where a driver has none.  Controllers and trackers can be
//! turned off when their drivers can do it, and the headset shows its IPD as
//! its slider moves.

use std::collections::HashMap;
use std::sync::mpsc;

use egui::{vec2, Align, Align2, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_assets::tint::{Ground, IconColors};
use openvrx_brand::motion;
use openvrx_brand::theme::{font, mix, palette, Tone};
use openvrx_brand::widgets::{self, Series};
use openvrx_brand::{icons, metrics};
use openvrx_core::device::DeviceClass;
use openvrx_core::DeviceSnapshot;
use openvrx_ipc::setting::SettingValue;

use super::personalize::Section;
use super::{runtime_required, PageCtx};
use crate::app::{AppAction, Page};
use crate::backend::Command;
use crate::devicon::{self, DeviceIcons};
use crate::model::{device_color, device_icon, device_order, display_name, role_name, tracking_status};

/// Devices page state.
#[derive(Default)]
pub struct State {
    pub selected: Option<u32>,
    /// What trackers are worn for, by serial number.
    roles: HashMap<String, Role>,
    /// The drivers' icons of the devices, once they are needed.
    icons: Option<DeviceIcons>,
}

/// A tracker's role as the runtime last told it.
#[derive(Default)]
struct Role {
    /// The value of its setting (`None` without one), or why it can't be
    /// read; `None` until the first answer.
    known: Option<Result<Option<String>, String>>,
    /// An answer on its way.
    waiting: Option<mpsc::Receiver<Result<Option<SettingValue>, String>>>,
    /// When it was asked last, in the page's seconds.
    asked: f64,
}

/// The section of SteamVR's settings with the roles of trackers.  The
/// runtime takes a tracker's serial number there for the name SteamVR keeps
/// its role under.
const ROLE_SECTION: &str = "trackers";
/// How often a tracker's role is read again while it is on screen: SteamVR's
/// settings can be changed by programs, too.
const ROLE_AGAIN_SECS: f64 = 3.0;
/// Side of the box around the icon above a device's details, in points.
const BOX: f32 = 56.0;
/// The roles there are, by their values in the settings, as SteamVR lists
/// them.
const ROLES: [(&str, &str); 18] = [
    ("TrackerRole_None", "None"),
    ("TrackerRole_Handed", "Held in hand"),
    ("TrackerRole_LeftFoot", "Left foot"),
    ("TrackerRole_RightFoot", "Right foot"),
    ("TrackerRole_LeftShoulder", "Left shoulder"),
    ("TrackerRole_RightShoulder", "Right shoulder"),
    ("TrackerRole_LeftElbow", "Left elbow"),
    ("TrackerRole_RightElbow", "Right elbow"),
    ("TrackerRole_LeftKnee", "Left knee"),
    ("TrackerRole_RightKnee", "Right knee"),
    ("TrackerRole_LeftWrist", "Left wrist"),
    ("TrackerRole_RightWrist", "Right wrist"),
    ("TrackerRole_LeftAnkle", "Left ankle"),
    ("TrackerRole_RightAnkle", "Right ankle"),
    ("TrackerRole_Waist", "Waist"),
    ("TrackerRole_Chest", "Chest"),
    ("TrackerRole_Camera", "Camera"),
    ("TrackerRole_Keyboard", "Keyboard"),
];

pub fn show(ui: &mut Ui, ctx: &mut PageCtx<'_>, _height: f32) {
    if runtime_required(ui, ctx, "your devices") {
        return;
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = metrics::gap(14.0);
        let model = ctx.model;
        for problem in model.info.iter().flat_map(|info| &info.problems) {
            widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
        }
        super::hardware::card(ui, ctx);
        tracked(ui, ctx);
        super::power::card(ui, ctx);
    });
}

/// The devices that a driver or the simulation reports.
fn tracked(ui: &mut Ui, ctx: &mut PageCtx<'_>) {
    let mut devices: Vec<&DeviceSnapshot> = ctx.model.devices.iter().collect();
    devices.sort_by_key(|d| device_order(d));
    if devices.is_empty() {
        widgets::card(ui, |ui| {
            let text = "No driver reports a device. Turn on your controllers, or look under Drivers.";
            widgets::empty_state(ui, icons::VIRTUAL_REALITY, "No devices", text);
        });
        return;
    }
    let slot = devices.iter().position(|d| Some(d.descriptor.id.0) == ctx.state.devices.selected).unwrap_or(0);
    let selected = devices[slot].descriptor.id.0;
    ctx.state.devices.selected = Some(selected);

    // Next to the list the details need some room.  With less, the devices
    // are a grid above them.
    if ui.available_width() < font::grown(660.0) {
        ui.vertical(|ui| {
            device_list(ui, ctx, &devices, selected, 2);
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
            detail(ui, ctx, devices[slot], slot);
        });
        return;
    }
    let list_w = 290.0;
    let gap = 18.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(vec2(list_w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(list_w);
            ui.spacing_mut().item_spacing.x = 8.0;
            device_list(ui, ctx, &devices, selected, 1);
        });
        ui.add_space(gap);
        let w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing = vec2(8.0, metrics::gap(14.0));
            detail(ui, ctx, devices[slot], slot);
        });
    });
}

/// The devices to choose from: one column under group headings, or more
/// columns without them.
fn device_list(ui: &mut Ui, ctx: &mut PageCtx<'_>, devices: &[&DeviceSnapshot], selected: u32, columns: usize) {
    let p = palette();
    if columns > 1 {
        let width = (ui.available_width() - 8.0 * (columns - 1) as f32) / columns as f32;
        for (line, row) in devices.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (column, dev) in row.iter().enumerate() {
                    device_row(ui, ctx, dev, line * columns + column, selected, width);
                }
            });
        }
        return;
    }
    let mut last_group = None;
    for (slot, dev) in devices.iter().enumerate() {
        let group = match dev.descriptor.class {
            DeviceClass::HeadMountedDisplay => "Headset",
            DeviceClass::Controller => "Controllers",
            DeviceClass::GenericTracker => "Trackers",
            DeviceClass::TrackingReference => "Base stations",
            _ => "Other",
        };
        if last_group != Some(group) {
            if last_group.is_some() {
                ui.add_space(8.0);
            }
            ui.label(RichText::new(group).font(font::semibold(12.0)).color(p.text_faint));
            last_group = Some(group);
        }
        device_row(ui, ctx, dev, slot, selected, ui.available_width());
        ui.add_space(2.0);
    }
}

/// One device to choose: icon, name, state and battery level.  `slot` is its
/// place in the list.
fn device_row(ui: &mut Ui, ctx: &mut PageCtx<'_>, dev: &DeviceSnapshot, slot: usize, selected: u32, width: f32) {
    let p = palette();
    let id = dev.descriptor.id.0;
    let is_sel = id == selected;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, metrics::height(60.0)), Sense::click());
    let hover = motion::bool(ui.ctx(), resp.id.with("hover"), resp.hovered(), motion::FAST);
    let sel = motion::bool(ui.ctx(), resp.id.with("sel"), is_sel, motion::NORMAL);
    let painter = ui.painter();
    let fill = mix(mix(p.bg0, p.surface, hover), p.surface_hi, sel);
    painter.rect_filled(rect, metrics::corner(12), fill);
    if sel > 0.0 {
        painter.rect_stroke(rect, metrics::corner(12), Stroke::new(1.0, mix(p.stroke, p.accent, sel * 0.7)), StrokeKind::Inside);
    }
    let icon_r = Rect::from_center_size(rect.left_center() + vec2(30.0, 0.0), vec2(36.0, 36.0));
    paint_icon(ui, ctx, dev, icon_r, slot, devicon::time(ctx.now));
    // The battery level, if there is one, sits on the right.
    let battery = dev.battery.and_then(|b| b.level);
    let right = if battery.is_some() { font::grown(56.0) } else { 14.0 };
    let name = widgets::elided(ui, &display_name(dev), font::semibold(14.0), p.text_strong, rect.width() - 60.0 - right);
    let middle = rect.left_center() + vec2(60.0, 0.0);
    painter.galley(middle - vec2(0.0, name.size().y - 1.0), name, p.text_strong);
    let (status, tone) = tracking_status(dev);
    let sub = if dev.activated { status.to_owned() } else { format!("{status} · hidden from apps") };
    let dot = middle + vec2(4.0, font::grown(11.0));
    widgets::paint_status_dot(ui, dot, 3.0, p.tone(tone), false);
    ui.painter().text(dot + vec2(9.0, 0.0), Align2::LEFT_CENTER, sub, font::regular(12.0), p.text_dim);
    if let Some(level) = battery {
        let c = if level < 0.15 {
            p.bad
        } else if level < 0.3 {
            p.warn
        } else {
            p.text_dim
        };
        ui.painter().text(rect.right_center() - vec2(14.0, 0.0), Align2::RIGHT_CENTER, format!("{:.0}%", level * 100.0), font::semibold(12.0), c);
    }
    if resp.clicked() {
        ctx.state.devices.selected = Some(id);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}

/// Everything about the selected device.  `slot` is its place in the list.
fn detail(ui: &mut Ui, ctx: &mut PageCtx<'_>, dev: &DeviceSnapshot, slot: usize) {
    let p = palette();
    let id = dev.descriptor.id.0;
    let history = ctx.model.history.get(&id);

    // Header.
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(BOX, BOX), Sense::hover());
            paint_icon(ui, ctx, dev, r, slot, devicon::time(ctx.now));
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add(egui::Label::new(RichText::new(display_name(dev)).font(font::semibold(21.0)).color(p.text_strong)).truncate());
                let d = &dev.descriptor;
                let maker = if d.manufacturer.is_empty() { String::new() } else { format!(" · {}", d.manufacturer) };
                ui.add(egui::Label::new(RichText::new(format!("{}{maker}", d.model)).color(p.text_dim)).truncate());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (status, tone) = tracking_status(dev);
                    widgets::status_pill(ui, status, tone, tone == Tone::Ok);
                    widgets::pill(ui, role_name(dev), Tone::Neutral);
                    if d.provider.contains("sim") || d.manufacturer.contains("Simulator") {
                        widgets::pill(ui, "Simulated", Tone::Info);
                    }
                });
            });
        });
        ui.separator();
        let mut on = dev.activated;
        let switched = widgets::setting_row(ui, "Available to apps", "Off: apps don't see this device. The runtime keeps tracking it.", |ui| {
            widgets::toggle(ui, &mut on).changed()
        });
        if switched {
            ctx.send(Command::SetActivated(id, on));
        }
        if dev.descriptor.class == DeviceClass::GenericTracker {
            tracker_role(ui, ctx, &dev.descriptor.serial);
        }
        if dev.descriptor.class == DeviceClass::HeadMountedDisplay {
            headset_ipd(ui, ctx, dev);
        }
        if openvrx_ipc::turn_off::offered_for(dev.descriptor.class) {
            turn_off(ui, ctx, dev);
        }
        let serial = &dev.descriptor.serial;
        if !serial.is_empty() {
            let change = widgets::setting_row(ui, "Icon", "A picture, color or size of its own", |ui| {
                ui.add(widgets::Btn::secondary("Change…").icon(icons::IMAGE).small()).clicked()
            });
            if change {
                ctx.actions.push(AppAction::Personalize(Section::Icons));
                ctx.state.personalize.go_to_icon(serial);
            }
        }
    });

    // Live stats.
    let q = dev.quality;
    widgets::card(ui, |ui| {
        let columns = if ui.available_width() < font::grown(400.0) { 2 } else { 4 };
        egui::Grid::new(("dev-stats", id, columns)).num_columns(columns).spacing(vec2(36.0, 4.0)).show(ui, |ui| {
            widgets::stat(ui, "Confidence", &format!("{:.0}", dev.pose.confidence * 100.0), "%", p.text_strong);
            let rate = history.map(|h| h.pose_rate_hz).unwrap_or(0.0);
            widgets::stat(ui, "Pose updates", &format!("{rate:.0}"), "Hz", p.text_strong);
            if columns == 2 {
                ui.end_row();
            }
            widgets::stat(ui, "Latency", &q.map(|q| format!("{:.1}", q.latency_ms)).unwrap_or("—".into()), "ms", p.text_strong);
            widgets::stat(ui, "Jitter", &q.map(|q| format!("{:.2}", q.position_jitter_mm)).unwrap_or("—".into()), "mm", p.text_strong);
            ui.end_row();
        });
    });

    if dev.descriptor.class != DeviceClass::TrackingReference {
        motion_card(ui, dev, history);
    }

    if !dev.input.buttons.is_empty() || !dev.input.axes.is_empty() || !dev.input.finger_curl.is_empty() {
        input_card(ui, dev);
    }

    match (dev.battery, dev.display_modes.is_empty()) {
        (Some(b), false) if ui.available_width() >= font::grown(480.0) => {
            ui.horizontal_top(|ui| {
                battery_card(ui, b, font::grown(240.0));
                ui.add_space(14.0);
                display_modes_card(ui, dev);
            });
        }
        (battery, no_modes) => {
            if let Some(b) = battery {
                battery_card(ui, b, ui.available_width());
            }
            if !no_modes {
                display_modes_card(ui, dev);
            }
        }
    }

    properties_card(ui, dev);
}

/// A device's icon in its box, in the colors and with the movement chosen in
/// Personalize.  The box has the color of the device's role; the icon's
/// colors, chosen for the status window, are changed as far as it takes to
/// see it there.  `slot` is its place in the list, and `now` the time for
/// what moves ([`devicon::time`]).
pub(super) fn paint_icon(ui: &Ui, ctx: &mut PageCtx<'_>, dev: &DeviceSnapshot, boxed: Rect, slot: usize, now: Option<f64>) {
    if !ui.is_rect_visible(boxed) {
        return;
    }
    let p = palette();
    let role = device_color(&p, dev);
    let back = p.tint(role, 0.16);
    let ratio = boxed.width() / BOX;
    ui.painter().rect_filled(boxed, metrics::corner((14.0 * ratio).round() as u8), back);

    let skin = &ctx.prefs.skin.icons;
    let colors = IconColors::adapted(&p, skin, Ground::of(back), now);
    let icons = ctx.state.devices.icons.get_or_insert_with(|| DeviceIcons::new(ctx.library.clone()));
    // At its height in the bigger of the two boxes, so that one texture
    // serves both: the smaller box shrinks it.
    let shown = devicon::Shown { height: 44.0, slot: slot as f32, now, glyph: device_icon(dev), glyph_size: 28.0 * ratio };
    icons.paint(ui, dev, boxed.shrink(6.0 * ratio), &colors, role, shown);
}

/// The headset's distance between the lenses, as it reports it: it follows
/// the IPD slider or knob on the headset.
fn headset_ipd(ui: &mut Ui, ctx: &mut PageCtx<'_>, dev: &DeviceSnapshot) {
    let p = palette();
    let manual = ctx.config().and_then(|config| config.ipd.override_metres());
    let help = match manual {
        Some(metres) => format!("The eyes are drawn at {:.1} mm: the IPD override in Video is on", metres * 1000.0),
        None => "Follows the IPD slider on the headset".to_owned(),
    };
    let shown = widgets::setting_row(ui, "IPD", &help, |ui| {
        let text = match dev.ipd {
            Some(metres) => format!("{:.1} mm", metres * 1000.0),
            None => "Not reported".to_owned(),
        };
        let color = if dev.ipd.is_some() { p.text_strong } else { p.text_dim };
        ui.label(RichText::new(text).font(font::semibold(15.0)).color(color));
        manual.is_some() && ui.add(widgets::Btn::ghost("Video").icon(icons::MONITOR).small()).clicked()
    });
    if shown {
        ctx.actions.push(crate::app::AppAction::Navigate(Page::Video));
    }
}

/// Turn a controller or tracker off, as SteamVR's menu does, when its driver
/// can.  Whether it went off shows when it disconnects.
fn turn_off(ui: &mut Ui, ctx: &mut PageCtx<'_>, dev: &DeviceSnapshot) {
    let id = dev.descriptor.id.0;
    let turning = ctx.model.turning_off.is_turning(id);
    let help = match () {
        _ if !dev.connected => "It is off",
        _ if !dev.can_power_off => openvrx_ipc::turn_off::CANT,
        _ if turning => "Its driver was asked; it is off when it disconnects",
        _ => "Its driver turns it off, as SteamVR's menu does",
    };
    let clicked = widgets::setting_row(ui, "Turn off", help, |ui| {
        if turning {
            widgets::spinner(ui, 16.0);
            return false;
        }
        let ready = openvrx_ipc::turn_off::possible(dev);
        ui.add_enabled(ready, widgets::Btn::secondary("Turn off").icon(icons::POWER).small()).clicked()
    });
    if clicked {
        ctx.send(Command::TurnOff { device: id, name: display_name(dev) });
    }
}

/// What a tracker is worn for, as in SteamVR's "Manage Trackers".  Games find
/// it there: on the left foot, at the waist, and so on.
fn tracker_role(ui: &mut Ui, ctx: &mut PageCtx<'_>, serial: &str) {
    let p = palette();
    let now = ctx.now;
    let ask = {
        let role = ctx.state.devices.roles.entry(serial.to_owned()).or_default();
        if let Some(waiting) = &role.waiting {
            match waiting.try_recv() {
                Ok(answer) => {
                    role.known = Some(answer.map(|value| value.map(text_of)));
                    role.waiting = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => role.waiting = None,
            }
        }
        role.waiting.is_none() && (role.known.is_none() || now - role.asked >= ROLE_AGAIN_SECS)
    };
    if ask {
        read_role(ctx, serial);
    }
    // Something to draw again for when the answer comes is asked for by the
    // backend; the regular reading needs a frame of its own.
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(ROLE_AGAIN_SECS));

    let known = ctx.state.devices.roles.get(serial).and_then(|role| role.known.clone());
    let help = "Games find it there, as with SteamVR's Manage Trackers";
    widgets::setting_row(ui, "Worn on", help, |ui| match known {
        None => {
            widgets::spinner(ui, 16.0);
        }
        Some(Err(problem)) => {
            ui.add(egui::Label::new(RichText::new(format!("Unknown: {problem}")).color(p.text_dim)).truncate());
        }
        Some(Ok(value)) => {
            let current = value.unwrap_or_else(|| ROLES[0].0.to_owned());
            let shown = ROLES.iter().find(|(setting, _)| setting.eq_ignore_ascii_case(&current)).map_or(current.as_str(), |(_, label)| label);
            let mut chosen = None;
            egui::ComboBox::from_id_salt(("tracker-role", serial)).selected_text(shown).width(font::grown(180.0)).show_ui(ui, |ui| {
                for (setting, label) in ROLES {
                    if ui.selectable_label(setting.eq_ignore_ascii_case(&current), label).clicked() {
                        chosen = Some(setting);
                    }
                }
            });
            if let Some(setting) = chosen.filter(|setting| !setting.eq_ignore_ascii_case(&current)) {
                ctx.send(Command::SetSetting {
                    section: ROLE_SECTION.into(),
                    key: serial.to_owned(),
                    value: SettingValue::Text(setting.to_owned()),
                    what: "change what the tracker is worn for",
                });
                // Read after the change, which comes first: what is shown is
                // what the runtime uses.
                read_role(ctx, serial);
            }
        }
    });
}

/// Ask the runtime for a tracker's role.
fn read_role(ctx: &mut PageCtx<'_>, serial: &str) {
    let (reply, waiting) = mpsc::channel();
    ctx.send(Command::GetSetting { section: ROLE_SECTION.into(), key: serial.to_owned(), reply });
    let role = ctx.state.devices.roles.entry(serial.to_owned()).or_default();
    role.waiting = Some(waiting);
    role.asked = ctx.now;
}

/// A setting's value as text.
fn text_of(value: SettingValue) -> String {
    match value {
        SettingValue::Text(text) => text,
        SettingValue::Bool(value) => value.to_string(),
        SettingValue::Int(value) => value.to_string(),
        SettingValue::Float(value) => value.to_string(),
    }
}

fn motion_card(ui: &mut Ui, dev: &DeviceSnapshot, history: Option<&crate::model::History>) {
    let p = palette();
    widgets::card(ui, |ui| {
        let pos = dev.pose.position;
        // The position goes under the title where it doesn't fit beside it.
        let position = RichText::new(format!("x {:+.3}  y {:+.3}  z {:+.3} m", pos.x, pos.y, pos.z)).font(font::mono(12.5)).color(p.text_dim);
        let beside = ui.available_width() >= font::grown(420.0);
        widgets::card_header(ui, icons::CHART_LINE, "Motion", Some("Last 10 seconds"), |ui| {
            if beside {
                ui.label(position.clone());
            }
        });
        if !beside {
            ui.label(position);
        }
        ui.add_space(10.0);
        let Some(h) = history else {
            ui.label(RichText::new("Collecting samples…").color(p.text_dim));
            return;
        };
        let xs = h.series(10.0, |s| s.pos[0]);
        let ys = h.series(10.0, |s| s.pos[1]);
        let zs = h.series(10.0, |s| s.pos[2]);
        // Centre each axis on its mean so small motions stay visible.
        let center = |v: &[f32]| {
            let (sum, n) = v.iter().filter(|x| x.is_finite()).fold((0.0, 0), |(sum, n), x| (sum + x, n + 1));
            sum / n.max(1) as f32
        };
        let (cx, cy, cz) = (center(&xs), center(&ys), center(&zs));
        let rel = |v: &[f32], c: f32| v.iter().map(|x| (x - c) * 1000.0).collect::<Vec<f32>>();
        let (rx, ry, rz) = (rel(&xs, cx), rel(&ys, cy), rel(&zs, cz));
        let span = rx.iter().chain(ry.iter()).chain(rz.iter()).fold(5.0f32, |m, v| m.max(v.abs())) * 1.15;
        let w = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            legend(ui, p.right, "x");
            legend(ui, p.ok, "y");
            legend(ui, p.left, "z");
            ui.label(RichText::new("offset from the 10 s mean, mm").font(font::regular(12.0)).color(p.text_faint));
        });
        widgets::plot(
            ui,
            &[Series { values: &ry, color: p.ok }, Series { values: &rx, color: p.right }, Series { values: &rz, color: p.left }],
            (-span, span),
            vec2(w, 150.0),
            "",
        );
        ui.add_space(8.0);
        let speed = h.series(10.0, |s| s.speed);
        let top = speed.iter().copied().fold(0.5f32, f32::max) * 1.15;
        ui.horizontal_wrapped(|ui| {
            legend(ui, p.accent, "speed");
            ui.label(RichText::new(format!("{:.2} m/s now", speed.last().copied().unwrap_or(0.0))).font(font::regular(12.0)).color(p.text_faint));
        });
        widgets::plot(ui, &[Series { values: &speed, color: p.accent }], (0.0, top), vec2(w, 90.0), "");

        // Tracking quality over the same window.
        ui.add_space(8.0);
        let confidence = h.series(10.0, |s| s.confidence * 100.0);
        let jitter = h.series(10.0, |s| s.jitter_mm.unwrap_or(f32::NAN));
        let has_jitter = jitter.iter().any(|v| v.is_finite());
        ui.horizontal_wrapped(|ui| {
            legend(ui, p.ok, "confidence %");
            if has_jitter {
                legend(ui, p.warn, "jitter (x10 mm)");
            }
        });
        let jitter_scaled: Vec<f32> = jitter.iter().map(|v| if v.is_finite() { (v * 10.0).min(100.0) } else { *v }).collect();
        let mut series = vec![Series { values: &confidence, color: p.ok }];
        if has_jitter {
            series.push(Series { values: &jitter_scaled, color: p.warn });
        }
        widgets::plot(ui, &series, (0.0, 105.0), vec2(w, 80.0), "");
    });
}

fn legend(ui: &mut Ui, color: egui::Color32, text: &str) {
    let p = palette();
    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().rect_filled(r.shrink(1.0), metrics::corner(2), color);
    ui.label(RichText::new(text).font(font::semibold(12.0)).color(p.text_dim));
    ui.add_space(6.0);
}

fn input_card(ui: &mut Ui, dev: &DeviceSnapshot) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::HAND_POINTING, "Input", Some("Live button, axis and finger state"), |_| {});
        ui.add_space(10.0);
        if !dev.input.buttons.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (name, pressed) in &dev.input.buttons {
                    let t = motion::bool(ui.ctx(), egui::Id::new(("btn", dev.descriptor.id.0, name)), *pressed, motion::FAST);
                    let g = ui.painter().layout_no_wrap(name.clone(), font::semibold(12.5), mix(p.text_dim, p.accent_ink, t));
                    let (r, _) = ui.allocate_exact_size(g.size() + vec2(22.0, 12.0), Sense::hover());
                    ui.painter().rect_filled(r, metrics::corner(8), mix(p.surface_top, p.accent, t));
                    ui.painter().galley(r.center() - g.size() * 0.5, g, p.text);
                }
            });
            ui.add_space(6.0);
        }
        let w = ui.available_width();
        for (name, value) in dev.input.axes.iter().chain(dev.input.finger_curl.iter()) {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(font::grown(110.0), font::grown(18.0)), egui::Label::new(RichText::new(name).color(p.text)).truncate());
                // Painted as it is now: the kit's meter glides to a new value.
                let (bar, _) = ui.allocate_exact_size(vec2((w - font::grown(180.0)).max(80.0), 8.0), Sense::hover());
                widgets::paint_meter(ui.painter(), bar, value.abs().min(1.0), p.accent);
                ui.label(RichText::new(format!("{value:.2}")).font(font::mono(12.5)).color(p.text_dim));
            });
        }
        if let Some(conf) = dev.input.hand_confidence {
            ui.label(RichText::new(format!("Hand tracking confidence {:.0}%", conf * 100.0)).color(p.text_dim));
        }
    });
}

fn battery_card(ui: &mut Ui, battery: openvrx_core::device::BatteryStatus, width: f32) {
    let p = palette();
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        widgets::card(ui, |ui| {
            ui.label(RichText::new("Battery").font(font::semibold(15.0)).color(p.text_strong));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                let level = battery.level.unwrap_or(0.0);
                let c = if level < 0.15 {
                    p.bad
                } else if level < 0.3 {
                    p.warn
                } else {
                    p.ok
                };
                widgets::paint_ring(ui.painter(), r.center(), 26.0, 6.0, level, c, p.surface_top);
                let icon = if battery.charging { icons::LIGHTNING } else { icons::BATTERY_HIGH };
                ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, font::icon(18.0), c);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    let text = battery.level.map(|l| format!("{:.0}%", l * 100.0)).unwrap_or("Unknown".into());
                    ui.label(RichText::new(text).font(font::display(26.0)).color(p.text_strong));
                    ui.label(RichText::new(if battery.charging { "Charging" } else { "On battery" }).color(p.text_dim));
                });
            });
        });
    });
}

fn display_modes_card(ui: &mut Ui, dev: &DeviceSnapshot) {
    let p = palette();
    let w = ui.available_width();
    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(w);
        widgets::card(ui, |ui| {
            ui.label(RichText::new("Display modes").font(font::semibold(15.0)).color(p.text_strong));
            ui.label(RichText::new("Panel modes reported by the headset (per eye)").font(font::regular(12.5)).color(p.text_dim));
            ui.add_space(8.0);
            ui.spacing_mut().interact_size.y = font::grown(22.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            ui.horizontal_wrapped(|ui| {
                for m in &dev.display_modes {
                    widgets::pill(ui, &format!("{} × {} · {:.0} Hz", m.width, m.height, m.refresh_hz()), Tone::Neutral);
                }
            });
        });
    });
}

fn properties_card(ui: &mut Ui, dev: &DeviceSnapshot) {
    let p = palette();
    let d = &dev.descriptor;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::LIST_BULLETS, "Properties", None, |_| {});
        ui.add_space(8.0);
        let rows: Vec<(&str, String)> = vec![
            ("Serial number", d.serial.clone()),
            ("Model", d.model.clone()),
            ("Manufacturer", d.manufacturer.clone()),
            ("Firmware", if d.firmware.is_empty() { "—".into() } else { d.firmware.clone() }),
            ("Tracking system", d.tracking_system.clone()),
            ("Provider", d.provider.clone()),
            ("Interfaces", if d.interfaces.is_empty() { "—".into() } else { d.interfaces.join(", ") }),
            ("Device id", d.id.0.to_string()),
            ("Pose updates", dev.pose_updates.to_string()),
        ];
        egui::Grid::new(("props", d.id.0)).num_columns(2).spacing(vec2(30.0, 7.0)).striped(false).show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(k).color(p.text_dim));
                ui.add(egui::Label::new(RichText::new(v).color(p.text)).truncate());
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use egui::Color32;
    use openvrx_assets::{AssetLibrary, IconState, Rgba, SteamVrInstall};
    use openvrx_core::device::DeviceAppearance;

    use super::*;
    use crate::app::RuntimeView;
    use crate::backend::Backend;
    use crate::model::{test_device, Model};
    use crate::pages::PageState;
    use crate::prefs::Prefs;
    use crate::render::Renderer;
    use crate::skin::{Gradient, IconAnimation, IconTint, Rgba8};

    /// The made-up icon: SteamVR's green, `SIDE` pixels high and wide.
    const GREEN: [u8; 4] = [133, 183, 23, 255];
    /// An icon is 44 points high on this page.
    const SIDE: usize = 44;

    /// The Devices page of a headset whose driver has an icon.
    struct Shown {
        ctx: egui::Context,
        backend: Backend,
        library: Arc<AssetLibrary>,
        renderer: Arc<Mutex<Renderer>>,
        state: PageState,
        model: Model,
        now: f64,
    }

    impl Shown {
        fn new(runtime: &std::path::Path) -> Shown {
            let ctx = egui::Context::default();
            openvrx_brand::theme::install_fonts(&ctx);
            let name = format!("openvrx-devices-page-{}", std::process::id());
            #[cfg(windows)]
            let nowhere = openvrx_ipc::Endpoint::NamedPipe(format!(r"\\.\pipe\{name}"));
            #[cfg(not(windows))]
            let nowhere = openvrx_ipc::Endpoint::Unix(std::env::temp_dir().join(name));
            // It asks for frames of its own, which are none of this page's.
            let backend = Backend::start(egui::Context::default(), nowhere);
            let library = Arc::new(AssetLibrary::new(SteamVrInstall::from_locations(Some(runtime.to_owned()), &[])));
            let renderer = Arc::new(Mutex::new(Renderer::new(library.clone())));
            let mut device = test_device(1, DeviceClass::HeadMountedDisplay);
            device.descriptor.appearance = DeviceAppearance { icon_driver: Some("mine".into()), ..DeviceAppearance::default() };
            let mut model = Model::default();
            model.devices = vec![device];
            Shown { ctx, backend, library, renderer, state: PageState::default(), model, now: 1.0 }
        }

        /// Draw the page a tenth of a second later.  Returns the icons that
        /// were painted for it.
        fn frame(&mut self, prefs: &mut Prefs) -> Vec<Vec<Color32>> {
            let output = self.draw(prefs, tracked);
            let images = output.textures_delta.set.into_iter().filter_map(|(_, delta)| match delta.image {
                egui::ImageData::Color(image) if image.size == [SIDE; 2] => Some(image.pixels.clone()),
                _ => None,
            });
            images.collect()
        }

        /// How long the icon of the first device stays as it is, when it is
        /// all there is to draw; `None`: until something else happens.
        fn rests(&mut self, prefs: &mut Prefs, reduced: bool) -> Option<Duration> {
            let device = self.model.devices[0].clone();
            let mut delay = Duration::ZERO;
            // The first frames of a context ask for others by themselves.
            for _ in 0..4 {
                let output = self.draw(prefs, |ui, page| {
                    let now = (!reduced).then_some(page.now);
                    let boxed = Rect::from_min_size(ui.max_rect().min, vec2(BOX, BOX));
                    paint_icon(ui, page, &device, boxed, 0, now);
                });
                delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            }
            (delay < Duration::MAX).then_some(delay)
        }

        /// Draw a part of the page a tenth of a second later.
        fn draw(&mut self, prefs: &mut Prefs, part: impl Fn(&mut Ui, &mut PageCtx<'_>)) -> egui::FullOutput {
            self.now += 0.1;
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0)));
            let input = egui::RawInput { screen_rect, time: Some(self.now), ..Default::default() };
            self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut page = PageCtx {
                        model: &self.model,
                        backend: &self.backend,
                        prefs: &mut *prefs,
                        state: &mut self.state,
                        now: self.now,
                        view: RuntimeView::Running,
                        actions: &mut Vec::new(),
                        daemon_exe: None,
                        library: &self.library,
                        renderer: &self.renderer,
                        skin_error: None,
                        font_problem: None,
                    };
                    part(ui, &mut page);
                });
            })
        }

        /// The icon once it was read.
        fn icon(&mut self, prefs: &mut Prefs) -> Vec<Color32> {
            for _ in 0..1000 {
                if let Some(icon) = self.frame(prefs).pop() {
                    return icon;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the page shows no icon");
        }
    }

    /// A folder of the test `name` with a SteamVR whose driver "mine" has
    /// made-up icons for headsets.
    fn made_up_steamvr(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("openvrx-ui-devices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let runtime = folder.join("SteamVR");
        let driver = runtime.join("drivers").join("mine");
        let icons = driver.join("resources").join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(driver.join("driver.vrdrivermanifest"), r#"{ "name": "mine" }"#).unwrap();
        let picture = |color: [u8; 4]| Rgba { width: SIDE as u32, height: SIDE as u32, pixels: color.repeat(SIDE * SIDE) }.to_png().unwrap();
        for state in ["ready", "ready_low"] {
            std::fs::write(icons.join(format!("headset_status_{state}.png")), picture(GREEN)).unwrap();
        }
        folder
    }

    #[test]
    fn devices_have_the_icon_colors_of_personalize() {
        let folder = made_up_steamvr("colors");
        let mut page = Shown::new(&folder.join("SteamVR"));
        let mut prefs = Prefs::default();
        prefs.skin.icons.tint = IconTint::Original;
        assert_eq!(page.icon(&mut prefs)[0], Color32::from_rgb(133, 183, 23), "as its driver drew it");

        // One color, which the page's cards let through as it is.
        prefs.skin.icons.tint = IconTint::Custom;
        prefs.skin.icons.color = Rgba8([170, 0, 90, 255]);
        let icons = page.frame(&mut prefs);
        assert_eq!(icons.len(), 1, "one picture for the list and the details");
        assert!(icons[0].iter().all(|pixel| *pixel == Color32::from_rgb(170, 0, 90)), "{:?}", icons[0][0]);
        assert!((0..5).all(|_| page.frame(&mut prefs).is_empty()), "nothing is painted again while nothing changes");

        // A gradient, still and moving.
        let stops = vec![Rgba8([170, 0, 0, 255]), Rgba8([0, 0, 170, 255])];
        prefs.skin.icons.tint = IconTint::Gradient;
        prefs.skin.icons.gradient = Gradient { stops, angle: 0.0, animate: false, speed: 1.0 };
        let still = page.frame(&mut prefs).pop().unwrap();
        assert!(still[0].r() > 150 && still[SIDE - 1].b() > 150, "{:?} to {:?}", still[0], still[SIDE - 1]);
        assert!(page.frame(&mut prefs).is_empty());
        prefs.skin.icons.gradient.animate = true;
        assert!((0..5).all(|_| page.frame(&mut prefs).len() == 1), "the colors flow");

        // A warning keeps its own color, as far as it can be seen, and
        // stands still.
        page.model.devices[0].battery = Some(openvrx_core::device::BatteryStatus { level: Some(0.05), charging: false });
        let warning = page.icon(&mut prefs);
        let p = palette();
        let expected = IconColors::adapted(&p, &prefs.skin.icons, Ground::of(p.tint(p.hmd, 0.16)), None).glyph(IconState::ReadyLow, p.hmd, &Default::default());
        assert!(warning.iter().all(|pixel| *pixel == expected), "{:?}", warning[0]);
        assert!((0..5).all(|_| page.frame(&mut prefs).is_empty()));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_page_is_drawn_again_only_while_an_icon_moves() {
        let folder = made_up_steamvr("repaints");
        let mut page = Shown::new(&folder.join("SteamVR"));
        let mut prefs = Prefs::default();
        prefs.skin.icons.tint = IconTint::Gradient;
        page.icon(&mut prefs);
        let soon = |rests: Option<Duration>| rests.is_some_and(|wait| wait < Duration::from_millis(50));
        assert_eq!(page.rests(&mut prefs, false), None, "a still gradient");

        prefs.skin.icons.gradient.animate = true;
        assert!(soon(page.rests(&mut prefs, false)), "a moving one");
        assert_eq!(page.rests(&mut prefs, true), None, "a moving one with less motion");
        page.model.devices[0].battery = Some(openvrx_core::device::BatteryStatus { level: Some(0.05), charging: false });
        assert_eq!(page.rests(&mut prefs, false), None, "a warning");
        page.model.devices[0].battery = None;

        prefs.skin.icons.gradient.animate = false;
        prefs.skin.icons.animation = IconAnimation::Bob;
        assert!(soon(page.rests(&mut prefs, false)), "an animation");
        assert_eq!(page.rests(&mut prefs, true), None, "an animation with less motion");
        prefs.skin.icons.animation_strength = 0.0;
        assert_eq!(page.rests(&mut prefs, false), None, "an animation without strength");
        prefs.skin.icons.animation_strength = 1.0;
        page.model.devices[0].connected = false;
        assert_eq!(page.rests(&mut prefs, false), None, "a device that is off");

        // Searching.
        page.model.devices[0].connected = true;
        page.model.devices[0].pose.result = openvrx_core::pose::TrackingResult::Lost;
        assert!(soon(page.rests(&mut prefs, false)), "it blinks");
        assert_eq!(page.rests(&mut prefs, true), None, "it doesn't with less motion");
        prefs.skin.icons.blink = false;
        assert_eq!(page.rests(&mut prefs, false), None, "it doesn't when that is off");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_icon_in_the_details_moves_with_the_one_in_the_list() {
        let folder = made_up_steamvr("step");
        let mut page = Shown::new(&folder.join("SteamVR"));
        let mut second = page.model.devices[0].clone();
        second.descriptor.id.0 = 2;
        second.descriptor.serial = "TEST-2".into();
        page.model.devices.push(second);
        page.state.devices.selected = Some(2);
        let mut prefs = Prefs::default();
        page.icon(&mut prefs);
        let icons = &mut prefs.skin.icons;
        (icons.animation, icons.animation_strength, icons.animation_wave) = (IconAnimation::Breathe, 1.0, true);
        let output = page.draw(&mut prefs, tracked);
        // The icons are the only pictures on the page, apart from the font.
        let opacity = |shape: &egui::epaint::ClippedShape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => Some(mesh.vertices[0].color.a()),
            _ => None,
        };
        let shown: Vec<u8> = output.shapes.iter().filter_map(opacity).collect();
        assert_eq!(shown.len(), 3, "two in the list, one in the details");
        assert_ne!(shown[0], shown[1], "one after another");
        assert_eq!(shown[1], shown[2], "the same device");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
