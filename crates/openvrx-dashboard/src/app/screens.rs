//! The desktop away from the dashboard: on a screen in the room that can be
//! moved, or on a controller.

use glam::Vec3;
use openvrx_config::desktop::DetachedPlace;
use openvrx_config::RuntimeConfig;
use openvrx_ipc::shared::{Placement, DEVICE_POSE_VALID};

use super::{typing, App};
use crate::aim::Holding;
use crate::easel::Panel;
use crate::geometry::Surface;
use crate::placement::heading_of;
use crate::pointer::{Change, Part, Pointing};
use crate::screen::{on_hand, strip_on_hand, Grip, Screen, Shape};
use crate::state::{DesktopView, Edit, Role};
use crate::ui::STRIP_HANDLE;

/// The desktop on a controller in this frame.
#[derive(Clone, Copy)]
pub(super) struct OnHand {
    pub(super) device: u32,
    /// Where it is in the tracking space.
    pub(super) surface: Surface,
    /// Where it is on the controller, while that moves too fast to steady
    /// it; `None` for a calm hand.
    pub(super) moving: Option<Surface>,
}

/// The desktop away from the panel in this frame, with what belongs to it.
#[derive(Clone, Copy)]
pub(super) struct Away {
    pub(super) desktop: Surface,
    /// The space for the buttons and the handle right under it.
    pub(super) strip: Surface,
    /// The corner to pull it by; on a hand there is none.
    pub(super) corner: Option<Surface>,
    /// The controller it moves with, and where the two are on that.  A calm
    /// hand holds them as still as if they stood in the room.
    pub(super) hung: Option<(u32, Surface, Surface)>,
}

/// To the millimetre: the settings are read by people too.
fn round(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

impl App {
    /// Width relative to height of the monitor that is shown.
    pub(super) fn desktop_aspect(&self) -> f32 {
        let size = self.monitor().map(|monitor| monitor.size()).filter(|size| !size.contains(&0));
        size.map_or(16.0 / 9.0, |[width, height]| width as f32 / height as f32)
    }

    /// The desktop is somewhere else than on the dashboard, and in view.
    pub(super) fn desktop_is_out(&self) -> bool {
        self.state.desktop.view.is_out() && (self.view.open || self.state.config.dashboard.desktop.stays)
    }

    /// What the screen in the room looks like; `None` when there is none.
    fn screen_shape(&self) -> Option<Shape> {
        let desktop = &self.state.config.dashboard.desktop;
        let bend = match self.state.desktop.view {
            DesktopView::Theater => desktop.theater.curvature,
            DesktopView::Detached => desktop.detached.curvature,
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => return None,
        };
        Some((self.desktop_aspect(), bend))
    }

    /// Where the screen in the room is.
    pub(super) fn screen_surface(&self) -> Option<Surface> {
        let (aspect, bend) = self.screen_shape()?;
        self.pc.out.map(|screen| screen.surface(aspect, bend))
    }

    /// The desktop away from the panel, if it is in view.
    pub(super) fn desktop_away(&self) -> Option<Away> {
        if !self.desktop_is_out() {
            return None;
        }
        if let Some(OnHand { device, surface, moving }) = self.pc.on_hand {
            let hung = moving.map(|desktop| (device, desktop, strip_on_hand(&desktop)));
            return Some(Away { desktop: surface, strip: strip_on_hand(&surface), corner: None, hung });
        }
        let (desktop, screen) = self.screen_surface().zip(self.pc.out)?;
        Some(Away { desktop, strip: screen.strip(&desktop), corner: Some(screen.corner(&desktop)), hung: None })
    }

    /// From where and in which direction the user has the dashboard before
    /// them: that is what a detached desktop is placed by.
    fn dashboard_seen(&self) -> Option<(Vec3, f32)> {
        if let Some(stand) = self.view.stand.filter(|_| self.view.open) {
            return Some((stand.eye, stand.heading));
        }
        let head = self.view.head?;
        let eye = head.translation();
        let ahead = match &self.pc.out {
            // Who uses the desktop without the dashboard looks at the desktop,
            // and the dashboard would still be beside that.
            Some(screen) if !self.view.open && self.state.desktop.view == DesktopView::Detached => {
                screen.heading_from(eye) - screen.turned
            }
            _ => heading_of(&head),
        };
        Some((eye, ahead))
    }

    /// A screen for somebody who has the dashboard there.
    fn new_screen(&self, view: DesktopView, dashboard: Option<(Vec3, f32)>) -> Option<Screen> {
        let config = &self.state.config.dashboard;
        match view {
            DesktopView::Theater => self.view.head.map(|head| Screen::theater(&head, &config.desktop)),
            DesktopView::Detached => dashboard.map(|(eye, ahead)| Screen::detached(eye, ahead, config)),
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => None,
        }
    }

    /// Put the picture of the desktop somewhere else.  The theater is in
    /// front of the user, and a detached desktop where it was put the last
    /// time, seen from the dashboard.
    pub(super) fn move_desktop(&mut self, view: DesktopView) {
        self.let_go_of_screen();
        let out = self.new_screen(view, self.dashboard_seen());
        if view.is_screen() && out.is_none() {
            self.state.problem = Some("The headset isn't tracked at the moment, so nobody knows where to put the desktop.".into());
            self.view.dirty = true;
            return;
        }
        self.release_mouse();
        tracing::info!(?view, "the desktop moves");
        (self.pc.out, self.pc.holding, self.state.desktop.view) = (out, None, view);
        self.bring_keyboard();
        // What was just taken out isn't hidden by what it was taken from.
        self.pc.front = view.is_out();
        self.view.dirty = true;
    }

    /// The keyboard that types on the screen stands before it: it goes along
    /// when that gets another place.
    fn bring_keyboard(&mut self) {
        if self.typing == typing::For::Desktop {
            self.view.keys = None;
        }
    }

    /// Bring the screen back to where it is at first.  Without the dashboard
    /// a detached one has nothing to be beside of: it comes before the user,
    /// and the place it was given counts again the next time.
    pub(super) fn bring_desktop(&mut self) {
        self.let_go_of_screen();
        if !self.view.open && self.state.desktop.view == DesktopView::Detached {
            if let Some(head) = &self.view.head {
                self.pc.out = Some(Screen::before(head, &self.state.config.dashboard));
                self.bring_keyboard();
            }
            return;
        }
        let dashboard = self.dashboard_seen();
        if self.state.desktop.view == DesktopView::Detached && self.state.config.dashboard.desktop.detached.place.is_some() {
            self.configure(Edit::new("detached-place", |config| config.dashboard.desktop.detached.place = None));
        }
        self.place_screen(dashboard);
    }

    /// Put the screen where it belongs, seen from where the user is now.
    pub(super) fn place_screen_again(&mut self) {
        self.place_screen(self.dashboard_seen());
    }

    fn place_screen(&mut self, dashboard: Option<(Vec3, f32)>) {
        if let Some(screen) = self.new_screen(self.state.desktop.view, dashboard) {
            self.pc.out = Some(screen);
            self.bring_keyboard();
        }
    }

    /// Take the settings as the runtime has them.  A detached desktop goes
    /// back to where it is at first when its place was forgotten elsewhere,
    /// such as in the app on the PC.
    pub(super) fn take_config(&mut self, config: RuntimeConfig) {
        let has_place = |app: &Self| app.state.config.dashboard.desktop.detached.place.is_some();
        let (before, dashboard) = (has_place(self), self.dashboard_seen());
        self.change_config(|shown| *shown = config);
        if before && !has_place(self) && self.state.desktop.view == DesktopView::Detached && self.pc.grip.is_none() {
            self.place_screen(dashboard);
        }
    }

    /// Keep the screen as the settings have it, and let it come along if it
    /// is to.
    pub(super) fn settle_screen(&mut self, seconds: f32) {
        let head = self.view.head;
        let Some(screen) = &mut self.pc.out else { return };
        screen.settle(seconds);
        if self.pc.grip.is_some() {
            return;
        }
        let config = &self.state.config.dashboard;
        match self.state.desktop.view {
            DesktopView::Theater => (screen.width, screen.away) = (config.desktop.theater.width, config.desktop.theater.distance),
            DesktopView::Detached => {
                screen.width = config.desktop.detached.width;
                let stood = (screen.eye, screen.heading);
                if let Some(head) = head.filter(|_| config.desktop.detached.follow) {
                    screen.follow(self.view.eye, heading_of(&head), self.pc.used, seconds);
                }
                if (screen.eye, screen.heading) != stood {
                    self.bring_keyboard();
                }
            }
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => {}
        }
    }

    /// What was pressed last is in front, like windows on a desk.
    pub(super) fn bring_forward(&mut self, pointing: &Pointing) {
        if ![pointing.primary, pointing.secondary].contains(&Some(Change::Pressed)) {
            return;
        }
        match pointing.touch.map(|touch| touch.part) {
            Some(Part::Desktop | Part::Strip | Part::Corner) => self.pc.front = true,
            Some(Part::Panel | Part::Page | Part::Rail | Part::Controls | Part::Bar | Part::Popover) => self.pc.front = false,
            // These are in front of both.
            Some(Part::Keyboard | Part::Notice | Part::World(_)) | None => {}
        }
    }

    /// Move the screen by its handle, and resize it by its corner.
    pub(super) fn drag_screen(&mut self, pointing: &Pointing, seconds: f32) {
        let view = self.state.desktop.view;
        self.pc.used = pointing.touch.is_some_and(|touch| self.is_of_desktop(touch.part));
        if let (Some(Change::Pressed), Some(touch), Some(ray), Some(shape)) = (pointing.primary, pointing.touch, pointing.ray, self.screen_shape()) {
            let on_handle = self.view.over.is_some_and(|(panel, at)| panel == Panel::Strip && STRIP_HANDLE.contains(at));
            let eye = self.view.eye;
            let dashboard = self.view.stand.filter(|_| self.view.open).map(|stand| stand.heading);
            if let Some(screen) = &mut self.pc.out {
                let grip = match touch.part {
                    Part::Strip if on_handle => Some(Grip::handle(screen, view, shape, eye, &ray, touch.hit)),
                    Part::Corner => Some(Grip::corner(view, shape, touch.hit.uv)),
                    _ => None,
                };
                let ahead = dashboard.unwrap_or(screen.heading - screen.turned);
                self.pc.grip = grip.map(|grip| (grip, ahead));
            }
        }
        if !pointing.held {
            self.let_go_of_screen();
        }
        if let (Some((grip, _)), Some(screen), Some(ray)) = (&mut self.pc.grip, &mut self.pc.out, pointing.ray) {
            grip.follow(screen, &ray, pointing.stick, seconds);
        }
    }

    /// Nobody holds the screen any more: remember where it is and how large.
    pub(super) fn let_go_of_screen(&mut self) {
        let Some((grip, ahead)) = self.pc.grip.take() else { return };
        self.bring_keyboard();
        let aspect = self.desktop_aspect();
        let Some(screen) = &mut self.pc.out else { return };
        let width = round(screen.width);
        match self.state.desktop.view {
            DesktopView::Theater => {
                let distance = round(screen.away);
                self.configure(Edit::new("theater-place", move |config| {
                    let theater = &mut config.dashboard.desktop.theater;
                    (theater.width, theater.distance) = (width, distance);
                }));
            }
            // It only got another size.  Where it stands may not be the place
            // it was given, see [`App::bring_desktop`].
            DesktopView::Detached if !grip.moves() => {
                self.configure(Edit::new("detached-width", move |config| config.dashboard.desktop.detached.width = width));
            }
            DesktopView::Detached => {
                let DetachedPlace { turn, lift, away } = screen.place(ahead, aspect);
                let place = DetachedPlace { turn: round(turn), lift: round(lift), away: round(away) };
                screen.turned = place.turn.to_radians();
                self.configure(Edit::new("detached-place", move |config| {
                    let detached = &mut config.dashboard.desktop.detached;
                    (detached.width, detached.place) = (width, Some(place));
                }));
            }
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => {}
        }
    }

    /// The controller the desktop is on.
    pub(super) fn desktop_hand(&self) -> Option<u32> {
        let role = match self.state.desktop.view {
            DesktopView::LeftHand => Role::Left,
            DesktopView::RightHand => Role::Right,
            _ => return None,
        };
        Some(self.state.device(role)?.id)
    }

    /// Where the desktop on a controller is in the frame that is seen at
    /// `time`.
    pub(super) fn hold_desktop(&mut self, time: u64, seconds: f32) {
        self.pc.on_hand = None;
        let found = self.desktop_hand().filter(|_| self.desktop_is_out()).and_then(|device| {
            let pose = self.link.device_pose(device);
            let placement = pose.has(DEVICE_POSE_VALID).then(|| pose.predict(time)).filter(Placement::is_finite)?;
            Some((device, placement))
        });
        let Some((device, pose)) = found else {
            self.pc.holding = None;
            return;
        };
        let holding = match &mut self.pc.holding {
            Some((of, holding)) if *of == device => holding,
            other => &mut other.insert((device, Holding::at(&pose))).1,
        };
        let (steady, calm) = holding.next(&pose, seconds);
        let local = on_hand(self.desktop_aspect(), &self.state.config.dashboard.desktop);
        let surface = Surface { placement: steady.then(&local.placement), ..local };
        let moving = (!calm).then(|| Surface { placement: pose.inverse().then(&surface.placement), ..local });
        self.pc.on_hand = Some(OnHand { device, surface, moving });
    }
}
