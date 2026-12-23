//! Really starting programs: `examples/launched.rs`, which writes down what it
//! was given.  It is built along with the tests by `cargo test`.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::{Duration, Instant};

use openvrx_apps::{AppLibrary, Launched, LibraryOptions, Place, RuntimeFiles};
use serde_json::{json, Value};

/// A folder for one test with everything in it.
struct Pc(PathBuf);

impl Pc {
    fn new(name: &str) -> Self {
        static FOREIGN: Once = Once::new();
        // As if OpenVRX had been started by a game from Steam.
        FOREIGN.call_once(|| {
            let foreign = [("SteamAppId", "99"), ("STEAMAPPUSER", "somebody"), ("VR_PATHREG_OVERRIDE", "x"), ("XR_RUNTIME_JSON", "other.json")];
            foreign.iter().for_each(|(name, value)| std::env::set_var(name, value));
            std::env::set_var("OPENVRX_INSTANCE", format!("apps-test-{}", std::process::id()));
            std::env::set_var("OPENVRX_HOME", std::env::temp_dir().join(format!("openvrx-apps-home-{}", std::process::id())));
        });
        let folder = std::env::temp_dir().join(format!("openvrx-apps-starting-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Put the test program somewhere.
    fn program(&self, name: &str) -> PathBuf {
        let tests = std::env::current_exe().unwrap();
        let built = tests.parent().and_then(Path::parent).unwrap().join(r"examples\launched.exe");
        assert!(built.is_file(), "{} isn't there; build it with `cargo build --example launched`", built.display());
        let path = self.write(name, "");
        std::fs::copy(built, &path).unwrap();
        path
    }

    fn runtime(&self, folder: &str) -> RuntimeFiles {
        self.write(&format!(r"{folder}\openvr\bin\vrclient_x64.dll"), "");
        RuntimeFiles {
            openxr_manifest: self.write(&format!(r"{folder}\openxr.json"), "{}"),
            openvr_folder: self.0.join(folder).join("openvr"),
            config: self.0.join(folder).join("config"),
            logs: self.0.join(folder).join("logs"),
        }
    }

    fn library(&self, steam: Place) -> AppLibrary {
        let library = AppLibrary::new(LibraryOptions { data: self.0.join("data"), steam, openvr_paths: Place::Nowhere });
        assert_eq!(library.refresh(), []);
        library
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        // Whatever still runs ends now, which takes a moment.
        let _ = std::fs::write(self.0.join("stop"), "");
        let end = Instant::now() + Duration::from_secs(3);
        while std::fs::remove_dir_all(&self.0).is_err() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn wait<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(answer) = ask() {
            return answer;
        }
        assert!(Instant::now() < end, "{what} didn't happen");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the started program wrote down.
fn report(program: &Path) -> Value {
    wait("the start", || serde_json::from_slice(&std::fs::read(program.with_extension("json")).ok()?).ok())
}

fn ended(launched: &Launched) -> u32 {
    wait("the end", || launched.exit_code())
}

fn same(a: &Value, b: &Path) -> bool {
    std::fs::canonicalize(a.as_str().unwrap()).unwrap() == std::fs::canonicalize(b).unwrap()
}

#[test]
fn a_registered_program_gets_its_arguments_and_the_way_to_openvrx() {
    let pc = Pc::new("manifest");
    let program = pc.program(r"a b\tool.exe");
    pc.write(r"work here\x", "");
    let arguments = r#"--name "a b" & echo %PATH% ^> x --exit 7"#;
    let manifest = json!({ "applications": [ {
        "app_key": "maker.tool", "launch_type": "binary", "binary_path_windows": "a b/tool.exe",
        "working_directory": "work here", "arguments": arguments
    } ] });
    let library = pc.library(Place::Nowhere);
    library.add_manifest(&pc.write("app.vrmanifest", &manifest.to_string()), true).unwrap();
    let runtime = pc.runtime("runtime");
    let launched = library.launch_registered("maker.tool", None, &[], r#" "more \" of it" "#, &runtime).unwrap();
    let report = report(&program);
    assert_eq!((launched.key.as_str(), &report["pid"]), ("maker.tool", &json!(launched.pid)));
    // No shell has made anything else of them.
    assert_eq!(report["arguments"], json!(["--name", "a b", "&", "echo", "%PATH%", "^>", "x", "--exit", "7", "more \" of it"]));
    assert!(same(&report["folder"], &pc.0.join("work here")));
    // The library in the program calls it what the list calls it.
    assert_eq!(report["key"], "maker.tool");
    let variables = &report["variables"];
    for (name, path) in [
        ("XR_RUNTIME_JSON", &runtime.openxr_manifest),
        ("VR_OVERRIDE", &runtime.openvr_folder),
        ("VR_CONFIG_PATH", &runtime.config),
        ("VR_LOG_PATH", &runtime.logs),
    ] {
        assert!(same(&variables[name], path), "{name} is {}", variables[name]);
    }
    for name in ["SteamAppId", "STEAMAPPUSER", "SteamAppUser", "VR_PATHREG_OVERRIDE"] {
        assert!(variables.get(name).is_none(), "{name} was passed on");
    }
    // Everything else is, so that it finds the same OpenVRX.
    assert_eq!(variables["OPENVRX_INSTANCE"], std::env::var("OPENVRX_INSTANCE").unwrap());
    assert_eq!(ended(&launched), 7);
    assert_eq!(launched.restarted_by_steam(), None);
    let last = library.registered()[0].last_launch;
    assert!(last > 1_700_000_000, "{last}");
}

#[test]
fn a_game_from_steam_believes_that_steam_started_it() {
    let pc = Pc::new("steam");
    // Steam's information is missing here, so the library beside the program
    // is the only sign of VR.
    let game = pc.program(r"steamapps\common\Cube World\cube.exe");
    pc.program(r"steamapps\common\Cube World\openvr_api.dll");
    let note = "\"AppState\" { \"appid\" \"12\" \"name\" \"Cube World\" \"StateFlags\" \"4\" \"installdir\" \"Cube World\" }";
    pc.write(r"steamapps\appmanifest_12.acf", note);
    let library = pc.library(Place::At(pc.0.clone()));
    let launched = library.launch("steam.app.12", &pc.runtime("runtime")).unwrap();
    let report = report(&game);
    assert_eq!(report["key"], "steam.app.12");
    for name in ["SteamAppId", "SteamGameId", "SteamOverlayGameId"] {
        assert_eq!(report["variables"][name], "12", "{name}");
    }
    assert!(same(&report["folder"], game.parent().unwrap()));
    assert_eq!(ended(&launched), 0);
    assert_eq!(launched.restarted_by_steam(), None);
}

#[test]
fn a_game_that_steam_started_again_is_recognised() {
    let pc = Pc::new("restart");
    let game = pc.program(r"steamapps\common\Cube\cube.exe");
    pc.program(r"steamapps\common\Cube\openvr_api.dll");
    pc.write(r"steamapps\appmanifest_12.acf", "\"AppState\" { \"StateFlags\" \"4\" \"installdir\" \"Cube\" }");
    let library = pc.library(Place::At(pc.0.clone()));
    let launched = library.launch("steam.app.12", &pc.runtime("runtime")).unwrap();
    report(&game);
    ended(&launched);

    // Started by somebody else it says nothing.
    let wait_until_stopped = |program: &Path| {
        std::fs::remove_file(game.with_extension("json")).unwrap();
        Command::new(program).args(["--start", r"steamapps\common\Cube\cube.exe", "--wait"]).spawn().unwrap()
    };
    let mut other = wait_until_stopped(&pc.program("other.exe"));
    report(&game);
    assert_eq!(launched.restarted_by_steam(), None);

    let mut steam = wait_until_stopped(&pc.program("steam.exe"));
    let second = report(&game)["pid"].as_u64().unwrap();
    assert_eq!(launched.restarted_by_steam().map(u64::from), Some(second));
    pc.write("stop", "");
    pc.write(r"steamapps\common\Cube\stop", "");
    other.wait().unwrap();
    steam.wait().unwrap();
}

#[test]
fn a_runtime_in_a_folder_with_other_letters_is_found() {
    let pc = Pc::new("letters");
    let program = pc.program("cube.exe");
    let library = pc.library(Place::Nowhere);
    library.add(&program, Some("Cube")).unwrap();
    let runtime = pc.runtime("Ünïcode folder");
    let launched = match library.launch("cube.exe", &runtime) {
        Ok(launched) => launched,
        Err(error) => {
            assert!(error.to_string().contains("English letters"), "{error}");
            eprintln!("skipped: this drive has no short names");
            return;
        }
    };
    let report = report(&program);
    let path = &report["variables"]["VR_OVERRIDE"];
    assert!(path.as_str().unwrap().is_ascii() && same(path, &runtime.openvr_folder), "{path}");
    assert_eq!(report["key"], "cube.exe");
    ended(&launched);
}

#[test]
fn a_start_can_be_taken_back() {
    let pc = Pc::new("cancel");
    let program = pc.program("slow.exe");
    let manifest = json!({ "applications": [ {
        "app_key": "maker.slow", "launch_type": "binary", "binary_path_windows": "slow.exe", "arguments": "--wait"
    } ] });
    let library = pc.library(Place::Nowhere);
    library.add_manifest(&pc.write("app.vrmanifest", &manifest.to_string()), true).unwrap();
    let launched = library.launch("maker.slow", &pc.runtime("runtime")).unwrap();
    report(&program);
    assert_eq!(launched.exit_code(), None);
    launched.end().unwrap();
    assert_eq!(ended(&launched), 1);
    launched.end().expect("nothing to do for one that has ended");
}

#[test]
fn a_program_that_wants_to_be_an_administrator_is_not_started_without_the_rights() {
    let pc = Pc::new("rights");
    let program = pc.program("admin.exe");
    pc.write(
        "admin.exe.manifest",
        r#"<?xml version="1.0" encoding="UTF-8"?><assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
        <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false"/></requestedPrivileges></security></trustInfo></assembly>"#,
    );
    let library = pc.library(Place::Nowhere);
    library.add(&program, None).unwrap();
    // Windows only refuses; it doesn't ask the user.
    match library.launch("admin.exe", &pc.runtime("runtime")) {
        Err(error) => assert!(error.to_string().contains("administrator rights"), "{error}"),
        Ok(launched) => {
            eprintln!("skipped: these tests have administrator rights, or Windows doesn't care about them");
            ended(&launched);
        }
    }
}

#[test]
fn an_application_made_from_a_template_starts_under_its_own_key() {
    let pc = Pc::new("template");
    let program = pc.program("player.exe");
    let template = json!({ "applications": [ {
        "app_key": "maker.player", "launch_type": "binary", "binary_path_windows": "player.exe", "is_template": true, "arguments": "--none"
    } ] });
    let library = pc.library(Place::Nowhere);
    library.add_manifest(&pc.write("app.vrmanifest", &template.to_string()), true).unwrap();
    let overrides = [("arguments".to_owned(), "\"film 1\"".to_owned()), ("name".to_owned(), "Film 1".to_owned())];
    let launched = library.launch_registered("maker.player", Some("maker.film1"), &overrides, "--loud", &pc.runtime("runtime")).unwrap();
    let report = report(&program);
    assert_eq!((&report["key"], &report["arguments"]), (&json!("maker.film1"), &json!(["film 1", "--loud"])));
    let all = library.registered();
    let film = all.iter().find(|one| one.key == "maker.film1").unwrap();
    assert!(film.instanced && !film.template && film.name == "Film 1" && film.last_launch > 0);
    ended(&launched);
    // The same again takes the place of the first.
    ended(&library.launch_registered("maker.player", Some("maker.film1"), &[], "", &pc.runtime("runtime")).unwrap());
    assert_eq!(library.registered().len(), 2);
}

#[test]
fn what_draws_a_world_is_remembered() {
    let pc = Pc::new("world");
    let program = pc.program("cube.exe");
    let panel = json!({ "applications": [ {
        "app_key": "maker.panel", "launch_type": "binary", "binary_path_windows": "cube.exe", "is_dashboard_overlay": true
    } ] });
    let library = pc.library(Place::Nowhere);
    library.add(&program, None).unwrap();
    assert!(!library.expects_world("cube.exe"), "nobody knows yet");
    assert!(library.may_draw_world("cube.exe"));
    library.remember_world("cube.exe", true);
    assert!(library.expects_world("cube.exe"));
    assert!(pc.library(Place::Nowhere).expects_world("cube.exe"), "also next time");
    library.remember_world("cube.exe", false);
    assert!(!library.expects_world("cube.exe") && !library.may_draw_world("cube.exe"));
    library.add_manifest(&pc.write("app.vrmanifest", &panel.to_string()), true).unwrap();
    assert!(!library.expects_world("maker.panel") && !library.expects_world("nobody"));
    assert!(!library.may_draw_world("maker.panel") && !library.may_draw_world("nobody"));

    // Whoever closes a game for this one asks first.
    let runtime = pc.runtime("runtime");
    library.check("cube.exe", &runtime).unwrap();
    std::fs::remove_file(&program).unwrap();
    assert!(library.check("cube.exe", &runtime).unwrap_err().to_string().contains("missing"));
    assert!(library.check("nobody", &runtime).is_err());
    assert!(!program.with_extension("json").exists(), "nothing was started");
}
