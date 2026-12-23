//! The real runtime without the app, and a stand-in for SteamVR: this test
//! program copied into a made-up SteamVR folder.  The PC's own SteamVR and its
//! registration are never touched: `VR_PATHREG_OVERRIDE` names a file of the
//! test, and then only the SteamVR in that file counts.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use openvrx_client::{AppIdentity, ConnectOptions, RuntimeLink};
use openvrx_compat::steamvr;
use openvrx_ipc::protocol::{ClientKind, INSTANCE_VARIABLE};
use openvrx_ipc::session::{AppApi, AppKind};

/// Makes a copy of this program play SteamVR.
const STAND_IN: &str = "OPENVRXD_STEAMVR_STAND_IN";
/// What Windows says when a file is open and not shared.
const SHARING_VIOLATION: i32 = 32;

/// A process that ends with the test.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_steamvr(server: &Path) -> std::io::Result<Running> {
    let mut command = Command::new(server);
    command.args(["--exact", "stand_in", "--ignored"]).env(STAND_IN, "1");
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(Running)
}

fn is_held(server: &Path) -> bool {
    std::fs::File::open(server).is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION))
}

#[test]
fn a_runtime_that_no_program_uses_makes_way_for_steamvr() {
    if steamvr::runs(&steamvr::processes().unwrap()) {
        eprintln!("skipped: SteamVR runs on this PC");
        return;
    }
    let folder = std::env::temp_dir().join(format!("openvrxd-steamvr-instead-{}", std::process::id()));
    // What an earlier run left behind may be missing.
    let _ = std::fs::remove_dir_all(&folder);
    let (home, install, path_file) = (folder.join("OpenVRX"), folder.join("SteamVR"), folder.join("openvrpaths.vrpath"));
    let server: PathBuf = install.join(r"bin\win64\vrserver.exe");
    std::fs::create_dir_all(server.parent().unwrap()).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
    let paths = serde_json::json!({ "jsonid": "vrpathreg", "runtime": [install], "version": 1 });
    std::fs::write(&path_file, paths.to_string()).unwrap();
    std::env::set_var("OPENVRX_HOME", &home);
    std::env::set_var(INSTANCE_VARIABLE, format!("steamvr-instead-{}", std::process::id()));
    std::env::set_var("VR_PATHREG_OVERRIDE", &path_file);

    let mut runtime = Running(
        Command::new(env!("CARGO_BIN_EXE_openvrxd"))
            .args(["--simulate", "vive", "--no-compositor"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let log = || std::fs::read_to_string(home.join("logs/openvrxd.log")).unwrap_or_default();
    let wait = |what: &str, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "waited in vain for {what}\n{}", log());
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    let connect = |key: &str| {
        let identity = AppIdentity { app_key: key.into(), ..AppIdentity::current() };
        let options = ConnectOptions { identity, client: ClientKind::Application, start_runtime: false, timeout: Duration::from_secs(5) };
        RuntimeLink::connect(&options)
    };
    // A program that is connected, though it has no session yet.
    let mut program = None;
    wait("the runtime", &mut || {
        program = connect("some.game").ok();
        program.is_some()
    });
    // Tools that draw nothing, as drivers start them; they stay to the end.
    let tools = [AppKind::Background, AppKind::Utility].map(|kind| {
        let link = connect("some.tool").unwrap();
        let session = link.open_session(AppApi::OpenVr, kind, Some("Some Tool")).unwrap();
        (link, session)
    });
    wait("SteamVR to be held", &mut || is_held(&server));
    assert!(start_steamvr(&server).is_err(), "Windows refuses to start it");
    drop(program);
    wait("SteamVR to be free", &mut || !is_held(&server));
    assert!(runtime.0.try_wait().unwrap().is_none(), "it goes on without a game");

    let mut steamvr = start_steamvr(&server).unwrap();
    let mut status = None;
    wait("the runtime to end", &mut || {
        status = runtime.0.try_wait().unwrap();
        status.is_some()
    });
    assert_eq!(status.unwrap().code(), Some(0), "it ends properly\n{}", log());
    assert!(log().contains("the runtime ends, so that SteamVR gets the headset"), "{}", log());
    assert!(steamvr.0.try_wait().unwrap().is_none(), "SteamVR isn't touched");
    drop((steamvr, tools));
    // Only tidying up.
    let _ = std::fs::remove_dir_all(&folder);
}

/// Not a test of its own: what a copy of this program does as SteamVR.
#[test]
#[ignore = "started by another test"]
fn stand_in() {
    if std::env::var_os(STAND_IN).is_some() {
        std::thread::sleep(Duration::from_secs(40));
    }
}
