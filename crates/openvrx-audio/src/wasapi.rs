//! Windows' sound devices, read through the Core Audio API and changed
//! through `IPolicyConfig`.
//!
//! Windows has no documented way to change the default sound device;
//! Windows' own Sound settings, SteamVR and tools like EarTrumpet use the
//! undocumented `IPolicyConfig` interface of the `PolicyConfigClient` class.
//! Its ids and the order of its methods are the ones those tools publish;
//! only `SetDefaultEndpoint` is called, the methods before it are declared
//! to keep the order of the table right and never used.

use windows::core::{IUnknown, Interface, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

use crate::route::{Endpoint, Endpoints, Flow};
use crate::AudioError;

/// What `GetDefaultAudioEndpoint` answers when there is no default device:
/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`.
pub(crate) const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32 as i32);

/// `PolicyConfigClient`, the class behind `IPolicyConfig`.
const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// `IPolicyConfig`, kept apart so that the names its methods must have
/// (and the methods that are only there for the order) are allowed.
mod policy {
    #![allow(non_snake_case, dead_code)]

    use windows::core::{interface, IUnknown, IUnknown_Vtbl, HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::ERole;

    /// The interface Windows' Sound settings use to change the default device
    /// (Windows 7 and later).
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, device: PCWSTR, format: *mut *mut std::ffi::c_void) -> HRESULT;
        fn GetDeviceFormat(&self, device: PCWSTR, default: i32, format: *mut *mut std::ffi::c_void) -> HRESULT;
        fn ResetDeviceFormat(&self, device: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, device: PCWSTR, endpoint: *mut std::ffi::c_void, mix: *mut std::ffi::c_void) -> HRESULT;
        fn GetProcessingPeriod(&self, device: PCWSTR, default: i32, default_period: *mut i64, minimum: *mut i64) -> HRESULT;
        fn SetProcessingPeriod(&self, device: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, device: PCWSTR, mode: *mut std::ffi::c_void) -> HRESULT;
        fn SetShareMode(&self, device: PCWSTR, mode: *mut std::ffi::c_void) -> HRESULT;
        fn GetPropertyValue(&self, device: PCWSTR, store: i32, key: *const std::ffi::c_void, value: *mut std::ffi::c_void) -> HRESULT;
        fn SetPropertyValue(&self, device: PCWSTR, store: i32, key: *const std::ffi::c_void, value: *mut std::ffi::c_void) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
    }
}

use policy::IPolicyConfig;

fn flow_of(flow: Flow) -> EDataFlow {
    match flow {
        Flow::Playback => eRender,
        Flow::Recording => eCapture,
    }
}

fn failed(what: &str, error: windows::core::Error) -> AudioError {
    AudioError::Enumeration(format!("{what}: {error}"))
}

/// COM set up on this thread; taken down again when dropped.
pub(crate) struct Com {
    initialized: bool,
    /// COM belongs to the thread.
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Com {
    pub(crate) fn new() -> Self {
        // SAFETY: plain COM call; `Drop` is its counterpart.
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { initialized, _not_send: std::marker::PhantomData }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: the counterpart of `CoInitializeEx` in `new`, on the
            // same thread as the type can't be sent.
            unsafe { CoUninitialize() };
        }
    }
}

/// Windows' sound devices.  Belongs to the thread that made it, which COM
/// is set up on.
pub struct WindowsEndpoints {
    devices: IMMDeviceEnumerator,
    policy: Option<IPolicyConfig>,
    /// Last, so that the objects above are released before COM ends.
    _com: Com,
}

impl WindowsEndpoints {
    /// Connect to Windows' sound devices.
    pub fn new() -> Result<Self, AudioError> {
        let com = Com::new();
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| failed("no sound devices", e))?;
            let policy = CoCreateInstance::<_, IUnknown>(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
                .and_then(|unknown| unknown.cast::<IPolicyConfig>())
                .inspect_err(|error| tracing::warn!(%error, "Windows doesn't let the default sound device be changed"))
                .ok();
            Ok(Self { devices, policy, _com: com })
        }
    }

    fn id_of(device: &IMMDevice) -> Result<String, AudioError> {
        // SAFETY: the string comes from COM's allocator and is freed after
        // it is copied.
        unsafe {
            let id: PWSTR = device.GetId().map_err(|e| failed("device without id", e))?;
            let text = id.to_string();
            CoTaskMemFree(Some(id.0 as *const _));
            text.map_err(|e| AudioError::Corrupt(e.to_string()))
        }
    }
}

impl Endpoints for WindowsEndpoints {
    fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError> {
        // SAFETY: plain COM calls whose results are checked.
        unsafe {
            let all = self.devices.EnumAudioEndpoints(flow_of(flow), DEVICE_STATE_ACTIVE).map_err(|e| failed("listing sound devices", e))?;
            let count = all.GetCount().map_err(|e| failed("listing sound devices", e))?;
            let mut list = Vec::with_capacity(count as usize);
            for index in 0..count {
                let Ok(device) = all.Item(index) else { continue };
                let id = Self::id_of(&device)?;
                let name = device
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                    .map(|value| value.to_string())
                    .unwrap_or_else(|_| id.clone());
                list.push(Endpoint { id, name });
            }
            Ok(list)
        }
    }

    fn default_id(&mut self, flow: Flow) -> Result<Option<String>, AudioError> {
        // SAFETY: plain COM call.
        match unsafe { self.devices.GetDefaultAudioEndpoint(flow_of(flow), eConsole) } {
            Ok(device) => Self::id_of(&device).map(Some),
            Err(error) if error.code() == E_NOTFOUND => Ok(None),
            Err(error) => Err(failed("reading the default sound device", error)),
        }
    }

    fn set_default(&mut self, flow: Flow, id: &str) -> Result<(), AudioError> {
        let policy = self.policy.as_ref().ok_or_else(|| AudioError::Enumeration("Windows doesn't let the default be changed".into()))?;
        let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
        // Windows' Sound settings set all three roles; doing the same keeps
        // games, media players and calls on the same device.
        for role in [eConsole, eMultimedia, eCommunications] {
            // SAFETY: the id ends with a zero and outlives the call.
            unsafe { policy.SetDefaultEndpoint(PCWSTR(wide.as_ptr()), role) }
                .ok()
                .map_err(|e| failed(&format!("making the {flow:?} device the default"), e))?;
        }
        Ok(())
    }
}

/// Play Windows' warning sound ("Exclamation") without waiting for it.
pub fn play_warning() {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    let alias: Vec<u16> = "SystemExclamation".encode_utf16().chain([0]).collect();
    // SAFETY: the name ends with a zero; with SND_ASYNC Windows copies what
    // it needs before returning.
    let played = unsafe { PlaySoundW(PCWSTR(alias.as_ptr()), HMODULE::default(), SND_ALIAS | SND_ASYNC | SND_NODEFAULT) };
    if !played.as_bool() {
        tracing::debug!("Windows has no warning sound to play");
    }
}
