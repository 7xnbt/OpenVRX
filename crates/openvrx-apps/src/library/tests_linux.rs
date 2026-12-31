//! The library on a Linux PC that the tests make up.  What it does with the
//! things that it finds is the same on every system, and `tests.rs` looks at
//! that on Windows.

use serde_json::json;

use super::*;
use crate::inspect::samples::{elf, x64};
use crate::steam::samples::{information, install};
use crate::testing::TempFolder;

const X86_64: u16 = 62;

/// Steam with a game for each system, and an overlay that has a manifest.
fn pc(name: &str) -> (TempFolder, AppLibrary) {
    let pc = TempFolder::new(name);
    for (id, name) in [(1, "Cube"), (2, "Native"), (3, "Both")] {
        install(&pc, "", id, name, name, 4);
    }
    let both = "0 { executable both.exe type vr config { oslist windows } } 1 { executable both type vr config { oslist linux } }";
    information(
        &pc,
        &[
            (1, "name Cube openvrsupport 1", "0 { executable \"Bin\\\\Cube.EXE\" arguments \"-vr\" type vr }"),
            (2, "name Native openxrsupport 1", "0 { executable \"native.sh\" type vr config { oslist linux } }"),
            (3, "name Both openvrsupport 1", both),
        ],
    );
    pc.write("steamapps/common/Cube/bin/cube.exe", x64());
    pc.write("steamapps/common/Native/native.sh", "#!/bin/sh\n");
    // The user has chosen the version for Proton in Steam.
    pc.write("steamapps/common/Both/both.exe", x64());
    pc.write("overlay/panel", "#!/bin/sh\necho \"$@\" > \"$OUT\"\n");
    let panel = json!({ "app_key": "maker.panel", "launch_type": "binary", "binary_path_linux": "panel", "binary_path_windows": "panel.exe",
        "arguments": "--all", "arguments_linux": "--linux", "is_dashboard_overlay": true, "strings": { "en_us": { "name": "Panel" } } });
    let manifest = pc.write("overlay/app.vrmanifest", json!({ "applications": [panel] }).to_string());
    pc.write("config/appconfig.json", json!({ "manifest_paths": [manifest] }).to_string());
    pc.write("openvrpaths.vrpath", json!({ "config": [pc.at("config")], "runtime": [], "version": 1 }).to_string());
    let options =
        LibraryOptions { data: pc.at("data"), steam: Place::At(pc.path().to_owned()), openvr_paths: Place::At(pc.at("openvrpaths.vrpath")) };
    let library = AppLibrary::new(options);
    assert_eq!(library.refresh(), []);
    (pc, library)
}

fn runtime(pc: &TempFolder) -> RuntimeFiles {
    pc.write("client/bin/linux64/vrclient.so", "");
    RuntimeFiles { openxr_manifest: pc.write("client/openxr.json", "{}"), openvr_folder: pc.at("client"), config: pc.at("c"), logs: pc.at("l") }
}

#[test]
fn games_for_both_systems_and_programs_with_manifests_are_found() {
    let (pc, library) = pc("linux-library");
    let found: Vec<_> = library.applications().into_iter().map(|app| (app.name, app.program.unwrap(), app.problem)).collect();
    let program = |name: &str, path: &str| (name.to_owned(), pc.at(path), None);
    assert_eq!(
        found,
        [
            program("Both", "steamapps/common/Both/both.exe"),
            program("Cube", "steamapps/common/Cube/bin/cube.exe"),
            program("Native", "steamapps/common/Native/native.sh"),
            program("Panel", "overlay/panel"),
        ]
    );
    // Once the version for Linux is installed that one counts.
    pc.write("steamapps/common/Both/both", elf(X86_64));
    library.refresh();
    assert_eq!(library.application("steam.app.3").unwrap().program, Some(pc.at("steamapps/common/Both/both")));
}

#[test]
fn steam_gets_only_the_arguments_that_it_does_not_know() {
    let (pc, library) = pc("linux-order");
    // It lies in the folder of a Steam app, but it isn't that app.
    let tool = library.add(&pc.write("steamapps/common/Cube/tool", elf(X86_64)), None).unwrap();
    let view = library.view();
    let order = |key: &str, arguments: &str| {
        let take = |order: Order| Ok((order.steam.map(|(id, _)| id), order.arguments.clone()));
        library.with_order(&view, key, arguments, take).unwrap().1
    };
    assert_eq!(order("steam.app.1", ""), (Some(1), String::new()));
    assert_eq!(order("steam.app.1", " -more "), (Some(1), "-more".into()));
    assert_eq!(order("maker.panel", "-more"), (None, "--linux -more".into()));
    assert_eq!(order(&tool.key, ""), (None, String::new()));
}

#[test]
fn a_program_for_linux_is_added_and_started_and_an_exe_is_not() {
    let (pc, library) = pc("linux-add");
    let error = library.add(&pc.write("Games/game.exe", x64()), None).unwrap_err().to_string();
    assert!(error.contains("Steam can start those"), "{error}");
    let game = pc.write("Games/Game.x86_64", "#!/bin/sh\necho \"$OPENVRX_APP_KEY $XR_RUNTIME_JSON\" > out.new && mv out.new out\n");
    let game = library.add(&game, None).unwrap();
    assert_eq!((game.key.as_str(), game.name.as_str()), ("game.x86_64", "Game"));
    let runtime = runtime(&pc);
    let launched = library.launch(&game.key, &runtime).unwrap();
    assert!(launched.pid > 0);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while launched.exit_code().is_none() {
        assert!(std::time::Instant::now() < end, "it doesn't end");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let out = std::fs::read_to_string(pc.at("Games/out")).unwrap();
    assert_eq!(out.trim(), format!("game.x86_64 {}", runtime.openxr_manifest.display()));
    library.check("maker.panel", &runtime).unwrap();
}
