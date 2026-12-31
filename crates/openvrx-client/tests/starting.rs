//! Starting the runtime for a program, on Linux.  A shell plays a runtime that
//! ends at once.

#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use openvrx_client::identity::AppIdentity;
use openvrx_client::runtime::{ConnectOptions, RuntimeLink};
use openvrx_client::ClientError;
use openvrx_ipc::launch::RuntimeProgram;
use openvrx_ipc::protocol::INSTANCE_VARIABLE;

fn problem(start: bool) -> ClientError {
    let options = ConnectOptions { timeout: Duration::from_secs(10), ..ConnectOptions::application(AppIdentity::current(), start) };
    RuntimeLink::connect(&options).expect_err("there is no runtime")
}

/// One test, because it is about the variables of the whole process.
#[test]
fn a_runtime_is_started_as_if_the_user_had_done_it() {
    let folder = std::env::temp_dir().join(format!("openvrx-starting-{}", std::process::id()));
    std::env::set_var("OPENVRX_HOME", &folder);
    std::env::set_var(INSTANCE_VARIABLE, format!("starting-{}", std::process::id()));
    assert_eq!(problem(false), ClientError::NotRunning);
    assert!(matches!(problem(true), ClientError::StartFailed(text) if text.contains("never run on this PC")));

    let script = r#"echo "game $SteamAppId, libraries $LD_LIBRARY_PATH, home $OPENVRX_HOME" > "$0/said"; cut -d" " -f6 /proc/$$/stat > "$0/session"; echo $$ >> "$0/session"; exit 3"#;
    let arguments = vec!["-c".into(), script.into(), folder.to_string_lossy().into_owned()];
    RuntimeProgram { program: "/bin/sh".into(), arguments }.save().unwrap();
    std::env::set_var("SteamAppId", "480");
    std::env::set_var("LD_LIBRARY_PATH", "/games/libraries");
    let started = Instant::now();
    let error = problem(true);
    assert!(matches!(&error, ClientError::StartFailed(text) if text.contains("ended at once") && text.contains('3')), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
    let said = std::fs::read_to_string(folder.join("said")).unwrap();
    assert_eq!(said, format!("game , libraries , home {}\n", folder.display()), "nothing says that a game started it");
    // It leads a session of its own, so it doesn't end with the game's.
    let session = std::fs::read_to_string(folder.join("session")).unwrap();
    let (session, process) = session.trim().split_once('\n').unwrap();
    assert_eq!(session, process);
    std::fs::remove_dir_all(folder).unwrap();
}
