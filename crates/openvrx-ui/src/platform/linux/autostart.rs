//! Launch at login: a file in the folder that all desktops look into
//! (freedesktop.org, "Desktop Application Autostart Specification").

use std::path::{Path, PathBuf};

const FILE: &str = "openvrx.desktop";

/// `$XDG_CONFIG_HOME/autostart`, or `~/.config/autostart`.
fn folder() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    config.or_else(|| Some(super::home()?.join(".config"))).map(|config| config.join("autostart"))
}

/// Whether OpenVRX is registered to start at login.
pub fn autostart_enabled() -> bool {
    folder().is_some_and(|folder| enabled_in(&folder))
}

/// Register or unregister start at login for `exe` (started with
/// `--background`).
pub fn set_autostart(enabled: bool, exe: &Path) -> Result<(), String> {
    let folder = folder().ok_or("neither XDG_CONFIG_HOME nor HOME is set, so the folder for it isn't known")?;
    set_in(&folder, enabled, exe)
}

/// Desktops keep the file and write one of two lines into it when the user
/// turns a program off there.
fn enabled_in(folder: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(folder.join(FILE)) else { return false };
    let is_off = |line: &str| {
        let Some((key, value)) = line.split_once('=') else { return false };
        matches!((key.trim(), value.trim()), ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false"))
    };
    !text.lines().any(is_off)
}

fn set_in(folder: &Path, enabled: bool, exe: &Path) -> Result<(), String> {
    let file = folder.join(FILE);
    if !enabled {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not remove {}: {e}", file.display())),
            _ => Ok(()),
        };
    }
    let command = quoted(exe)?;
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=OpenVRX\nComment=Virtual reality runtime\nExec={command} --background\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    std::fs::create_dir_all(folder).map_err(|e| format!("could not make {}: {e}", folder.display()))?;
    std::fs::write(&file, text).map_err(|e| format!("could not write {}: {e}", file.display()))
}

/// A program's path for an `Exec` line ("Desktop Entry Specification", "The
/// Exec key").  Its backslashes are read twice: as those of any text in the
/// file, and then as those of a quoted argument.
fn quoted(program: &Path) -> Result<String, String> {
    let path = program.to_str().filter(|path| !path.contains(['\n', '\r'])).ok_or_else(|| {
        format!("the path {} has letters that can't be written into a file for launching at login", program.display())
    })?;
    let mut text = String::from("\"");
    for letter in path.chars() {
        match letter {
            '\\' => text.push_str(r"\\\\"),
            '"' | '`' | '$' => text.extend([r"\\", letter.to_string().as_str()]),
            '%' => text.push_str("%%"),
            _ => text.push(letter),
        }
    }
    text.push('"');
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launching_at_login_is_turned_on_and_off_with_a_file() {
        let folder = std::env::temp_dir().join(format!("openvrx-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(!enabled_in(&folder));
        set_in(&folder, false, Path::new("/opt/openvrx")).expect("it is off already");
        set_in(&folder, true, Path::new("/opt/Open VRX/openvrx")).unwrap();
        assert!(enabled_in(&folder));
        let text = std::fs::read_to_string(folder.join(FILE)).unwrap();
        assert!(text.starts_with("[Desktop Entry]\n") && text.contains("\nExec=\"/opt/Open VRX/openvrx\" --background\n"), "{text}");

        // The desktop's own settings turn it off.
        for line in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            std::fs::write(folder.join(FILE), format!("{}\n{line}\n", text.replace("X-GNOME-Autostart-enabled=true\n", ""))).unwrap();
            assert!(!enabled_in(&folder), "{line}");
        }
        set_in(&folder, false, Path::new("/opt/openvrx")).unwrap();
        assert!(!folder.join(FILE).exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn letters_with_a_meaning_are_written_as_the_desktops_read_them() {
        assert_eq!(quoted(Path::new("/a b/$c")).unwrap(), r#""/a b/\\$c""#);
        assert_eq!(quoted(Path::new(r#"/a"\100%"#)).unwrap(), r#""/a\\"\\\\100%%""#);
        assert!(quoted(Path::new("/a\nExec=b")).is_err());
    }
}
