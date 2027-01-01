//! The package for Linux: one folder with the program, its entry for the menu
//! and the texts, in a `.tar.gz`.  The program carries the two libraries that VR
//! programs load, and the `vrpathreg` that drivers' installers run, as it does
//! on Windows, and writes them into its own folder.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::{build, cargo_home, carries, failed, home, mentions, Options};

const TARGET: &str = "x86_64-unknown-linux-gnu";
/// What the program carries and writes into its runtime folder.
const LIBRARIES: [&str; 3] = ["libopenvrx_openvr.so", "libopenvrx_openxr.so", "vrpathreg"];
/// Files of the source, and their names in the package.
const FILES: [(&str, &str); 5] = [
    ("xtask/linux/openvrx.desktop", "openvrx.desktop"),
    ("assets/brand/openvrx-icon-256.png", "openvrx.png"),
    ("LICENSE-MIT", "LICENSE-MIT"),
    ("LICENSE-APACHE", "LICENSE-APACHE"),
    ("THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt"),
];
const README: &str = "README-LINUX.txt";
/// Parts of glibc, whose version the package's text names.
const GLIBC: [&str; 3] = ["libc.so.6", "libm.so.6", "ld-linux-x86-64.so.2"];
/// What the libraries may need besides.  They are loaded into games, in the
/// container of Steam too, where nobody has read which packages are missing.
const EVERYWHERE: &str = "libgcc_s.so.1";

/// Build the program and pack it.
pub fn dist(root: &Path, folder: &Path, options: &Options) -> Result<(), String> {
    if options.art.is_some() {
        return Err("--art is only for Windows".into());
    }
    let built = folder.join(TARGET).join("release");
    build(root, folder, TARGET, &["openvrx-openvr", "openvrx-openxr", "openvrx-vrpathreg"], options, None)?;
    let embed = folder.join("embed");
    fs::create_dir_all(&embed).map_err(failed(&embed))?;
    for name in LIBRARIES {
        fs::copy(built.join(name), embed.join(name)).map_err(failed(&built.join(name)))?;
        for library in libraries(&embed.join(name))? {
            if !GLIBC.contains(&library.as_str()) && library != EVERYWHERE {
                return Err(format!("{name} needs {library}, which not every game has"));
            }
        }
    }
    build(root, folder, TARGET, &["openvrx"], options, Some(&embed))?;
    let program = built.join("openvrx");
    let content = fs::read(&program).map_err(failed(&program))?;
    carries(&content, &embed, &LIBRARIES)?;
    if let Some(path) = path_of_this_pc(&content, root) {
        return Err(format!("the program contains paths of this PC ({path}...)"));
    }

    // What it carries names its versions in there, too.
    let glibc = glibc(&content).ok_or("the program doesn't say which glibc it needs")?;
    let readme = root.join("xtask").join("linux").join(README);
    let text = fs::read_to_string(&readme).map_err(failed(&readme))?;
    let text = text.replace("{version}", env!("CARGO_PKG_VERSION")).replace("{glibc}", &format!("2.{glibc}"));
    for library in libraries(&program)? {
        if !GLIBC.contains(&library.as_str()) && !text.contains(&library) {
            return Err(format!("the program needs {library}, and {README} doesn't say so"));
        }
    }

    let name = format!("openvrx-{}-linux-x86_64", env!("CARGO_PKG_VERSION"));
    let package = folder.join(&name);
    if package.exists() {
        fs::remove_dir_all(&package).map_err(failed(&package))?;
    }
    fs::create_dir_all(&package).map_err(failed(&package))?;
    // Only `copy` keeps that a file may be run.
    fs::copy(&program, package.join("openvrx")).map_err(failed(&package))?;
    for (from, to) in FILES {
        let from = root.join(from);
        let content = fs::read(&from).map_err(failed(&from))?;
        fs::write(package.join(to), content).map_err(failed(&package))?;
    }
    fs::write(package.join(README), text).map_err(failed(&package))?;

    let out = options.out.clone().unwrap_or_else(|| folder.join(format!("{name}.tar.gz")));
    // Without the name of the user who packs it.
    let mut tar = Command::new("tar");
    tar.args(["--owner=0", "--group=0", "--numeric-owner", "--sort=name", "-czf"]).arg(&out).arg("-C").arg(folder).arg(&name);
    let status = tar.status().map_err(|e| format!("tar can't be started: {e}"))?;
    if !status.success() {
        return Err(format!("{} can't be packed", out.display()));
    }
    let size = fs::metadata(&out).map_err(failed(&out))?.len();
    println!("{} ({:.1} MB), for glibc 2.{glibc} and newer", out.display(), size as f64 / 1e6);
    Ok(())
}

/// A folder of this PC that the file names: that of the source, of Cargo or of
/// the user.
fn path_of_this_pc(file: &[u8], root: &Path) -> Option<String> {
    // `/root` tells nothing about anybody, and D-Bus has objects below a
    // `/root/` too.
    let home = home().filter(|home| home != Path::new("/root"));
    let folders = [Some(root.to_owned()), cargo_home(), home];
    let mut paths = folders.into_iter().flatten().map(|folder| format!("{}/", folder.display()));
    paths.find(|path| mentions(file, path.as_bytes()))
}

/// The newest `GLIBC_2.<number>` that the program asks for.
fn glibc(program: &[u8]) -> Option<u32> {
    const VERSION: &[u8] = b"GLIBC_2.";
    let digits = |at: usize| program[at..].iter().take_while(|byte| byte.is_ascii_digit()).fold(0, |number, byte| number * 10 + u32::from(byte - b'0'));
    let starts = program.windows(VERSION.len()).enumerate().filter(|(_, part)| *part == VERSION);
    starts.map(|(at, _)| digits(at + VERSION.len())).max()
}

/// The libraries that the program can't start without.
fn libraries(program: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("readelf").args(["-d", "-W"]).arg(program).env("LC_ALL", "C").output();
    let output = output.map_err(|e| format!("readelf can't be started: {e}"))?;
    let name = |line: &str| Some(line.split_once("(NEEDED)")?.1.split_once('[')?.1.split_once(']')?.0.to_owned());
    let found: Vec<String> = String::from_utf8_lossy(&output.stdout).lines().filter_map(name).collect();
    (output.status.success() && !found.is_empty()).then_some(found).ok_or_else(|| "readelf can't read the program".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_glibc_counts() {
        assert_eq!(glibc(b"\0GLIBC_2.2.5\0GLIBC_2.34\0GLIBC_2.4\0GLIBC_PRIVATE\0"), Some(34));
        assert_eq!(glibc(b"\0GCC_3.0\0GLIBC_2"), None);
        assert_eq!(glibc(b"GLIBC_2.35"), Some(35));
    }
}
