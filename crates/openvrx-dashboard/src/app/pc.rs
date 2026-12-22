//! The PC's desktop on its page, with the pointer as its mouse.

use std::time::{Duration, Instant};

use glam::{Quat, Vec2, Vec3};
use openvrx_ipc::shared::Placement;

use super::App;
use crate::desktop::{whole, InputEvent};
use crate::geometry::Surface;
use crate::gpu::Canvas;
use crate::placement::{Arrangement, Stand, heading_of};
use crate::pointer::{Change, Part, Pointing};
use crate::stage::{Sheet, Stage, Trouble};
use crate::state::{DesktopView, Monitor, Page, Role};
use crate::ui::PAGE_AREA;

/// Points to scroll for one step of the wheel.
const STEP: f32 = 70.0;
/// Around a click the mouse stays where it was for this long, unless it
/// moves farther than this many pixels: two clicks of a trembling hand have
/// to count as a double click.
const SETTLE: Duration = Duration::from_millis(450);
const TREMBLE: i32 = 14;
/// Time before a capture that failed is tried again.
const RETRY: Duration = Duration::from_millis(800);
/// The view moves along when the pointer gets this close to its edge, by at
/// most this much of the picture per second.
const EDGE: f32 = 0.14;
const PAN: f32 = 0.9;
/// The theater's screen: metres in front of the eye, its width, how far its
/// middle is above the eye, and how much it is bent around the user.
const THEATER_DISTANCE: f32 = 3.2;
const THEATER_WIDTH: f32 = 4.0;
const THEATER_LIFT: f32 = 0.25;
const THEATER_CURVATURE: f32 = 0.06;
/// The desktop on a controller: its width, and where its middle is from the
/// controller, above it and a little towards the user.
const ON_HAND_WIDTH: f32 = 0.3;
const ON_HAND_AT: Vec3 = Vec3::new(0.0, 0.14, 0.04);
/// It leans back, so that it faces the eye of somebody who holds the
/// controller in front of them.
const ON_HAND_LEAN: f32 = -35.0_f32 * std::f32::consts::PI / 180.0;

/// The mouse as Windows knows it.
pub(super) struct Pc {
    /// Where it was put last.
    at: Option<[i32; 2]>,
    /// Buttons that are down: left, right.
    down: [bool; 2],
    /// Where a button went down, and when it last did something.
    settled: Option<([i32; 2], Instant)>,
    /// Scrolling that isn't a whole step yet.
    rest: Vec2,
    /// The middle of what is seen of a magnified desktop, in 0..1.
    center: Vec2,
    /// When to capture again after it didn't work.
    again: Option<Instant>,
    /// The keyboard layout that was active, and when that was looked at.
    pub(super) layout: Option<(isize, Instant)>,
    /// Where the theater's screen or the detached desktop is in the room.
    pub(super) out: Option<Surface>,
}

impl Default for Pc {
    fn default() -> Self {
        Self { at: None, down: [false; 2], settled: None, rest: Vec2::ZERO, center: Vec2::splat(0.5), again: None, layout: None, out: None }
    }
}

/// How far the middle of the view may go.
fn range(zoom: f32) -> (Vec2, Vec2) {
    let half = 0.5 / zoom.max(1.0);
    (Vec2::splat(half), Vec2::splat(1.0 - half))
}

impl Pc {
    /// The part of the picture that is seen: left, top, right, bottom.
    pub(super) fn bounds(&self, zoom: f32) -> [f32; 4] {
        let (least, most) = range(zoom);
        let middle = self.center.clamp(least, most);
        [middle.x - least.x, middle.y - least.y, middle.x + least.x, middle.y + least.y]
    }

    /// Move the view when the pointer is close to its edge.
    fn pan(&mut self, uv: Vec2, zoom: f32, seconds: f32) {
        let push = |v: f32| ((v - (1.0 - EDGE)) / EDGE).clamp(0.0, 1.0) - ((EDGE - v) / EDGE).clamp(0.0, 1.0);
        let (least, most) = range(zoom);
        let step = Vec2::new(push(uv.x), push(uv.y)) * PAN / zoom.max(1.0) * seconds;
        self.center = (self.center.clamp(least, most) + step).clamp(least, most);
    }

    /// Look at the middle of another picture.
    pub(super) fn center(&mut self) {
        self.center = Vec2::splat(0.5);
        self.again = None;
    }

    /// Turn what the pointer does at `pixel` into what a mouse would do.
    fn follow(&mut self, pixel: [i32; 2], pointing: &Pointing, now: Instant) -> Vec<InputEvent> {
        let mut events = Vec::new();
        let near = |a: [i32; 2]| (a[0] - pixel[0]).abs().max((a[1] - pixel[1]).abs()) <= TREMBLE;
        let held = self.down[0] || self.down[1];
        self.settled = self.settled.filter(|(at, since)| near(*at) && (held || now.duration_since(*since) < SETTLE));
        if [pointing.primary, pointing.secondary].contains(&Some(Change::Pressed)) {
            self.settled = Some((self.settled.map_or(pixel, |(at, _)| at), now));
        }
        let at = self.settled.map_or(pixel, |(at, _)| at);
        if self.at != Some(at) {
            self.at = Some(at);
            events.push(InputEvent::Move(at));
        }
        for (index, change) in [pointing.primary, pointing.secondary].into_iter().enumerate() {
            let Some(change) = change else { continue };
            let down = change == Change::Pressed;
            if down != self.down[index] {
                self.down[index] = down;
                events.push(InputEvent::Button { right: index == 1, down });
                if let Some((_, since)) = &mut self.settled {
                    *since = now;
                }
            }
        }
        self.rest += pointing.scroll / STEP;
        let steps = self.rest.trunc();
        self.rest -= steps;
        for (sideways, steps) in [(false, steps.y as i32), (true, steps.x as i32)] {
            if steps != 0 {
                events.push(InputEvent::Wheel { sideways, steps });
            }
        }
        events
    }

    /// Let go of the buttons.
    fn release(&mut self) -> Vec<InputEvent> {
        let down = std::mem::take(&mut self.down);
        (self.at, self.settled, self.rest) = (None, None, Vec2::ZERO);
        [false, true].into_iter().zip(down).filter(|(_, down)| *down).map(|(right, _)| InputEvent::Button { right, down: false }).collect()
    }
}

/// The pixel of the desktop at a place on a monitor's picture.
fn pixel(monitor: &Monitor, bounds: [f32; 4], uv: Vec2) -> [i32; 2] {
    let [left, top, right, bottom] = monitor.area;
    let on = |uv: f32, from: f32, to: f32| (from + (to - from) * uv).clamp(0.0, 1.0);
    let pick = |part: f32, start: i32, end: i32| (start + (part * (end - start) as f32) as i32).min(end - 1);
    [pick(on(uv.x, bounds[0], bounds[2]), left, right), pick(on(uv.y, bounds[1], bounds[3]), top, bottom)]
}

impl App {
    /// The monitor that is shown.
    pub(super) fn monitor(&self) -> Option<&Monitor> {
        let desktop = &self.state.desktop;
        desktop.monitors.get(desktop.selected).or_else(|| desktop.monitors.first())
    }

    /// Hand events to Windows.  What goes wrong is shown to the user.
    pub(super) fn send_input(&mut self, events: &[InputEvent]) {
        if events.is_empty() {
            return;
        }
        let desktop = whole(&self.state.desktop.monitors);
        if let Err(problem) = self.input.send(desktop, events) {
            if self.state.problem.as_ref() != Some(&problem) {
                tracing::warn!(problem, "input refused");
                (self.state.problem, self.view.dirty) = (Some(problem), true);
            }
        }
    }

    pub(super) fn release_mouse(&mut self) {
        let events = self.pc.release();
        self.send_input(&events);
    }

    /// Width relative to height of the monitor that is shown.
    pub(super) fn desktop_aspect(&self) -> Option<f32> {
        let [width, height] = self.monitor()?.size();
        (width > 0 && height > 0).then(|| width as f32 / height as f32)
    }

    /// Another monitor, or another resolution, has another shape: give the
    /// screen away from the panel that one, where it is.
    pub(super) fn reshape_desktop(&mut self) {
        let Some(aspect) = self.desktop_aspect() else { return };
        let there = Placement::new(Vec3::ZERO, Quat::IDENTITY);
        let shape = match self.state.desktop.view {
            DesktopView::Theater => theater(&there, aspect),
            DesktopView::Detached => Arrangement::new(&Stand::in_front_of(&there), &self.state.config.dashboard, 1.0).page(PAGE_AREA, aspect),
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => return,
        };
        if let Some(out) = &mut self.pc.out {
            (out.size, out.curvature) = (shape.size, shape.curvature);
        }
    }

    /// Put the picture of the desktop somewhere else.  The theater is in
    /// front of the user, and a detached desktop stays where it is over the
    /// main panel now.
    pub(super) fn move_desktop(&mut self, view: DesktopView) {
        let aspect = self.desktop_aspect().unwrap_or(16.0 / 9.0);
        let out = match view {
            DesktopView::Theater => self.view.head.map(|head| theater(&head, aspect)),
            DesktopView::Detached => {
                let config = &self.state.config.dashboard;
                self.view.stand.filter(|_| self.view.open).map(|stand| Arrangement::new(&stand, config, 1.0).page(PAGE_AREA, aspect))
            }
            DesktopView::Panel | DesktopView::LeftHand | DesktopView::RightHand => None,
        };
        if matches!(view, DesktopView::Theater | DesktopView::Detached) && out.is_none() {
            self.state.problem = Some("The headset isn't tracked at the moment, so nobody knows where to put the desktop.".into());
            self.view.dirty = true;
            return;
        }
        self.release_mouse();
        tracing::info!(?view, "the desktop moves");
        (self.pc.out, self.state.desktop.view) = (out, view);
        self.view.dirty = true;
    }

    /// The controller the desktop is on, and where it is relative to it.
    pub(super) fn desktop_on_hand(&self) -> Option<(u32, Surface)> {
        let role = match self.state.desktop.view {
            DesktopView::LeftHand => Role::Left,
            DesktopView::RightHand => Role::Right,
            _ => return None,
        };
        let device = self.state.device(role)?.id;
        let aspect = self.desktop_aspect().unwrap_or(16.0 / 9.0);
        Some((device, on_hand(aspect)))
    }

    /// The pointer is the desktop's mouse while it is on the page.
    pub(super) fn point_at_desktop(&mut self, pointing: &Pointing, seconds: f32) {
        let over_panel = |part: Part| part == Part::Page && self.state.page == Page::Desktop && !self.state.desktop.view.is_out();
        let on = pointing.touch.filter(|t| t.part == Part::Desktop || over_panel(t.part));
        let Some(touch) = on else {
            if self.pc.at.is_some() {
                self.release_mouse();
            }
            return;
        };
        let zoom = self.state.desktop.zoom;
        self.pc.pan(touch.hit.uv, zoom, seconds);
        let Some(monitor) = self.monitor() else { return };
        let at = pixel(monitor, self.pc.bounds(zoom), touch.hit.uv);
        let events = self.pc.follow(at, pointing, Instant::now());
        self.send_input(&events);
    }

    /// Get the newest picture of the desktop.
    pub(super) fn draw_desktop(&mut self, stage: &mut Stage) -> Result<(), Trouble> {
        let seen = match self.state.desktop.view {
            DesktopView::Panel => self.state.page == Page::Desktop && self.view.open,
            DesktopView::Theater | DesktopView::Detached => true,
            DesktopView::LeftHand | DesktopView::RightHand => self.desktop_on_hand().is_some(),
        };
        if !seen {
            if self.state.desktop.shown {
                self.source.stop();
                self.state.desktop.shown = false;
                if let Some((sheet, _)) = &mut stage.desktop {
                    sheet.hide()?;
                }
            }
            return Ok(());
        }
        if self.pc.again.is_some_and(|again| Instant::now() < again) {
            return Ok(());
        }
        let Some(monitor) = self.monitor().cloned() else { return Ok(()) };
        let size = monitor.size();
        if size.contains(&0) {
            return Ok(());
        }
        if stage.desktop.as_ref().is_none_or(|(sheet, _)| sheet.size() != size) {
            // The old one goes first, because it has the same name.
            stage.desktop = None;
            stage.desktop = Some((Sheet::new(&stage.tools, "desktop", size, 3)?, Canvas::new(&stage.tools.gpu, size[0], size[1])?));
            self.source.stop();
        }
        let Some((sheet, canvas)) = &mut stage.desktop else { return Ok(()) };
        let (shown, problem) = match self.source.draw(&stage.tools.gpu, &monitor, canvas) {
            Ok(changed) => {
                if changed || sheet.is_waiting() {
                    sheet.publish(&stage.tools, canvas)?;
                }
                self.pc.again = None;
                (self.state.desktop.shown || changed, None)
            }
            Err(problem) => {
                self.pc.again = Some(Instant::now() + RETRY);
                // It may have been switched off or given another size.
                self.state.desktop.monitors = self.source.monitors();
                let last = self.state.desktop.monitors.len().saturating_sub(1);
                self.state.desktop.selected = self.state.desktop.selected.min(last);
                (false, Some(problem))
            }
        };
        if problem.is_some() {
            self.reshape_desktop();
        }
        let desktop = &mut self.state.desktop;
        if (desktop.shown, &desktop.problem) != (shown, &problem) {
            (desktop.shown, desktop.problem) = (shown, problem);
            self.view.dirty = true;
        }
        Ok(())
    }
}

/// The theater's screen in front of a user whose head is there, level
/// whichever way the head is tilted.
fn theater(head: &Placement, aspect: f32) -> Surface {
    let turn = Quat::from_rotation_y(heading_of(head));
    let middle = head.translation() + turn * Vec3::new(0.0, THEATER_LIFT, -THEATER_DISTANCE);
    Surface { placement: Placement::new(middle, turn), size: Vec2::new(THEATER_WIDTH, THEATER_WIDTH / aspect), curvature: THEATER_CURVATURE }
}

/// The desktop above a controller, relative to it.
fn on_hand(aspect: f32) -> Surface {
    let placement = Placement::new(ON_HAND_AT, Quat::from_rotation_x(ON_HAND_LEAN));
    Surface { placement, size: Vec2::new(ON_HAND_WIDTH, ON_HAND_WIDTH / aspect), curvature: 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theater_is_far_ahead_and_level() {
        // Looking along -x, a little down.
        let head = Placement::new(Vec3::new(1.0, 1.6, 2.0), Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(-0.3));
        let screen = theater(&head, 2.0);
        let middle = screen.placement.translation();
        assert!((middle - Vec3::new(1.0 - THEATER_DISTANCE, 1.6 + THEATER_LIFT, 2.0)).length() < 1e-4, "{middle}");
        let facing = screen.placement.rotation() * Vec3::Z;
        assert!((facing - Vec3::X).length() < 1e-4, "it faces the user: {facing}");
        assert_eq!(screen.size, Vec2::new(THEATER_WIDTH, THEATER_WIDTH / 2.0));
    }

    #[test]
    fn on_a_hand_it_is_above_the_controller_and_faces_up_and_back() {
        let surface = on_hand(16.0 / 9.0);
        let facing = surface.placement.rotation() * Vec3::Z;
        assert!(surface.placement.translation().y > 0.05);
        assert!(facing.y > 0.4 && facing.z > 0.6, "{facing}");
    }

    fn monitor() -> Monitor {
        Monitor { device: "1".into(), area: [-1080, -555, 0, 1365], primary: false }
    }

    #[test]
    fn the_pointer_hits_the_pixel_it_is_on() {
        let all = [0.0, 0.0, 1.0, 1.0];
        assert_eq!(pixel(&monitor(), all, Vec2::ZERO), [-1080, -555]);
        assert_eq!(pixel(&monitor(), all, Vec2::ONE), [-1, 1364]);
        assert_eq!(pixel(&monitor(), all, Vec2::splat(7.0)), [-1, 1364]);
        // Twice as large, and the middle of it.
        let pc = Pc::default();
        assert_eq!(pixel(&monitor(), pc.bounds(2.0), Vec2::ZERO), [-810, -75]);
    }

    #[test]
    fn a_trembling_hand_can_click_twice() {
        let mut pc = Pc::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let press = Pointing { primary: Some(Change::Pressed), held: true, ..Pointing::default() };
        let release = Pointing { primary: Some(Change::Released), ..Pointing::default() };
        let left = |down| InputEvent::Button { right: false, down };
        assert_eq!(pc.follow([100, 100], &press, at(0)), [InputEvent::Move([100, 100]), left(true)]);
        assert_eq!(pc.follow([104, 97], &Pointing::default(), at(50)), []);
        assert_eq!(pc.follow([104, 97], &release, at(100)), [left(false)]);
        assert_eq!(pc.follow([108, 103], &press, at(300)), [left(true)], "the second click is on the same pixel");
        assert_eq!(pc.follow([160, 100], &Pointing::default(), at(350)), [InputEvent::Move([160, 100])], "dragging");
        assert_eq!(pc.release(), [left(false)]);
        assert_eq!(pc.release(), []);
    }

    #[test]
    fn scrolling_adds_up_to_whole_steps() {
        let mut pc = Pc::default();
        let scroll = Pointing { scroll: Vec2::new(0.0, STEP * 0.4), ..Pointing::default() };
        let events: Vec<InputEvent> = (0..6).flat_map(|_| pc.follow([1, 1], &scroll, Instant::now())).collect();
        let step = InputEvent::Wheel { sideways: false, steps: 1 };
        assert_eq!(events, [InputEvent::Move([1, 1]), step, step]);
    }

    #[test]
    fn a_magnified_desktop_moves_along_and_stops_at_its_end() {
        let mut pc = Pc::default();
        (0..300).for_each(|_| pc.pan(Vec2::new(1.0, 0.5), 2.0, 0.011));
        assert_eq!(pc.bounds(2.0), [0.5, 0.25, 1.0, 0.75]);
        assert_eq!(pc.bounds(1.0), [0.0, 0.0, 1.0, 1.0]);
    }
}
