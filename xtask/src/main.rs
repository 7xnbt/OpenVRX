//! `cargo dist`: OpenVRX as people get it.  On Linux that is a package, see
//! `linux.rs`; on Windows it is one file:
//!
//! 1. Build the two libraries that VR programs load, and the `vrpathreg.exe`
//!    that drivers' installers run.
//! 2. Build the program with the libraries in it.
//! 3. Check that it needs nothing that a fresh Windows doesn't have.
//! 4. With `--art <pack>`, append a pack of device art.  `openvrx ctl pack`
//!    makes one from your SteamVR.  Such a file is for yourself: the art
//!    belongs to Valve and the makers of the devices.
//!
//! A signature goes on last, because it covers everything before it.
//!
//! `cargo shaders` is something else: see `shaders.rs`.

mod linux;
mod shaders;

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const TARGET: &str = "x86_64-pc-windows-msvc";
/// What the program carries and writes into its runtime folder.
const LIBRARIES: [&str; 3] = ["openvrx_openvr.dll", "openvrx_openxr.dll", "vrpathreg.exe"];
const USAGE: &str = "cargo dist [--art <pack>] [--out <file>] [--offline]";

#[derive(Default)]
struct Options {
    art: Option<PathBuf>,
    out: Option<PathBuf>,
    offline: bool,
}

fn options() -> Result<Options, String> {
    let mut options = Options::default();
    let mut arguments = env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        let mut file = || arguments.next().map(PathBuf::from).ok_or(USAGE.to_owned());
        match argument.to_string_lossy().as_ref() {
            "--art" => options.art = Some(file()?),
            "--out" => options.out = Some(file()?),
            "--offline" => options.offline = true,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(options)
}

/// The user's folder.
fn home() -> Option<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// Where Cargo keeps the source of the packages.
fn cargo_home() -> Option<PathBuf> {
    env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| Some(home()?.join(".cargo")))
}

/// Everything is compiled into the files, and no path of this PC is.
fn flags(root: &Path) -> String {
    let mut flags = Vec::new();
    if cfg!(windows) {
        flags.push("-Ctarget-feature=+crt-static".to_owned());
    }
    flags.push(format!("--remap-path-prefix={}=openvrx", root.display()));
    if let Some(cargo) = cargo_home() {
        flags.push(format!("--remap-path-prefix={}=cargo", cargo.display()));
    }
    flags.join("\x1f")
}

/// What goes wrong with a file, in words.
fn failed(what: &Path) -> impl FnOnce(io::Error) -> String {
    let what = what.display().to_string();
    move |e| format!("{what}: {e}")
}

fn build(root: &Path, folder: &Path, target: &str, packages: &[&str], options: &Options, embed: Option<&Path>) -> Result<(), String> {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or("cargo".into()));
    cargo.current_dir(root).args(["build", "--release", "--target", target, "--target-dir"]).arg(folder);
    for package in packages {
        cargo.args(["--package", package]);
    }
    if options.offline {
        cargo.arg("--offline");
    }
    cargo.env("CARGO_ENCODED_RUSTFLAGS", flags(root)).env_remove("RUSTFLAGS");
    if cfg!(not(windows)) {
        // On Windows it is in a file of its own.
        cargo.env("CARGO_PROFILE_RELEASE_STRIP", "debuginfo");
    }
    if let Some(embed) = embed {
        cargo.env("OPENVRX_EMBED_DIR", embed);
    }
    let status = cargo.status().map_err(|e| format!("cargo can't be started: {e}"))?;
    status.success().then_some(()).ok_or_else(|| format!("{} can't be built", packages.join(" and ")))
}

/// The start of a path into the user's folder, if the file has one: whoever
/// gets the program shouldn't read the user's name in it.
fn path_of_this_pc(file: &[u8]) -> Option<String> {
    let name = env::var("USERNAME").ok().filter(|name| !name.is_empty())?;
    let paths = [format!("\\Users\\{name}\\"), format!("/Users/{name}/")];
    let wide = |text: &str| text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    paths.into_iter().find(|path| mentions(file, path.as_bytes()) || mentions(file, &wide(path)))
}

/// Whether the text is in the file, in any case.
fn mentions(file: &[u8], text: &[u8]) -> bool {
    file.windows(text.len()).any(|part| part.eq_ignore_ascii_case(text))
}

fn dist() -> Result<(), String> {
    let options = options()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no workspace")?;
    let folder = root.join("target").join("dist");
    if cfg!(windows) {
        return windows(root, &folder, options);
    }
    linux::dist(root, &folder, &options)
}

/// Whether the program has these files of a folder in it.
fn carries(program: &[u8], embed: &Path, names: &[&str]) -> Result<(), String> {
    for name in names {
        let library = fs::read(embed.join(name)).map_err(failed(&embed.join(name)))?;
        let head = &library[..library.len().min(4096)];
        let inside = program.windows(head.len()).position(|part| part == head).is_some_and(|at| program[at..].starts_with(&library));
        if !inside {
            return Err(format!("{name} isn't in the program"));
        }
    }
    Ok(())
}

fn windows(root: &Path, folder: &Path, options: Options) -> Result<(), String> {
    let built = folder.join(TARGET).join("release");

    build(root, folder, TARGET, &["openvrx-openvr", "openvrx-openxr", "openvrx-vrpathreg"], &options, None)?;
    let embed = folder.join("embed");
    fs::create_dir_all(&embed).map_err(failed(&embed))?;
    for name in LIBRARIES {
        fs::copy(built.join(name), embed.join(name)).map_err(failed(&built.join(name)))?;
    }
    build(root, folder, TARGET, &["openvrx"], &options, Some(&embed))?;

    let program = built.join("openvrx.exe");
    let mut content = fs::read(&program).map_err(failed(&program))?;
    carries(&content, &embed, &LIBRARIES)?;
    if mentions(&content, b"vcruntime140") || mentions(&content, b"msvcp140") {
        return Err("the program needs the Visual C++ runtime, which not every PC has".into());
    }
    if let Some(path) = path_of_this_pc(&content) {
        return Err(format!("the program contains paths of this PC ({path}...)"));
    }
    if let Some(art) = &options.art {
        let pack = fs::read(art).map_err(failed(art))?;
        if !(pack.starts_with(b"OVXPACK1") && pack.ends_with(b"OVXPEND1")) {
            return Err(format!("{} is no pack of device art", art.display()));
        }
        content.extend_from_slice(&pack);
    }
    let out = options.out.unwrap_or_else(|| folder.join("openvrx.exe"));
    let mut file = fs::File::create(&out).map_err(failed(&out))?;
    file.write_all(&content).map_err(failed(&out))?;
    println!("{} ({:.1} MB)", out.display(), content.len() as f64 / 1e6);
    if options.art.is_some() {
        println!("It contains device art of Valve and others. Keep it to yourself.");
    }
    Ok(())
}

/// `cargo shaders [--check]`.
fn shaders(arguments: &[String]) -> Result<(), String> {
    let only_check = match arguments {
        [] => false,
        [check] if check == "--check" => true,
        _ => return Err("cargo shaders [--check]".into()),
    };
    shaders::run(Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no workspace")?, only_check)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args_os().skip(1).map(|argument| argument.to_string_lossy().into_owned()).collect();
    let done = match arguments.split_first() {
        Some((first, rest)) if first == "shaders" => shaders(rest),
        _ => dist(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}
