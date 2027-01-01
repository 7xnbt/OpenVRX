//! The beams of the hands, the cursor and the corner to pull a screen by.

mod light;

use egui::Color32;
use glam::{Quat, Vec2, Vec3};
use openvrx_brand::color::Swatches;
use openvrx_brand::elements::Element;
use openvrx_brand::look::Look;
use openvrx_brand::styled;
use openvrx_brand::theme::palette_of;
use openvrx_ipc::shared::{Placement, RoomOrigins, DEVICE_POSE_VALID};

use super::frame::{part_of, Scene, WHOLE};
use super::App;
use crate::easel::Panel;
use crate::geometry::{Ray, Surface};
use crate::pointer::{Beam, Part, Pointing};
use crate::stage::laser::{beam, picture_for, BeamOn, Cursor, Shine};
use crate::stage::{lay_on, order, Stage, Trouble};
use light::{Light, Now};

/// The cursor's size for every metre it is away from the eye.
const CURSOR: f32 = 0.022;
/// On the desktop, where Windows' own is too, it is this much smaller, and
/// only a dot.
pub(super) const DOT: f32 = 0.45;
/// Colour of the beams with the stock colours.
const LIGHT: [f32; 3] = [0.72, 0.9, 0.96];

/// A hand with some light, and where it pointed last.
struct Hand {
    /// The controller's device index.
    device: u32,
    light: Light,
    ray: Ray,
    /// The controller's own pose then.
    pose: Placement,
    /// Its beam stays where it is in the room instead of moving with the
    /// controller.
    stands: bool,
    /// Where its cursor is, and how large, compared to that on a panel.
    spot: Option<(Placement, f32)>,
    /// The picture its beam has.
    picture: Option<u32>,
}

/// The light of the hands.  Those that stop pointing keep some for a moment.
#[derive(Default)]
pub(super) struct Lights {
    /// In the order of the stage's beams.
    hands: [Option<Hand>; 2],
    /// The one that is the mouse, or was it last.  The stage's first cursor
    /// belongs to it.
    mouse: usize,
    /// When the picture before is seen, on the runtime's clock.
    time: u64,
}

impl Lights {
    /// There still is some.
    pub(super) fn are_on(&self) -> bool {
        self.hands.iter().any(Option::is_some)
    }

    /// Seconds from the picture before to the one that is seen at `time`.
    fn pass(&mut self, time: u64) -> f32 {
        let passed = time.saturating_sub(self.time) as f32 * 1e-9;
        self.time = time;
        // After a pause the light only begins to come.
        passed.clamp(5e-4, if self.are_on() { 0.1 } else { 0.01 })
    }

    /// The place of a hand's light.  A hand without one only gets one when it
    /// is `shown`; what has to make room for that is a hand that is gone.
    fn place(&self, device: u32, shown: bool, beams: &[Beam]) -> Option<usize> {
        let find = |test: &dyn Fn(Option<u32>) -> bool| self.hands.iter().position(|hand| test(hand.as_ref().map(|h| h.device)));
        let new = || find(&|there| there.is_none()).or_else(|| find(&|there| beams.iter().all(|b| Some(b.device) != there)));
        find(&|there| there == Some(device)).or_else(|| if shown { new() } else { None })
    }
}

/// Colour of the beams: light with some of the accent in it, the theme's or
/// the one the user picked.
fn light(look: &Look) -> [f32; 3] {
    if look.swatches == Swatches::default() && look.accent.is_none() {
        LIGHT
    } else {
        linear(palette_of(look).accent).map(|c| 0.5 + 0.5 * c)
    }
}

/// A color of the interface as the compositor multiplies with it: linear,
/// with its alpha taken into the channels.
fn linear(color: Color32) -> [f32; 3] {
    let [red, green, blue, alpha] = color.to_srgba_unmultiplied();
    let alpha = f32::from(alpha) / 255.0;
    openvrx_brand::color::Rgb(red, green, blue).to_linear().map(|c| c * alpha)
}

impl App {
    /// Where the cursor of a hand is on what it points at.
    fn spot(&self, scene: &Scene, hand: &Beam) -> Option<Placement> {
        let touch = hand.touch?;
        let surface = scene.places.surface(touch.part)?;
        // A button that caught the pointer has the cursor on it too.
        let caught = self.view.over.filter(|(panel, _)| hand.leads && part_of(*panel) == touch.part);
        let typing = self.state.fingers.iter().find(|finger| finger.device == hand.device && hand.types());
        let caught = caught.or(typing.map(|finger| (Panel::Keyboard, finger.at)));
        let uv = caught.map_or(touch.hit.uv, |(panel, at)| Vec2::new(at.x / panel.size().x, at.y / panel.size().y));
        Some(surface.pose_at(uv))
    }

    /// Let the light follow what the hands do.
    fn follow_hands(&mut self, scene: &Scene, pointing: &Pointing) {
        let own = self.view.open || self.state.keyboard.is_some();
        let free = self.state.config.dashboard.laser_length;
        let still = self.look.appearance().reduce_motion;
        let seconds = self.lights.pass(self.last_shown);
        for hand in &pointing.beams {
            // In a game a beam is only seen when it points at something.
            let shown = own || hand.touch.is_some();
            let Some(place) = self.lights.place(hand.device, shown, &pointing.beams) else { continue };
            let (mut ray, mut meets) = (hand.ray, hand.touch.map(|touch| (touch.part, touch.hit.distance)));
            let spot = self.spot(scene, hand);
            if let (Some((_, distance)), Some(spot)) = (&mut meets, &spot) {
                // The beam ends where the cursor is.
                let way = spot.translation() - ray.origin;
                if way.length() > 1e-3 {
                    (ray.direction, *distance) = (way.normalize(), way.length());
                }
            }
            let spot = spot.zip(hand.touch.and_then(|touch| self.cursor_on(touch.part)));
            // Both hands are seen to type.
            let types = hand.types();
            let presses = self.state.fingers.iter().any(|finger| finger.device == hand.device && finger.down.is_some());
            let (leads, pressed) = (hand.leads || types, if types { presses } else { hand.leads && pointing.held });
            let now = Now { shown, cursor: shown && leads && spot.is_some(), leads, pressed, meets, free };
            if hand.leads {
                self.lights.mouse = place;
            }
            let old = self.lights.hands[place].take().filter(|old| old.device == hand.device);
            let (mut light, last, picture) = old.map_or_else(Default::default, |old| (old.light, old.spot, old.picture));
            light.go(&now, seconds, still);
            self.lights.hands[place] =
                Some(Hand { device: hand.device, light, ray, pose: hand.pose, stands: hand.calm, spot: spot.or(last), picture });
        }
        for hand in self.lights.hands.iter_mut().flatten().filter(|hand| pointing.beams.iter().all(|b| b.device != hand.device)) {
            // It goes out with the controller, or where it was when that got
            // lost.
            hand.stands = !self.link.device_pose(hand.device).has(DEVICE_POSE_VALID);
            hand.light.go_out(seconds, still);
        }
        for hand in &mut self.lights.hands {
            hand.take_if(|hand| hand.light.is_out());
        }
    }

    /// Show the beams and the cursor.
    pub(super) fn show_hands(&mut self, stage: &mut Stage, scene: &Scene, pointing: &Pointing, room: &RoomOrigins) -> Result<(), Trouble> {
        self.follow_hands(scene, pointing);
        let eye = self.view.eye;
        let (beam_style, cursor_style) = (styled::of(Element::DashBeam), styled::of(Element::DashCursor));
        let light = if beam_style.has_accent() { linear(beam_style.accent(Color32::WHITE)) } else { light(&self.look.appearance().look) };
        for (sheet, hand) in stage.beams.iter_mut().zip(&mut self.lights.hands) {
            let Some(hand) = hand else {
                sheet.hide()?;
                continue;
            };
            let picture = picture_for(hand.light.reach(), hand.picture);
            hand.picture = Some(picture);
            let shine = Shine { reach: hand.light.reach(), end: hand.light.end(), picture };
            let on = if hand.stands { BeamOn::Room(room) } else { BeamOn::Controller(hand.device, &hand.pose) };
            let color = [light[0], light[1], light[2], hand.light.beam() * beam_style.opacity()];
            let mut state = beam(on, &hand.ray, &shine, eye, color);
            // A wider beam keeps its picture's proportions across.
            state.width_m *= beam_style.scale();
            state.texel_aspect *= beam_style.scale();
            sheet.show(state)?;
        }
        match scene.corner {
            Some(corner) => {
                let taken = pointing.touch.is_some_and(|touch| touch.part == Part::Corner);
                let clear = if self.view.open { self.view.appearing } else { 1.0 } * if taken { 1.0 } else { 0.55 };
                let order = if scene.near { order::NEAR_STRIP } else { order::STRIP };
                stage.corner.show(lay_on(&corner, room, stage.corner.size(), WHOLE, clear, order))?;
            }
            None => stage.corner.hide()?,
        }
        let color = if cursor_style.has_accent() { linear(cursor_style.accent(Color32::WHITE)) } else { [1.0; 3] };
        // The mouse comes last: when the other hand becomes it, the cursor
        // that goes out is there twice for a moment rather than not at all.
        for (index, sheet) in stage.cursors.iter_mut().enumerate().rev() {
            let place = if index == 0 { self.lights.mouse } else { 1 - self.lights.mouse };
            let hand = self.lights.hands[place].as_ref().filter(|hand| hand.light.cursor() > 0.0);
            let Some((light, (spot, part_of_size))) = hand.and_then(|hand| Some((&hand.light, hand.spot?))) else {
                sheet.hide()?;
                continue;
            };
            let placement = spot.then(&Placement::new(Vec3::Z * 0.003, Quat::IDENTITY));
            let size = (eye.distance(placement.translation()) * CURSOR).clamp(0.01, 0.135) * cursor_style.scale() * part_of_size * light.cursor_size();
            let surface = Surface { placement, size: Vec2::splat(size), curvature: 0.0 };
            let bounds = if part_of_size < 1.0 { Cursor::Dot } else { Cursor::Ring }.bounds();
            let mut state = lay_on(&surface, room, sheet.size(), bounds, light.cursor(), order::CURSOR);
            state.color[..3].copy_from_slice(&color);
            sheet.show(state)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use openvrx_brand::color::Rgb;
    use openvrx_brand::look::DashboardColors;

    use super::*;

    #[test]
    fn the_beams_have_the_accent_the_user_sees() {
        let of = |look: Look, colors| light(&look.in_headset(colors));
        for colors in DashboardColors::ALL {
            assert_eq!(of(Look::default(), colors), LIGHT, "as ever with the stock colours, {colors:?}");
            // Only the accent is another one, or only the swatches are.
            let picked = of(Look { accent: Some(Rgb(220, 40, 40)), ..Look::default() }, colors);
            let sun = Rgb(0xEF, 0xA3, 0x7A);
            let themed = of(Look { swatches: Swatches { sky: sun, slate: sun, ..Swatches::COASTAL }, ..Look::default() }, colors);
            for [red, _, blue] in [picked, themed] {
                assert!(red > blue + 0.05, "{colors:?}: {red} {blue}");
            }
        }
    }

    #[test]
    fn a_hand_keeps_its_place_and_only_one_that_is_gone_makes_room() {
        let beam = |device: u32| Beam {
            device,
            pose: Placement::default(),
            ray: Ray { origin: Vec3::ZERO, direction: Vec3::NEG_Z },
            calm: false,
            touch: None,
            leads: false,
        };
        let hand = |device: u32| Hand {
            device,
            light: Light::default(),
            ray: beam(device).ray,
            pose: Placement::default(),
            stands: false,
            spot: None,
            picture: None,
        };
        let mut lights = Lights::default();
        assert_eq!(lights.place(4, false, &[beam(4)]), None, "one that isn't shown needs none");
        assert_eq!(lights.place(4, true, &[beam(4)]), Some(0));
        lights.hands = [Some(hand(4)), None];
        assert_eq!(lights.place(4, false, &[beam(4)]), Some(0), "it goes out where it is");
        assert_eq!(lights.place(7, true, &[beam(7)]), Some(1));
        lights.hands = [Some(hand(4)), Some(hand(7))];
        assert_eq!(lights.place(9, true, &[beam(7), beam(9)]), Some(0));
        assert_eq!(lights.place(9, true, &[beam(4), beam(7), beam(9)]), None);
    }

    #[test]
    fn the_time_between_two_pictures_counts_but_no_pause() {
        let mut lights = Lights::default();
        assert!(lights.pass(5_000_000_000) <= 0.01, "nothing was seen before");
        lights.hands[0] = Some(Hand {
            device: 1,
            light: Light::default(),
            ray: Ray { origin: Vec3::ZERO, direction: Vec3::NEG_Z },
            pose: Placement::default(),
            stands: false,
            spot: None,
            picture: None,
        });
        assert!((lights.pass(5_025_000_000) - 0.025).abs() < 1e-6);
    }
}
