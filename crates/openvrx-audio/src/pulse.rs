//! Linux' sound devices, through `pactl`, which PulseAudio and PipeWire both
//! answer.  It comes with either, or as the package `pulseaudio-utils`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::route::{Endpoint, Endpoints, Flow};
use crate::AudioError;

/// A device and how loud it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Loudness {
    /// The device.
    pub endpoint: Endpoint,
    /// From 0 to 1, as the desktops show it.  It can be more: the server makes
    /// things louder than they are if the user wants it.
    pub level: f32,
    /// It is silent whatever the level.
    pub muted: bool,
}

/// The sound server's number for a level of 1.
const FULL: f32 = 65536.0;

/// The sound devices of the user's sound server.
pub struct PulseEndpoints {
    pactl: PathBuf,
}

impl PulseEndpoints {
    /// Connect to the sound server.
    pub fn new() -> Result<Self, AudioError> {
        Self::through("pactl".into())
    }

    /// The same with another program in place of `pactl`, for tests.
    #[doc(hidden)]
    pub fn through(pactl: PathBuf) -> Result<Self, AudioError> {
        let endpoints = Self { pactl };
        endpoints.ask(&["info"])?;
        Ok(endpoints)
    }

    /// The devices of one direction with their loudness.
    pub fn loudness(&mut self, flow: Flow) -> Result<Vec<Loudness>, AudioError> {
        Ok(devices_in(&self.ask(&["list", kind(flow, "sinks", "sources")])?))
    }

    /// Make a device as loud as this, from 0 to 1.
    pub fn set_level(&mut self, flow: Flow, id: &str, level: f32) -> Result<(), AudioError> {
        let level = format!("{:.0}", level.clamp(0.0, 1.0) * FULL);
        self.ask(&[kind(flow, "set-sink-volume", "set-source-volume"), id, &level]).map(|_| ())
    }

    /// Silence a device, or have it heard again.
    pub fn set_muted(&mut self, flow: Flow, id: &str, muted: bool) -> Result<(), AudioError> {
        self.ask(&[kind(flow, "set-sink-mute", "set-source-mute"), id, if muted { "1" } else { "0" }]).map(|_| ())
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

fn kind(flow: Flow, playback: &'static str, recording: &'static str) -> &'static str {
    match flow {
        Flow::Playback => playback,
        Flow::Recording => recording,
    }
}

/// The loudest channel in `front-left: 32768 /  50% / -18.06 dB,   front-right: ...`.
fn level_in(text: &str) -> Option<f32> {
    let channels = text.split(',').filter_map(|channel| channel.split_once(':')?.1.split('/').next()?.trim().parse::<f32>().ok());
    channels.reduce(f32::max).map(|loudest| loudest / FULL)
}

/// The devices in what `pactl list sinks` or `pactl list sources` prints: a
/// line at the margin for each, and what is known about it below, once
/// indented.
fn devices_in(text: &str) -> Vec<Loudness> {
    let mut found: Vec<Loudness> = Vec::new();
    let mut in_device = false;
    for line in text.lines() {
        if !line.starts_with(['\t', ' ']) {
            in_device = line.starts_with("Sink #") || line.starts_with("Source #");
            if in_device {
                found.push(Loudness { endpoint: Endpoint { id: String::new(), name: String::new() }, level: 1.0, muted: false });
            }
            continue;
        }
        let Some(device) = found.last_mut().filter(|_| in_device) else { continue };
        let Some(line) = line.strip_prefix('\t').filter(|line| !line.starts_with(['\t', ' '])) else { continue };
        match line.split_once(": ") {
            Some(("Name", id)) => device.endpoint.id = id.trim().to_owned(),
            Some(("Description", name)) => device.endpoint.name = name.trim().to_owned(),
            Some(("Mute", muted)) => device.muted = muted.trim() == "yes",
            Some(("Volume", channels)) => device.level = level_in(channels).unwrap_or(device.level),
            _ => {}
        }
    }
    // What a sound card plays can be recorded, too; that is no microphone.
    found.retain(|device| !device.endpoint.id.is_empty() && !device.endpoint.id.ends_with(".monitor"));
    for Loudness { endpoint: device, .. } in &mut found {
        if device.name.is_empty() || device.name == "(null)" {
            device.name = device.id.clone();
        }
    }
    found
}

impl Endpoints for PulseEndpoints {
    fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError> {
        Ok(self.loudness(flow)?.into_iter().map(|device| device.endpoint).collect())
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
        let devices_in = |text| devices_in(text).into_iter().map(|device| device.endpoint).collect::<Vec<_>>();
        let device = |id: &str, name: &str| Endpoint { id: id.into(), name: name.into() };
        assert_eq!(devices_in(SINKS), [device("alsa_output.pci-0000_00.analog-stereo", "Built-in Audio Analog Stereo"), device("headset", "headset")]);
        let sources = "Source #1\n\tName: out.monitor\n\tDescription: Monitor of Speakers\n\nSource #2\n\tName: mic\n\tDescription: Microphone\n";
        assert_eq!(devices_in(sources), [device("mic", "Microphone")]);
        assert!(devices_in("").is_empty());
    }

    #[test]
    fn the_loudness_is_read_as_well() {
        let text = "Sink #3\n\tName: a\n\tMute: yes\n\tVolume: front-left: 16384 /  25% / -36.12 dB,   front-right: 32768 /  50% / -18.06 dB\n\t        \
                    balance 0.33\n\tBase Volume: 65536 / 100% / 0.00 dB\nSink #4\n\tName: b\n\tMute: no\n\tVolume: (invalid)\n";
        let found = devices_in(text);
        assert_eq!(found.iter().map(|device| (device.level, device.muted)).collect::<Vec<_>>(), [(0.5, true), (1.0, false)]);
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
