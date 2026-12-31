//! `vrpathreg.exe` (`vrpathreg` on Linux) in OpenVRX's runtime folder.
//!
//! Installers of SteamVR drivers ask OpenVR where the runtime is and run
//! `bin\win64\vrpathreg.exe adddriver <folder>` (`bin/linux64/vrpathreg` on
//! Linux) from there.  While OpenVRX
//! acts as SteamVR that folder is OpenVRX's, so this program is found
//! instead of SteamVR's.  It does what SteamVR's does with drivers: it lists
//! them in `external_drivers` of `openvrpaths.vrpath`, the file that SteamVR
//! and OpenVRX both read.  A driver installed that way works in both.
//!
//! Which runtime programs use is OpenVRX's setting "Act as SteamVR", so
//! `setruntime` is refused rather than done behind its back.  Other commands
//! of SteamVR's tool that this one doesn't have say so and fail.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Map, Value};

/// Like SteamVR's tool, tests and second copies of OpenVR can name another
/// file.
const OVERRIDE: &str = "VR_PATHREG_OVERRIDE";
const MANIFEST: &str = "driver.vrdrivermanifest";
const KEY: &str = "external_drivers";

const USAGE: &str = "\
OpenVRX's vrpathreg: registers SteamVR drivers, for SteamVR and OpenVRX alike.

  vrpathreg show                           what is registered
  vrpathreg adddriver <folder>             register the driver in this folder
  vrpathreg removedriver <folder>          unregister the driver in this folder
  vrpathreg removedriverswithname <name>   unregister every driver of this name

Which runtime programs use is set in OpenVRX: Settings, Startup / Shutdown,
\"Act as SteamVR while OpenVRX runs\".";

fn path_file() -> Result<PathBuf, String> {
    if let Some(file) = std::env::var_os(OVERRIDE).filter(|file| !file.is_empty()) {
        return Ok(PathBuf::from(file));
    }
    Ok(base()?.join("openvr").join("openvrpaths.vrpath"))
}

#[cfg(windows)]
fn base() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA isn't set, so OpenVR's file can't be found")?;
    Ok(PathBuf::from(base))
}

#[cfg(not(windows))]
fn base() -> Result<PathBuf, String> {
    let whole = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
    let base = whole("XDG_CONFIG_HOME").or_else(|| Some(whole("HOME")?.join(".config")));
    base.ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set, so OpenVR's file can't be found".to_owned())
}

/// The file's content; an empty object when there is no file yet.
fn read(file: &Path) -> Result<Map<String, Value>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(format!("{} can't be read: {error}", file.display())),
    };
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(format!("{} isn't a JSON object; it's left as it is", file.display())),
        Err(error) => Err(format!("{} isn't valid JSON ({error}); it's left as it is", file.display())),
    }
}

/// Write the whole file at once, so that no reader ever sees half of it.
fn write(file: &Path, content: &Map<String, Value>) -> Result<(), String> {
    let mut text = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"\t");
    let mut serializer = serde_json::Serializer::with_formatter(&mut text, formatter);
    serde::Serialize::serialize(content, &mut serializer).map_err(|e| e.to_string())?;
    text.extend_from_slice(b"\n");
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{} can't be made: {e}", folder.display()))?;
    }
    let new = file.with_extension("vrpath.new");
    std::fs::write(&new, &text).map_err(|e| format!("{} can't be written: {e}", new.display()))?;
    std::fs::rename(&new, file).map_err(|e| format!("{} can't be replaced: {e}", file.display()))
}

fn drivers(content: &Map<String, Value>) -> Vec<String> {
    content.get(KEY).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// Windows doesn't tell upper from lower case, and some write a slash at the
/// end.
#[cfg(windows)]
fn same(a: &str, b: &str) -> bool {
    let plain = |path: &str| path.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    plain(a) == plain(b)
}

/// Some write a slash at the end.
#[cfg(not(windows))]
fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// The name a driver gives itself, or its folder's.
fn name_of(folder: &Path) -> String {
    let named = std::fs::read_to_string(folder.join(MANIFEST))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|manifest| manifest.get("name").and_then(Value::as_str).map(str::to_owned));
    named.unwrap_or_else(|| folder.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

fn absolute(folder: &OsString) -> Result<String, String> {
    let path = std::path::absolute(Path::new(folder)).map_err(|e| format!("{} isn't a folder name: {e}", Path::new(folder).display()))?;
    Ok(path.to_string_lossy().trim_end_matches(if cfg!(windows) { &['\\', '/'][..] } else { &['/'] }).to_owned())
}

fn show(file: &Path) -> Result<(), String> {
    let content = read(file)?;
    let first = |key: &str| content.get(key).and_then(Value::as_array).and_then(|list| list.first()).and_then(Value::as_str).unwrap_or("").to_owned();
    println!("Runtime path = {}", first("runtime"));
    println!("Config path = {}", first("config"));
    println!("Log path = {}", first("log"));
    println!("External Drivers:");
    for driver in drivers(&content) {
        println!("\t{} : {driver}", name_of(Path::new(&driver)));
    }
    Ok(())
}

/// Change the list of drivers, and write the file only when it changed.
fn change(file: &Path, edit: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
    let mut content = read(file)?;
    let before = drivers(&content);
    let mut after = before.clone();
    edit(&mut after);
    if after == before {
        return Ok(());
    }
    content.insert(KEY.to_owned(), Value::Array(after.into_iter().map(Value::String).collect()));
    write(file, &content)
}

fn run(arguments: &[OsString]) -> Result<(), String> {
    let file = path_file()?;
    let command = arguments.first().map(|a| a.to_string_lossy().to_lowercase()).unwrap_or_default();
    let argument = arguments.get(1);
    match (command.as_str(), argument) {
        ("show", _) => show(&file),
        ("adddriver", Some(folder)) => {
            let folder = absolute(folder)?;
            if !Path::new(&folder).join(MANIFEST).is_file() {
                eprintln!("warning: {folder} has no {MANIFEST}; it's registered anyway, as SteamVR's tool does");
            }
            change(&file, |list| {
                if !list.iter().any(|known| same(known, &folder)) {
                    list.push(folder);
                }
            })
        }
        ("removedriver", Some(folder)) => {
            let folder = absolute(folder)?;
            change(&file, |list| list.retain(|known| !same(known, &folder)))
        }
        ("removedriverswithname", Some(name)) => {
            let name = name.to_string_lossy().into_owned();
            change(&file, |list| list.retain(|known| !name_of(Path::new(known)).eq_ignore_ascii_case(&name)))
        }
        ("setruntime", _) => Err("OpenVRX sets which runtime programs use: Settings, Startup / Shutdown, \"Act as SteamVR while OpenVRX runs\". \
             Nothing was changed."
            .into()),
        ("" | "help" | "-h" | "--help" | "/?", _) => {
            println!("{USAGE}");
            Ok(())
        }
        (other, _) => Err(format!("\"{other}\" isn't something this vrpathreg does, or it is missing its argument.\n\n{USAGE}")),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, because the file is named by an environment variable.
    #[test]
    fn drivers_are_added_and_removed_and_the_rest_stays() {
        let folder = std::env::temp_dir().join(format!("openvrx-vrpathreg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let driver = folder.join("mydriver");
        std::fs::create_dir_all(&driver).unwrap();
        std::fs::write(driver.join(MANIFEST), r#"{"name": "special"}"#).unwrap();
        let file = folder.join("openvrpaths.vrpath");
        std::fs::write(&file, "{\"runtime\": [\"C:\\\\OpenVRX\\\\client\"], \"version\": 1, \"jsonid\": \"vrpathreg\"}").unwrap();
        std::env::set_var(OVERRIDE, &file);
        let os = |text: &str| OsString::from(text);
        let driver_text = driver.to_string_lossy().into_owned();

        run(&[os("adddriver"), os(&driver_text)]).unwrap();
        let other_spelling = if cfg!(windows) { format!("{}\\", driver_text.to_uppercase()) } else { format!("{driver_text}/") };
        run(&[os("adddriver"), os(&other_spelling)]).unwrap();
        let content = read(&file).unwrap();
        assert_eq!(drivers(&content), std::slice::from_ref(&driver_text), "once, however it is spelled");
        assert_eq!(content["runtime"], serde_json::json!(["C:\\OpenVRX\\client"]), "the runtime stays");
        assert_eq!(content["version"], 1);

        run(&[os("removedriverswithname"), os("SPECIAL")]).unwrap();
        assert!(drivers(&read(&file).unwrap()).is_empty());
        run(&[os("adddriver"), os(&driver_text)]).unwrap();
        run(&[os("removedriver"), os(&driver_text)]).unwrap();
        assert!(drivers(&read(&file).unwrap()).is_empty());

        assert!(run(&[os("setruntime"), os("C:\\elsewhere")]).is_err());
        assert_eq!(read(&file).unwrap()["runtime"], serde_json::json!(["C:\\OpenVRX\\client"]));
        assert!(run(&[os("adddriver")]).is_err(), "a folder is needed");

        std::fs::write(&file, "not json").unwrap();
        assert!(run(&[os("adddriver"), os(&driver_text)]).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not json", "a broken file is left alone");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
