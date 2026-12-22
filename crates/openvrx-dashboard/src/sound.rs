//! The loudness of the headset's speakers and microphone.

use openvrx_core::properties::PropertyStore;
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

use crate::state::{Direction, Endpoint, Sound, SoundChange};

/// OpenVR's properties with the names of the headset's sound devices.
const HEADSET_OUTPUT: u32 = 2300;
const HEADSET_INPUT: u32 = 2301;

/// Which sound devices are the headset's, as Windows calls them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The speakers.
    pub output: Option<String>,
    /// The microphone.
    pub input: Option<String>,
}

impl Wanted {
    /// What the headset's driver says about it.
    pub fn of(headset: &PropertyStore) -> Self {
        let name = |id| headset.string(id).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        Self { output: name(HEADSET_OUTPUT), input: name(HEADSET_INPUT) }
    }

    fn name(&self, direction: Direction) -> Option<&str> {
        match direction {
            Direction::Output => self.output.as_deref(),
            Direction::Input => self.input.as_deref(),
        }
    }
}

/// Reads and changes the loudness.
pub trait SoundControl {
    /// How loud it is.
    fn read(&mut self, wanted: &Wanted) -> Sound;
    /// Change it.  Fails with a reason for the user.
    fn change(&mut self, wanted: &Wanted, change: SoundChange) -> Result<(), String>;
}

/// Windows' sound devices.  Belongs to one thread.
pub struct WindowsSound {
    devices: Option<IMMDeviceEnumerator>,
    /// The thread's COM was set up here.
    initialized: bool,
}

impl WindowsSound {
    /// Connect to Windows' sound.
    pub fn new() -> Self {
        // SAFETY: plain COM calls; what was set up is taken down again when
        // this is dropped, on the same thread because it can't be sent.
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let devices = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            let devices = devices.inspect_err(|error: &windows::core::Error| tracing::warn!(%error, "no sound devices")).ok();
            Self { devices, initialized }
        }
    }

    /// The headset's device, or the one Windows uses when the headset has
    /// none or it isn't there.
    fn device(&self, wanted: &Wanted, direction: Direction) -> windows::core::Result<IMMDevice> {
        let devices = self.devices.as_ref().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        if let Some(name) = wanted.name(direction) {
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: the name ends with a zero and lives for the call.
            if let Ok(device) = unsafe { devices.GetDevice(PCWSTR(name.as_ptr())) } {
                // SAFETY: plain COM call.
                let state = unsafe { device.GetState() };
                if state == Ok(windows::Win32::Media::Audio::DEVICE_STATE_ACTIVE) {
                    return Ok(device);
                }
            }
        }
        let flow = if direction == Direction::Output { eRender } else { eCapture };
        // SAFETY: plain COM call.
        unsafe { devices.GetDefaultAudioEndpoint(flow, eConsole) }
    }

    /// Windows' names of the devices of one direction that can be used now,
    /// sorted.  The runtime finds the device the user chose by this name.
    fn names(&self, direction: Direction) -> windows::core::Result<Vec<String>> {
        let devices = self.devices.as_ref().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL))?;
        let flow = if direction == Direction::Output { eRender } else { eCapture };
        // SAFETY: plain COM calls whose results are checked.
        let mut names = unsafe {
            let list = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let mut names = Vec::new();
            for index in 0..list.GetCount()? {
                let device = list.Item(index)?;
                names.push(device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string());
            }
            names
        };
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        Ok(names)
    }

    fn describe(&self, wanted: &Wanted, direction: Direction) -> windows::core::Result<Endpoint> {
        let device = self.device(wanted, direction)?;
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            Ok(Endpoint { name, level: volume.GetMasterVolumeLevelScalar()?.clamp(0.0, 1.0), muted: volume.GetMute()?.as_bool() })
        }
    }
}

impl Default for WindowsSound {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowsSound {
    fn drop(&mut self) {
        self.devices = None;
        if self.initialized {
            // SAFETY: the counterpart of the call in `new`; no object of COM
            // is left.
            unsafe { CoUninitialize() };
        }
    }
}

impl SoundControl for WindowsSound {
    fn read(&mut self, wanted: &Wanted) -> Sound {
        let read = |direction| {
            // Having no microphone is nothing to write about.
            self.describe(wanted, direction).inspect_err(|error| tracing::trace!(%error, ?direction, "no sound device")).ok()
        };
        let names = |direction| {
            self.names(direction).inspect_err(|error| tracing::debug!(%error, ?direction, "the sound devices can't be listed")).unwrap_or_default()
        };
        Sound { output: read(Direction::Output), input: read(Direction::Input), outputs: names(Direction::Output), inputs: names(Direction::Input) }
    }

    fn change(&mut self, wanted: &Wanted, change: SoundChange) -> Result<(), String> {
        let (SoundChange::Level(direction, _) | SoundChange::Mute(direction, _)) = change;
        let device = self.device(wanted, direction);
        // SAFETY: plain COM calls whose results are checked.
        let result = device.and_then(|device| unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            match change {
                SoundChange::Level(_, level) => volume.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null()),
                SoundChange::Mute(_, muted) => volume.SetMute(muted, std::ptr::null()),
            }
        });
        result.map_err(|error| format!("Windows didn't change the loudness: {}", error.message()))
    }
}

/// Windows' name of a device, for tests of [`Wanted`].
#[doc(hidden)]
pub fn default_output() -> Option<String> {
    let sound = WindowsSound::new();
    let device = sound.device(&Wanted::default(), Direction::Output).ok()?;
    // SAFETY: the string is copied before it is freed.
    unsafe {
        let id: PWSTR = device.GetId().ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.as_ptr().cast()));
        drop(device.cast::<IMMDevice>());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads: the user may be listening to something.
    #[test]
    fn the_sound_devices_can_be_read() {
        let mut sound = WindowsSound::new();
        let found = sound.read(&Wanted::default());
        let Some(output) = &found.output else {
            eprintln!("skipped: this PC has no speakers");
            return;
        };
        assert!(!output.name.is_empty() && (0.0..=1.0).contains(&output.level), "{output:?}");
        assert!(found.outputs.contains(&output.name), "{:?} is among {:?}", output.name, found.outputs);
        // The same one by its name, and the default one for a wrong name.
        let by_name = sound.read(&Wanted { output: default_output(), input: None });
        assert_eq!(by_name.output.map(|o| o.name), Some(output.name.clone()));
        let unknown = sound.read(&Wanted { output: Some("no such thing".into()), input: None });
        assert_eq!(unknown.output.map(|o| o.name), Some(output.name.clone()));
    }
}
