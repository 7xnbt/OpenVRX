//! The pointer as the mouse of other programs' overlays.

use glam::Vec2;
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_ipc::events;
use openvrx_ipc::session::{OverlayAnchor, OverlayDetail, OverlayInput, OverlayScroll};
use openvrx_ipc::shared::{Placement, RoomOrigins};

use crate::geometry::Surface;
use crate::pointer::{Change, Pointing};

/// Points the pointer has to scroll for what programs take for a whole swipe
/// over a trackpad.
const SWIPE: f32 = 640.0;
/// Points for one step of a mouse wheel.
const STEP: f32 = 70.0;
/// OpenVR's numbers of the mouse buttons.
const LEFT: u32 = 1;
const RIGHT: u32 = 2;

/// An overlay that gets mouse events.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    /// The overlay.
    pub overlay: u32,
    /// Its size in the units of its events.
    pub scale: [f32; 2],
    /// What it wants to hear.
    pub input: OverlayInput,
}

/// An event for an overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    /// The overlay.
    pub overlay: u32,
    /// One of [`openvrx_ipc::events`].
    pub kind: u32,
    /// What goes with it.
    pub data: [u32; 8],
}

/// Remembers what the overlays were told, and works out what to tell them
/// next.
#[derive(Debug, Default)]
pub struct RemoteMouse {
    target: Option<Target>,
    at: [f32; 2],
    down: [bool; 2],
    /// Scrolling that isn't a whole step yet.
    rest: Vec2,
}

fn message(overlay: u32, kind: u32, data: [f32; 2], third: u32) -> Message {
    Message { overlay, kind, data: [data[0].to_bits(), data[1].to_bits(), third, 0, 0, 0, 0, 0] }
}

impl RemoteMouse {
    /// The overlay the pointer is on.
    pub fn target(&self) -> Option<u32> {
        self.target.map(|t| t.overlay)
    }

    /// The pointer is at `uv` of an overlay (0 to 1 from the upper left), or
    /// on none.
    pub fn follow(&mut self, on: Option<(Target, Vec2)>, pointing: &Pointing) -> Vec<Message> {
        let mut messages = Vec::new();
        let on = on.filter(|(target, _)| target.input.mouse);
        if self.target.map(|t| t.overlay) != on.map(|(t, _)| t.overlay) {
            self.leave(&mut messages);
        }
        let Some((target, uv)) = on else { return messages };
        let overlay = target.overlay;
        // In OpenVR y goes up.
        let at = [uv.x * target.scale[0], (1.0 - uv.y) * target.scale[1]];
        let entered = self.target.is_none();
        if entered {
            messages.push(Message { overlay, kind: events::FOCUS_ENTER, data: [0; 8] });
        }
        self.target = Some(target);
        let moved = (0..2).any(|i| (at[i] - self.at[i]).abs() > target.scale[i].abs() * 1e-5);
        if entered || moved {
            self.at = at;
            messages.push(message(overlay, events::MOUSE_MOVE, at, 0));
        }
        for (index, (change, button)) in [(pointing.primary, LEFT), (pointing.secondary, RIGHT)].into_iter().enumerate() {
            match change {
                Some(Change::Pressed) if !self.down[index] => {
                    self.down[index] = true;
                    messages.push(message(overlay, events::MOUSE_BUTTON_DOWN, self.at, button));
                }
                Some(Change::Released) if self.down[index] => {
                    self.down[index] = false;
                    messages.push(message(overlay, events::MOUSE_BUTTON_UP, self.at, button));
                }
                _ => {}
            }
        }
        self.scroll(&target, pointing.scroll, &mut messages);
        messages
    }

    fn scroll(&mut self, target: &Target, scroll: Vec2, messages: &mut Vec<Message>) {
        match target.input.scroll {
            OverlayScroll::None => {}
            OverlayScroll::Smooth if scroll == Vec2::ZERO => {}
            OverlayScroll::Smooth => {
                let mut event = message(target.overlay, events::SCROLL_SMOOTH, (scroll / SWIPE).to_array(), 0);
                // All of the overlay is in view.
                event.data[3] = 1.0_f32.to_bits();
                messages.push(event);
            }
            OverlayScroll::Steps => {
                self.rest += scroll / STEP;
                let steps = self.rest.trunc();
                if steps != Vec2::ZERO {
                    self.rest -= steps;
                    let mut event = message(target.overlay, events::SCROLL_DISCRETE, steps.to_array(), 0);
                    event.data[3] = 1.0_f32.to_bits();
                    messages.push(event);
                }
            }
        }
    }

    fn leave(&mut self, messages: &mut Vec<Message>) {
        if let Some(target) = self.target.take() {
            for (down, button) in self.down.iter().zip([LEFT, RIGHT]) {
                if *down {
                    messages.push(message(target.overlay, events::MOUSE_BUTTON_UP, self.at, button));
                }
            }
            messages.push(Message { overlay: target.overlay, kind: events::FOCUS_LEAVE, data: [0; 8] });
        }
        *self = Self::default();
    }
}

/// Where an overlay in the world is, in the tracking space.  `None` when it
/// has no picture, or hangs on a device that isn't tracked.
pub fn surface_of(detail: &OverlayDetail, room: &RoomOrigins, device: &dyn Fn(u32) -> Option<Placement>) -> Option<Surface> {
    let state = &detail.state;
    let height = detail.height_m()?;
    let placement = match &state.anchor {
        OverlayAnchor::Room { transform, seated } => {
            let space = if *seated { Space::Seated } else { Space::Standing };
            TrackingSpace::new(room, 1.0).from_app(space, &Placement::from_rows(transform))
        }
        OverlayAnchor::Device { index, transform } => device(*index)?.then(&Placement::from_rows(transform)),
    };
    let visible = state.visible && state.color[3] > 0.01;
    (visible && placement.is_finite()).then(|| Surface {
        placement,
        size: Vec2::new(state.width_m, height),
        curvature: state.curvature.clamp(0.0, 1.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_ipc::session::{OverlayPurpose, OverlayState};

    fn target(overlay: u32, scroll: OverlayScroll) -> Target {
        Target { overlay, scale: [800.0, 600.0], input: OverlayInput { mouse: true, scroll, ..Default::default() } }
    }

    fn kinds(messages: &[Message]) -> Vec<(u32, u32)> {
        messages.iter().map(|m| (m.overlay, m.kind)).collect()
    }

    fn place(message: &Message) -> [f32; 2] {
        [f32::from_bits(message.data[0]), f32::from_bits(message.data[1])]
    }

    #[test]
    fn a_page_hears_of_the_mouse_in_its_own_units_with_y_going_up() {
        let mut mouse = RemoteMouse::default();
        let page = target(5, OverlayScroll::None);
        let messages = mouse.follow(Some((page, Vec2::new(0.25, 0.25))), &Pointing::default());
        assert_eq!(kinds(&messages), [(5, events::FOCUS_ENTER), (5, events::MOUSE_MOVE)]);
        assert_eq!(place(&messages[1]), [200.0, 450.0]);
        assert!(mouse.follow(Some((page, Vec2::new(0.25, 0.25))), &Pointing::default()).is_empty(), "nothing has changed");
        let pressed = Pointing { primary: Some(Change::Pressed), ..Default::default() };
        let messages = mouse.follow(Some((page, Vec2::new(0.5, 0.5))), &pressed);
        assert_eq!(kinds(&messages), [(5, events::MOUSE_MOVE), (5, events::MOUSE_BUTTON_DOWN)]);
        assert_eq!((place(&messages[1]), messages[1].data[2]), ([400.0, 300.0], LEFT));
    }

    #[test]
    fn who_leaves_a_page_lets_go_of_its_buttons() {
        let mut mouse = RemoteMouse::default();
        let pressed = Pointing { secondary: Some(Change::Pressed), ..Default::default() };
        mouse.follow(Some((target(5, OverlayScroll::None), Vec2::ZERO)), &pressed);
        let messages = mouse.follow(Some((target(6, OverlayScroll::None), Vec2::ZERO)), &Pointing::default());
        let expected = [(5, events::MOUSE_BUTTON_UP), (5, events::FOCUS_LEAVE), (6, events::FOCUS_ENTER), (6, events::MOUSE_MOVE)];
        assert_eq!(kinds(&messages), expected);
        assert_eq!(kinds(&mouse.follow(None, &Pointing::default())), [(6, events::FOCUS_LEAVE)]);
        let deaf = Target { input: OverlayInput::default(), ..target(7, OverlayScroll::Smooth) };
        assert!(mouse.follow(Some((deaf, Vec2::ZERO)), &pressed).is_empty(), "it wants no mouse");
    }

    #[test]
    fn scrolling_comes_the_way_the_page_wants_it() {
        let scrolled = |y: f32| Pointing { scroll: Vec2::new(0.0, y), ..Default::default() };
        let mut mouse = RemoteMouse::default();
        let steps = |messages: &[Message]| messages.iter().filter(|m| m.kind == events::SCROLL_DISCRETE).map(|m| place(m)[1]).sum::<f32>();
        let page = Some((target(1, OverlayScroll::Steps), Vec2::ZERO));
        let total: f32 = (0..30).map(|_| steps(&mouse.follow(page, &scrolled(10.0)))).sum();
        assert_eq!(total, 4.0, "300 points are four steps of 70");
        let page = Some((target(2, OverlayScroll::Smooth), Vec2::ZERO));
        let messages = mouse.follow(page, &scrolled(-64.0));
        let smooth = messages.iter().find(|m| m.kind == events::SCROLL_SMOOTH).unwrap();
        assert!((place(smooth)[1] + 0.1).abs() < 1e-6);
    }

    #[test]
    fn overlays_are_where_their_program_put_them() {
        let room = RoomOrigins { standing: Placement::new(glam::Vec3::new(1.0, 0.0, 0.0), glam::Quat::IDENTITY), ..Default::default() };
        let at = Placement::new(glam::Vec3::new(0.0, 1.0, -2.0), glam::Quat::IDENTITY).rows();
        let mut detail = OverlayDetail {
            overlay: 1,
            session: 1,
            key: String::new(),
            name: String::new(),
            purpose: OverlayPurpose::World,
            state: OverlayState { visible: true, width_m: 2.0, anchor: OverlayAnchor::Room { transform: at, seated: false }, ..Default::default() },
            image_size: [400, 100],
            input: OverlayInput::default(),
            mouse_scale: [1.0; 2],
        };
        let nowhere = |_: u32| None;
        let surface = surface_of(&detail, &room, &nowhere).unwrap();
        assert_eq!((surface.placement.translation(), surface.size), (glam::Vec3::new(1.0, 1.0, -2.0), Vec2::new(2.0, 0.5)));
        detail.state.anchor = OverlayAnchor::Device { index: 2, transform: at };
        assert!(surface_of(&detail, &room, &nowhere).is_none(), "its device isn't tracked");
        let hand = |_: u32| Some(Placement::new(glam::Vec3::Y, glam::Quat::IDENTITY));
        assert_eq!(surface_of(&detail, &room, &hand).unwrap().placement.translation(), glam::Vec3::new(0.0, 2.0, -2.0));
        detail.image_size = [0, 0];
        assert!(surface_of(&detail, &room, &hand).is_none(), "it has no picture");
    }
}
