//! OpenVRX as the PC's OpenVR runtime while it runs.
//!
//! Programs that are started by Steam or by a shortcut find the runtime in
//! the first entry of `runtime` in `openvrpaths.vrpath`.  While the app or
//! the runtime of OpenVRX runs, that entry is OpenVRX's; the entries that
//! were there stay behind it.  When the last of them ends, what was there is
//! put back (`openvrx_apps::restore_default`).  A part that ends without
//! letting go (a crash) is noticed by the next one, which puts things right.
//!
//! SteamVR goes in front again whenever it starts (`vrstartup.exe` logs
//! "Reset Runtime based on Executable").  That is noticed and reported;
//! OpenVRX goes in front again once no part of SteamVR runs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use openvrx_apps::{default_runtimes, make_default, restore_default, DefaultError, DefaultOf, Restored, RuntimeFiles};

use crate::holders::{self, Holder, Role};
use crate::lock::lock;
use crate::place::{lock_name, may_register, same_folder};
use crate::process::Identity;

/// Longest wait for the other part of OpenVRX.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Where things stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeoverState {
    /// This part doesn't hold the registration: the setting is off, or it has
    /// let go.
    Off,
    /// OpenVRX is the first OpenVR runtime.
    Active,
    /// Another runtime is in front although OpenVRX wants to be there.  It
    /// is left there while SteamVR runs.
    Displaced {
        /// The runtime in front, `None` when there is none.
        first: Option<PathBuf>,
    },
    /// It can't be done; why, in words for the user.
    Failed(String),
}

/// One part of OpenVRX that wants to be the OpenVR runtime.  Dropping it lets
/// go.
pub struct Takeover {
    me: Holder,
    files: RuntimeFiles,
    data: PathBuf,
    holding: bool,
    /// What crashed parts left behind has been put right.
    looked_after_others: bool,
    state: TakeoverState,
}

impl Takeover {
    /// Nothing changes yet.  `files` are OpenVRX's files for programs, `data`
    /// is where the original registration is kept (`place::data_folder`).
    pub fn new(role: Role, files: RuntimeFiles, data: PathBuf) -> Self {
        let me = Holder { process: Identity::current(), role };
        Self { me, files, data, holding: false, looked_after_others: false, state: TakeoverState::Off }
    }

    /// The state after the last [`update`](Self::update).
    pub fn state(&self) -> &TakeoverState {
        &self.state
    }

    /// Hold the registration or let go of it, as `wanted` says, and look
    /// whether OpenVRX is still in front.  `steamvr_runs` keeps OpenVRX from
    /// pushing SteamVR back while it runs.  Call it at start and every few
    /// seconds.
    pub fn update(&mut self, wanted: bool, steamvr_runs: bool) -> &TakeoverState {
        let state = match may_register() {
            Ok(()) if wanted => self.hold(steamvr_runs),
            Ok(()) if self.holding => self.let_go().map(|_| TakeoverState::Off),
            // A part that crashed may have left OpenVRX in front.
            Ok(()) if !self.looked_after_others => repair(&self.data).map(|_| TakeoverState::Off),
            Ok(()) => Ok(TakeoverState::Off),
            // Nothing was ever held, so there is nothing to put back.
            Err(reason) => Err(reason),
        };
        let state = state.unwrap_or_else(TakeoverState::Failed);
        self.looked_after_others = true;
        if state != self.state {
            match &state {
                TakeoverState::Active => tracing::info!(role = ?self.me.role, "OpenVRX is the PC's OpenVR runtime"),
                TakeoverState::Off => tracing::info!(role = ?self.me.role, "this part of OpenVRX doesn't hold the OpenVR registration"),
                TakeoverState::Displaced { first } => {
                    tracing::warn!(first = ?first, "another OpenVR runtime went in front of OpenVRX; SteamVR does that when it starts")
                }
                TakeoverState::Failed(reason) => tracing::warn!("OpenVRX can't be the PC's OpenVR runtime: {reason}"),
            }
        }
        self.state = state;
        &self.state
    }

    /// For tests of other things: leave alone what crashed parts left behind.
    #[cfg(test)]
    pub(crate) fn others_are_fine(&mut self) {
        self.looked_after_others = true;
    }

    /// Let go now.  Returns what became of the registration when this was
    /// the last part that held it.
    pub fn release(&mut self) -> Result<Option<Restored>, String> {
        let result = self.let_go();
        self.state = TakeoverState::Off;
        result
    }

    fn hold(&mut self, steamvr_runs: bool) -> Result<TakeoverState, String> {
        let _locked = lock(&lock_name(), LOCK_WAIT).map_err(|e| e.to_string())?;
        let mut all = holders::alive(holders::read(&self.data).map_err(|e| format!("{}: {e}", self.data.display()))?);
        if !all.contains(&self.me) {
            all.push(self.me);
        }
        holders::write(&self.data, &all).map_err(|e| format!("{}: {e}", self.data.display()))?;
        self.holding = true;
        let first = default_runtimes().openvr;
        if first.as_deref().is_some_and(|first| same_folder(first, &self.files.openvr_folder)) {
            return Ok(TakeoverState::Active);
        }
        // SteamVR's own parts find their runtime by this entry too.
        if steamvr_runs {
            return Ok(TakeoverState::Displaced { first });
        }
        if self.state == TakeoverState::Active {
            // Steam runs SteamVR's vrpathreg at times, also without SteamVR.
            tracing::warn!(first = ?first, "another program changed the OpenVR registration; OpenVRX goes in front again");
        }
        make_default(DefaultOf::OpenVr, &self.files, &self.data).map_err(|e| e.to_string())?;
        Ok(TakeoverState::Active)
    }

    fn let_go(&mut self) -> Result<Option<Restored>, String> {
        if !self.holding {
            return Ok(None);
        }
        let _locked = lock(&lock_name(), LOCK_WAIT).map_err(|e| e.to_string())?;
        let all = holders::read(&self.data).map_err(|e| format!("{}: {e}", self.data.display()))?;
        let others: Vec<Holder> = holders::alive(all).into_iter().filter(|holder| *holder != self.me).collect();
        holders::write(&self.data, &others).map_err(|e| format!("{}: {e}", self.data.display()))?;
        self.holding = false;
        if !others.is_empty() {
            return Ok(None);
        }
        put_back(&self.data)
    }
}

impl Drop for Takeover {
    fn drop(&mut self) {
        if let Err(error) = self.release() {
            tracing::error!("the OpenVR registration couldn't be put back: {error}");
        }
    }
}

/// Put back what was registered, if OpenVRX changed it and nobody holds it.
fn put_back(data: &Path) -> Result<Option<Restored>, String> {
    match restore_default(DefaultOf::OpenVr, data) {
        Ok(restored) => {
            tracing::info!(?restored, "the OpenVR runtime that was there before OpenVRX is back");
            Ok(Some(restored))
        }
        Err(DefaultError::NothingToRestore) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// After a part of OpenVRX ended without letting go: when no living part
/// holds the registration any more, put back what was there.  Call it when
/// OpenVRX starts and won't hold the registration itself.
pub fn repair(data: &Path) -> Result<Option<Restored>, String> {
    may_register()?;
    let _locked = lock(&lock_name(), LOCK_WAIT).map_err(|e| e.to_string())?;
    let noted = holders::read(data).map_err(|e| format!("{}: {e}", data.display()))?;
    let alive = holders::alive(noted.clone());
    if !alive.is_empty() {
        return Ok(None);
    }
    if !noted.is_empty() {
        tracing::warn!(holders = noted.len(), "parts of OpenVRX ended without putting back the OpenVR registration");
        holders::write(data, &[]).map_err(|e| format!("{}: {e}", data.display()))?;
    }
    put_back(data)
}

/// What the app shows, read without changing anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// The runtime that programs use, `None` when none is registered.
    pub first: Option<PathBuf>,
    /// It is OpenVRX's.
    pub is_openvrx: bool,
    /// Parts of OpenVRX that hold it and still run.
    pub holders: Vec<Holder>,
}

/// The registration as it is.
pub fn registration(files: &RuntimeFiles, data: &Path) -> Registration {
    let first = default_runtimes().openvr;
    let is_openvrx = first.as_deref().is_some_and(|first| same_folder(first, &files.openvr_folder));
    let holders = match holders::read(data) {
        Ok(all) => holders::alive(all),
        Err(error) => {
            tracing::debug!(%error, "who holds the OpenVR registration is unknown");
            Vec::new()
        }
    };
    Registration { first, is_openvrx, holders }
}
