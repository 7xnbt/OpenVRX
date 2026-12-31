//! When the bar of the VR View is there although it hides itself, and when the
//! mouse pointer is.

/// The bar comes when the mouse is this close to the upper edge, in points.
const EDGE: f32 = 6.0;
/// It stays while the mouse is on it or this close below it.
const BELOW: f32 = 14.0;
/// And this much longer, in seconds.
const LINGERS_S: f64 = 0.4;
/// When it begins to hide itself, it shows for this long where it has gone.
const GREETS_S: f64 = 1.6;
/// The pointer goes when it hasn't moved for this long.
const POINTER_S: f64 = 2.0;

/// The bar and the pointer over a picture.
#[derive(Debug, Default)]
pub struct Reveal {
    /// The bar hides itself.
    hides: bool,
    shown: bool,
    until: f64,
    pointer: Option<[f32; 2]>,
    moved: f64,
}

impl Reveal {
    /// Whether the bar is to be seen.  `hides`: it hides itself.  `pointer`:
    /// where the mouse is, from the upper left corner; `height`: of the bar;
    /// `held`: something that belongs to it is open.
    pub fn update(&mut self, now: f64, hides: bool, pointer: Option<[f32; 2]>, height: f32, held: bool) -> bool {
        if self.pointer != pointer {
            (self.pointer, self.moved) = (pointer, now);
        }
        if std::mem::replace(&mut self.hides, hides) != hides && hides {
            (self.shown, self.until) = (true, now + GREETS_S);
        }
        if !hides {
            self.shown = true;
            return true;
        }
        let reach = if self.shown { height + BELOW } else { EDGE };
        if held || pointer.is_some_and(|[_, y]| y <= reach) {
            self.shown = true;
            self.until = self.until.max(now + LINGERS_S);
        } else if now >= self.until {
            self.shown = false;
        }
        self.shown
    }

    /// Whether the pointer has kept still for long enough to be in the way.
    pub fn pointer_rests(&self, now: f64) -> bool {
        self.pointer.is_some() && !self.shown && now - self.moved >= POINTER_S
    }

    /// In how many seconds something changes by itself.
    pub fn next_change(&self, now: f64) -> Option<f64> {
        let bar = (self.hides && self.shown).then_some(self.until - now);
        let pointer = self.pointer.map(|_| self.moved + POINTER_S - now);
        [bar, pointer].into_iter().flatten().filter(|left| *left > 0.0).reduce(f64::min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: f32 = 50.0;

    #[test]
    fn the_bar_comes_at_the_upper_edge_and_goes_again() {
        let mut reveal = Reveal::default();
        assert!(reveal.update(0.0, false, None, BAR, false), "in an ordinary window it is always there");
        assert!(reveal.update(1.0, true, Some([300.0, 300.0]), BAR, false), "it shows where it goes");
        assert!(reveal.update(2.5, true, Some([300.0, 300.0]), BAR, false));
        assert!(!reveal.update(2.7, true, Some([300.0, 300.0]), BAR, false));
        assert!(!reveal.update(3.0, true, Some([300.0, 40.0]), BAR, false), "where the bar would be, but not at the edge");
        assert!(reveal.update(4.0, true, Some([300.0, 2.0]), BAR, false));
        assert!(reveal.update(5.0, true, Some([300.0, 55.0]), BAR, false), "on it, and a little below");
        assert!(reveal.update(5.2, true, Some([300.0, 90.0]), BAR, false), "not at once");
        assert!(reveal.next_change(5.2).is_some_and(|left| (left - 0.2).abs() < 1e-6));
        assert!(!reveal.update(5.5, true, Some([300.0, 90.0]), BAR, false));
        assert!(reveal.update(6.0, true, Some([300.0, 500.0]), BAR, true), "its options are open");
        assert!(reveal.update(7.0, false, None, BAR, false));
    }

    #[test]
    fn the_pointer_rests_when_nobody_moves_it() {
        let mut reveal = Reveal::default();
        reveal.update(0.0, true, Some([10.0, 200.0]), BAR, false);
        reveal.update(2.1, true, Some([10.0, 200.0]), BAR, false);
        assert!(reveal.pointer_rests(2.1));
        reveal.update(2.2, true, Some([11.0, 200.0]), BAR, false);
        assert!(!reveal.pointer_rests(2.2));
        assert!(reveal.next_change(2.2).is_some_and(|left| (left - 2.0).abs() < 1e-6));
        reveal.update(9.0, true, None, BAR, false);
        assert!(!reveal.pointer_rests(12.0), "it isn't here");
    }
}
