//! Several sounds at once, for a sound device of any rate and number of
//! channels.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::Cue;

/// What is louder than this is pressed below full strength.
const KNEE: f32 = 0.8;

struct Voice {
    samples: Arc<[f32]>,
    /// The sample that comes next.
    next: usize,
    /// Frames of silence before it.
    wait: usize,
    gain: f32,
}

/// Plays sounds over each other: a new one leaves the one before its end.
pub struct Mixer {
    rate: u32,
    channels: usize,
    ready: HashMap<Cue, Arc<[f32]>>,
    voices: Vec<Voice>,
}

impl Mixer {
    /// For a device of this rate and number of channels.  The sounds are
    /// made here, not when they are needed.
    pub fn new(rate: u32, channels: u16) -> Self {
        let ready = Cue::ALL.into_iter().map(|cue| (cue, cue.samples(rate).into())).collect();
        Self { rate, channels: usize::from(channels.max(1)), ready, voices: Vec::new() }
    }

    /// Forget what plays and go on with another device.  Making the sounds
    /// takes longer than opening one, so they are kept if they fit.
    pub fn suit(&mut self, rate: u32, channels: u16) {
        if rate != self.rate {
            *self = Self::new(rate, channels);
            return;
        }
        self.channels = usize::from(channels.max(1));
        self.voices.clear();
    }

    /// Begin a sound after some time.  `volume` goes from 0 to 1, as evenly
    /// as the ear hears it.
    pub fn add(&mut self, cue: Cue, volume: f32, after: Duration) {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        if let Some(samples) = self.ready.get(&cue) {
            let wait = (after.as_secs_f32() * self.rate as f32) as usize;
            self.voices.push(Voice { samples: Arc::clone(samples), next: 0, wait, gain: volume * volume });
        }
    }

    /// Whether nothing is left to play.
    pub fn is_silent(&self) -> bool {
        self.voices.is_empty()
    }

    /// Write the next frames, interleaved.  Of several channels the first
    /// two, which are the front ones, get the sound.
    pub fn fill(&mut self, out: &mut [f32]) {
        let heard = self.channels.min(2);
        for frame in out.chunks_mut(self.channels) {
            let sum: f32 = self.voices.iter_mut().map(Voice::step).sum();
            frame.fill(0.0);
            frame.iter_mut().take(heard).for_each(|sample| *sample = pressed(sum));
        }
        self.voices.retain(|voice| voice.next < voice.samples.len());
    }
}

impl Voice {
    fn step(&mut self) -> f32 {
        if self.wait > 0 {
            self.wait -= 1;
            return 0.0;
        }
        let sample = self.samples.get(self.next).copied().unwrap_or(0.0);
        self.next += 1;
        sample * self.gain
    }
}

/// Never more than full strength, without a hard edge.
fn pressed(sample: f32) -> f32 {
    let over = sample.abs() - KNEE;
    if over <= 0.0 {
        return sample;
    }
    (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).copysign(sample)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_of(mixer: &mut Mixer, chunk: usize) -> Vec<f32> {
        let mut all = Vec::new();
        while !mixer.is_silent() {
            let mut part = vec![9.0; chunk * mixer.channels];
            mixer.fill(&mut part);
            all.extend(part);
        }
        all
    }

    #[test]
    fn the_front_channels_of_any_device_get_the_sound() {
        for (rate, channels) in [(44_100, 1), (48_000, 2), (96_000, 2), (48_000, 6), (192_000, 8)] {
            let mut mixer = Mixer::new(rate, channels);
            mixer.add(Cue::Page, 1.0, Duration::ZERO);
            let samples = Cue::Page.samples(rate);
            let out = all_of(&mut mixer, 480);
            for (index, frame) in out.chunks(usize::from(channels)).enumerate() {
                let sample = samples.get(index).copied().unwrap_or(0.0);
                for (channel, heard) in frame.iter().enumerate() {
                    assert_eq!(*heard, if channel < 2 { sample } else { 0.0 }, "{rate} Hz, frame {index}, channel {channel}");
                }
            }
        }
    }

    #[test]
    fn another_device_gets_the_sounds_that_are_there() {
        let mut mixer = Mixer::new(48_000, 2);
        let made = Arc::clone(&mixer.ready[&Cue::Open]);
        mixer.add(Cue::Start, 1.0, Duration::ZERO);
        mixer.suit(48_000, 1);
        assert!(mixer.is_silent(), "what played is over with the old device");
        assert!(Arc::ptr_eq(&made, &mixer.ready[&Cue::Open]), "nothing is made twice");
        for rate in [48_000, 44_100] {
            mixer.suit(rate, 1);
            mixer.add(Cue::Press, 1.0, Duration::ZERO);
            let samples = Cue::Press.samples(rate);
            assert_eq!(all_of(&mut mixer, 480)[..samples.len()], samples);
        }
    }

    #[test]
    fn a_second_sound_leaves_the_first_one_its_end() {
        let mut mixer = Mixer::new(48_000, 1);
        mixer.add(Cue::Open, 1.0, Duration::ZERO);
        let mut start = vec![0.0; 4800];
        mixer.fill(&mut start);
        mixer.add(Cue::Press, 1.0, Duration::ZERO);
        let rest = all_of(&mut mixer, 64);
        let (open, press) = (Cue::Open.samples(48_000), Cue::Press.samples(48_000));
        assert_eq!(start, open[..4800]);
        for (index, heard) in rest.iter().enumerate() {
            let both = open.get(4800 + index).unwrap_or(&0.0) + press.get(index).unwrap_or(&0.0);
            assert!((heard - pressed(both)).abs() < 1e-6, "{index}: {heard} and {both}");
        }
        assert!(rest.len() >= open.len() - 4800);
    }

    #[test]
    fn a_sound_can_wait_and_be_quieter() {
        let mut mixer = Mixer::new(1000, 1);
        mixer.add(Cue::Press, 0.5, Duration::from_millis(30));
        let out = all_of(&mut mixer, 7);
        assert!(out[..30].iter().all(|s| *s == 0.0));
        for (heard, full) in out[30..].iter().zip(Cue::Press.samples(1000)) {
            assert!((heard - 0.25 * full).abs() < 1e-6);
        }
    }

    #[test]
    fn many_at_once_stay_below_full_strength() {
        let mut mixer = Mixer::new(48_000, 2);
        (0..12).for_each(|_| mixer.add(Cue::Start, 1.0, Duration::ZERO));
        mixer.add(Cue::Start, f32::NAN, Duration::ZERO);
        let out = all_of(&mut mixer, 480);
        assert!(out.iter().all(|s| s.abs() <= 1.0), "nothing is cut off");
        assert!(out.iter().any(|s| s.abs() > KNEE));
        assert_eq!(pressed(0.5), 0.5);
    }
}
