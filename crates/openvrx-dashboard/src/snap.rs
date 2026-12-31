//! Makes buttons easier to hit.  A pointer that is just outside one lands on
//! it, and one that has only just left a button is still on it.

use egui::{Pos2, Rect};

/// A button catches a pointer that is this close to it, in points; 14 points
/// are about one degree of the user's view.
pub const REACH: f32 = 10.0;
/// A pointer that comes from a button leaves it only this far outside, where
/// the next one is right beside it.
const STICKY: f32 = 3.0;

/// The button the pointer was on last.
#[derive(Debug, Clone, Copy, Default)]
pub struct Snap {
    on: Option<Rect>,
}

impl Snap {
    /// Where the pointer counts when it is at `at` and these places can be
    /// clicked.  With a button of the controller `held` only what it went
    /// down on catches it.
    pub fn place(&mut self, at: Pos2, buttons: &[Rect], held: bool) -> Pos2 {
        // Things move and go.
        self.on = self.on.filter(|on| buttons.contains(on));
        let into = |rect: Rect| rect.shrink2(rect.size().min(egui::Vec2::splat(4.0)) / 4.0).clamp(at);
        let apart = |rect: &Rect| rect.distance_to_pos(at);
        if let Some(on) = self.on.filter(|on| apart(on) <= if held { REACH } else { STICKY }) {
            // Something small on it, like the star of a tile, still counts.
            let within = |r: &&Rect| r.contains(at) && on.contains_rect(**r) && **r != on;
            if held || !buttons.iter().any(|r| within(&r)) {
                return if on.contains(at) { at } else { into(on) };
            }
        }
        if held {
            return at;
        }
        // The smallest, which lies on the others.
        let area = |rect: &Rect| rect.area();
        self.on = buttons.iter().filter(|r| r.contains(at)).min_by(|a, b| area(a).total_cmp(&area(b))).copied();
        if self.on.is_some() {
            return at;
        }
        self.on = buttons.iter().filter(|r| apart(r) <= REACH).min_by(|a, b| apart(a).total_cmp(&apart(b))).copied();
        self.on.map_or(at, into)
    }

    /// The pointer is somewhere else.
    pub fn leave(&mut self) {
        self.on = None;
    }
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    fn button(x: f32, y: f32, width: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), egui::vec2(width, 40.0))
    }

    #[test]
    fn a_pointer_just_outside_a_button_lands_on_it() {
        let buttons = [button(0.0, 0.0, 50.0), button(70.0, 0.0, 50.0)];
        let mut snap = Snap::default();
        assert!(buttons[0].contains(snap.place(pos2(57.0, 20.0), &buttons, false)), "the closer one");
        assert!(buttons[1].contains(snap.place(pos2(64.0, 20.0), &buttons, false)));
        assert!(buttons[1].contains(snap.place(pos2(90.0, -8.0), &buttons, false)));
        let far = pos2(90.0, 40.0 + REACH + 5.0);
        assert_eq!(snap.place(far, &buttons, false), far, "but not from anywhere");
        let on = pos2(20.0, 20.0);
        assert_eq!(snap.place(on, &buttons, false), on, "and on a button nothing changes");
    }

    #[test]
    fn a_trembling_hand_between_two_buttons_stays_on_one() {
        let buttons = [button(0.0, 0.0, 50.0), button(50.0, 0.0, 50.0)];
        let mut snap = Snap::default();
        snap.place(pos2(45.0, 20.0), &buttons, false);
        for x in [51.0, 49.0, 52.0, 48.0] {
            assert!(snap.place(pos2(x, 20.0), &buttons, false).x < 50.0, "{x}");
        }
        let over = pos2(55.0, 20.0);
        assert_eq!(snap.place(over, &buttons, false), over);
        assert!(snap.place(pos2(48.0, 20.0), &buttons, false).x > 50.0, "and the same the other way");
    }

    #[test]
    fn something_small_on_a_large_button_can_be_reached_and_left() {
        let tile = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(200.0, 100.0));
        let star = Rect::from_min_size(pos2(160.0, 0.0), egui::vec2(36.0, 36.0));
        let mut snap = Snap::default();
        snap.place(pos2(100.0, 50.0), &[tile, star], false);
        let on_star = pos2(170.0, 20.0);
        assert_eq!(snap.place(on_star, &[tile, star], false), on_star);
        let back = pos2(100.0, 50.0);
        assert_eq!(snap.place(back, &[tile, star], false), back);
        // Next to the star but on the tile it is the tile.
        let beside = pos2(152.0, 20.0);
        assert_eq!(snap.place(beside, &[tile, star], false), beside);
    }

    #[test]
    fn what_is_dragged_goes_on_beyond_the_button() {
        let buttons = [button(0.0, 0.0, 50.0), button(70.0, 0.0, 50.0)];
        let mut snap = Snap::default();
        snap.place(pos2(45.0, 20.0), &buttons, false);
        assert!(buttons[0].contains(snap.place(pos2(56.0, 20.0), &buttons, true)), "a click may slip off a little");
        let away = pos2(90.0, 20.0);
        assert_eq!(snap.place(away, &buttons, true), away);
    }
}
