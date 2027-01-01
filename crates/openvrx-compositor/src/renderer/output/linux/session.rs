//! What kind of desktop this program runs in, and what to tell the user when the
//! headset's display can't be reached through it.

use super::lease_wayland::offers;
use super::wayland::connect;
use super::x11::Server;
use crate::gpu::Vendor;
use crate::renderer::output::Refused;

/// The desktop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// There is a Wayland desktop to connect to.
    pub wayland: bool,
    /// There is an X server to connect to.
    pub x11: bool,
    /// Its name as it writes it itself, `GNOME`.
    pub desktop: Option<String>,
    /// What keeps this program apart from the system, if something does.
    pub sandbox: Option<&'static str>,
}

impl Session {
    /// The one this program runs in.
    pub fn here() -> Self {
        Self::from(|name| std::env::var(name).ok(), |path| std::path::Path::new(path).exists())
    }

    fn from(variable: impl Fn(&str) -> Option<String>, exists: impl Fn(&str) -> bool) -> Self {
        let set = |name: &str| variable(name).filter(|value| !value.is_empty());
        let sandbox = if exists("/.flatpak-info") {
            Some("Flatpak")
        } else if set("SNAP").is_some() {
            Some("Snap")
        } else if set("container").is_some() || exists("/run/.containerenv") || exists("/.dockerenv") {
            Some("a container")
        } else {
            None
        };
        Self {
            wayland: set("WAYLAND_DISPLAY").is_some() || set("WAYLAND_SOCKET").is_some(),
            x11: set("DISPLAY").is_some(),
            desktop: set("XDG_CURRENT_DESKTOP"),
            sandbox,
        }
    }

    fn is(&self, name: &str) -> bool {
        self.desktop.as_ref().is_some_and(|desktop| desktop.split(':').any(|part| part.eq_ignore_ascii_case(name)))
    }
}

/// What a way to the panel found out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Lends {
    /// It wasn't asked.
    #[default]
    Unasked,
    /// The desktop can't be reached.
    Unreachable(String),
    /// It never lends displays.
    Never,
    /// It would, but has none to lend.
    Nothing,
    /// It lends some, but not the headset's.
    Others,
}

/// What is known when no way found the panel.
#[derive(Debug, Clone, Default)]
pub struct Findings {
    pub session: Session,
    /// The connector the kernel sees the headset's display at.
    pub connector: Option<String>,
    /// The kernel lists displays at all.
    pub any_display: bool,
    pub wayland: Lends,
    pub x11: Lends,
    /// Who made the graphics cards.
    pub vendors: Vec<Vendor>,
}

/// Why the panel can't be used, and what to do about it.  All of it can change
/// without a setting of OpenVRX.
pub fn not_found(headset: &str, findings: &Findings) -> Refused {
    let Findings { session, connector, any_display, wayland, x11, vendors } = findings;
    let lends = |found: &Lends| matches!(found, Lends::Nothing | Lends::Others);
    if let Some(sandbox) = session.sandbox.filter(|_| !lends(wayland) && !lends(x11)) {
        return Refused::for_now(format!(
            "OpenVRX runs in {sandbox}, which keeps it away from the display of the {headset}. Install OpenVRX without {sandbox}."
        ));
    }
    let Some(connector) = connector else {
        if !any_display && vendors.contains(&Vendor::Nvidia) {
            return Refused::for_now(format!(
                "Linux sees no display at all on the NVIDIA card, so the {headset} can't be found either. Start Linux with the kernel \
                 option nvidia_drm.modeset=1, and connect the headset to the graphics card."
            ));
        }
        return Refused::for_now(format!(
            "The display of the {headset} isn't connected to this PC, or is switched off. Check its cable to the graphics card and its \
             power supply, and that the cable isn't in a connector of the mainboard."
        ));
    };
    if !session.wayland && !session.x11 {
        return Refused::for_now(format!(
            "The {headset} is connected at {connector}, but there is no desktop that could lend its display to OpenVRX. Log in to a \
             desktop and start OpenVRX there, not over a remote connection."
        ));
    }
    if let (Lends::Unreachable(why), Lends::Unasked | Lends::Unreachable(_)) | (Lends::Unasked, Lends::Unreachable(why)) = (wayland, x11) {
        let asked = format!("The desktop can't be asked for the display of the {headset} ({why}).");
        return Refused::for_now(format!("{asked} Start OpenVRX from the desktop itself."));
    }
    if lends(wayland) || lends(x11) {
        return Refused::for_now(format!(
            "The {headset} is connected at {connector}, but the desktop doesn't lend its display. Another program may have it: close \
             SteamVR, Monado and everything else for headsets. If that doesn't help, unplug the headset's display cable and plug it in \
             again."
        ));
    }
    let what_to_do = if session.wayland && session.is("GNOME") {
        "GNOME does that since version 47. Update it, or use KDE Plasma, Sway or Hyprland"
    } else if session.wayland {
        "Use a desktop that does, such as KDE Plasma, GNOME 47, Sway or Hyprland, or choose a session with X11 when you log in"
    } else {
        "Update the X server (it needs RandR 1.6) and the graphics driver, or use KDE Plasma, GNOME 47, Sway or Hyprland with Wayland"
    };
    Refused::for_now(format!(
        "The {headset} is connected at {connector}, but this desktop can't lend its display to OpenVRX. {what_to_do}."
    ))
}

/// The desktop and what it lends, in lines for a report.
pub fn describe() -> Vec<String> {
    let session = Session::here();
    let through = match (session.wayland, session.x11) {
        (true, true) => "Wayland and X11",
        (true, false) => "Wayland",
        (false, true) => "X11",
        (false, false) => "none",
    };
    let mut lines = vec![format!("Desktop: {}, through {through}", session.desktop.as_deref().unwrap_or("unknown"))];
    if let Some(sandbox) = session.sandbox {
        lines.push(format!("This runs in {sandbox}"));
    }
    if session.wayland {
        let (lends, offers) = offers(connect());
        lines.push(match lends {
            Lends::Unreachable(why) => format!("Displays that the Wayland desktop lends: it can't be asked ({why})"),
            Lends::Never => "Displays that the Wayland desktop lends: it can't do that (wp_drm_lease_device_v1 is missing)".into(),
            _ if offers.is_empty() => "Displays that the Wayland desktop lends: none now".into(),
            _ => {
                let names: Vec<_> = offers.iter().map(|offer| offer.name.as_str()).collect();
                format!("Displays that the Wayland desktop lends: {}", names.join(", "))
            }
        });
    }
    if session.x11 {
        match Server::connect().and_then(|server| server.outputs().map(|all| (server.randr, all)).map_err(|error| error.to_string())) {
            Ok(((major, minor), all)) => {
                lines.push(format!("X server: RandR {major}.{minor}"));
                lines.extend(all.iter().filter(|it| it.output.connected).map(|it| {
                    let kept = if it.output.non_desktop { ", kept out of the desktop" } else { "" };
                    let mode = format!(", {} x {} at {:.2} Hz", it.area.width, it.area.height, it.hz);
                    let used = if it.output.crtc != 0 { mode.as_str() } else { ", dark" };
                    format!("Output of the X server: {}{kept}{used}", it.output.name)
                }));
            }
            Err(why) => lines.push(format!("X server: it can't be asked ({why})")),
        }
    }
    lines
}

/// The driver of the graphics card can't do this.
pub fn driver_lacks(card: &str, vendor: Vendor, extension: &str) -> Refused {
    let who = if vendor == Vendor::Nvidia { "NVIDIA's newest driver" } else { "the newest Mesa" };
    Refused::for_good(format!("The driver of {card} can't show pictures on a headset's display ({extension} is missing). Install {who}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(variables: &[(&str, &str)], files: &[&str]) -> Session {
        let variables = variables.to_vec();
        Session::from(
            |name| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()),
            |path| files.contains(&path),
        )
    }

    #[test]
    fn the_session_is_read_from_the_environment() {
        let gnome = session(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")], &[]);
        assert!(gnome.wayland && gnome.x11 && gnome.is("gnome") && !gnome.is("KDE") && gnome.sandbox.is_none());
        let nothing = session(&[("DISPLAY", "")], &[]);
        assert_eq!(nothing, Session::default());
        assert_eq!(session(&[], &["/.flatpak-info"]).sandbox, Some("Flatpak"));
        assert_eq!(session(&[("container", "podman")], &[]).sandbox, Some("a container"));
    }

    fn says(change: impl FnOnce(&mut Findings), words: &[&str]) {
        let desktop = Session { wayland: true, x11: true, desktop: Some("GNOME".into()), sandbox: None };
        let mut findings = Findings { session: desktop, connector: Some("DP-2".into()), any_display: true, ..Default::default() };
        change(&mut findings);
        let refused = not_found("Test Headset", &findings);
        assert!(refused.retry && refused.problem.contains("Test Headset"), "{refused:?}");
        for word in words {
            assert!(refused.problem.contains(word), "{word:?} isn't in {:?}", refused.problem);
        }
    }

    #[test]
    fn every_reason_comes_with_something_to_do() {
        says(|f| f.connector = None, &["isn't connected", "cable"]);
        says(|f| (f.connector, f.any_display, f.vendors) = (None, false, vec![Vendor::Nvidia]), &["nvidia_drm.modeset=1"]);
        says(|f| (f.connector, f.any_display, f.vendors) = (None, false, vec![Vendor::Amd]), &["isn't connected"]);
        says(|f| f.session = Session::default(), &["DP-2", "Log in to a desktop"]);
        says(|f| (f.wayland, f.x11) = (Lends::Never, Lends::Never), &["GNOME does that since version 47"]);
        says(|f| (f.wayland, f.session.desktop) = (Lends::Never, None), &["KDE Plasma"]);
        says(|f| (f.x11, f.session.wayland) = (Lends::Never, false), &["RandR 1.6"]);
        says(|f| f.wayland = Lends::Nothing, &["Another program may have it", "SteamVR"]);
        says(|f| f.wayland = Lends::Unreachable("no socket".into()), &["no socket", "from the desktop itself"]);
        says(|f| (f.wayland, f.x11) = (Lends::Unreachable("no socket".into()), Lends::Others), &["Another program may have it"]);
        says(|f| f.session.sandbox = Some("Flatpak"), &["Flatpak", "without"]);
        // A sandbox that lets it through isn't the reason.
        says(|f| (f.session.sandbox, f.wayland) = (Some("Flatpak"), Lends::Nothing), &["Another program may have it"]);
        assert!(!driver_lacks("Card", Vendor::Amd, "VK_KHR_display").retry);
    }
}
