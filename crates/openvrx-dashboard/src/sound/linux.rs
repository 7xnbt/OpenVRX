//! The devices of the user's sound server: PipeWire or PulseAudio.

use openvrx_audio::pulse::{Loudness, PulseEndpoints};
use openvrx_audio::{AudioError, Endpoints, Flow};

use super::{SoundControl, Wanted};
use crate::state::{Direction, Endpoint, Sound, SoundChange};

/// What the user reads where there is no such device.
pub(crate) const NO_OUTPUT: &str = "There is no sound output";
pub(crate) const NO_SPEAKERS: &str = "There are no speakers";
pub(crate) const NO_INPUT: &str = "There is no microphone";

/// Whether the runtime can play the headset's sound on the PC as well.
pub(crate) const CAN_MIRROR: bool = false;

/// The sound server's devices.
pub struct PulseSound {
    server: Option<PulseEndpoints>,
    connect: Box<dyn Fn() -> Result<PulseEndpoints, AudioError>>,
    /// The log has the reason why there is no server.
    told: bool,
}

fn flow_of(direction: Direction) -> Flow {
    match direction {
        Direction::Output => Flow::Playback,
        Direction::Input => Flow::Recording,
    }
}

impl PulseSound {
    /// Connect to the sound server.
    pub fn new() -> Self {
        Self::with(PulseEndpoints::new)
    }

    fn with(connect: impl Fn() -> Result<PulseEndpoints, AudioError> + 'static) -> Self {
        Self { server: None, connect: Box::new(connect), told: false }
    }

    /// The server.  It may come later than the dashboard.
    fn server(&mut self) -> Result<&mut PulseEndpoints, AudioError> {
        if self.server.is_none() {
            match (self.connect)() {
                Ok(server) => (self.server, self.told) = (Some(server), false),
                Err(error) => {
                    if !std::mem::replace(&mut self.told, true) {
                        tracing::warn!(%error, "the loudness can't be shown or changed");
                    }
                    return Err(error);
                }
            }
        }
        self.server.as_mut().ok_or_else(|| AudioError::Enumeration("there is no sound server".into()))
    }

    /// The devices of one direction, and the one of them that is meant: the
    /// headset's, or the default one when the headset has none or it isn't there.
    fn devices(&mut self, wanted: &Wanted, direction: Direction) -> Result<(Vec<Loudness>, Option<usize>), AudioError> {
        let server = self.server()?;
        let devices = server.loudness(flow_of(direction))?;
        let place = |id: &str| devices.iter().position(|device| device.endpoint.id == id);
        let chosen = match wanted.name(direction).and_then(place) {
            Some(headsets) => Some(headsets),
            None => server.default_id(flow_of(direction))?.as_deref().and_then(place),
        };
        Ok((devices, chosen))
    }

    /// What is meant, and the names of all of them, sorted.  The runtime finds the
    /// device the user chose by this name.
    fn describe(&mut self, wanted: &Wanted, direction: Direction) -> (Option<Endpoint>, Vec<String>) {
        let (devices, chosen) = match self.devices(wanted, direction) {
            Ok(found) => found,
            Err(error) => {
                tracing::debug!(%error, ?direction, "the sound devices can't be listed");
                // The next time asks for a server again: this one may be gone.
                self.server = None;
                return Default::default();
            }
        };
        let endpoint = chosen.map(|n| &devices[n]).map(|device| Endpoint {
            name: device.endpoint.name.clone(),
            level: device.level.clamp(0.0, 1.0),
            muted: device.muted,
        });
        let mut names: Vec<String> = devices.into_iter().map(|device| device.endpoint.name).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        (endpoint, names)
    }
}

impl Default for PulseSound {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundControl for PulseSound {
    fn read(&mut self, wanted: &Wanted) -> Sound {
        let (output, outputs) = self.describe(wanted, Direction::Output);
        let (input, inputs) = self.describe(wanted, Direction::Input);
        Sound { output, input, outputs, inputs }
    }

    fn change(&mut self, wanted: &Wanted, change: SoundChange) -> Result<(), String> {
        let (SoundChange::Level(direction, _) | SoundChange::Mute(direction, _)) = change;
        let flow = flow_of(direction);
        let result = self.devices(wanted, direction).and_then(|(devices, chosen)| {
            let missing = || AudioError::Enumeration("there is no such device".into());
            let id = chosen.map(|n| devices[n].endpoint.id.as_str()).ok_or_else(missing)?;
            match change {
                SoundChange::Level(_, level) => self.server()?.set_level(flow, id, level.clamp(0.0, 1.0)),
                SoundChange::Mute(_, muted) => self.server()?.set_muted(flow, id, muted),
            }
        });
        result.map_err(|error| format!("The loudness can't be changed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Stands in for `pactl`.  The first speakers' loudness is in a file.
    const SCRIPT: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$1 $2" in
"info ") echo "Default Sink: speakers"; echo "Default Source: n/a";;
"list sinks") cat <<END
Sink #0
	Name: speakers
	Description: Speakers
	Mute: $(cat muted)
	Volume: front-left: $(cat level) /  50% / -18.06 dB,   front-right: 100 / 0% / -inf dB
Sink #1
	Name: headset
	Description: Headset
	Mute: no
	Volume: mono: 98304 / 150% / 10.57 dB
END
;;
"list sources") ;;
"set-sink-volume speakers") echo "$3" > level;;
"set-sink-mute speakers") [ "$3" = 1 ] && echo yes > muted || echo no > muted;;
*) echo "Failure: No such entity" >&2; exit 1;;
esac
"#;

    fn pc(folder: &std::path::Path) -> PulseSound {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("level"), "32768").unwrap();
        std::fs::write(folder.join("muted"), "no").unwrap();
        let script = folder.join("pactl");
        std::fs::write(&script, SCRIPT).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        PulseSound::with(move || {
            // Another test's new process may still have the script open for
            // writing.
            let pause = std::time::Duration::from_millis(20);
            (0..100).find_map(|_| PulseEndpoints::through(script.clone()).inspect_err(|_| std::thread::sleep(pause)).ok())
                .ok_or_else(|| AudioError::Enumeration("the script doesn't start".into()))
        })
    }

    #[test]
    fn the_default_device_or_the_headsets_is_read_and_changed() {
        let folder = std::env::temp_dir().join(format!("openvrx-dashboard-sound-{}", std::process::id()));
        let (mut sound, default) = (pc(&folder), Wanted::default());
        let found = sound.read(&default);
        assert_eq!(found.output, Some(Endpoint { name: "Speakers".into(), level: 0.5, muted: false }));
        assert_eq!((found.input, found.outputs), (None, vec!["Headset".to_owned(), "Speakers".to_owned()]));

        sound.change(&default, SoundChange::Level(Direction::Output, 0.25)).unwrap();
        sound.change(&default, SoundChange::Mute(Direction::Output, true)).unwrap();
        assert_eq!(sound.read(&default).output, Some(Endpoint { name: "Speakers".into(), level: 0.25, muted: true }));

        // Louder than the slider goes.
        let headset = Wanted { output: Some("headset".into()), input: None };
        assert_eq!(sound.read(&headset).output, Some(Endpoint { name: "Headset".into(), level: 1.0, muted: false }));
        let gone = Wanted { output: Some("no such thing".into()), input: None };
        assert_eq!(sound.read(&gone).output.map(|output| output.name).as_deref(), Some("Speakers"));

        let refused = sound.change(&headset, SoundChange::Mute(Direction::Output, true)).unwrap_err();
        assert!(refused.contains("No such entity"), "{refused}");
        assert!(sound.change(&default, SoundChange::Mute(Direction::Input, true)).is_err(), "there is no microphone");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn without_a_sound_server_there_are_no_devices() {
        let mut sound = PulseSound::with(|| Err(AudioError::Enumeration("nobody answers".into())));
        assert_eq!(sound.read(&Wanted::default()), Sound::default());
        let refused = sound.change(&Wanted::default(), SoundChange::Mute(Direction::Output, true)).unwrap_err();
        assert!(refused.contains("nobody answers"), "{refused}");
    }
}
