//! Settings for programs that expect SteamVR.

use serde::{Deserialize, Serialize};

/// How OpenVRX stands in for SteamVR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompatConfig {
    /// While OpenVRX runs (the app or the runtime), it is the PC's OpenVR
    /// runtime: the first entry of `runtime` in `openvrpaths.vrpath`.  What
    /// was there before is put back when the last part of OpenVRX ends.
    /// Off until the user turns it on: it changes a file of the PC that
    /// SteamVR and every OpenVR program read.
    pub act_as_steamvr: bool,
    /// A program that starts VR while the runtime isn't running starts it,
    /// as SteamVR's library does with SteamVR.
    pub start_runtime_for_programs: bool,
    /// Tell the user when SteamVR runs at the same time as the runtime.
    pub warn_about_steamvr: bool,
    /// While the app is open, or a game or overlay uses the runtime,
    /// SteamVR can't start: Windows refuses to run its programs.  One that ran
    /// before stays, and Steam can't update SteamVR meanwhile.  A runtime that
    /// nobody uses ends when SteamVR starts.
    pub keep_steamvr_from_starting: bool,
}

impl Default for CompatConfig {
    fn default() -> Self {
        Self { act_as_steamvr: false, start_runtime_for_programs: true, warn_about_steamvr: true, keep_steamvr_from_starting: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_the_section_gets_the_defaults() {
        let config: CompatConfig = toml::from_str("").unwrap();
        assert_eq!(config, CompatConfig::default());
        let config: CompatConfig = toml::from_str("act_as_steamvr = true").unwrap();
        assert!(config.act_as_steamvr && config.start_runtime_for_programs && config.keep_steamvr_from_starting);
        assert!(!CompatConfig::default().act_as_steamvr, "the user turns it on");
    }
}
