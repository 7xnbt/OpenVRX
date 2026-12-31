//! Linux' sound devices, through `pactl`, which PulseAudio and PipeWire both
//! answer.  It comes with either, or as the package `pulseaudio-utils`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::route::{Endpoint, Endpoints, Flow};
use crate::AudioError;

/// The sound devices of the user's sound server.
pub struct PulseEndpoints {
    pactl: PathBuf,
}

impl PulseEndpoints {
    /// Connect to the sound server.
    pub fn new() -> Result<Self, AudioError> {
        Self::through("pactl".into())
    }

    fn through(pactl: PathBuf) -> Result<Self, AudioError> {
        let endpoints = Self { pactl };
        endpoints.ask(&["info"])?;
        Ok(endpoints)
    }

    fn ask(&self, arguments: &[&str]) -> Result<String, AudioError> {
        // Its words are read, so they have to be the English ones.
        let output = Command::new(&self.pactl).args(arguments).env("LC_ALL", "C").stdin(Stdio::null()).output();
        let output = output.map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => AudioError::Enumeration("the program pactl isn't installed (package pulseaudio-utils or libpulse)".into()),
            _ => AudioError::Enumeration(format!("pactl can't be started: {error}")),
        })?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(AudioError::Enumeration(format!("pactl {}: {}", arguments.join(" "), String::from_utf8_lossy(&output.stderr).trim())))
    }
}

/// The devices in what `pactl list sinks` or `pactl list sources` prints: a
/// line at the margin for each, and what is known about it below, once
/// indented.
fn devices_in(text: &str) -> Vec<Endpoint> {
    let mut found: Vec<Endpoint> = Vec::new();
    let mut in_device = false;
    for line in text.lines() {
        if !line.starts_with(['\t', ' ']) {
            in_device = line.starts_with("Sink #") || line.starts_with("Source #");
            if in_device {
                found.push(Endpoint { id: String::new(), name: String::new() });
            }
            continue;
        }
        let Some(device) = found.last_mut().filter(|_| in_device) else { continue };
        let Some(line) = line.strip_prefix('\t').filter(|line| !line.starts_with(['\t', ' '])) else { continue };
        match line.split_once(": ") {
            Some(("Name", id)) => device.id = id.trim().to_owned(),
            Some(("Description", name)) => device.name = name.trim().to_owned(),
            _ => {}
        }
    }
    // What a sound card plays can be recorded, too; that is no microphone.
    found.retain(|device| !device.id.is_empty() && !device.id.ends_with(".monitor"));
    for device in &mut found {
        if device.name.is_empty() || device.name == "(null)" {
            device.name = device.id.clone();
        }
    }
    found
}

impl Endpoints for PulseEndpoints {
    fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError> {
        let kind = match flow {
            Flow::Playback => "sinks",
            Flow::Recording => "sources",
        };
        Ok(devices_in(&self.ask(&["list", kind])?))
    }

    fn default_id(&mut self, flow: Flow) -> Result<Option<String>, AudioError> {
        let title = match flow {
            Flow::Playback => "Default Sink: ",
            Flow::Recording => "Default Source: ",
        };
        let info = self.ask(&["info"])?;
        let id = info.lines().find_map(|line| line.strip_prefix(title)).map(str::trim);
        // What PulseAudio and PipeWire say when there is none.
        Ok(id.filter(|id| !matches!(*id, "" | "n/a" | "@DEFAULT_SINK@" | "@DEFAULT_SOURCE@")).map(str::to_owned))
    }

    fn set_default(&mut self, flow: Flow, id: &str) -> Result<(), AudioError> {
        let command = match flow {
            Flow::Playback => "set-default-sink",
            Flow::Recording => "set-default-source",
        };
        self.ask(&[command, id]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = "Sink #0\n\tState: RUNNING\n\tName: alsa_output.pci-0000_00.analog-stereo\n\tDescription: Built-in Audio Analog Stereo\n\
        \tProperties:\n\t\tdevice.description = \"x: y\"\n\t\tName: not this\n\nSink #7\n\tState: IDLE\n\tName: headset\n\tDescription: (null)\n";

    #[test]
    fn devices_are_read_from_what_pactl_prints() {
        let device = |id: &str, name: &str| Endpoint { id: id.into(), name: name.into() };
        assert_eq!(devices_in(SINKS), [device("alsa_output.pci-0000_00.analog-stereo", "Built-in Audio Analog Stereo"), device("headset", "headset")]);
        let sources = "Source #1\n\tName: out.monitor\n\tDescription: Monitor of Speakers\n\nSource #2\n\tName: mic\n\tDescription: Microphone\n";
        assert_eq!(devices_in(sources), [device("mic", "Microphone")]);
        assert!(devices_in("").is_empty());
    }

    /// A script stands in for `pactl` and keeps the default in a file.
    #[test]
    fn the_default_device_is_read_and_changed() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("openvrx-pactl-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (script, sinks, default) = (folder.join("pactl"), folder.join("sinks"), folder.join("default"));
        std::fs::write(&sinks, SINKS).unwrap();
        std::fs::write(&default, "speakers").unwrap();
        let text = format!(
            "#!/bin/sh\ncase \"$1\" in\ninfo) echo \"Server Name: test\"; echo \"Default Sink: $(cat {default})\"; echo \"Default Source: n/a\";;\n\
             list) cat {sinks};;\nset-default-sink) printf %s \"$2\" > {default};;\n*) echo \"Failure: No such entity\" >&2; exit 1;;\nesac\n",
            default = default.display(),
            sinks = sinks.display()
        );
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Another test's new process may still have the script open for writing.
        let mut pc = (0..100).find_map(|_| PulseEndpoints::through(script.clone()).inspect_err(|_| std::thread::sleep(std::time::Duration::from_millis(20))).ok()).unwrap();
        assert_eq!(pc.default_id(Flow::Playback).unwrap().as_deref(), Some("speakers"));
        assert_eq!(pc.default_id(Flow::Recording).unwrap(), None);
        assert_eq!(pc.list(Flow::Playback).unwrap().len(), 2);
        pc.set_default(Flow::Playback, "headset").unwrap();
        assert_eq!(pc.default_id(Flow::Playback).unwrap().as_deref(), Some("headset"));
        assert!(pc.set_default(Flow::Recording, "mic").unwrap_err().to_string().contains("No such entity"));
        assert!(PulseEndpoints::through(folder.join("missing")).is_err_and(|e| e.to_string().contains("isn't installed")));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
