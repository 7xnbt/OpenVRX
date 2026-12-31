//! The package for macOS: an app for Apple's and Intel's processors with the
//! texts beside it, in a `.zip`.
//!
//! It is signed without a name, which Apple's processors ask of every program.
//! Nobody has paid Apple to vouch for it, so macOS asks before it opens it the
//! first time; the text in the package says how to go on.
//!
//! `THIRD-PARTY-NOTICES.txt` in the source lists the crates of the Windows and
//! the Linux program.  What only this one contains is added while it is packed.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{build, cargo_home, failed, home, mentions, Options};

/// The kinds of processor.
const TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
/// The oldest macOS it is made for.
pub const OLDEST: &str = "11.0";
/// Files of the source that go into it as they are.
const FILES: [&str; 2] = ["LICENSE-MIT", "LICENSE-APACHE"];
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const README: &str = "README-MACOS.txt";
/// The sizes of the icon, and which of the pictures each one is.
const ICONS: [(&str, u32); 10] = [
    ("16x16", 16),
    ("16x16@2x", 32),
    ("32x32", 32),
    ("32x32@2x", 64),
    ("128x128", 128),
    ("128x128@2x", 256),
    ("256x256", 256),
    ("256x256@2x", 512),
    ("512x512", 512),
    ("512x512@2x", 1024),
];

/// Build the program for both processors and pack it.
pub fn dist(root: &Path, folder: &Path, options: &Options) -> Result<(), String> {
    if options.art.is_some() {
        return Err("--art is only for Windows".into());
    }
    let version = env!("CARGO_PKG_VERSION");
    let name = format!("openvrx-{version}-macos");
    let package = folder.join(&name);
    if package.exists() {
        fs::remove_dir_all(&package).map_err(failed(&package))?;
    }
    let contents = package.join("OpenVRX.app").join("Contents");
    for part in ["MacOS", "Resources"] {
        fs::create_dir_all(contents.join(part)).map_err(failed(&contents))?;
    }

    let mut both = Command::new("lipo");
    both.arg("-create").arg("-output").arg(contents.join("MacOS").join("openvrx"));
    for target in TARGETS {
        build(root, folder, target, &["openvrx"], options, None)?;
        let program = folder.join(target).join("release").join("openvrx");
        let content = fs::read(&program).map_err(failed(&program))?;
        let folders = [Some(root.to_owned()), cargo_home(), home()];
        let paths = folders.into_iter().flatten().map(|folder| format!("{}/", folder.display()));
        if let Some(path) = paths.into_iter().find(|path| mentions(&content, path.as_bytes())) {
            return Err(format!("the program contains paths of this Mac ({path}...)"));
        }
        both.arg(&program);
    }
    run(&mut both)?;

    let iconset = folder.join("openvrx.iconset");
    fs::create_dir_all(&iconset).map_err(failed(&iconset))?;
    for (size, pixels) in ICONS {
        let from = root.join(format!("assets/brand/openvrx-icon-{pixels}.png"));
        fs::copy(&from, iconset.join(format!("icon_{size}.png"))).map_err(failed(&from))?;
    }
    run(Command::new("iconutil").args(["--convert", "icns", "--output"]).arg(contents.join("Resources").join("openvrx.icns")).arg(&iconset))?;
    let filled = |file: &str| {
        let file = root.join("xtask").join("macos").join(file);
        let text = fs::read_to_string(&file).map_err(failed(&file))?;
        Ok::<_, String>(text.replace("{version}", version).replace("{oldest}", OLDEST))
    };
    fs::write(contents.join("Info.plist"), filled("Info.plist")?).map_err(failed(&contents))?;
    // After everything else that is in it.
    run(Command::new("codesign").args(["--force", "--sign", "-"]).arg(package.join("OpenVRX.app")))?;

    fs::write(package.join(README), filled(README)?).map_err(failed(&package))?;
    for name in FILES {
        fs::copy(root.join(name), package.join(name)).map_err(failed(&root.join(name)))?;
    }
    let known = fs::read_to_string(root.join(NOTICES)).map_err(failed(&root.join(NOTICES)))?;
    let more = notices(&known, &crates(root)?, &sources()?)?;
    fs::write(package.join(NOTICES), known + &more).map_err(failed(&package))?;
    let out = options.out.clone().unwrap_or_else(|| folder.join(format!("{name}.zip")));
    // Apple's own way, which keeps the signature.
    run(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&package).arg(&out))?;
    let size = fs::metadata(&out).map_err(failed(&out))?.len();
    println!("{} ({:.1} MB), for macOS {OLDEST} and newer", out.display(), size as f64 / 1e6);
    Ok(())
}

/// The crates in the program, one in a line: name, version, licence, address.
fn crates(root: &Path) -> Result<String, String> {
    let mut all = String::new();
    for target in TARGETS {
        let mut tree = Command::new(env::var_os("CARGO").unwrap_or("cargo".into()));
        tree.current_dir(root).args(["tree", "--offline", "--package", "openvrx", "--edges", "normal", "--prefix", "none"]);
        let output = tree.args(["--target", target, "--format", "{p}|{l}|{r}"]).output().map_err(|e| format!("cargo can't be started: {e}"))?;
        if !output.status.success() {
            return Err(format!("cargo doesn't list the crates: {}", String::from_utf8_lossy(&output.stderr)));
        }
        all += &String::from_utf8_lossy(&output.stdout);
    }
    Ok(all)
}

/// The folders with the source of downloaded crates.
fn sources() -> Result<Vec<PathBuf>, String> {
    let folder = cargo_home().ok_or("Cargo has no folder")?.join("registry").join("src");
    list(&folder)
}

/// What is in a folder, in order.
fn list(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(folder).map_err(failed(folder))?;
    let mut paths = entries.map(|entry| entry.map(|entry| entry.path())).collect::<Result<Vec<_>, _>>().map_err(failed(folder))?;
    paths.sort();
    Ok(paths)
}

/// The files with a crate's licences.
fn licences(sources: &[PathBuf], folder: &str) -> Result<Vec<PathBuf>, String> {
    let home = sources.iter().map(|source| source.join(folder)).find(|home| home.is_dir()).ok_or_else(|| format!("{folder} isn't there"))?;
    let mut found = Vec::new();
    for path in list(&home)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if !["license", "licence", "copying", "copyright", "notice", "unlicense"].iter().any(|start| name.starts_with(start)) {
            continue;
        }
        if path.is_dir() {
            found.extend(list(&path)?.into_iter().filter(|path| path.is_file()));
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

/// The part of the notices about crates that aren't in them yet.
fn notices(known: &str, crates: &str, sources: &[PathBuf]) -> Result<String, String> {
    let listed: Vec<&str> = known.lines().filter_map(|line| Some(line.split_once("  -  ")?.0)).collect();
    let mut new = BTreeMap::new();
    for line in crates.lines().filter(|line| !line.is_empty()) {
        let line = line.replace(" (*)", "");
        let mut parts = line.split('|');
        let (package, licence, address) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let mut words = package.split_whitespace();
        let (Some(name), Some(version)) = (words.next(), words.next()) else {
            return Err(format!("cargo lists something else: {line}"));
        };
        let version = version.trim_start_matches('v');
        // OpenVRX's own have a folder after the version.
        let own = words.any(|word| word.starts_with('(') && word != "(proc-macro)");
        if !own && !listed.contains(&format!("{name} {version}").as_str()) {
            new.insert(format!("{name} {version}"), (licence.to_owned(), address.to_owned()));
        }
    }
    let line = "=".repeat(80);
    let mut text = format!("\n{line}\nRust crates that only the macOS program contains ({})\n{line}\n\n", new.len());
    let mut texts: Vec<(String, Vec<String>)> = Vec::new();
    let mut without = String::new();
    for (name, (licence, address)) in &new {
        text += &format!("{name}  -  {licence}");
        text += &if address.is_empty() { "\n".to_owned() } else { format!("  -  {address}\n") };
        let files = licences(sources, &name.replace(' ', "-"))?;
        if files.is_empty() {
            without += &format!("{name}: {licence}\n");
        }
        for file in files {
            let words = String::from_utf8_lossy(&fs::read(&file).map_err(failed(&file))?).replace("\r\n", "\n").trim().to_owned();
            let who = format!("{name} ({})", file.file_name().unwrap_or_default().to_string_lossy());
            match texts.iter_mut().find(|(known, _)| *known == words) {
                Some((_, all)) => all.push(who),
                None => texts.push((words, vec![who])),
            }
        }
    }
    text += &format!("\n{line}\nTheir licence texts\n{line}\n\n");
    for (words, who) in texts {
        text += &format!("--- {}\n\n{words}\n\n", who.join(",\n    "));
    }
    if !without.is_empty() {
        text += "--- Crates whose package has no licence file; their manifest names the\n--- licence. The terms of MIT and Apache-2.0 are in LICENSE-MIT and\n--- LICENSE-APACHE.\n\n";
        text += &without;
    }
    Ok(text)
}

fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|e| format!("{name} can't be started: {e}"))?;
    status.success().then_some(()).ok_or_else(|| format!("{name} has failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates_that_the_notices_dont_have_are_added_with_their_licences() {
        let source = env::temp_dir().join(format!("openvrx-notices-{}", std::process::id()));
        for (file, text) in [("a-1.0.0/LICENSE-MIT", "words of a\r\n"), ("b-2.0.0/licenses/MIT.txt", "words of a"), ("c-3.0.0/readme.md", "none")] {
            let file = source.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let tree = "openvrx v0.1.3 (/work/bins/openvrx)|MIT|\nknown v0.5.0|MIT|\na v1.0.0|MIT|https://a\nb v2.0.0 (proc-macro)|MIT|\nc v3.0.0|Zlib|\na v1.0.0 (*)|MIT|https://a\n";
        let text = notices("known 0.5.0  -  MIT\n", tree, std::slice::from_ref(&source));
        let missing = notices("", "d v4.0.0|MIT|", std::slice::from_ref(&source));
        fs::remove_dir_all(&source).unwrap();
        let text = text.unwrap();
        assert!(text.contains("macOS program contains (3)\n"), "{text}");
        assert!(text.contains("\na 1.0.0  -  MIT  -  https://a\nb 2.0.0  -  MIT\nc 3.0.0  -  Zlib\n"), "{text}");
        assert!(text.contains("--- a 1.0.0 (LICENSE-MIT),\n    b 2.0.0 (MIT.txt)\n\nwords of a\n\n"), "{text}");
        assert!(text.ends_with("LICENSE-APACHE.\n\nc 3.0.0: Zlib\n"), "{text}");
        assert!(missing.is_err(), "a crate without its source can't be left out quietly");
    }

    #[test]
    fn the_pictures_of_the_icon_are_there() {
        let brand = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/brand");
        for (_, pixels) in ICONS {
            assert!(brand.join(format!("openvrx-icon-{pixels}.png")).is_file(), "{pixels}");
        }
    }
}
