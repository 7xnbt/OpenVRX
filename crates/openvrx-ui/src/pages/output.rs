//! Where the compositor's picture goes, and how it is doing.

use egui::{RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets;
use openvrx_config::OutputChoice;

use crate::model::Model;
use crate::platform;

/// The kinds of places, without the monitor's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Automatic,
    Nothing,
    Window,
    Monitor,
}

impl Kind {
    fn of(choice: &OutputChoice) -> Kind {
        match choice {
            OutputChoice::Automatic => Kind::Automatic,
            OutputChoice::Nothing => Kind::Nothing,
            OutputChoice::Window => Kind::Window,
            OutputChoice::Monitor(_) => Kind::Monitor,
        }
    }

    fn explained(self) -> &'static str {
        match self {
            Kind::Automatic => "The headset, in whichever way it can be reached.",
            Kind::Nothing => "Nowhere. The VR View still shows what the headset would.",
            Kind::Window => "A window on the desktop shows the picture as the lenses need it. For testing.",
            Kind::Monitor => if cfg!(windows) { "Full screen on one monitor, for headsets that Windows uses as a monitor." } else { "Full screen on one monitor, for headsets that the desktop uses as a monitor." },
        }
    }
}

/// `\\.\DISPLAY2` without what is only for programs.
fn short(monitor: &str) -> &str {
    monitor.trim_start_matches(r"\\.\")
}

/// Why no monitor can be chosen.
const NO_OTHER: &str = if platform::PREVIEW {
    "OpenVRX can't show the picture on a monitor on macOS."
} else {
    "There is only one monitor, and the picture would cover the desktop on it."
};

pub fn card(ui: &mut Ui, model: &Model, output: &mut OutputChoice) {
    let p = palette();
    widgets::card(ui, |ui| {
        widgets::card_header(ui, icons::MONITOR_PLAY, "Picture", Some("Where the compositor sends its frames"), |_| {});
        ui.add_space(4.0);
        let mut kind = Kind::of(output);
        let before = kind;
        let kinds = [(Kind::Automatic, "Headset"), (Kind::Monitor, "Monitor"), (Kind::Window, "Window"), (Kind::Nothing, "Nothing")];
        widgets::segmented(ui, "output-kind", &mut kind, &kinds);
        let monitors = if kind == Kind::Monitor { platform::monitors() } else { Vec::new() };
        if kind != before {
            *output = match kind {
                Kind::Automatic => OutputChoice::Automatic,
                Kind::Nothing => OutputChoice::Nothing,
                Kind::Window => OutputChoice::Window,
                // Never the main one by itself: the picture would cover the
                // desktop, and these settings with it.
                Kind::Monitor => match monitors.iter().find(|m| !m.main) {
                    Some(monitor) => OutputChoice::Monitor(monitor.name.clone()),
                    None => output.clone(),
                },
            };
            let refused = Kind::of(output) != kind;
            ui.data_mut(|d| d.insert_temp(egui::Id::new("output-no-second"), refused));
        }
        ui.label(RichText::new(kind.explained()).font(font::regular(12.5)).color(p.text_dim));
        if let OutputChoice::Monitor(chosen) = output {
            let mut choices: Vec<(String, String)> = monitors
                .iter()
                .map(|m| (m.name.clone(), format!("{} · {} × {}{}", short(&m.name), m.size[0], m.size[1], if m.main { " · main" } else { "" })))
                .collect();
            if !choices.iter().any(|(name, _)| name == chosen) {
                choices.push((chosen.clone(), format!("{} · not connected", short(chosen))));
            }
            let text = choices.iter().find(|(name, _)| name == chosen).map(|(_, text)| text.clone()).unwrap_or_default();
            egui::ComboBox::from_id_salt("output-monitor").selected_text(text).width(font::grown(260.0)).truncate().show_ui(ui, |ui| {
                for (name, text) in choices {
                    ui.selectable_value(chosen, name, text);
                }
            });
        } else if ui.data(|d| d.get_temp(egui::Id::new("output-no-second")).unwrap_or(false)) {
            widgets::callout(ui, icons::INFO, Tone::Info, NO_OTHER);
        }
        status(ui, model, output);
    });
}

/// What the compositor says about itself.
fn status(ui: &mut Ui, model: &Model, choice: &OutputChoice) {
    let p = palette();
    let Some(status) = &model.live.compositor else { return };
    if let Some(problem) = &status.problem {
        widgets::callout(ui, icons::WARNING, Tone::Warn, problem);
    } else if !status.presenting && *choice != OutputChoice::Nothing {
        widgets::callout(ui, icons::INFO, Tone::Info, "No picture is sent at the moment.");
    }
    if status.presenting {
        let mut parts = vec![status.output.clone()];
        if status.refresh_hz > 0.0 {
            parts.push(format!("{:.0} Hz", status.refresh_hz));
        }
        ui.horizontal_wrapped(|ui| {
            widgets::pill(ui, "Sending", Tone::Ok);
            ui.label(RichText::new(parts.join(" · ")).color(p.text));
        });
    }
    if !status.adapter.is_empty() {
        ui.label(RichText::new(format!("Drawn by {}", status.adapter)).font(font::regular(12.5)).color(p.text_dim));
    }
    if status.render_size != [0, 0] {
        let [width, height] = status.render_size;
        let text = format!("Applications are asked for {width} × {height} per eye at 100%");
        ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_are_named_without_the_device_prefix() {
        assert_eq!(short(r"\\.\DISPLAY2"), "DISPLAY2");
        assert_eq!(Kind::of(&OutputChoice::Monitor("x".into())), Kind::Monitor);
    }

    #[test]
    fn one_monitor_is_the_main_one() {
        let monitors = platform::monitors();
        // A PC without any screen has none.
        assert!(monitors.is_empty() || monitors.iter().filter(|m| m.main).count() == 1, "{monitors:?}");
    }
}
