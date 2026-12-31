//! Making a binding: each action of the program is bound to parts of the
//! controller, the way SteamVR's binding editor does it, and the result is
//! saved as an OpenVR binding file (see [`super::bindings`]).

use std::path::{Path, PathBuf};

use egui::{Align, Layout, RichText, Ui};
use openvrx_brand::icons;
use openvrx_brand::theme::{font, palette, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_input::editing::{controller_label, inputs_of, part_label, parts_of, parts_used, Part, Use, HANDS, HAPTIC, POSES};
use openvrx_input::{Action, ActionKind, Binding, Mode};

use super::bindings::{folder_for, new_file, Manifest};

/// A binding being made.
pub struct Editor {
    /// The program's actions.
    manifest: Manifest,
    /// The binding as it is now.
    pub binding: Binding,
    /// The file of OpenVRX's it was read from and goes back to; `None` for a
    /// new file.
    file: Option<PathBuf>,
    /// The action set shown, as a place in the manifest's sets.
    set: usize,
    /// What is being added to an action.
    adding: Option<Draft>,
    /// Why it couldn't be saved.
    pub problem: Option<String>,
}

/// What the editor wants after a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing yet.
    Editing,
    /// Save it and use it.
    Save,
    /// Forget it.
    Cancelled,
}

/// The choices for one more thing an action is bound to.  The numbers are
/// places in the lists [`offer`] makes; they are kept in range there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// The action.
    pub action: String,
    /// Place in [`HANDS`].
    pub hand: usize,
    /// The part, or for poses the place in [`POSES`].
    pub part: usize,
    /// The mode.
    pub mode: usize,
    /// The input of the mode.
    pub input: usize,
}

/// What a draft can be, given its hand and part.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Offer {
    /// Parts of the hand that an action of this kind can be bound to.
    pub parts: Vec<Part>,
    /// Their modes that fit.
    pub modes: Vec<Mode>,
    /// The inputs of the mode that fit.
    pub inputs: Vec<&'static str>,
}

/// The parts, modes and inputs an action of `kind` can be bound to on the
/// controller of a hand.  `draft` is kept in range.
pub fn offer(controller: &str, binding: &Binding, kind: ActionKind, draft: &mut Draft) -> Offer {
    draft.hand = draft.hand.min(HANDS.len() - 1);
    let hand = HANDS[draft.hand].0;
    let fitting_modes = |part: &Part| -> Vec<Mode> {
        part.kind.modes().iter().copied().filter(|mode| inputs_of(*mode).iter().any(|(_, output)| output.fits(kind))).collect()
    };
    let mut parts = parts_of(controller, hand);
    for part in parts_used(binding, hand) {
        if !parts.iter().any(|known| known.path == part.path) {
            parts.push(part);
        }
    }
    parts.retain(|part| !fitting_modes(part).is_empty());
    if parts.is_empty() {
        return Offer::default();
    }
    draft.part = draft.part.min(parts.len() - 1);
    let modes = fitting_modes(&parts[draft.part]);
    draft.mode = draft.mode.min(modes.len() - 1);
    let inputs: Vec<&'static str> = inputs_of(modes[draft.mode]).iter().filter(|(_, output)| output.fits(kind)).map(|(name, _)| *name).collect();
    draft.input = draft.input.min(inputs.len().saturating_sub(1));
    Offer { parts, modes, inputs }
}

/// What a draft for an action of `kind` adds, if it can add anything.
pub fn draft_use(controller: &str, binding: &Binding, kind: ActionKind, draft: &mut Draft) -> Option<Use> {
    draft.hand = draft.hand.min(HANDS.len() - 1);
    let hand = HANDS[draft.hand].0;
    match kind {
        ActionKind::Boolean | ActionKind::Vector1 | ActionKind::Vector2 => {
            let offer = offer(controller, binding, kind, draft);
            let part = offer.parts.get(draft.part)?;
            Some(Use::Input {
                path: format!("{hand}{}", part.path),
                mode: *offer.modes.get(draft.mode)?,
                input: (*offer.inputs.get(draft.input)?).to_owned(),
            })
        }
        ActionKind::Pose => {
            draft.part = draft.part.min(POSES.len() - 1);
            Some(Use::Pose(format!("{hand}{}", POSES[draft.part].0)))
        }
        ActionKind::Vibration => Some(Use::Haptic(format!("{hand}{HAPTIC}"))),
        ActionKind::Skeleton => {
            let side = if hand.ends_with("left") { "left" } else { "right" };
            Some(Use::Skeleton(format!("{hand}/input/skeleton/{side}")))
        }
        ActionKind::Vector3 | ActionKind::EyeTracking => None,
    }
}

/// A hand's name for people, and the rest of the path.
fn split_hand(path: &str) -> (&str, &str) {
    HANDS.iter().find_map(|(hand, name)| Some((*name, path.strip_prefix(hand)?))).unwrap_or(("", path))
}

/// What an action is bound to, in words.
pub fn describe(what: &Use) -> String {
    let words = |text: &str| text.replace('_', " ");
    match what {
        Use::Input { path, mode, input } => {
            let (hand, part) = split_hand(path);
            format!("{hand} {} · {} · {}", part_label(part), words(mode.name()), input).trim().to_owned()
        }
        Use::Pose(path) => {
            let (hand, pose) = split_hand(path);
            let name = POSES.iter().find(|(known, _)| *known == pose).map_or(pose, |(_, name)| name);
            format!("{hand} hand · pose {name}").trim().to_owned()
        }
        Use::Haptic(path) => format!("{} hand · vibration", split_hand(path).0).trim().to_owned(),
        Use::Skeleton(path) => format!("{} hand · fingers", split_hand(path).0).trim().to_owned(),
        Use::Chord(inputs) => {
            let parts: Vec<String> = inputs.iter().map(|(path, input)| format!("{} {input}", describe_part(path))).collect();
            format!("Together: {}", parts.join(" + "))
        }
    }
}

fn describe_part(path: &str) -> String {
    let (hand, part) = split_hand(path);
    format!("{hand} {}", part_label(part)).trim().to_owned()
}

/// What an action is, in a word.
fn kind_word(kind: ActionKind) -> &'static str {
    match kind {
        ActionKind::Boolean => "button",
        ActionKind::Vector1 => "value",
        ActionKind::Vector2 => "position",
        ActionKind::Vector3 => "three numbers",
        ActionKind::Skeleton => "hand",
        ActionKind::Vibration => "vibration",
        ActionKind::Pose => "pose",
        ActionKind::EyeTracking => "eyes",
    }
}

/// The last part of an action's name, for people.
fn action_label(action: &Action) -> String {
    action.name.rsplit('/').next().unwrap_or(&action.name).replace('_', " ")
}

impl Editor {
    /// Edit `binding` for the program of `manifest`; it goes back to `file`,
    /// or to a new one.
    pub fn new(manifest: Manifest, binding: Binding, file: Option<PathBuf>) -> Self {
        Self { manifest, binding, file, set: 0, adding: None, problem: None }
    }

    /// The file it is to be saved to, for the application `app_key`, with
    /// OpenVRX's bindings below `root`.
    pub fn target(&self, root: &Path, app_key: &str) -> PathBuf {
        match &self.file {
            Some(file) => file.clone(),
            None => new_file(&folder_for(root, app_key), &self.binding.controller_type, &self.binding.name),
        }
    }
}

/// Show the editor.
pub fn show(ui: &mut Ui, editor: &mut Editor) -> Outcome {
    let p = palette();
    let mut outcome = Outcome::Editing;
    widgets::card(ui, |ui| {
        let controller = editor.binding.controller_type.clone();
        let title = format!("Binding for the {}", controller_label(&controller));
        let detail = match &editor.file {
            Some(file) => file.display().to_string(),
            None => "Saved as a new file in OpenVRX's folder".to_owned(),
        };
        widgets::card_header(ui, icons::PENCIL_SIMPLE, &title, Some(&detail), |_| {});
        ui.add_space(4.0);
        widgets::setting_row(ui, "Name", "How it is listed", |ui| {
            ui.add(widgets::text_field(&mut editor.binding.name, "My binding"));
        });
        widgets::setting_row(ui, "Description", "What it is like, for whoever chooses it", |ui| {
            ui.add(widgets::text_field(&mut editor.binding.description, "Optional"));
        });
        ui.add_space(4.0);

        let sets = &editor.manifest.actions.sets;
        editor.set = editor.set.min(sets.len().saturating_sub(1));
        if sets.len() > 1 {
            let names: Vec<String> = sets.iter().map(|set| set.name.rsplit('/').next().unwrap_or(&set.name).to_owned()).collect();
            let options: Vec<(usize, &str)> = names.iter().enumerate().map(|(i, name)| (i, name.as_str())).collect();
            widgets::chips(ui, "binding-sets", &mut editor.set, &options);
            ui.add_space(4.0);
        }
        let actions: Vec<Action> = editor.manifest.actions.actions.iter().filter(|action| action.set == editor.set).cloned().collect();
        if actions.is_empty() {
            ui.label(RichText::new("This set has no actions.").color(p.text_dim));
        }
        for action in &actions {
            ui.separator();
            action_rows(ui, editor, &controller, action);
        }
        ui.add_space(6.0);
        if let Some(problem) = &editor.problem {
            widgets::callout(ui, icons::WARNING_CIRCLE, Tone::Bad, problem);
        }
        ui.horizontal(|ui| {
            let named = !editor.binding.name.trim().is_empty();
            let response = ui.add_enabled(named, Btn::primary("Save and use").icon(icons::FLOPPY_DISK));
            if response.clicked() {
                outcome = Outcome::Save;
            }
            if !named {
                response.on_disabled_hover_text("It needs a name");
            }
            if ui.add(Btn::ghost("Cancel")).clicked() {
                outcome = Outcome::Cancelled;
            }
        });
    });
    outcome
}

/// An action, what it is bound to, and the means to bind it to more.
fn action_rows(ui: &mut Ui, editor: &mut Editor, controller: &str, action: &Action) {
    let p = palette();
    let can_bind = !matches!(action.kind, ActionKind::Vector3 | ActionKind::EyeTracking);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let adding_this = editor.adding.as_ref().is_some_and(|draft| draft.action == action.name);
            if can_bind && !adding_this && widgets::icon_button(ui, icons::PLUS, "Bind it to something").clicked() {
                editor.adding = Some(Draft { action: action.name.clone(), ..Draft::default() });
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(action_label(action)).font(font::semibold(13.5)).color(p.text_strong)).on_hover_text(&action.name);
                ui.label(RichText::new(kind_word(action.kind)).font(font::regular(12.0)).color(p.text_faint));
            });
        });
    });
    let uses = editor.binding.uses(&action.name);
    if uses.is_empty() {
        let text = if can_bind { "Not bound" } else { "Can't be bound here" };
        ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_faint));
    }
    let mut remove = None;
    for what in &uses {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            if widgets::icon_button(ui, icons::X, "Not this any more").clicked() {
                remove = Some(what.clone());
            }
            ui.label(RichText::new(describe(what)).font(font::regular(12.5)).color(p.text));
        });
    }
    if let Some(what) = remove {
        editor.binding.remove(&action.name, &what);
    }
    let Some(draft) = editor.adding.as_mut().filter(|draft| draft.action == action.name) else { return };
    let mut close = false;
    let mut add = None;
    ui.horizontal_wrapped(|ui| {
        ui.add_space(8.0);
        let id = action.name.as_str();
        let hands: Vec<(usize, &str)> = HANDS.iter().enumerate().map(|(i, (_, name))| (i, *name)).collect();
        widgets::segmented(ui, ("binding-hand", id), &mut draft.hand, &hands);
        match action.kind {
            ActionKind::Boolean | ActionKind::Vector1 | ActionKind::Vector2 => {
                let offer = offer(controller, &editor.binding, action.kind, draft);
                combo(ui, ("binding-part", id), &mut draft.part, &offer.parts.iter().map(Part::label).collect::<Vec<_>>());
                let modes: Vec<String> = offer.modes.iter().map(|mode| mode.name().replace('_', " ")).collect();
                combo(ui, ("binding-mode", id), &mut draft.mode, &modes);
                combo(ui, ("binding-input", id), &mut draft.input, &offer.inputs.iter().map(|input| (*input).to_owned()).collect::<Vec<_>>());
            }
            ActionKind::Pose => {
                combo(ui, ("binding-pose", id), &mut draft.part, &POSES.iter().map(|(_, name)| (*name).to_owned()).collect::<Vec<_>>());
            }
            _ => {}
        }
        if ui.add(Btn::secondary("Add").small()).clicked() {
            add = draft_use(controller, &editor.binding, action.kind, draft);
            close = true;
        }
        if ui.add(Btn::ghost("Cancel").small()).clicked() {
            close = true;
        }
    });
    if let Some(what) = add {
        editor.binding.add(&action.name, what);
    }
    if close {
        editor.adding = None;
    }
}

/// A choice of one of `options` by its place.
fn combo(ui: &mut Ui, id: impl std::hash::Hash, chosen: &mut usize, options: &[String]) {
    let shown = options.get(*chosen).cloned().unwrap_or_default();
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(font::grown(120.0)).show_ui(ui, |ui| {
        for (i, option) in options.iter().enumerate() {
            ui.selectable_value(chosen, i, option);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_offers_only_what_fits_the_action() {
        let binding = Binding::new("oculus_touch");
        let mut draft = Draft { action: "/actions/main/in/move".into(), hand: 1, part: 99, mode: 99, input: 99 };
        let offer = offer("oculus_touch", &binding, ActionKind::Vector2, &mut draft);
        let parts: Vec<&str> = offer.parts.iter().map(|part| part.path.as_str()).collect();
        assert_eq!(parts, ["/input/joystick"], "only the stick has two numbers");
        assert_eq!((offer.modes.as_slice(), offer.inputs.as_slice()), ([Mode::Joystick, Mode::Scroll].as_slice(), ["scroll"].as_slice()));
        assert_eq!((draft.part, draft.mode, draft.input), (0, 1, 0), "kept in range");

        let mut draft = Draft { hand: 0, part: 2, ..Draft::default() };
        let fire = draft_use("oculus_touch", &binding, ActionKind::Boolean, &mut draft).unwrap();
        assert_eq!(fire, Use::Input { path: "/user/hand/left/input/trigger".into(), mode: Mode::Trigger, input: "click".into() });
        assert_eq!(describe(&fire), "Left Trigger · trigger · click");
        let mut draft = Draft { hand: 1, part: 1, ..Draft::default() };
        let pose = draft_use("oculus_touch", &binding, ActionKind::Pose, &mut draft).unwrap();
        assert_eq!((pose.clone(), describe(&pose)), (Use::Pose("/user/hand/right/pose/tip".into()), "Right hand · pose Tip".into()));
        let haptic = draft_use("oculus_touch", &binding, ActionKind::Vibration, &mut Draft::default()).unwrap();
        assert_eq!(haptic, Use::Haptic("/user/hand/left/output/haptic".into()));
        let skeleton = draft_use("oculus_touch", &binding, ActionKind::Skeleton, &mut Draft { hand: 1, ..Draft::default() }).unwrap();
        assert_eq!(skeleton, Use::Skeleton("/user/hand/right/input/skeleton/right".into()));
        assert_eq!(draft_use("oculus_touch", &binding, ActionKind::Vector3, &mut Draft::default()), None);
    }

    #[test]
    fn a_new_binding_goes_to_a_new_file_and_an_old_one_back() {
        let manifest = Manifest { path: PathBuf::from(r"C:\Game\actions.json"), actions: openvrx_input::ActionManifest::default() };
        let mut binding = Binding::new("knuckles");
        binding.name = "Left handed".into();
        let root = Path::new(if cfg!(windows) { r"C:\nowhere-for-openvrx-tests" } else { "/nowhere-for-openvrx-tests" });
        let new = Editor::new(manifest.clone(), binding.clone(), None);
        assert_eq!(new.target(root, "steam.app.1"), root.join("steam.app.1").join("knuckles_left_handed.json"));
        let old = Editor::new(manifest, binding, Some(root.join("mine.json")));
        assert_eq!(old.target(root, "steam.app.1"), root.join("mine.json"));
    }
}
