//! Making the headset Windows' default sound device while OpenVRX runs, as
//! SteamVR does, and giving Windows its own choice back afterwards.
//!
//! The decisions live here, apart from Windows, so that they can be tested
//! with a stand-in for Windows' sound devices ([`Endpoints`]).

use serde::{Deserialize, Serialize};

use crate::AudioError;

/// Playback or recording, as Windows keeps one default for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Flow {
    /// Speakers and headphones.
    Playback,
    /// Microphones.
    Recording,
}

impl Flow {
    /// Both, in a fixed order.
    pub const BOTH: [Flow; 2] = [Flow::Playback, Flow::Recording];
}

/// One of Windows' sound devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// Windows' id of the device; drivers report the headset's with it.
    pub id: String,
    /// The name Windows shows, which is also what [`crate::AudioDevice`]
    /// calls it.
    pub name: String,
}

/// Windows' sound devices, or a stand-in for them.
pub trait Endpoints {
    /// The devices that are there now.
    fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError>;
    /// The id of the default device; `None` when there is none.
    fn default_id(&mut self, flow: Flow) -> Result<Option<String>, AudioError>;
    /// Make a device the default for everything (games, calls, the rest).
    fn set_default(&mut self, flow: Flow, id: &str) -> Result<(), AudioError>;
}

/// The headset's own sound devices, as its driver reports them (OpenVR's
/// `Prop_Audio_DefaultPlaybackDeviceId_String` and
/// `Prop_Audio_DefaultRecordingDeviceId_String`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadsetEndpoints {
    /// Its speakers or headphones.
    pub playback: Option<String>,
    /// Its microphone.
    pub recording: Option<String>,
}

impl HeadsetEndpoints {
    fn of(&self, flow: Flow) -> Option<&str> {
        match flow {
            Flow::Playback => self.playback.as_deref(),
            Flow::Recording => self.recording.as_deref(),
        }
        .map(str::trim)
        .filter(|id| !id.is_empty())
    }
}

/// What the runtime wants from Windows' sound.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// A headset is there and OpenVRX runs; without one nothing is switched
    /// and what was switched is given back.
    pub active: bool,
    /// Use the headset's own devices when the user chose none.
    pub follow_headset: bool,
    /// The speakers the user chose, as a device id of [`crate::AudioDevice`]
    /// (`Output:<name>`) or a bare name; empty is automatic.
    pub playback: String,
    /// The microphone the user chose, the same way; empty is automatic.
    pub recording: String,
    /// The headset's own devices.
    pub headset: HeadsetEndpoints,
    /// Give Windows its default devices back when no longer active.
    pub restore: bool,
}

impl Request {
    fn chosen(&self, flow: Flow) -> &str {
        let chosen = match flow {
            Flow::Playback => self.playback.as_str(),
            Flow::Recording => self.recording.as_str(),
        };
        // The settings keep `Output:<name>`; Windows only knows the name.
        chosen.strip_prefix("Output:").or_else(|| chosen.strip_prefix("Input:")).unwrap_or(chosen).trim()
    }
}

/// A default device changed by OpenVRX, remembered so that it can be given
/// back, also after OpenVRX ended without doing so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// Windows' default before; `None` when there was none.
    pub previous: Option<String>,
    /// The device OpenVRX made the default.
    pub ours: String,
}

/// What OpenVRX changed, for each flow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switched {
    /// Speakers.
    pub playback: Option<Switch>,
    /// Microphone.
    pub recording: Option<Switch>,
}

impl Switched {
    /// The switch of one flow.
    pub fn of(&self, flow: Flow) -> Option<&Switch> {
        match flow {
            Flow::Playback => self.playback.as_ref(),
            Flow::Recording => self.recording.as_ref(),
        }
    }

    fn slot(&mut self, flow: Flow) -> &mut Option<Switch> {
        match flow {
            Flow::Playback => &mut self.playback,
            Flow::Recording => &mut self.recording,
        }
    }

    /// Nothing is switched.
    pub fn is_empty(&self) -> bool {
        self.playback.is_none() && self.recording.is_none()
    }
}

/// Something the router did, for the log and the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A device was made the default.
    Switched { flow: Flow, to: String },
    /// Windows' own choice was given back.
    Restored { flow: Flow, to: String },
    /// The user picked another default meanwhile; it is left alone.
    LeftAlone { flow: Flow },
}

/// Switches Windows' defaults to the headset and back.
#[derive(Debug, Default)]
pub struct Router {
    switched: Switched,
    /// The device each flow was last pointed at, so that a default the user
    /// picks while OpenVRX runs isn't taken away again every few seconds.
    applied: [Option<String>; 2],
    /// The chosen device of each flow that isn't there, as the log says it
    /// already; this is asked every few seconds.
    missing: [Option<String>; 2],
}

impl Router {
    /// A router that remembers what an earlier run switched.
    pub fn resume(switched: Switched) -> Self {
        let applied = [switched.playback.as_ref().map(|s| s.ours.clone()), switched.recording.as_ref().map(|s| s.ours.clone())];
        Self { switched, applied, ..Self::default() }
    }

    /// What is switched now, to be kept on disk.
    pub fn switched(&self) -> &Switched {
        &self.switched
    }

    /// The device that should be the default, `None` for Windows' own.
    pub fn wanted(request: &Request, flow: Flow, devices: &[Endpoint]) -> Option<Endpoint> {
        if !request.active {
            return None;
        }
        let chosen = request.chosen(flow);
        if !chosen.is_empty() {
            if let Some(device) = devices.iter().find(|d| d.name == chosen || d.id == chosen) {
                return Some(device.clone());
            }
        }
        if request.follow_headset || !chosen.is_empty() {
            let id = request.headset.of(flow)?;
            return devices.iter().find(|d| d.id.eq_ignore_ascii_case(id)).cloned();
        }
        None
    }

    /// The user's choice, if it isn't there and that is news.
    fn newly_missing<'a>(&mut self, request: &'a Request, flow: Flow, index: usize, devices: &[Endpoint]) -> Option<&'a str> {
        let chosen = request.chosen(flow);
        let is_missing = request.active && !chosen.is_empty() && !devices.iter().any(|d| d.name == chosen || d.id == chosen);
        let missing = is_missing.then_some(chosen);
        if self.missing[index].as_deref() == missing {
            return None;
        }
        self.missing[index] = missing.map(str::to_owned);
        missing
    }

    /// Bring Windows' defaults in line with the request.  Errors of one flow
    /// don't keep the other from being done; the first is returned.
    pub fn apply(&mut self, endpoints: &mut dyn Endpoints, request: &Request) -> Result<Vec<Change>, AudioError> {
        let mut changes = Vec::new();
        let mut first_error = None;
        for (index, flow) in Flow::BOTH.into_iter().enumerate() {
            match self.apply_flow(endpoints, request, flow, index) {
                Ok(Some(change)) => changes.push(change),
                Ok(None) => {}
                Err(error) => {
                    let which = if cfg!(windows) { "Windows'" } else { "the default" };
                    tracing::warn!(?flow, %error, "cannot change {which} sound device");
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) if changes.is_empty() => Err(error),
            _ => Ok(changes),
        }
    }

    fn apply_flow(&mut self, endpoints: &mut dyn Endpoints, request: &Request, flow: Flow, index: usize) -> Result<Option<Change>, AudioError> {
        let devices = endpoints.list(flow)?;
        if let Some(chosen) = self.newly_missing(request, flow, index, &devices) {
            tracing::warn!(?flow, chosen, "the chosen sound device is not there; following the headset");
        }
        let Some(wanted) = Self::wanted(request, flow, &devices) else {
            self.applied[index] = None;
            if request.restore {
                return self.restore(endpoints, flow);
            }
            return Ok(self.switched.slot(flow).take().map(|_| Change::LeftAlone { flow }));
        };
        if self.applied[index].as_deref() == Some(wanted.id.as_str()) {
            return Ok(None);
        }
        let current = endpoints.default_id(flow)?;
        self.applied[index] = Some(wanted.id.clone());
        if current.as_deref() == Some(wanted.id.as_str()) {
            return Ok(None);
        }
        endpoints.set_default(flow, &wanted.id)?;
        let slot = self.switched.slot(flow);
        // Switching from one of our own choices to another keeps what
        // Windows had before the first.
        let previous = match slot.take() {
            Some(switch) => switch.previous,
            None => current,
        };
        *slot = Some(Switch { previous, ours: wanted.id.clone() });
        Ok(Some(Change::Switched { flow, to: wanted.name }))
    }

    /// Give one flow its default back, unless the user picked another one
    /// meanwhile or the old one is gone.
    pub fn restore(&mut self, endpoints: &mut dyn Endpoints, flow: Flow) -> Result<Option<Change>, AudioError> {
        let Some(switch) = self.switched.slot(flow).clone() else { return Ok(None) };
        let current = endpoints.default_id(flow)?;
        let change = match &switch.previous {
            Some(previous) if current.as_deref() == Some(switch.ours.as_str()) => {
                let devices = endpoints.list(flow)?;
                match devices.iter().find(|d| &d.id == previous) {
                    Some(device) => {
                        endpoints.set_default(flow, previous)?;
                        Some(Change::Restored { flow, to: device.name.clone() })
                    }
                    None => {
                        tracing::info!(?flow, "the earlier default sound device is gone; nothing to give back");
                        None
                    }
                }
            }
            Some(_) => Some(Change::LeftAlone { flow }),
            None => None,
        };
        *self.switched.slot(flow) = None;
        Ok(change)
    }

    /// Give both flows their defaults back.
    pub fn restore_all(&mut self, endpoints: &mut dyn Endpoints) -> Vec<Change> {
        self.applied = [None, None];
        Flow::BOTH
            .into_iter()
            .filter_map(|flow| {
                let restored = self.restore(endpoints, flow);
                restored.inspect_err(|error| tracing::warn!(?flow, %error, "cannot give the sound device back")).ok()
            })
            .flatten()
            .collect()
    }
}

/// A stand-in for Windows' sound devices, for tests.
#[derive(Debug, Default, Clone)]
pub struct FakeEndpoints {
    /// The devices of each flow.
    pub devices: [Vec<Endpoint>; 2],
    /// The defaults.
    pub defaults: [Option<String>; 2],
    /// Every `set_default` call, in order.
    pub calls: Vec<(Flow, String)>,
}

impl FakeEndpoints {
    fn index(flow: Flow) -> usize {
        match flow {
            Flow::Playback => 0,
            Flow::Recording => 1,
        }
    }

    /// Add a device.
    pub fn add(&mut self, flow: Flow, id: &str, name: &str) {
        self.devices[Self::index(flow)].push(Endpoint { id: id.into(), name: name.into() });
    }

    /// The default of a flow.
    pub fn default_of(&self, flow: Flow) -> Option<&str> {
        self.defaults[Self::index(flow)].as_deref()
    }

    /// Change the default as the user would in Windows.
    pub fn user_picks(&mut self, flow: Flow, id: &str) {
        self.defaults[Self::index(flow)] = Some(id.into());
    }
}

impl Endpoints for FakeEndpoints {
    fn list(&mut self, flow: Flow) -> Result<Vec<Endpoint>, AudioError> {
        Ok(self.devices[Self::index(flow)].clone())
    }

    fn default_id(&mut self, flow: Flow) -> Result<Option<String>, AudioError> {
        Ok(self.defaults[Self::index(flow)].clone())
    }

    fn set_default(&mut self, flow: Flow, id: &str) -> Result<(), AudioError> {
        if !self.devices[Self::index(flow)].iter().any(|d| d.id == id) {
            return Err(AudioError::DeviceGone(id.into()));
        }
        self.calls.push((flow, id.into()));
        self.defaults[Self::index(flow)] = Some(id.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc() -> FakeEndpoints {
        let mut pc = FakeEndpoints::default();
        pc.add(Flow::Playback, "{speakers}", "Speakers (Realtek)");
        pc.add(Flow::Playback, "{hmd}", "Headset Earphones");
        pc.add(Flow::Recording, "{webcam}", "Webcam Microphone");
        pc.add(Flow::Recording, "{hmd-mic}", "Headset Microphone");
        pc.user_picks(Flow::Playback, "{speakers}");
        pc.user_picks(Flow::Recording, "{webcam}");
        pc
    }

    fn headset() -> Request {
        Request {
            active: true,
            follow_headset: true,
            headset: HeadsetEndpoints { playback: Some("{HMD}".into()), recording: Some("{hmd-mic}".into()) },
            restore: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_headset_becomes_the_default_and_windows_gets_its_own_back() {
        let mut pc = pc();
        let mut router = Router::default();
        let changes = router.apply(&mut pc, &headset()).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!((pc.default_of(Flow::Playback), pc.default_of(Flow::Recording)), (Some("{hmd}"), Some("{hmd-mic}")));
        assert_eq!(router.switched().of(Flow::Playback).unwrap().previous.as_deref(), Some("{speakers}"));
        // Asking again changes nothing.
        assert!(router.apply(&mut pc, &headset()).unwrap().is_empty());
        assert_eq!(pc.calls.len(), 2);
        // The headset goes away.
        let changes = router.apply(&mut pc, &Request { active: false, ..headset() }).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!((pc.default_of(Flow::Playback), pc.default_of(Flow::Recording)), (Some("{speakers}"), Some("{webcam}")));
        assert!(router.switched().is_empty());
    }

    #[test]
    fn a_default_the_user_picks_meanwhile_is_neither_fought_nor_undone() {
        let mut pc = pc();
        let mut router = Router::default();
        router.apply(&mut pc, &headset()).unwrap();
        pc.user_picks(Flow::Playback, "{speakers}");
        assert!(router.apply(&mut pc, &headset()).unwrap().is_empty(), "not taken away again");
        assert_eq!(pc.default_of(Flow::Playback), Some("{speakers}"));
        pc.user_picks(Flow::Recording, "{webcam}");
        let changes = router.restore_all(&mut pc);
        assert_eq!(changes, vec![Change::LeftAlone { flow: Flow::Playback }, Change::LeftAlone { flow: Flow::Recording }]);
        assert_eq!(pc.calls.len(), 2, "nothing set while giving back");
    }

    #[test]
    fn the_users_choice_wins_over_the_headsets_devices() {
        let mut pc = pc();
        let mut router = Router::default();
        let request = Request { playback: "Output:Speakers (Realtek)".into(), recording: "Input:Webcam Microphone".into(), ..headset() };
        assert!(router.apply(&mut pc, &request).unwrap().is_empty(), "they are the defaults already");
        assert!(pc.calls.is_empty());
        // A chosen device that isn't there falls back to the headset's.
        let request = Request { playback: "Output:Unplugged USB".into(), ..headset() };
        router.apply(&mut pc, &request).unwrap();
        assert_eq!(pc.default_of(Flow::Playback), Some("{hmd}"));
    }

    #[test]
    fn a_chosen_device_that_is_gone_is_news_only_once() {
        let mut pc = pc();
        let mut router = Router::default();
        let mut news = |pc: &FakeEndpoints, request: &Request| {
            router.newly_missing(request, Flow::Playback, 0, &pc.devices[0]).map(str::to_owned)
        };
        let request = Request { playback: "Output:Unplugged USB".into(), ..headset() };
        assert_eq!(news(&pc, &request).as_deref(), Some("Unplugged USB"));
        assert_eq!(news(&pc, &request), None, "the log says so already");
        pc.add(Flow::Playback, "{usb}", "Unplugged USB");
        assert_eq!(news(&pc, &request), None);
        pc.devices[0].pop();
        assert_eq!(news(&pc, &request).as_deref(), Some("Unplugged USB"), "it was there meanwhile");
        assert_eq!(news(&pc, &Request { active: false, ..request.clone() }), None);
        assert_eq!(news(&pc, &headset()), None, "nothing was chosen");
    }

    #[test]
    fn without_following_the_headset_or_knowing_its_devices_nothing_changes() {
        let mut pc = pc();
        let mut router = Router::default();
        router.apply(&mut pc, &Request { follow_headset: false, ..headset() }).unwrap();
        router.apply(&mut pc, &Request { headset: HeadsetEndpoints::default(), ..headset() }).unwrap();
        let unknown = HeadsetEndpoints { playback: Some("{not-there}".into()), recording: Some("  ".into()) };
        router.apply(&mut pc, &Request { headset: unknown, ..headset() }).unwrap();
        assert!(pc.calls.is_empty() && router.switched().is_empty());
    }

    #[test]
    fn without_giving_back_the_headset_stays_the_default() {
        let mut pc = pc();
        let mut router = Router::default();
        router.apply(&mut pc, &Request { restore: false, ..headset() }).unwrap();
        router.apply(&mut pc, &Request { active: false, restore: false, ..headset() }).unwrap();
        assert_eq!(pc.default_of(Flow::Playback), Some("{hmd}"));
        assert!(router.switched().is_empty(), "and it isn't remembered for later either");
    }

    #[test]
    fn what_an_ended_run_switched_is_given_back_by_the_next() {
        let mut pc = pc();
        let mut router = Router::default();
        router.apply(&mut pc, &headset()).unwrap();
        let kept = toml::to_string(router.switched()).unwrap();
        // OpenVRX ended without giving back; the next run reads the file.
        let mut router = Router::resume(toml::from_str(&kept).unwrap());
        router.apply(&mut pc, &Request { active: false, ..headset() }).unwrap();
        assert_eq!(pc.default_of(Flow::Playback), Some("{speakers}"));
        // And with the headset still there it carries on without switching twice.
        let mut pc = self::pc();
        let mut router = Router::default();
        router.apply(&mut pc, &headset()).unwrap();
        let mut router = Router::resume(router.switched().clone());
        assert!(router.apply(&mut pc, &headset()).unwrap().is_empty());
        router.restore_all(&mut pc);
        assert_eq!(pc.default_of(Flow::Recording), Some("{webcam}"));
    }

    #[test]
    fn a_vanished_old_default_is_not_restored() {
        let mut pc = pc();
        let mut router = Router::default();
        router.apply(&mut pc, &headset()).unwrap();
        pc.devices[0].retain(|d| d.id != "{speakers}");
        assert!(router.restore(&mut pc, Flow::Playback).unwrap().is_none());
        assert_eq!(pc.default_of(Flow::Playback), Some("{hmd}"));
    }
}
