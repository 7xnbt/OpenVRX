//! Short sounds that answer what the user does in the headset.
//!
//! They are one family, made here from a few decaying sine tones: notes of
//! the pentatonic scale on D for what works, and two low notes beside that
//! scale for what doesn't.
//!
//! ```text
//! cues       what sounds there are, and their samples
//!   mixer      several at once, for any number of channels
//!   player     a thread that opens the sound device only as long as needed
//!     windows, linux   the sound device
//! ```

mod mixer;
mod player;

#[cfg_attr(windows, path = "cues/windows.rs")]
#[cfg_attr(target_os = "linux", path = "cues/linux.rs")]
mod system;

use std::f32::consts::{PI, TAU};

pub use mixer::Mixer;
pub use player::{CuePlayer, Player};

/// What a sound says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cue {
    /// The dashboard opens.
    Open,
    /// It closes.
    Close,
    /// A button was pressed.
    Press,
    /// Another page.
    Page,
    /// Something was switched on.
    On,
    /// Something was switched off.
    Off,
    /// An application starts.
    Start,
    /// Something didn't work.
    Trouble,
}

/// One tone.
struct Note {
    /// When it begins.
    at_ms: f32,
    hz: f32,
    /// Compared to the other notes of the sound.
    level: f32,
    /// How long it takes to swell.
    attack_ms: f32,
    /// The time in which it falls to a third.
    decay_ms: f32,
}

const fn note(at_ms: f32, hz: f32, level: f32, attack_ms: f32, decay_ms: f32) -> Note {
    Note { at_ms, hz, level, attack_ms, decay_ms }
}

const D4: f32 = 293.66;
const E_FLAT4: f32 = 311.13;
const G4: f32 = 392.0;
const A4: f32 = 440.0;
const B4: f32 = 493.88;
const D5: f32 = 587.33;
const E5: f32 = 659.26;
const F_SHARP5: f32 = 739.99;
const A5: f32 = 880.0;

/// What is heard above a tone, compared to it: how many times as high, how
/// strong, and how much sooner it is gone.  Little, and gone at once: a soft
/// knock, no bell.
const OVERTONES: [(f32, f32, f32); 3] = [(1.0, 1.0, 1.0), (2.0, 0.16, 0.5), (3.0, 0.05, 0.3)];
/// Every sound fades out over this time at its end.
const FADE_MS: f32 = 18.0;
/// Loudness of every sound: the effective value of its loudest
/// [`LOUDEST_MS`], with each tone weighted as the ear does.
const LOUDNESS: f32 = 0.14;
/// Within the time over which the ear adds up what it hears.
const LOUDEST_MS: f32 = 60.0;

impl Cue {
    /// All of them.
    pub const ALL: [Cue; 8] = [Cue::Open, Cue::Close, Cue::Press, Cue::Page, Cue::On, Cue::Off, Cue::Start, Cue::Trouble];

    /// Its length and its notes.
    fn score(self) -> (f32, &'static [Note]) {
        match self {
            // Three slow steps up, and down again.
            Cue::Open => (
                250.0,
                const { &[note(0.0, D4, 0.7, 16.0, 90.0), note(45.0, A4, 0.8, 16.0, 80.0), note(90.0, D5, 0.8, 16.0, 70.0)] },
            ),
            Cue::Close => (
                220.0,
                const { &[note(0.0, D5, 0.6, 12.0, 45.0), note(40.0, A4, 0.8, 14.0, 55.0), note(80.0, D4, 0.9, 16.0, 60.0)] },
            ),
            Cue::Press => (70.0, const { &[note(0.0, D5, 1.0, 7.0, 18.0)] }),
            // Two close together: the sheet is turned.
            Cue::Page => (110.0, const { &[note(0.0, B4, 0.7, 7.0, 22.0), note(28.0, F_SHARP5, 0.8, 7.0, 26.0)] }),
            Cue::On => (140.0, const { &[note(0.0, E5, 0.7, 7.0, 24.0), note(50.0, A5, 0.9, 7.0, 30.0)] }),
            Cue::Off => (140.0, const { &[note(0.0, A5, 0.7, 7.0, 24.0), note(50.0, E5, 0.9, 7.0, 30.0)] }),
            Cue::Start => (
                250.0,
                const {
                    &[
                        note(0.0, D5, 0.7, 7.0, 40.0),
                        note(50.0, F_SHARP5, 0.7, 7.0, 40.0),
                        note(100.0, A5, 0.8, 8.0, 55.0),
                        note(100.0, D5, 0.4, 8.0, 55.0),
                    ]
                },
            ),
            Cue::Trouble => (240.0, const { &[note(0.0, G4, 0.9, 8.0, 45.0), note(95.0, E_FLAT4, 1.0, 10.0, 55.0)] }),
        }
    }

    /// How long it is, in seconds.
    pub fn seconds(self) -> f32 {
        self.score().0 / 1000.0
    }

    /// Its samples for a sound device of this rate, one channel, at full
    /// volume.  It begins and ends at zero.
    pub fn samples(self, rate: u32) -> Vec<f32> {
        let (length_ms, notes) = self.score();
        let rate = rate.max(1) as f32;
        let count = (length_ms / 1000.0 * rate).round() as usize;
        let draw = |weight: fn(f32) -> f32| -> Vec<f32> {
            let mut samples = vec![0.0; count];
            notes.iter().for_each(|note| note.add(&mut samples, rate, weight));
            settle(&mut samples, rate);
            samples
        };
        let gain = LOUDNESS / loudest(&draw(ear), rate).max(1e-6);
        let mut samples = draw(|_| 1.0);
        samples.iter_mut().for_each(|sample| *sample *= gain);
        samples
    }
}

impl Note {
    /// Add it to a sound, each tone times what `weight` says of its pitch.
    fn add(&self, samples: &mut [f32], rate: f32, weight: fn(f32) -> f32) {
        let first = (self.at_ms / 1000.0 * rate) as usize;
        for (times, strength, sooner) in OVERTONES {
            let hz = self.hz * times;
            // A device that can't play it would play another one instead.
            if hz > 0.45 * rate {
                continue;
            }
            let level = self.level * strength * weight(hz);
            for (index, sample) in samples.iter_mut().skip(first).enumerate() {
                let t = index as f32 / rate;
                let swell = 0.5 - 0.5 * (PI * (t * 1000.0 / self.attack_ms).min(1.0)).cos();
                let decay = (-t * 1000.0 / (self.decay_ms * sooner)).exp();
                *sample += level * swell * decay * (TAU * hz * t).sin();
            }
        }
    }
}

/// Fade a sound out, and take away what would push the speaker to one side.
fn settle(samples: &mut [f32], rate: f32) {
    let count = samples.len();
    let fade = ((FADE_MS / 1000.0 * rate) as usize).clamp(1, count.max(1));
    for (index, sample) in samples.iter_mut().rev().take(fade).enumerate() {
        *sample *= 0.5 - 0.5 * (PI * index as f32 / fade as f32).cos();
    }
    // Spread over the whole sound, and nothing of it at the ends.
    let shift = 2.0 * samples.iter().sum::<f32>() / count.max(1) as f32;
    for (index, sample) in samples.iter_mut().enumerate() {
        *sample -= shift * (PI * index as f32 / (count - 1).max(1) as f32).sin().powi(2);
    }
}

/// The effective value of the loudest part of a sound.
fn loudest(samples: &[f32], rate: f32) -> f32 {
    let window = ((LOUDEST_MS / 1000.0 * rate) as usize).max(1);
    let (mut sum, mut most) = (0.0f64, 0.0f64);
    for (index, sample) in samples.iter().enumerate() {
        sum += f64::from(*sample).powi(2);
        if index >= window {
            sum -= f64::from(samples[index - window]).powi(2);
        }
        most = most.max(sum);
    }
    (most / window as f64).sqrt() as f32
}

/// How strongly the ear hears a pitch, compared to 1000 Hz: the A-weighting
/// of IEC 61672.
fn ear(hz: f32) -> f32 {
    let f2 = hz * hz;
    let heard = 12194.0f32.powi(2) * f2 * f2
        / ((f2 + 20.6f32.powi(2)) * ((f2 + 107.7f32.powi(2)) * (f2 + 737.9f32.powi(2))).sqrt() * (f2 + 12194.0f32.powi(2)));
    1.2589 * heard
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: [u32; 4] = [22_050, 44_100, 48_000, 96_000];

    /// How much of a sound is above a pitch, as a part of its power.
    fn power_above(samples: &[f32], rate: f32, limit: f32) -> f64 {
        let (mut above, mut all) = (0.0, 0.0);
        for step in 1..200 {
            let hz = step as f32 * 50.0;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (index, sample) in samples.iter().enumerate() {
                let angle = f64::from(TAU * hz) * index as f64 / f64::from(rate);
                re += f64::from(*sample) * angle.cos();
                im += f64::from(*sample) * angle.sin();
            }
            let power = re * re + im * im;
            all += power;
            above += if hz > limit { power } else { 0.0 };
        }
        above / all
    }

    #[test]
    fn they_are_short_and_quiet_and_begin_and_end_at_zero() {
        for (cue, rate) in Cue::ALL.into_iter().flat_map(|cue| RATES.map(|rate| (cue, rate))) {
            let samples = cue.samples(rate);
            let seconds = samples.len() as f32 / rate as f32;
            assert!((0.04..=0.2501).contains(&seconds), "{cue:?}: {seconds} s");
            assert!((seconds - cue.seconds()).abs() < 1e-3);
            let peak = samples.iter().fold(0.0f32, |most, s| most.max(s.abs()));
            assert!((0.1..0.75).contains(&peak), "{cue:?} at {rate}: {peak}");
            // The first and the last half of a thousandth of a second.
            let edge = rate as usize / 2000;
            for part in [&samples[..edge], &samples[samples.len() - edge..]] {
                assert!(part.iter().all(|s| s.abs() < 0.02 * peak), "{cue:?} at {rate}: {part:?}");
            }
            assert!(samples[0].abs() < 1e-6 && samples[samples.len() - 1].abs() < 1e-6, "{cue:?} at {rate}");
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            assert!(mean.abs() < 1e-4, "{cue:?} at {rate}: pushes to one side by {mean}");
        }
    }

    #[test]
    fn nothing_in_them_is_sudden_or_shrill() {
        for cue in Cue::ALL {
            let samples = cue.samples(48_000);
            let peak = samples.iter().fold(0.0f32, |most, s| most.max(s.abs()));
            let step = samples.windows(2).fold(0.0f32, |most, w| most.max((w[1] - w[0]).abs()));
            // As steep as a tone of 2 kHz at full strength would be.
            assert!(step < peak * TAU * 2000.0 / 48_000.0, "{cue:?}: a step of {step} with a peak of {peak}");
            let high = power_above(&samples, 48_000.0, 4000.0);
            assert!(high < 1e-3, "{cue:?}: {high} of it is above 4 kHz");
        }
    }

    #[test]
    fn they_are_equally_loud_at_every_rate() {
        for (cue, rate) in Cue::ALL.into_iter().flat_map(|cue| RATES.map(|rate| (cue, rate))) {
            let plain = loudest(&cue.samples(rate), rate as f32);
            // Without the weights the low ones have more power, for which the
            // ear hears less.
            assert!((0.9 * LOUDNESS..2.6 * LOUDNESS).contains(&plain), "{cue:?} at {rate}: {plain}");
            let same = loudest(&cue.samples(48_000), 48_000.0);
            assert!((plain / same - 1.0).abs() < 0.02, "{cue:?} at {rate}: {plain} and {same}");
        }
        assert!((ear(1000.0) - 1.0).abs() < 0.01 && (ear(440.0) - 0.61).abs() < 0.03, "{} {}", ear(1000.0), ear(440.0));
    }

    #[test]
    fn each_is_told_from_every_other() {
        // How much two sounds are alike, from 0 to 1, wherever they begin.
        let alike = |a: &[f32], b: &[f32]| {
            let power = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
            let shifted = |shift: usize| a.iter().skip(shift).zip(b).map(|(a, b)| a * b).sum::<f32>();
            (0..400).map(|shift| shifted(shift).abs()).fold(0.0, f32::max) / (power(a) * power(b)).sqrt()
        };
        let all = Cue::ALL.map(|cue| (cue, cue.samples(8000)));
        for (index, (cue, samples)) in all.iter().enumerate() {
            assert!(alike(samples, samples) > 0.99);
            for (other, theirs) in &all[index + 1..] {
                let most = alike(samples, theirs).max(alike(theirs, samples));
                assert!(most < 0.85, "{cue:?} and {other:?} are alike: {most}");
            }
        }
    }
}
