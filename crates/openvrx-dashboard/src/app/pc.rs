//! The PC's desktop on its page, with the pointer as its mouse.

use std::time::{Duration, Instant};

use glam::Vec2;

use super::screens::OnHand;
use super::App;
use crate::aim::Holding;
use crate::desktop::{whole, InputEvent, MouseButton};
use crate::gpu::Canvas;
use crate::pointer::{Change, Part, Pointing};
use crate::screen::{Grip, Screen};
use crate::stage::{Sheet, Stage, Trouble};
use crate::state::{Click, DesktopView, Monitor, Page};

/// Points to scroll for one step of the wheel.
const STEP: f32 = 70.0;
/// Around a click the mouse stays where it was for this long, unless it
/// moves farther than this many pixels: two clicks of a trembling hand have
/// to count as a double click.
const SETTLE: Duration = Duration::from_millis(450);
const TREMBLE: i32 = 14;
/// The same as a part of the monitor's longer side: the pixels of a large
/// one are smaller to the user.  About half a degree on the dashboard.
const TREMBLE_PART: f32 = 0.009;
/// The pointer rests once it has been within this part of the picture for
/// this many seconds.
const RESTING: (f32, f32) = (0.05, 0.2);
/// Time before a capture that failed is tried again.
const RETRY: Duration = Duration::from_millis(800);
/// The view moves along when the pointer gets this close to its edge, by at
/// most this much of the picture per second.
const EDGE: f32 = 0.14;
const PAN: f32 = 0.9;
/// The mouse as Windows knows it.
pub(super) struct Pc {
    /// Where it was put last.
    at: Option<[i32; 2]>,
    /// Buttons that are down: left, right, middle.
    down: [bool; 3],
    /// What the trigger holds down.
    pulled: Option<MouseButton>,
    /// The left button stays down until the next pull of the trigger.
    latched: bool,
    /// Farther than this many pixels isn't trembling.
    tremble: i32,
    /// Where a button went down, and when it last did something.
    settled: Option<([i32; 2], Instant)>,
    /// Scrolling that isn't a whole step yet.
    rest: Vec2,
    /// The middle of what is seen of a magnified desktop, in 0..1.
    center: Vec2,
    /// Where on the picture the pointer rested last, in 0..1.
    looked: Vec2,
    /// Where it is resting now, and for how many seconds.
    dwell: (Vec2, f32),
    /// When to capture again after it didn't work.
    pub(super) again: Option<Instant>,
    /// The keyboard layout that was active, and when that was looked at.
    pub(super) layout: Option<(isize, Instant)>,
    /// Where the theater's screen or the detached desktop is in the room.
    pub(super) out: Option<Screen>,
    /// Somebody holds that, and the direction it is placed by: where the
    /// dashboard is, or was.
    pub(super) grip: Option<(Grip, f32)>,
    /// The pointer is on it, or on what belongs to it.
    pub(super) used: bool,
    /// It was used last, so it is in front of the dashboard.
    pub(super) front: bool,
    /// Steadies the controller the desktop is on, and where that is now.
    pub(super) holding: Option<(u32, Holding)>,
    pub(super) on_hand: Option<OnHand>,
}

impl Default for Pc {
    fn default() -> Self {
        Self {
            at: None,
            down: [false; 3],
            pulled: None,
            latched: false,
            tremble: TREMBLE,
            settled: None,
            rest: Vec2::ZERO,
            center: Vec2::splat(0.5),
            looked: Vec2::splat(0.5),
            dwell: (Vec2::splat(0.5), 0.0),
            again: None,
            layout: None,
            out: None,
            grip: None,
            used: false,
            front: false,
            holding: None,
            on_hand: None,
        }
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
        (self.center, self.looked) = (Vec2::splat(0.5), Vec2::splat(0.5));
        self.again = None;
    }

    /// The pointer is at a place of the picture.  Only where it rests
    /// counts: on its way to a button it crosses half of the picture.
    fn look(&mut self, at: Vec2, seconds: f32) {
        self.dwell = if self.dwell.0.distance(at) > RESTING.0 { (at, 0.0) } else { (self.dwell.0, self.dwell.1 + seconds) };
        if self.dwell.1 >= RESTING.1 {
            // Not where it is by now: it may be leaving.
            self.looked = self.dwell.0;
        }
    }

    /// Look at the place the pointer rested on last, before magnifying.
    pub(super) fn center_on_pointer(&mut self) {
        self.center = self.looked;
    }

    /// Turn a pull of the trigger into buttons that go down or up.  `click`
    /// is what the next pull does.
    fn pull(&mut self, change: Change, click: &mut Click) -> Option<(MouseButton, bool)> {
        match change {
            Change::Pressed if std::mem::take(&mut self.latched) => {
                *click = Click::Left;
                Some((MouseButton::Left, false))
            }
            Change::Pressed => {
                let button = match click {
                    Click::Left => MouseButton::Left,
                    Click::Right => MouseButton::Right,
                    Click::Middle => MouseButton::Middle,
                    Click::Hold => {
                        self.latched = true;
                        return Some((MouseButton::Left, true));
                    }
                };
                *click = Click::Left;
                self.pulled = Some(button);
                Some((button, true))
            }
            Change::Released => self.pulled.take().map(|button| (button, false)),
        }
    }

    /// Turn what the pointer does at `pixel` into what a mouse would do.
    fn follow(&mut self, pixel: [i32; 2], pointing: &Pointing, click: &mut Click, now: Instant) -> Vec<InputEvent> {
        let mut events = Vec::new();
        let apart = |a: [i32; 2]| (a[0] - pixel[0]).abs().max((a[1] - pixel[1]).abs());
        let held = self.down.contains(&true);
        self.settled = self.settled.filter(|(at, since)| apart(*at) <= self.tremble && (held || now.duration_since(*since) < SETTLE));
        if [pointing.primary, pointing.secondary].contains(&Some(Change::Pressed)) {
            self.settled = Some((self.settled.map_or(pixel, |(at, _)| at), now));
        }
        // A mouse that flutters between two pixels keeps the desktop, and
        // whatever is below it, from ever coming to rest.
        let at = self.settled.map_or(self.at.filter(|at| apart(*at) <= 1).unwrap_or(pixel), |(at, _)| at);
        if self.at != Some(at) {
            self.at = Some(at);
            events.push(InputEvent::Move(at));
        }
        let pulled = pointing.primary.and_then(|change| self.pull(change, click));
        let second = pointing.secondary.map(|change| (MouseButton::Right, change == Change::Pressed));
        for (button, down) in pulled.into_iter().chain(second) {
            if down != self.down[button as usize] {
                self.down[button as usize] = down;
                events.push(InputEvent::Button { button, down });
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
        (self.pulled, self.latched) = (None, false);
        let buttons = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
        buttons.into_iter().zip(down).filter(|(_, down)| *down).map(|(button, _)| InputEvent::Button { button, down: false }).collect()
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
        if self.state.desktop.click == Click::Hold && !events.is_empty() {
            (self.state.desktop.click, self.view.dirty) = (Click::Left, true);
        }
        self.send_input(&events);
    }

    /// The pointer is the desktop's mouse while it is on the page, or on the
    /// desktop away from that.  Without the dashboard that has to be selected.
    pub(super) fn point_at_desktop(&mut self, pointing: &Pointing, seconds: f32) {
        let over_panel = |part: Part| part == Part::Page && self.state.page == Page::Desktop && !self.state.desktop.view.is_out();
        let usable = self.view.open || self.direct.who.is_selected();
        let on = pointing.touch.filter(|t| usable && (t.part == Part::Desktop || over_panel(t.part)));
        let Some(touch) = on else {
            if self.pc.at.is_some() {
                self.release_mouse();
            }
            return;
        };
        let zoom = self.state.desktop.zoom;
        self.pc.pan(touch.hit.uv, zoom, seconds);
        let Some(monitor) = self.monitor() else { return };
        let bounds = self.pc.bounds(zoom);
        let at = pixel(monitor, bounds, touch.hit.uv);
        let [width, height] = monitor.size();
        self.pc.tremble = TREMBLE.max((width.max(height) as f32 * TREMBLE_PART / zoom.max(1.0)) as i32);
        let [left, top, right, bottom] = bounds;
        let looks = Vec2::new(left, top) + Vec2::new(right - left, bottom - top) * touch.hit.uv;
        self.pc.look(looks.clamp(Vec2::ZERO, Vec2::ONE), seconds);
        let mut click = self.state.desktop.click;
        let events = self.pc.follow(at, pointing, &mut click, Instant::now());
        if std::mem::replace(&mut self.state.desktop.click, click) != click {
            self.view.dirty = true;
        }
        self.send_input(&events);
    }

    /// Get the newest picture of the desktop.
    pub(super) fn draw_desktop(&mut self, stage: &mut Stage) -> Result<(), Trouble> {
        let seen = match self.state.desktop.view {
            DesktopView::Panel => self.state.page == Page::Desktop && self.view.open,
            DesktopView::Theater | DesktopView::Detached => self.desktop_is_out(),
            DesktopView::LeftHand | DesktopView::RightHand => self.desktop_is_out() && self.desktop_hand().is_some(),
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
            stage.desktop = Some((Sheet::for_any_size(&stage.tools, "desktop", size, 3)?, Canvas::new(&stage.tools.gpu, size[0], size[1])?));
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
        let desktop = &mut self.state.desktop;
        if (desktop.shown, &desktop.problem) != (shown, &problem) {
            (desktop.shown, desktop.problem) = (shown, problem);
            self.view.dirty = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let left = |down| InputEvent::Button { button: MouseButton::Left, down };
        assert_eq!(pc.follow([100, 100], &press, &mut Click::Left, at(0)), [InputEvent::Move([100, 100]), left(true)]);
        assert_eq!(pc.follow([104, 97], &Pointing::default(), &mut Click::Left, at(50)), []);
        assert_eq!(pc.follow([104, 97], &release, &mut Click::Left, at(100)), [left(false)]);
        assert_eq!(pc.follow([108, 103], &press, &mut Click::Left, at(300)), [left(true)], "the second click is on the same pixel");
        assert_eq!(pc.follow([160, 100], &Pointing::default(), &mut Click::Left, at(350)), [InputEvent::Move([160, 100])], "dragging");
        assert_eq!(pc.release(), [left(false)]);
        assert_eq!(pc.release(), []);
    }

    #[test]
    fn the_next_click_can_be_another_button_or_last_until_the_one_after() {
        let mut pc = Pc::default();
        let now = Instant::now();
        let press = Pointing { primary: Some(Change::Pressed), held: true, ..Pointing::default() };
        let release = Pointing { primary: Some(Change::Released), ..Pointing::default() };
        let mut click = Click::Left;
        let pull = |pc: &mut Pc, click: &mut Click| {
            let events = [pc.follow([9, 9], &press, click, now), pc.follow([9, 9], &release, click, now)].concat();
            events.into_iter().filter(|event| !matches!(event, InputEvent::Move(_))).collect::<Vec<_>>()
        };
        let both = |button| [InputEvent::Button { button, down: true }, InputEvent::Button { button, down: false }];
        for (next, button) in [(Click::Right, MouseButton::Right), (Click::Middle, MouseButton::Middle)] {
            click = next;
            assert_eq!(pull(&mut pc, &mut click), both(button));
            assert_eq!(click, Click::Left, "only once");
        }
        assert_eq!(pull(&mut pc, &mut click), both(MouseButton::Left));
        click = Click::Hold;
        assert_eq!(pull(&mut pc, &mut click), both(MouseButton::Left)[..1], "it goes down and stays down");
        assert_eq!(click, Click::Hold);
        assert_eq!(pull(&mut pc, &mut click), both(MouseButton::Left)[1..], "until the next pull");
        assert_eq!(click, Click::Left);
        click = Click::Hold;
        pull(&mut pc, &mut click);
        assert_eq!(pc.release(), both(MouseButton::Left)[1..], "nothing stays down when the pointer leaves");
    }

    #[test]
    fn a_mouse_at_rest_does_not_flutter_between_pixels() {
        let mut pc = Pc::default();
        let mut at = |x: i32| pc.follow([x, 50], &Pointing::default(), &mut Click::Left, Instant::now());
        assert_eq!(at(100).len(), 1);
        assert!([101, 100, 99, 101].into_iter().all(|x| at(x).is_empty()));
        assert_eq!(at(102), [InputEvent::Move([102, 50])]);
    }

    #[test]
    fn magnifying_shows_what_was_pointed_at() {
        let mut pc = Pc::default();
        (0..30).for_each(|_| pc.look(Vec2::new(0.7, 0.4), 0.011));
        // Then it goes down to the button, across the picture.
        (0..20).for_each(|step| pc.look(Vec2::new(0.7, 0.4 + 0.03 * step as f32), 0.011));
        pc.center_on_pointer();
        let [left, top, right, bottom] = pc.bounds(2.0);
        assert!(((left + right) / 2.0 - 0.7).abs() < 1e-5 && ((top + bottom) / 2.0 - 0.4).abs() < 1e-5);
    }

    #[test]
    fn scrolling_adds_up_to_whole_steps() {
        let mut pc = Pc::default();
        let scroll = Pointing { scroll: Vec2::new(0.0, STEP * 0.4), ..Pointing::default() };
        let events: Vec<InputEvent> = (0..6).flat_map(|_| pc.follow([1, 1], &scroll, &mut Click::Left, Instant::now())).collect();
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
