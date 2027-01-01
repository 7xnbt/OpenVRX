//! A monitor of the desktop, covered by a window: for headsets that the desktop
//! treats like one (SteamVR calls it extended mode), and for whoever has
//! chosen a monitor.
//!
//! Drivers and desktops hand the images of such a window to the monitor
//! directly where they can.  Where they can't, every picture appears some
//! refreshes later, and [`super::traffic`] finds out how many.

use openvrx_core::display::{DisplayGeometry, EdidId, PixelRect};

use super::chain::{Chain, ChainRequest, Pace};
use super::decide::Place;
use super::paced::{images_for, About, Paced, DEEPEST};
use super::panel::{connector_for, connectors};
use super::session::Session;
use super::window::{wayland_screens, Desktop, Host, Kind};
use super::x11::Server;
use crate::gpu::{Gpu, Rank};
use crate::renderer::output::{Feedback, Moment, Output, Refused, Shown};
use crate::renderer::paint::{Canvas, Painter};

/// A refresh rate that is so far from the panel's isn't the panel's.
const WRONG_HZ: f64 = 5.0;

/// A monitor of the desktop.
#[derive(Debug, Clone, PartialEq)]
struct Screen {
    through: Desktop,
    name: String,
    area: PixelRect,
    hz: f64,
    /// Only X11 tells.
    edid: Option<EdidId>,
}

fn screens(session: &Session) -> Vec<Screen> {
    let mut found = Vec::new();
    if session.wayland {
        match wayland_screens() {
            Ok(all) => found.extend(all.into_iter().filter(|screen| !screen.size.contains(&0)).map(|screen| Screen {
                through: Desktop::Wayland,
                name: screen.name,
                area: PixelRect { width: screen.size[0], height: screen.size[1], ..Default::default() },
                hz: screen.hz,
                edid: None,
            })),
            Err(why) => tracing::debug!("the Wayland desktop doesn't tell its monitors: {why}"),
        }
    }
    // Under Wayland, X11's windows go through the desktop once more.
    if found.is_empty() && session.x11 {
        match Server::connect().and_then(|server| server.outputs().map_err(|error| error.to_string())) {
            Ok(all) => found.extend(all.into_iter().filter(|placed| placed.output.crtc != 0 && placed.area.width != 0).map(|placed| Screen {
                through: Desktop::X11,
                name: placed.output.name,
                area: placed.area,
                hz: placed.hz,
                edid: placed.output.edid,
            })),
            Err(why) => tracing::debug!("the X server doesn't tell its monitors: {why}"),
        }
    }
    found
}

/// The monitor that is the headset's panel.  Nothing is guessed here: a mistake
/// would cover what the user works on.
fn headsets_screen<'a>(screens: &'a [Screen], edid: Option<EdidId>, place: Option<&Place>) -> Option<&'a Screen> {
    let only = |test: &dyn Fn(&&Screen) -> bool| {
        let mut like_it = screens.iter().filter(test);
        like_it.next().filter(|_| like_it.next().is_none())
    };
    // The kernel's name counts only under Wayland: X servers have names of their
    // own.
    let at_place = |screen: &&Screen| place.is_some_and(|place| place.name.eq_ignore_ascii_case(&screen.name));
    only(&|screen| edid.is_some() && screen.edid == edid)
        .or_else(|| only(&|screen| screen.through == Desktop::Wayland && at_place(screen)))
}

/// The monitor, covered by a window.
pub struct Cover {
    name: String,
    // Goes before the window does.
    paced: Paced,
    host: Host,
}

impl Cover {
    /// Use the monitor the user has chosen.
    pub fn open_named(gpu: &Gpu, name: &str) -> Result<Self, Refused> {
        let screens = screens(&Session::here());
        let found = screens.iter().find(|screen| screen.name.eq_ignore_ascii_case(name));
        let missing = || Refused::for_now(format!("There is no monitor {name}. Choose another output in the settings."));
        Self::open(gpu, found.ok_or_else(missing)?)
    }

    /// Use the monitor that is the headset's panel.  `Ok(None)` when no monitor
    /// of the desktop is.
    pub fn open_for(gpu: &Gpu, headset: &str, geometry: &DisplayGeometry) -> Result<Option<Self>, Refused> {
        let connectors = connectors();
        let place = connector_for(&connectors, geometry).map(|it| Place { name: it.name.clone(), id: it.id, card: None });
        if geometry.edid.is_none() && place.is_none() {
            return Ok(None);
        }
        let screens = screens(&Session::here());
        let Some(found) = headsets_screen(&screens, geometry.edid, place.as_ref()) else { return Ok(None) };
        let wanted = f64::from(geometry.mode_hz());
        if found.hz > 1.0 && (found.hz - wanted).abs() > WRONG_HZ {
            tracing::warn!(
                "the desktop runs {} at {:.0} Hz, not at the {wanted:.0} Hz of the {headset}; its display settings can change that",
                found.name,
                found.hz
            );
        }
        let size = [geometry.window.width, geometry.window.height];
        if [found.area.width, found.area.height] != size {
            return Err(Refused::for_now(format!(
                "The desktop runs the display of the {headset} with {} x {} pixels instead of {} x {}. Change that in the desktop's \
                 display settings, without turning it.",
                found.area.width, found.area.height, size[0], size[1]
            )));
        }
        Self::open(gpu, found).map(Some)
    }

    fn open(gpu: &Gpu, screen: &Screen) -> Result<Self, Refused> {
        // No test covers more than a corner of somebody's desktop.
        #[cfg(test)]
        let screen = &tests::corner(screen);
        let no_window = |why: String| Refused::for_now(format!("no window can be opened on {}: {why}", screen.name));
        let host = Host::open(screen.through, Kind::Cover { name: screen.name.clone(), area: screen.area }).map_err(no_window)?;
        let pace = if screen.through == Desktop::Wayland { Pace::Timely } else { Pace::InOrder };
        let request = ChainRequest { size: host.size(), pace, images: images_for(gpu, true), follows: false };
        let mut chain = Chain::new(gpu, host.surface(gpu)?, request)?;
        chain.begin()?;
        // Some desktops don't say how often a monitor refreshes.
        let hz = if screen.hz > 1.0 { screen.hz } else { 60.0 };
        let about = About { name: screen.name.clone(), refresh_ns: (1e9 / hz) as u64, through_desktop: true };
        let paced = Paced::start(gpu, chain, about, |_| Vec::new())?;
        tracing::info!(monitor = screen.name, hz, through = ?screen.through, "covering a monitor of the desktop");
        Ok(Self { name: screen.name.clone(), paced, host })
    }
}

impl Output for Cover {
    fn name(&self) -> String {
        format!("Monitor {}", self.name)
    }

    /// The desktop knows better than the headset's driver: it may run the panel
    /// at another rate than the driver expects.
    fn refresh_ns(&self) -> Option<u64> {
        Some(self.paced.refresh_ns())
    }

    fn deepest(&self) -> u32 {
        DEEPEST
    }

    fn rank(&self) -> Rank {
        Rank::Realtime
    }

    fn draw(&mut self, painter: &Painter, canvas: &Canvas, moment: &Moment) -> Result<(), Refused> {
        if self.host.is_closed() {
            return Err(Refused::for_now(format!("the window on {} was closed", self.name)));
        }
        self.paced.draw(painter, canvas, moment)
    }

    fn present(&mut self, moment: &Moment) -> Result<Shown, Refused> {
        self.paced.present(moment)
    }

    fn feedback(&mut self, _: u64) -> Option<Feedback> {
        self.paced.feedback()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::output::linux::window::tests::play;

    /// A small part of the monitor, at its upper right.
    pub(super) fn corner(screen: &Screen) -> Screen {
        let side = 64;
        let x = screen.area.x + screen.area.width as i32 - side;
        Screen { area: PixelRect { x, y: screen.area.y, width: side as u32, height: side as u32 }, ..screen.clone() }
    }

    const ITS_OWN: EdidId = EdidId { vendor: 1, product: 1 };

    fn screen(through: Desktop, name: &str, edid: Option<EdidId>) -> Screen {
        Screen { through, name: name.into(), area: PixelRect::default(), hz: 90.0, edid }
    }

    #[test]
    fn only_the_headsets_own_monitor_is_covered() {
        let place = Place { name: "DP-2".into(), id: None, card: None };
        let x11 = [screen(Desktop::X11, "DisplayPort-1", Some(ITS_OWN)), screen(Desktop::X11, "DP-2", None)];
        let name = |found: Option<&Screen>| found.map(|screen| screen.name.clone());
        assert_eq!(name(headsets_screen(&x11, Some(ITS_OWN), Some(&place))).as_deref(), Some("DisplayPort-1"));
        assert_eq!(headsets_screen(&x11[1..], Some(ITS_OWN), Some(&place)), None, "X servers count connectors differently");
        let wayland = [screen(Desktop::Wayland, "DP-1", None), screen(Desktop::Wayland, "DP-2", None)];
        assert_eq!(name(headsets_screen(&wayland, Some(ITS_OWN), Some(&place))).as_deref(), Some("DP-2"));
        assert_eq!(headsets_screen(&wayland, Some(ITS_OWN), None), None);
        assert_eq!(headsets_screen(&wayland[..1], None, None), None, "the only one is what the user looks at");
    }

    /// In WSLg; a real desktop shows a small picture in its corner for a moment.
    #[test]
    fn pictures_go_on_in_a_window_without_a_frame() {
        let session = Session { wayland: false, ..Session::here() };
        let Some(screen) = screens(&session).into_iter().next() else {
            eprintln!("skipped: there is no X server with a monitor");
            return;
        };
        let gpu = crate::renderer::output::linux::chain::tests::gpu();
        let mut cover = Cover::open(&gpu, &screen).expect("a window");
        let report = play(&gpu, &mut cover, 120);
        println!("{}: {report:?}", cover.name());
        // A server that copies the pictures lets go of them at once: then nothing
        // tells of refreshes, and they go on all the same.
        assert!(report.shown >= 30, "{report:?}");
    }
}
