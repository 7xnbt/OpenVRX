//! The program as it was built, in the role of an installer that a running
//! OpenVRX has downloaded and started.
#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_openvrx");

/// A folder for one test, deleted after it.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let folder = std::env::temp_dir().join(format!("openvrx-program-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Temp(folder)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where Windows looks for the libraries that a program can't start without,
/// as the program itself says (`DependentLoadFlags`).  0: in the program's own
/// folder first.
fn looks_for_libraries_in(program: &[u8]) -> u16 {
    let short = |at: usize| usize::from(u16::from_le_bytes([program[at], program[at + 1]]));
    let long = |at: usize| u32::from_le_bytes(program[at..at + 4].try_into().unwrap()) as usize;
    let header = long(0x3c);
    assert_eq!(&program[header..header + 4], b"PE\0\0");
    let (sections, optional) = (short(header + 6), header + 24);
    // The load configuration is entry 10 of the directories in a 64-bit
    // program.  Its address is one in memory; the sections lead to the file.
    let address = long(optional + 112 + 10 * 8);
    let mut starts = (0..sections).map(|section| optional + short(header + 20) + section * 40);
    let section = starts.find(|at| (long(at + 12)..long(at + 12) + long(at + 8)).contains(&address)).expect("a load configuration");
    let configuration = address - long(section + 12) + long(section + 20);
    short(configuration + 0x4e) as u16
}

#[track_caller]
fn assert_looks_only_in_system32() {
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u16 = 0x800;
    assert_eq!(looks_for_libraries_in(&std::fs::read(PROGRAM).unwrap()), LOAD_LIBRARY_SEARCH_SYSTEM32);
}

#[test]
fn the_libraries_for_the_start_come_only_from_windows() {
    assert_looks_only_in_system32();
}

/// The OpenVRX that started it closes only when it has seen the first line in
/// the log, and gives up after 15 seconds.
#[test]
fn an_installer_says_at_once_that_it_is_there() {
    // Without that, Windows would show an error about the library below.
    assert_looks_only_in_system32();
    let temp = Temp::new("sign");
    let installer = temp.0.join("openvrx-9.9.9-setup.exe");
    std::fs::hard_link(PROGRAM, &installer).or_else(|_| std::fs::copy(PROGRAM, &installer).map(drop)).unwrap();
    // The program needs one with this name, but not this one.
    std::fs::write(temp.0.join("dxgi.dll"), "a download that is no library").unwrap();

    let log = temp.0.join("logs").join("update.log");
    let since = Instant::now();
    let mut process = Command::new(&installer)
        .arg("--update")
        .arg("--exe")
        .arg(temp.0.join("openvrx.exe"))
        // This process doesn't end, so nothing is replaced.
        .args(["--wait-pid", &std::process::id().to_string()])
        .arg("--log")
        .arg(&log)
        .arg("--result")
        .arg(temp.0.join("result.json"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut said = String::new();
    while !said.contains('\n') && since.elapsed() < Duration::from_secs(15) && process.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(5));
        said = std::fs::read_to_string(&log).unwrap_or_default();
    }
    // Its window would open after three seconds.
    process.kill().unwrap();
    process.wait().unwrap();
    eprintln!("the first line came after {:?}", since.elapsed());
    assert!(said.lines().next().is_some_and(|line| line.contains("updating ") && line.contains("openvrx.exe")), "{said:?}");
}
