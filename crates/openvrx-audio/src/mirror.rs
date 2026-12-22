//! Playing what the headset plays on a second device too, like SteamVR's
//! "Mirror audio": Windows' loopback capture of the headset's speakers is
//! played again on the desktop's.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

use crate::AudioError;

/// The most sound kept waiting for the second device, in seconds.  More
/// would make the mirror lag behind; what doesn't fit is dropped.
const MOST_WAITING_S: f32 = 0.12;

/// Turns sound of one rate and channel count into another.  Linear
/// interpolation: plenty for listening along on desktop speakers.
#[derive(Debug, Clone)]
pub struct Converter {
    in_channels: usize,
    out_channels: usize,
    /// Input frames per output frame.
    step: f64,
    /// Where the next output frame is, in input frames after `previous`.
    phase: f64,
    /// The last input frame of the previous call.
    previous: Vec<f32>,
}

impl Converter {
    /// A converter; channel counts below one are taken as one.
    pub fn new(in_rate: u32, in_channels: u16, out_rate: u32, out_channels: u16) -> Self {
        let in_channels = usize::from(in_channels.max(1));
        Self {
            in_channels,
            out_channels: usize::from(out_channels.max(1)),
            step: f64::from(in_rate.max(1)) / f64::from(out_rate.max(1)),
            phase: 0.0,
            previous: vec![0.0; in_channels],
        }
    }

    /// One output channel from one input frame.  Mono goes to every
    /// channel, a mono output gets the average, and channels the input
    /// doesn't have stay silent.
    fn channel(&self, frame: &[f32], out: usize) -> f32 {
        if self.out_channels == 1 {
            frame.iter().sum::<f32>() / frame.len() as f32
        } else if self.in_channels == 1 {
            frame[0]
        } else {
            frame.get(out).copied().unwrap_or(0.0)
        }
    }

    /// Convert interleaved input and add it to `out`, interleaved.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / self.in_channels;
        if frames == 0 {
            return;
        }
        let frame = |index: usize| -> &[f32] {
            if index == 0 {
                &self.previous
            } else {
                &input[(index - 1) * self.in_channels..index * self.in_channels]
            }
        };
        while self.phase + 1.0 <= frames as f64 {
            let index = self.phase as usize;
            let t = (self.phase - index as f64) as f32;
            let (a, b) = (frame(index), frame(index + 1));
            for channel in 0..self.out_channels {
                let (a, b) = (self.channel(a, channel), self.channel(b, channel));
                out.push(a + (b - a) * t);
            }
            self.phase += self.step;
        }
        self.phase -= frames as f64;
        self.previous.copy_from_slice(&input[(frames - 1) * self.in_channels..frames * self.in_channels]);
    }
}

/// Sound on its way from the headset to the second device.
#[derive(Debug)]
struct Waiting {
    samples: VecDeque<f32>,
    most: usize,
}

impl Waiting {
    fn put(&mut self, samples: &[f32]) {
        self.samples.extend(samples);
        let extra = self.samples.len().saturating_sub(self.most);
        self.samples.drain(..extra);
    }

    fn take(&mut self, out: &mut [f32]) {
        for sample in out.iter_mut() {
            *sample = self.samples.pop_front().unwrap_or(0.0);
        }
    }
}

/// A running mirror; it stops when dropped.  Belongs to the thread that
/// started it.
pub struct Mirror {
    _from: Stream,
    _to: Stream,
    broken: Arc<AtomicBool>,
    /// The device listened to.
    pub source: String,
    /// The device played on.
    pub sink: String,
}

impl Mirror {
    /// Play what `source` plays on `sink` too; both are Windows' device
    /// names.
    pub fn start(source: &str, sink: &str) -> Result<Self, AudioError> {
        if source == sink {
            return Err(AudioError::Enumeration("the mirror would play into the device it listens to".into()));
        }
        let host = cpal::default_host();
        let find = |name: &str| -> Result<cpal::Device, AudioError> {
            let mut devices = host.output_devices().map_err(|e| AudioError::Enumeration(e.to_string()))?;
            devices.find(|d| d.name().is_ok_and(|n| n == name)).ok_or_else(|| AudioError::DeviceGone(name.into()))
        };
        let (from, to) = (find(source)?, find(sink)?);
        let listen = from.default_output_config().map_err(|e| AudioError::Enumeration(e.to_string()))?;
        let play = to.default_output_config().map_err(|e| AudioError::Enumeration(e.to_string()))?;
        let (listen_format, play_format) = (listen.sample_format(), play.sample_format());
        let (listen, play): (StreamConfig, StreamConfig) = (listen.into(), play.into());
        let most = (play.sample_rate.0 as f32 * MOST_WAITING_S) as usize * usize::from(play.channels);
        let waiting = Arc::new(Mutex::new(Waiting { samples: VecDeque::with_capacity(most), most }));
        let broken = Arc::new(AtomicBool::new(false));
        let mut converter = Converter::new(listen.sample_rate.0, listen.channels, play.sample_rate.0, play.channels);

        let into = Arc::clone(&waiting);
        let mut converted = Vec::new();
        let heard = move |samples: &[f32]| {
            converted.clear();
            converter.push(samples, &mut converted);
            // A poisoned lock means the other side panicked; the mirror is
            // then silent, never a reason to stop the headset's sound.
            if let Ok(mut waiting) = into.lock() {
                waiting.put(&converted);
            }
        };
        let from_stream = listen_stream(&from, &listen, listen_format, heard, error_flag(&broken, "listening to the headset"))?;
        let out = Arc::clone(&waiting);
        let wanted = move |samples: &mut [f32]| match out.lock() {
            Ok(mut waiting) => waiting.take(samples),
            Err(_) => samples.fill(0.0),
        };
        let to_stream = play_stream(&to, &play, play_format, wanted, error_flag(&broken, "playing the mirror"))?;
        from_stream.play().map_err(|e| AudioError::Enumeration(e.to_string()))?;
        to_stream.play().map_err(|e| AudioError::Enumeration(e.to_string()))?;
        tracing::info!(source, sink, "mirroring the headset's sound");
        Ok(Self { _from: from_stream, _to: to_stream, broken, source: source.into(), sink: sink.into() })
    }

    /// A device went away or failed; the mirror has to be started again.
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

fn error_flag(broken: &Arc<AtomicBool>, what: &'static str) -> impl FnMut(cpal::StreamError) + Send + 'static {
    let broken = Arc::clone(broken);
    move |error| {
        tracing::warn!(%error, what, "the sound mirror stopped");
        broken.store(true, Ordering::Relaxed);
    }
}

fn build_error(error: cpal::BuildStreamError) -> AudioError {
    AudioError::Enumeration(error.to_string())
}

/// Listen to an output device (Windows' loopback), as `f32` whatever its
/// format.
fn listen_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    format: SampleFormat,
    mut heard: impl FnMut(&[f32]) + Send + 'static,
    error: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<Stream, AudioError> {
    let mut floats = Vec::new();
    match format {
        SampleFormat::F32 => device.build_input_stream(config, move |data: &[f32], _: &_| heard(data), error, None),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _: &_| {
                floats.clear();
                floats.extend(data.iter().map(|s| f32::from(*s) / 32768.0));
                heard(&floats);
            },
            error,
            None,
        ),
        SampleFormat::I32 => device.build_input_stream(
            config,
            move |data: &[i32], _: &_| {
                floats.clear();
                floats.extend(data.iter().map(|s| *s as f32 / 2_147_483_648.0));
                heard(&floats);
            },
            error,
            None,
        ),
        other => return Err(AudioError::Enumeration(format!("the headset's sound format {other:?} can't be mirrored"))),
    }
    .map_err(build_error)
}

/// Play on an output device, from `f32` whatever its format.
fn play_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    format: SampleFormat,
    mut wanted: impl FnMut(&mut [f32]) + Send + 'static,
    error: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<Stream, AudioError> {
    let mut floats = Vec::new();
    match format {
        SampleFormat::F32 => device.build_output_stream(config, move |data: &mut [f32], _: &_| wanted(data), error, None),
        SampleFormat::I16 => device.build_output_stream(
            config,
            move |data: &mut [i16], _: &_| {
                floats.resize(data.len(), 0.0);
                wanted(&mut floats);
                for (to, from) in data.iter_mut().zip(&floats) {
                    *to = (from.clamp(-1.0, 1.0) * 32767.0) as i16;
                }
            },
            error,
            None,
        ),
        SampleFormat::I32 => device.build_output_stream(
            config,
            move |data: &mut [i32], _: &_| {
                floats.resize(data.len(), 0.0);
                wanted(&mut floats);
                for (to, from) in data.iter_mut().zip(&floats) {
                    *to = (f64::from(from.clamp(-1.0, 1.0)) * 2_147_483_647.0) as i32;
                }
            },
            error,
            None,
        ),
        other => return Err(AudioError::Enumeration(format!("the mirror device's sound format {other:?} isn't supported"))),
    }
    .map_err(build_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_rate_and_channels_pass_through_one_frame_late() {
        let mut converter = Converter::new(48_000, 2, 48_000, 2);
        let mut out = Vec::new();
        converter.push(&[0.1, 0.2, 0.3, 0.4], &mut out);
        converter.push(&[0.5, 0.6], &mut out);
        assert_eq!(out, vec![0.0, 0.0, 0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn rates_change_the_number_of_frames_but_not_the_length_of_the_sound() {
        let input: Vec<f32> = (0..4800).map(|i| i as f32 / 4800.0).collect();
        for (from, to) in [(48_000, 44_100), (44_100, 48_000), (96_000, 48_000)] {
            let mut converter = Converter::new(from, 1, to, 1);
            let mut out = Vec::new();
            for chunk in input.chunks(441) {
                converter.push(chunk, &mut out);
            }
            let expected = input.len() as f64 * f64::from(to) / f64::from(from);
            assert!((out.len() as f64 - expected).abs() <= 2.0, "{from}->{to}: {} vs {expected}", out.len());
            // A ramp stays a rising ramp.
            assert!(out.windows(2).all(|w| w[1] >= w[0]), "{from}->{to}");
        }
    }

    #[test]
    fn channels_are_spread_or_mixed() {
        let mut out = Vec::new();
        Converter::new(1, 1, 1, 2).push(&[0.0, 0.5], &mut out);
        assert_eq!(out, vec![0.0, 0.0, 0.0, 0.0]);
        let mut out = Vec::new();
        let mut mono_to_stereo = Converter::new(1, 1, 1, 2);
        mono_to_stereo.push(&[0.5, 0.5], &mut out);
        assert_eq!(&out[2..], &[0.5, 0.5]);
        let mut out = Vec::new();
        let mut stereo_to_mono = Converter::new(1, 2, 1, 1);
        stereo_to_mono.push(&[0.2, 0.4, 0.2, 0.4], &mut out);
        assert!((out[1] - 0.3).abs() < 1e-6);
        let mut out = Vec::new();
        let mut stereo_to_six = Converter::new(1, 2, 1, 6);
        stereo_to_six.push(&[0.2, 0.4, 0.2, 0.4], &mut out);
        assert_eq!(&out[6..], &[0.2, 0.4, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_lagging_mirror_drops_the_oldest_sound() {
        let mut waiting = Waiting { samples: VecDeque::new(), most: 4 };
        waiting.put(&[1.0, 2.0, 3.0]);
        waiting.put(&[4.0, 5.0, 6.0]);
        let mut out = [0.0; 6];
        waiting.take(&mut out);
        assert_eq!(out, [3.0, 4.0, 5.0, 6.0, 0.0, 0.0], "and silence when nothing waits");
    }

    #[test]
    fn mirroring_into_the_same_device_is_refused() {
        assert!(Mirror::start("Headset", "Headset").is_err());
    }
}
