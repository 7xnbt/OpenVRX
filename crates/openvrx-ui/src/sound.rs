//! The sounds of notifications: the system's own, or a `.wav` file.

use std::path::Path;

use openvrx_brand::theme::Tone;

use crate::prefs::Notices;

/// Play the sound for a notification, if the settings want one.  It plays
/// in the background.  When the chosen file can't be played, that is logged
/// and the system's own sound is heard instead.
pub fn play(settings: &Notices, tone: Tone) {
    if !settings.sound.plays(tone) {
        return;
    }
    let file = settings.sound_file.clone();
    let spawned = std::thread::Builder::new().name("openvrx-sound".into()).spawn(move || {
        let played = imp::play(file.as_deref(), tone).or_else(|why| {
            tracing::warn!(file = ?file, "{why}");
            if file.is_some() {
                imp::play(None, tone)
            } else {
                Ok(())
            }
        });
        if let Err(why) = played {
            tracing::warn!("{why}");
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "couldn't start a thread to play a sound");
    }
}

/// Whether the system can play this file, as far as its beginning tells.
/// (Windows itself only plays `.wav` files this way.)
pub fn check(file: &Path) -> Result<(), String> {
    use std::io::Read;
    let mut head = [0u8; 12];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)).map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    if &head[..4] == b"RIFF" && &head[8..] == b"WAVE" {
        Ok(())
    } else {
        Err(format!("{} is not a .wav file", file.display()))
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use openvrx_brand::theme::Tone;
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_FILENAME, SND_NODEFAULT, SND_SYNC};

    /// Plays until the end.
    pub fn play(file: Option<&Path>, tone: Tone) -> Result<(), String> {
        let (name, flags): (Vec<u16>, _) = match file {
            Some(file) => (file.as_os_str().encode_wide().collect(), SND_FILENAME),
            None => {
                // The names of events in Windows' sound settings.
                let event = match tone {
                    Tone::Bad => "SystemHand",
                    Tone::Warn => "SystemExclamation",
                    _ => "SystemNotification",
                };
                (event.encode_utf16().collect(), SND_ALIAS)
            }
        };
        let name: Vec<u16> = name.into_iter().chain([0]).collect();
        // SAFETY: `name` ends with a zero and outlives the call, which
        // returns when the sound has ended.
        let played = unsafe { PlaySoundW(name.as_ptr(), std::ptr::null_mut(), flags | SND_SYNC | SND_NODEFAULT) };
        match (played, file) {
            (0, Some(_)) => Err("Windows couldn't play the notification sound".to_owned()),
            // The user may have turned this event's sound off in Windows.
            _ => Ok(()),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod imp {
    use std::path::Path;

    use openvrx_audio::sounds::{self, Event};
    use openvrx_brand::theme::Tone;

    /// Plays until the end.
    pub fn play(file: Option<&Path>, tone: Tone) -> Result<(), String> {
        match file {
            Some(file) => sounds::play_file(file),
            None => sounds::play_event(match tone {
                Tone::Bad => Event::Error,
                Tone::Warn => Event::Warning,
                _ => Event::Message,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tenth of a second of silence: 16 bit, mono, 8 kHz.
    fn silence() -> Vec<u8> {
        let samples = vec![0u8; 1600];
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + samples.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        for (value, bytes) in [(1u32, 2), (1, 2), (8000, 4), (16000, 4), (2, 2), (16, 2)] {
            wav.extend(&value.to_le_bytes()[..bytes]);
        }
        wav.extend(b"data");
        wav.extend((samples.len() as u32).to_le_bytes());
        wav.extend(samples);
        wav
    }

    #[test]
    fn only_wave_files_are_accepted() {
        let dir = std::env::temp_dir().join(format!("openvrx-sound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("silence.wav"), dir.join("text.wav"));
        std::fs::write(&good, silence()).unwrap();
        std::fs::write(&bad, "this is no sound, whatever it is called").unwrap();
        assert_eq!(check(&good), Ok(()));
        assert!(check(&bad).unwrap_err().contains("is not a .wav file"));
        assert!(check(&dir.join("missing.wav")).unwrap_err().contains("can't be read"));

        #[cfg(windows)]
        {
            // SAFETY: no preconditions.
            if unsafe { windows_sys::Win32::Media::Audio::waveOutGetNumDevs() } == 0 {
                eprintln!("no audio output here; not playing the silent file");
            } else {
                assert_eq!(imp::play(Some(&good), Tone::Info), Ok(()));
            }
            assert!(imp::play(Some(&bad), Tone::Info).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
