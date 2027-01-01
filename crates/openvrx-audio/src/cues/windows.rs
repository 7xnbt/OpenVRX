//! The sound device on Windows, in WASAPI's shared mode: Windows mixes the
//! sounds with everything else that is heard.

use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetThreadPriority, WaitForSingleObject, THREAD_PRIORITY_HIGHEST,
};

use super::player::Output;
use super::{Cue, Mixer};
use crate::wasapi::{Com, E_NOTFOUND};

/// Sound that is written ahead, in units of 100 ns: three of Windows' usual
/// periods.  A sound that comes while another plays waits behind it.
const AHEAD: i64 = 300_000;
/// A device that hasn't asked for sound after this time doesn't work.
const PATIENCE_MS: u32 = 500;
/// Silence after the last sound, for what is still on its way to the
/// speakers when the device is stopped.
const TAIL_MS: u32 = 30;
/// Many headsets' speakers fall asleep as soon as nothing plays and swallow
/// the beginning of what comes next, which may be all of a click.  While more
/// sounds may come, the device goes on for this long after the last one.
const AWAKE: Duration = Duration::from_secs(30);
/// Samples as `f32`, in a format's tag and, where that says "see below", in
/// the first field of the id below.
const FLOAT: u16 = 3;
const SEE_BELOW: u16 = 0xFFFE;

/// Windows' default device, opened when it is needed.
pub struct Device {
    devices: Option<IMMDeviceEnumerator>,
    stream: Option<Stream>,
    mixer: Mixer,
    /// [`AWAKE`], or less in a test.
    awake: Duration,
    /// Last, so that the objects above are released before COM ends.
    _com: Com,
}

struct Stream {
    /// Windows' id of the device.
    device: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    /// Windows wants more sound.
    wants: Event,
    /// Frames that fit into the buffer.
    size: u32,
    rate: u32,
    channels: u16,
    runs: bool,
    /// Since when everything was heard.
    rests: Option<Instant>,
    /// Frames of silence to write after the last sound, and those written.
    tail: u32,
    quiet: u32,
}

/// An event of Windows'.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is this object's own.  Nothing could be done
        // if it couldn't be closed.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |error| format!("{what}: {}", error.message())
}

fn id_of(device: &IMMDevice) -> Result<String, String> {
    // SAFETY: the string comes from COM's allocator and is freed after it is
    // copied.
    unsafe {
        let id: PWSTR = device.GetId().map_err(failed("the sound device has no id"))?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0 as *const _));
        text.map_err(|error| error.to_string())
    }
}

impl Device {
    pub fn new() -> Self {
        // SAFETY: a plain call about this thread.  Without the priority the
        // sounds may only stutter while the PC is busy.
        if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) } {
            tracing::debug!(%error, "the sounds' thread keeps its usual priority");
        }
        // Most devices have this rate.
        Self { devices: None, stream: None, mixer: Mixer::new(48_000, 2), awake: AWAKE, _com: Com::new() }
    }

    /// The device games are heard from now.
    fn default_device(&mut self) -> Result<IMMDevice, String> {
        let devices = match &self.devices {
            Some(devices) => devices,
            None => {
                // SAFETY: plain COM call; COM is set up on this thread.
                let made = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
                self.devices.insert(made.map_err(failed("Windows doesn't tell its sound devices"))?)
            }
        };
        // SAFETY: plain COM call.
        unsafe { devices.GetDefaultAudioEndpoint(eRender, eConsole) }.map_err(|error| match error.code() {
            E_NOTFOUND => "Windows has no sound output".to_owned(),
            _ => failed("Windows doesn't tell its default sound device")(error),
        })
    }
}

impl Output for Device {
    fn prepare(&mut self) -> Result<(), String> {
        let device = self.default_device()?;
        let id = id_of(&device)?;
        if self.stream.as_ref().is_some_and(|stream| stream.device == id) {
            return Ok(());
        }
        // A sound that plays on the old one is over with it.
        self.stream = None;
        let stream = Stream::open(&device, id)?;
        self.mixer.suit(stream.rate, stream.channels);
        self.stream = Some(stream);
        Ok(())
    }

    fn play(&mut self, cue: Cue, volume: f32, after: Duration) -> Result<(), String> {
        let stream = self.stream.as_mut().ok_or("the sound device isn't open")?;
        self.mixer.add(cue, volume, after);
        (stream.quiet, stream.rests) = (0, None);
        stream.fill(&mut self.mixer)?;
        if stream.runs {
            return Ok(());
        }
        // SAFETY: plain COM call.
        unsafe { stream.client.Start() }.map_err(failed("the sound device can't be started"))?;
        stream.runs = true;
        Ok(())
    }

    fn go_on(&mut self, stay: bool) -> Result<bool, String> {
        let Some(stream) = &mut self.stream else { return Ok(false) };
        // SAFETY: the event lives as long as the stream.
        if unsafe { WaitForSingleObject(stream.wants.0, PATIENCE_MS) } != WAIT_OBJECT_0 {
            return Err("the sound device has stopped".to_owned());
        }
        if !stream.fill(&mut self.mixer)? {
            return Ok(true);
        }
        // Nothing is written meanwhile, so that the next sound waits behind
        // nothing; Windows plays silence by itself.
        if stay && stream.rests.get_or_insert_with(Instant::now).elapsed() < self.awake {
            return Ok(true);
        }
        // SAFETY: plain COM calls.  A device that is stopped keeps nothing
        // awake.
        unsafe { stream.client.Stop().and_then(|()| stream.client.Reset()) }.map_err(failed("the sound device can't be stopped"))?;
        (stream.runs, stream.rests) = (false, None);
        Ok(false)
    }

    fn release(&mut self) {
        self.stream = None;
    }
}

impl Stream {
    fn open(device: &IMMDevice, id: String) -> Result<Self, String> {
        // SAFETY: COM calls whose results are checked; the format belongs to
        // COM's allocator and is freed after its last use.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(failed("the sound device can't be opened"))?;
            let own = client.GetMixFormat().map_err(failed("the sound device has no format"))?;
            let is_float = takes_float(own);
            // Windows converts what has another format.
            let (format, flags) = if is_float {
                (own.read_unaligned(), 0)
            } else {
                (stereo(), AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY)
            };
            let wanted: *const WAVEFORMATEX = if is_float { own } else { &format };
            let begun = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK | flags, AHEAD, 0, wanted, None);
            CoTaskMemFree(Some(own as *const _));
            begun.map_err(failed("the sound device doesn't take the sounds"))?;
            let wants = Event(CreateEventW(None, false, false, None).map_err(failed("Windows has no event for the sound device"))?);
            client.SetEventHandle(wants.0).map_err(failed("the sound device can't ask for sound"))?;
            let size = client.GetBufferSize().map_err(failed("the sound device has no buffer"))?;
            let render = client.GetService().map_err(failed("the sound device can't be written to"))?;
            let (rate, channels) = (format.nSamplesPerSec, format.nChannels);
            tracing::debug!(id, rate, channels, size, "sound device opened");
            Ok(Self { device: id, client, render, wants, size, rate, channels, runs: false, rests: None, tail: rate * TAIL_MS / 1000, quiet: 0 })
        }
    }

    /// Write as much as fits.  Returns whether everything was heard.
    fn fill(&mut self, mixer: &mut Mixer) -> Result<bool, String> {
        let failed = failed("the sound device takes no more sound");
        // SAFETY: the buffer has room for as many frames as were asked for,
        // of `channels` samples each, until it is given back.
        unsafe {
            let waiting = self.client.GetCurrentPadding().map_err(&failed)?;
            if mixer.is_silent() && self.quiet >= self.tail {
                return Ok(waiting == 0);
            }
            let free = self.size.saturating_sub(waiting);
            if free == 0 {
                return Ok(false);
            }
            if mixer.is_silent() {
                self.quiet += free;
            }
            let buffer = self.render.GetBuffer(free).map_err(&failed)?;
            let samples = std::slice::from_raw_parts_mut(buffer.cast::<f32>(), free as usize * usize::from(self.channels));
            mixer.fill(samples);
            self.render.ReleaseBuffer(free, 0).map_err(&failed)?;
        }
        Ok(false)
    }
}

/// Whether a format's samples are `f32`, as Windows mixes them.
///
/// # Safety
/// It has to point to a format with all the bytes it says it has.
unsafe fn takes_float(format: *const WAVEFORMATEX) -> bool {
    let head = format.read_unaligned();
    let (tag, bits, more) = (head.wFormatTag, head.wBitsPerSample, head.cbSize);
    // The id is behind two fields of six bytes.
    let below = || unsafe { format.add(1).cast::<u8>().add(6).cast::<u32>().read_unaligned() };
    bits == 32 && (tag == FLOAT || tag == SEE_BELOW && more >= 22 && below() == u32::from(FLOAT))
}

/// Two channels of `f32` at 48 kHz.
fn stereo() -> WAVEFORMATEX {
    let (rate, channels, bytes) = (48_000, 2, 4);
    WAVEFORMATEX {
        wFormatTag: FLOAT,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(channels * bytes),
        nBlockAlign: channels * bytes,
        wBitsPerSample: 8 * bytes,
        cbSize: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_told_apart() {
        #[repr(C, packed(1))]
        struct Long(WAVEFORMATEX, [u8; 6], u32, [u8; 12]);
        let head = WAVEFORMATEX { wFormatTag: SEE_BELOW, cbSize: 22, nChannels: 8, nSamplesPerSec: 96_000, ..stereo() };
        // SAFETY: each has the bytes it says it has.
        unsafe {
            assert!(takes_float(&stereo()));
            assert!(!takes_float(&WAVEFORMATEX { wFormatTag: 1, wBitsPerSample: 16, ..stereo() }));
            for (kind, is_float) in [(3, true), (1, false)] {
                let format = Long(head, [0; 6], kind, [0; 12]);
                assert_eq!(takes_float((&raw const format).cast()), is_float, "{kind}");
            }
        }
    }

    #[test]
    fn the_device_stays_awake_between_sounds_for_a_while() {
        let mut device = Device::new();
        if let Err(problem) = device.prepare() {
            eprintln!("skipped: {problem}");
            return;
        }
        device.awake = Duration::from_millis(300);
        for _ in 0..2 {
            let begin = Instant::now();
            device.play(Cue::Press, 0.0, Duration::ZERO).unwrap();
            // Until everything was heard.
            while device.stream.as_ref().unwrap().rests.is_none() {
                assert!(device.go_on(true).unwrap() && begin.elapsed() < Duration::from_secs(5));
            }
            let stream = device.stream.as_ref().unwrap();
            // SAFETY: plain COM call.
            assert_eq!(unsafe { stream.client.GetCurrentPadding() }.unwrap(), 0, "the next sound waits behind nothing");
            assert!(stream.runs && begin.elapsed().as_secs_f32() > 0.8 * Cue::Press.seconds());
        }
        let begin = Instant::now();
        while device.go_on(true).unwrap() {
            assert!(begin.elapsed() < Duration::from_secs(5), "not for ever");
        }
        assert!(begin.elapsed() > Duration::from_millis(200) && !device.stream.as_ref().unwrap().runs);
        // Nor when nothing more may come.
        device.play(Cue::Press, 0.0, Duration::ZERO).unwrap();
        let begin = Instant::now();
        while device.go_on(false).unwrap() {}
        assert!(begin.elapsed() < Duration::from_millis(280), "{:?}", begin.elapsed());
    }

    /// At no volume: somebody may be listening to something.
    #[test]
    fn the_default_device_is_played_on_and_stopped() {
        let mut device = Device::new();
        if let Err(problem) = device.prepare() {
            eprintln!("skipped: {problem}");
            return;
        }
        let opened = device.stream.as_ref().map(|stream| stream.client.clone());
        for cue in [Cue::Press, Cue::Page] {
            let begin = Instant::now();
            device.prepare().unwrap();
            device.play(cue, 0.0, Duration::ZERO).unwrap();
            let begun = begin.elapsed();
            while device.go_on(false).unwrap() {
                assert!(begin.elapsed() < Duration::from_secs(5), "it ends");
            }
            assert!(begin.elapsed().as_secs_f32() > 0.8 * cue.seconds(), "it isn't cut off");
            let stream = device.stream.as_ref().unwrap();
            // SAFETY: plain COM call.
            let latency = unsafe { stream.client.GetStreamLatency() }.unwrap() as f32 * 1e-4;
            eprintln!("{cue:?}: {:.2} ms to start, {latency:.1} ms on the way", begun.as_secs_f32() * 1000.0);
            assert!(!stream.runs, "nothing plays any more");
        }
        assert_eq!(opened, device.stream.as_ref().map(|stream| stream.client.clone()), "the same stream serves all of them");
        device.release();
        assert!(device.stream.is_none());
    }
}
