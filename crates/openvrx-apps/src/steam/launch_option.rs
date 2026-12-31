//! Which of an app's ways to start it is the one for VR on this PC.
//!
//! The entries are those of `config/launch` in Steam's information about an
//! app.  Their types and conditions are described in the Steamworks
//! documentation; which of them are really used was looked up in the cache
//! of a Steam installation.

use openvrx_ipc::session::AppKind;

use crate::keyvalues::Node;
use crate::system::NAME;

/// One way to start an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchOption {
    /// Program, relative to the app's folder.
    pub executable: String,
    /// The rest of the command line.
    pub arguments: String,
    /// Folder to start it in, relative to the app's folder.
    pub working_folder: Option<String>,
    /// What comes out.
    pub kind: AppKind,
}

/// What an entry is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// OpenVR or OpenXR.  The type doesn't tell reliably which: there are
    /// apps whose `vr` entry starts an OpenXR program.
    Vr,
    /// A panel in front of other applications.
    Overlay,
    /// Another interface, in practice that of Meta's headsets.
    OtherVr,
    /// The ordinary way.
    Plain,
    /// Settings, editors, flat screen mode and the like.
    Special,
}

fn purpose(option: &Node) -> Purpose {
    match option.text("type").as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("vr" | "openxr") => Purpose::Vr,
        Some("openvroverlay") => Purpose::Overlay,
        Some("othervr") => Purpose::OtherVr,
        None | Some("default" | "none") => Purpose::Plain,
        Some(_) => Purpose::Special,
    }
}

/// True when Steam would offer this entry on a 64-bit PC with `system`
/// (`windows` or `linux`) that has `branch` of the app installed (empty for
/// the public one).
fn is_offered(option: &Node, branch: &str, system: &str) -> bool {
    let Some(config) = option.get("config") else {
        return true;
    };
    // A condition that isn't there is met.
    let met = |name: &str, fits: &dyn Fn(&str) -> bool| config.text(name).is_none_or(|list| list.split([',', ' ']).any(fits));
    let ordinary = branch.is_empty() || branch.eq_ignore_ascii_case("public");
    met("oslist", &|name| name.eq_ignore_ascii_case(system))
        && met("realm", &|realm| !realm.eq_ignore_ascii_case("steamchina"))
        && met("betakey", &|key| !key.is_empty() && if ordinary { key.eq_ignore_ascii_case("default") } else { key.eq_ignore_ascii_case(branch) })
}

/// True when the app supports one of the VR interfaces, or has an entry
/// that says so.
pub(crate) fn is_vr(info: &Node) -> bool {
    let supports = info.get("common").is_some_and(|common| {
        ["openvrsupport", "openxrsupport", "openvroverlaysupport", "othervrsupport", "onlyvrsupport"].iter().any(|name| common.flag(name))
    });
    supports || options(info).iter().any(|option| matches!(purpose(option), Purpose::Vr | Purpose::Overlay | Purpose::OtherVr))
}

fn options(info: &Node) -> &[Node] {
    info.at(&["config", "launch"]).map_or(&[], Node::nodes)
}

/// Choose how to start an app on `system`, or say why there is no way.
///
/// The first entry for VR counts, as in Steam's own question, where it is the
/// one that is preselected.
pub(crate) fn choose(info: &Node, branch: &str, system: &str) -> Result<LaunchOption, String> {
    let offered: Vec<(&Node, Purpose)> =
        options(info).iter().filter(|o| o.text("executable").is_some() && is_offered(o, branch, system)).map(|o| (o, purpose(o))).collect();
    let of = |wanted: &[Purpose]| best(&offered, wanted);
    let common = info.get("common");
    let supports = |names: &[&str]| common.is_some_and(|common| names.iter().any(|name| common.flag(name)));

    let chosen = of(&[Purpose::Vr, Purpose::Overlay]).or_else(|| {
        // Without an entry of its own the ordinary one is the way, unless
        // everything points to an interface that OpenVRX doesn't have.
        let other = of(&[Purpose::OtherVr]).is_some() || supports(&["othervrsupport"]);
        let ours = supports(&["openvrsupport", "openxrsupport", "openvroverlaysupport"]);
        if other && !ours {
            None
        } else {
            of(&[Purpose::Plain])
        }
    });
    let Some((option, purpose)) = chosen else {
        return Err(if of(&[Purpose::OtherVr]).is_some() {
            "It only works with the software of Meta's headsets, and has no mode for OpenVR or OpenXR.".into()
        } else {
            format!("Steam knows no way to start it in VR on {NAME}.")
        });
    };
    let overlay = match purpose {
        Purpose::Overlay => true,
        Purpose::Plain => supports(&["openvroverlaysupport"]) && !supports(&["openvrsupport", "openxrsupport"]),
        _ => false,
    };
    let text = |name: &str| option.text(name).map(|text| text.into_owned());
    Ok(LaunchOption {
        executable: text("executable").unwrap_or_default(),
        arguments: text("arguments").unwrap_or_default().trim().to_owned(),
        working_folder: text("workingdir"),
        kind: if overlay { AppKind::Overlay } else { AppKind::Scene },
    })
}

/// The first entry of one of the kinds in `wanted`.  Entries for a 32-bit
/// Windows come last, and those that need an extra the user may not own.
fn best<'a>(offered: &[(&'a Node, Purpose)], wanted: &[Purpose]) -> Option<(&'a Node, Purpose)> {
    let rank = |option: &Node| {
        let config = option.get("config");
        let narrow = config.and_then(|config| config.text("osarch")).is_some_and(|bits| bits == "32");
        let extra = config.is_some_and(|config| config.text("ownsdlc").is_some());
        (extra, narrow)
    };
    // The first one wins among equals.
    offered.iter().filter(|(_, purpose)| wanted.contains(purpose)).min_by_key(|(option, _)| rank(option)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyvalues::parse_text;

    /// The information about an app with these flags and entries.
    fn info(common: &str, launch: &str) -> Node {
        parse_text(&format!("common {{ {common} }} config {{ launch {{ {launch} }} }}")).unwrap()
    }

    fn start(common: &str, launch: &str) -> (String, String, AppKind) {
        let option = choose(&info(common, launch), "", "windows").unwrap();
        (option.executable, option.arguments, option.kind)
    }

    #[test]
    fn the_first_vr_entry_for_windows_is_taken() {
        let launch = r#"
            0 { executable game.exe arguments "--flat" type option1 }
            1 { executable game.apk type openxr config { oslist android } }
            2 { executable game.sh type vr config { oslist linux } }
            3 { executable game.exe arguments "-vrmode openvr" type vr config { oslist windows osarch 64 } }
            4 { executable game.exe arguments "-vrmode oculus" type othervr config { oslist windows } }
            5 { executable game.exe arguments "-vrmode openxr" type openxr config { oslist "macos,windows" } }
        "#;
        assert_eq!(start("openvrsupport 1 openxrsupport 1", launch), ("game.exe".into(), "-vrmode openvr".into(), AppKind::Scene));
        assert_eq!(choose(&info("openvrsupport 1", launch), "", "linux").unwrap().executable, "game.sh");
    }

    #[test]
    fn overlays_are_known_by_their_entry_or_their_flag() {
        let typed = "0 { executable panel.exe type openvroverlay }";
        assert_eq!(start("openvrsupport 1", typed).2, AppKind::Overlay);
        assert_eq!(start("openvroverlaysupport 1", "0 { executable panel.exe }").2, AppKind::Overlay);
        assert_eq!(start("openvroverlaysupport 1 openvrsupport 1", "0 { executable panel.exe }").2, AppKind::Scene);
    }

    #[test]
    fn conditions_are_respected() {
        let launch = r#"
            0 { executable old.exe type vr config { osarch 32 } }
            1 { executable extra.exe type vr config { ownsdlc 123 } }
            2 { executable china.exe type vr config { realm steamchina } }
            3 { executable beta.exe type vr config { betakey "test, preview" } }
            4 { executable new.exe type vr config { osarch 64 realm steamglobal betakey "default, rc" } workingdir "bin\\game" }
        "#;
        let app = info("openvrsupport 1", launch);
        for branch in ["", "public"] {
            let ordinary = choose(&app, branch, "windows").unwrap();
            assert_eq!((ordinary.executable.as_str(), ordinary.working_folder.as_deref()), ("new.exe", Some(r"bin\game")));
        }
        assert_eq!(choose(&app, "preview", "windows").unwrap().executable, "beta.exe");
        assert_eq!(choose(&app, "rc", "windows").unwrap().executable, "new.exe");
        // Better a 32-bit one than none: the reason it doesn't run is shown then.
        assert_eq!(start("openvrsupport 1", "0 { executable old.exe type vr config { osarch 32 } }").0, "old.exe");
    }

    #[test]
    fn an_app_without_a_vr_entry_starts_the_ordinary_way() {
        assert_eq!(start("onlyvrsupport 1 openvrsupport 1", "0 { executable a.exe type config } 1 { executable b.exe type default }").0, "b.exe");
        assert_eq!(start("openxrsupport 1 othervrsupport 1", "0 { executable b.exe }").0, "b.exe");
    }

    #[test]
    fn what_openvrx_cannot_do_is_said() {
        let error = |common: &str, launch: &str| choose(&info(common, launch), "", "windows").unwrap_err();
        assert!(error("othervrsupport 1 onlyvrsupport 1", "0 { executable a.exe type othervr } 1 { executable a.exe }").contains("Meta"));
        assert!(error("openvrsupport 1", "0 { executable a.sh type vr config { oslist linux } }").contains("no way"));
        assert!(error("openvrsupport 1", "0 { type vr }").contains("no way"));
        assert!(error("openvrsupport 1", "").contains("no way"));
    }

    #[test]
    fn flags_or_entries_make_a_vr_app() {
        assert!(is_vr(&info("openxrsupport 1", "")));
        assert!(is_vr(&info("", "0 { executable a.exe type openvroverlay }")));
        assert!(is_vr(&info("othervrsupport 1", "")));
        // These only describe what else the app could be used with.
        assert!(!is_vr(&info("openvrsupport 0 controllervr { steamvr 1 } playareavr { seated 1 }", "0 { executable a.exe }")));
    }
}
