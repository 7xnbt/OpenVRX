//! The sound device on Linux: every sound is handed to a program of the
//! sound server, which mixes them.  Nothing is open between two sounds.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::player::Output;
use super::{Cue, Mixer};

const RATE: u32 = 48_000;
/// Programs that play samples from their input on the default device, with
/// their arguments.  The first comes with `pactl`.
const PLAYERS: [(&str, &[&str]); 2] = [
    ("pacat", &["--playback", "--format=s16le", "--rate=48000", "--channels=1", "--latency-msec=20", "--client-name=OpenVRX dashboard"]),
    ("aplay", &["--quiet", "--file-type=raw", "--format=S16_LE", "--rate=48000", "--channels=1", "-"]),
];
/// How often it is looked whether a program has ended.
const LOOK: Duration = Duration::from_millis(20);

/// A program that plays one short sound for longer than this hangs, as it
/// does when the sound server doesn't answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// The user's sound server.
pub struct Device {
    players: Vec<(String, Vec<String>)>,
    mixer: Mixer,
    /// Since when each plays.
    playing: Vec<(Child, Instant)>,
    patience: Duration,
}

/// End a program that isn't waited for any longer.
fn end(child: &mut Child) {
    if let Err(error) = child.kill().and_then(|()| child.wait()) {
        tracing::debug!(%error, "a program that plays sounds can't be ended");
    }
}

impl Device {
    pub fn new() -> Self {
        Self::through(PLAYERS.map(|(name, arguments)| (name.to_owned(), arguments.iter().map(|a| (*a).to_owned()).collect())).into())
    }

    fn through(players: Vec<(String, Vec<String>)>) -> Self {
        Self { players, mixer: Mixer::new(RATE, 1), playing: Vec::new(), patience: PATIENCE }
    }

    /// A sound as the programs take it.
    fn bytes(&mut self, cue: Cue, volume: f32, after: Duration) -> Vec<u8> {
        self.mixer.add(cue, volume, after);
        let frames = ((after.as_secs_f32() + cue.seconds()) * RATE as f32).ceil() as usize + 1;
        let mut samples = vec![0.0; frames];
        self.mixer.fill(&mut samples);
        samples.iter().flat_map(|sample| ((sample * f32::from(i16::MAX)).round() as i16).to_le_bytes()).collect()
    }
}

impl Output for Device {
    /// The programs find the default device by themselves.
    fn prepare(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn play(&mut self, cue: Cue, volume: f32, after: Duration) -> Result<(), String> {
        let bytes = self.bytes(cue, volume, after);
        for (player, arguments) in &self.players {
            let mut command = Command::new(player);
            let mut child = match command.args(arguments).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
                Ok(child) => child,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{player} can't be started: {error}")),
            };
            // All of it fits into the pipe, so this doesn't wait.  A program
            // that ended at once says why when it is looked at.
            if let Some(mut input) = child.stdin.take() {
                if let Err(error) = input.write_all(&bytes) {
                    tracing::debug!(%error, player, "the program took no sound");
                }
            }
            self.playing.push((child, Instant::now()));
            return Ok(());
        }
        let names: Vec<&str> = self.players.iter().map(|(name, _)| name.as_str()).collect();
        Err(format!("no program that plays sounds is installed ({})", names.join(" or ")))
    }

    fn go_on(&mut self, _stay: bool) -> Result<bool, String> {
        std::thread::sleep(LOOK);
        let mut problem = None;
        self.playing.retain_mut(|(child, begun)| match child.try_wait() {
            Ok(None) if begun.elapsed() < self.patience => true,
            Ok(None) => {
                end(child);
                problem = Some("the program that plays sounds doesn't come to an end".to_owned());
                false
            }
            Ok(Some(status)) if status.success() => false,
            Ok(Some(status)) => {
                let mut said = String::new();
                let read = child.stderr.take().map(|mut stderr| stderr.read_to_string(&mut said));
                let line = said.lines().next().filter(|_| matches!(read, Some(Ok(_))));
                problem = Some(line.map_or_else(|| format!("the program that plays sounds failed: {status}"), str::to_owned));
                false
            }
            Err(error) => {
                problem = Some(format!("nobody knows what became of the program that plays sounds: {error}"));
                false
            }
        });
        problem.map_or(Ok(!self.playing.is_empty()), Err)
    }

    /// Something plays still only when something went wrong.
    fn release(&mut self) {
        self.playing.drain(..).for_each(|(mut child, _)| end(&mut child));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> (String, Vec<String>) {
        ("sh".into(), vec!["-c".into(), script.into()])
    }

    #[test]
    fn a_program_gets_the_whole_sound() {
        let file = std::env::temp_dir().join(format!("openvrx-cue-{}", std::process::id()));
        let missing = ("openvrx-no-such-player".to_owned(), Vec::new());
        let mut device = Device::through(vec![missing, shell(&format!("cat > {}", file.display()))]);
        let after = Duration::from_millis(80);
        device.prepare().unwrap();
        device.play(Cue::Open, 1.0, after).unwrap();
        while device.go_on(false).unwrap() {}
        let bytes = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(bytes.len() < 64 * 1024, "{} bytes fit into a pipe", bytes.len());
        let samples: Vec<i16> = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let quiet = (0.08 * RATE as f32) as usize;
        assert!(samples[..quiet].iter().all(|s| *s == 0));
        for (heard, sample) in samples[quiet..].iter().zip(Cue::Open.samples(RATE)) {
            assert!((f32::from(*heard) / f32::from(i16::MAX) - sample).abs() < 1e-3);
        }
        assert!(samples.len() >= quiet + Cue::Open.samples(RATE).len());
    }

    #[test]
    fn a_program_that_hangs_is_ended() {
        let mut device = Device::through(vec![shell("exec sleep 60")]);
        device.patience = Duration::from_millis(100);
        device.play(Cue::Press, 1.0, Duration::ZERO).unwrap();
        let id = device.playing[0].0.id();
        let begun = Instant::now();
        let said = loop {
            match device.go_on(false) {
                Ok(playing) => assert!(playing && begun.elapsed() < Duration::from_secs(5), "it is waited for"),
                Err(problem) => break problem,
            }
        };
        assert!(said.contains("doesn't come to an end"), "{said}");
        assert!(device.playing.is_empty());
        assert!(!std::path::Path::new(&format!("/proc/{id}")).exists(), "nothing is left of it");
    }

    #[test]
    fn what_goes_wrong_is_told() {
        let mut device = Device::through(vec![shell("cat > /dev/null; echo Connection refused >&2; exit 1")]);
        device.play(Cue::Press, 1.0, Duration::ZERO).unwrap();
        let end = loop {
            match device.go_on(false) {
                Ok(true) => {}
                other => break other,
            }
        };
        assert_eq!(end, Err("Connection refused".to_owned()));
        let mut device = Device::through(vec![("openvrx-no-such-player".into(), Vec::new())]);
        let none = device.play(Cue::Press, 1.0, Duration::ZERO).unwrap_err();
        assert_eq!(none, "no program that plays sounds is installed (openvrx-no-such-player)");
    }
}
