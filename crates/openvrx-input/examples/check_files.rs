//! Reads action manifests and bindings, says what it found in them, and tries
//! the programs' own bindings with made-up controllers.
//!
//! `cargo run -p openvrx-input --example check_files -- list.txt`, where the
//! text file has the path of one file in each line.

use std::path::Path;

use openvrx_core::components::{ComponentInfo, ComponentKind};
use openvrx_input::{ActionManifest, ActiveSet, Binding, Controller, FileError, InputEngine, Reading, Values};

/// What an Index controller has.
const INDEX: &str = "system/click trigger/click trigger/touch trigger/value trackpad/x trackpad/y trackpad/touch trackpad/force grip/touch \
    grip/force grip/value thumbstick/click thumbstick/touch thumbstick/x thumbstick/y a/click a/touch b/click b/touch pinch/value \
    finger/index finger/middle finger/ring finger/pinky";
/// What a Touch controller has; both hands at once.
const TOUCH: &str = "system/click application_menu/click trigger/click trigger/touch trigger/value grip/value grip/touch grip/click \
    joystick/click joystick/touch joystick/x joystick/y a/click a/touch b/click b/touch x/click x/touch y/click y/touch thumbrest/touch";
/// What a Vive controller has.
const WAND: &str = "system/click application_menu/click trigger/click trigger/value trackpad/x trackpad/y trackpad/touch trackpad/click grip/click";

fn components(inputs: &str, side: &str) -> Vec<ComponentInfo> {
    let input = |path: &str| ComponentInfo { path: format!("/input/{path}"), kind: ComponentKind::ScalarOneSided };
    let mut all: Vec<ComponentInfo> = inputs.split_whitespace().map(input).collect();
    all.push(ComponentInfo { path: "/pose/raw".into(), kind: ComponentKind::Pose });
    all.push(ComponentInfo { path: "/output/haptic".into(), kind: ComponentKind::Haptic });
    all.push(ComponentInfo { path: format!("/input/skeleton/{side}"), kind: ComponentKind::Skeleton });
    all
}

fn read(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => {
            println!("{}: {error}", path.display());
            None
        }
    }
}

/// Use a program's own binding, with everything pressed.
fn try_controller(path: &str, manifest: &ActionManifest, controller_type: &str, inputs: &str) {
    let Some(file) = manifest.default_binding(controller_type).map(|binding| binding.file.replace('\\', "/")) else { return };
    let folder = Path::new(path).parent().unwrap_or(Path::new(""));
    let Some(Ok(binding)) = read(&folder.join(file)).map(|text| Binding::parse(&text)) else { return };
    let mut engine = InputEngine::new(manifest.clone());
    let mut values = Vec::new();
    for (device, side) in [(1, "left"), (2, "right")] {
        let (components, place) = (components(inputs, side), format!("/user/hand/{side}"));
        engine.set_controller(&Controller { device, place: &place, controller_type, components: &components, binding: &binding });
        values.push(Values { device, readings: vec![Reading { value: 1.0, active: true, changed_ns: 0 }; components.len()] });
    }
    let sets: Vec<ActiveSet> = (0..manifest.sets.len()).map(|set| ActiveSet { set, ..ActiveSet::default() }).collect();
    for now_ns in [1, 2] {
        engine.update(&sets, &values, now_ns, true);
    }
    // Actions that the file names, and what became of them.
    let hands = |path: &str| path.starts_with("/user/hand/");
    let mut named: Vec<&str> = Vec::new();
    for set in &binding.sets {
        let sources = set.sources.iter().filter(|source| hands(&source.path));
        named.extend(sources.flat_map(|source| source.inputs.iter().map(|(_, action)| action.as_str())));
        let links = set.poses.iter().chain(&set.haptics).chain(&set.skeletons);
        named.extend(links.filter(|link| hands(&link.path)).map(|link| link.output.as_str()));
        named.extend(set.chords.iter().map(|chord| chord.output.as_str()));
    }
    named.sort_unstable();
    named.dedup();
    let known: Vec<(&str, usize)> = named.iter().filter_map(|name| Some((*name, manifest.action(name)?))).collect();
    let dead: Vec<&str> = known.iter().filter(|(_, action)| engine.origins(*action).is_empty()).map(|(name, _)| *name).collect();
    println!("{controller_type}: {} of {} actions have an origin {dead:?} ({path})", known.len() - dead.len(), known.len());
}

fn main() {
    let list = std::env::args().nth(1).expect("the path of a list of files");
    let list = std::fs::read_to_string(list).expect("a list that can be read");
    let (mut manifests, mut actions, mut bindings, mut counts) = (0, 0, 0, [0usize; 6]);
    for path in list.lines().filter(|line| !line.is_empty()) {
        let Some(text) = read(Path::new(path)) else { continue };
        if let Ok(manifest) = ActionManifest::parse(&text) {
            manifests += 1;
            actions += manifest.actions.len();
            for (kind, inputs) in [("knuckles", INDEX), ("oculus_touch", TOUCH), ("vive_controller", WAND)] {
                try_controller(path, &manifest, kind, inputs);
            }
        }
        match Binding::parse(&text) {
            Ok(binding) => {
                bindings += 1;
                for set in &binding.sets {
                    let inputs = set.sources.iter().map(|source| source.inputs.len()).sum();
                    let found = [set.sources.len(), inputs, set.poses.len(), set.haptics.len(), set.skeletons.len(), set.chords.len()];
                    counts.iter_mut().zip(found).for_each(|(sum, number)| *sum += number);
                }
            }
            Err(FileError::Missing(_)) => {}
            Err(error) => println!("{path}: {error}"),
        }
    }
    println!("{manifests} manifests with {actions} actions; {bindings} bindings");
    println!("sources, inputs, poses, haptics, skeletons, chords: {counts:?}");
}
