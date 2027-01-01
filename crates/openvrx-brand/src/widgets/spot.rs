//! A place on a page that a search leads to: the page scrolls there, and the
//! place is marked for a moment.
//!
//! [`setting_row`](super::setting_row) and [`card_header`](super::card_header)
//! compare their titles with it while the page is drawn inside [`Spot::show`].

use egui::layers::ShapeIdx;
use egui::style::ScrollAnimation;
use egui::{vec2, Align, Id, Rect, Shape, Stroke, StrokeKind, Ui};

use crate::metrics;
use crate::motion;
use crate::theme::{palette, with_alpha};

/// How long the mark is seen, in seconds.
const MARKED: f64 = 1.8;
/// The page keeps scrolling to the place for this long: what is above it may
/// still change its height.
const SETTLES: f64 = 0.4;
/// How long the place may take to show up, in seconds and in frames.
const WAITS: f64 = 1.0;
const FRAMES: u32 = 4;

/// Where a search leads: a card, or a settings line on it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spot {
    /// The title of the card.  Empty: the line may be anywhere.
    card: &'static str,
    /// The title of the line; `None` for the card itself.
    row: Option<&'static str>,
    /// When it was looked for first, and how many frames ago.
    asked: Option<f64>,
    frames: u32,
    /// When it was drawn first.
    reached: Option<f64>,
    /// About the frame that is drawn now: the last title was the card's, and
    /// the place was drawn already.
    in_card: bool,
    drawn: bool,
    /// The card was there.
    card_seen: bool,
}

/// What came of a [`Spot`] in a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Search {
    /// Show the page with this one the next time, too.
    Going(Spot),
    /// It was shown long enough.
    Over,
    /// It isn't on the page.
    Missing,
}

impl Spot {
    /// A card.
    pub fn card(card: &'static str) -> Spot {
        Spot { card, ..Spot::default() }
    }

    /// A settings line of a card.  With an empty `card`, the first line of
    /// the page that is called so.
    pub fn row(card: &'static str, row: &'static str) -> Spot {
        Spot { row: Some(row), ..Spot::card(card) }
    }

    /// Whether it was drawn already.
    pub fn is_reached(&self) -> bool {
        self.reached.is_some()
    }

    /// Draw a page that it may be on.  A line that isn't there leads to its
    /// card.
    pub fn show(mut self, ui: &mut Ui, page: impl FnOnce(&mut Ui)) -> Search {
        let now = ui.input(|i| i.time);
        let asked = *self.asked.get_or_insert(now);
        self.frames += 1;
        (self.in_card, self.drawn) = (self.card.is_empty(), false);
        ui.data_mut(|d| d.insert_temp(key(), self));
        page(ui);
        let Some(mut spot) = ui.data_mut(|d| d.remove_temp::<Spot>(key())) else { return Search::Over };
        ui.ctx().request_repaint();
        match spot.reached {
            Some(reached) if now - reached > MARKED => Search::Over,
            None if spot.frames > FRAMES && now - asked > WAITS => {
                if spot.row.is_none() || !spot.card_seen {
                    return Search::Missing;
                }
                (spot.row, spot.asked, spot.frames) = (None, None, 0);
                Search::Going(spot)
            }
            _ => Search::Going(spot),
        }
    }
}

fn key() -> Id {
    Id::new("openvrx-spot")
}

/// A card's title is about to be drawn.  Returns where its mark goes, below
/// it, when it is the place somebody looks for.
pub(crate) fn before_card(ui: &Ui, title: &str) -> Option<ShapeIdx> {
    let mut spot = ui.data(|d| d.get_temp::<Spot>(key()))?;
    if !spot.card.is_empty() {
        spot.in_card = spot.card == title;
        spot.card_seen |= spot.in_card;
        ui.data_mut(|d| d.insert_temp(key(), spot));
    }
    (spot.row.is_none() && spot.in_card && !spot.drawn).then(|| ui.painter().add(Shape::Noop))
}

/// The same for a settings line.
pub(crate) fn before_row(ui: &Ui, title: &str) -> Option<ShapeIdx> {
    let spot = ui.data(|d| d.get_temp::<Spot>(key()))?;
    (spot.row == Some(title) && spot.in_card && !spot.drawn).then(|| ui.painter().add(Shape::Noop))
}

/// Whether the line somebody looks for belongs to this card and wasn't drawn
/// the last time, so that it must be in what is folded away.
pub(crate) fn is_hidden(ui: &Ui) -> bool {
    let spot = ui.data(|d| d.get_temp::<Spot>(key()));
    spot.is_some_and(|spot| spot.row.is_some() && spot.in_card && !spot.drawn && spot.reached.is_none() && spot.frames > 1)
}

/// Mark what was drawn since, and scroll to it.
pub(crate) fn mark(ui: &Ui, below: Option<ShapeIdx>, rect: Rect) {
    let Some((below, mut spot)) = below.zip(ui.data(|d| d.get_temp::<Spot>(key()))) else { return };
    let now = ui.input(|i| i.time);
    let since = now - *spot.reached.get_or_insert(now);
    spot.drawn = true;
    ui.data_mut(|d| d.insert_temp(key(), spot));
    if since <= SETTLES {
        // A card's title belongs to the top, with some of what is above it.
        let (area, align) = if spot.row.is_some() { (rect, Align::Center) } else { (rect.expand(24.0), Align::TOP) };
        let animation = if motion::reduce_motion() { ScrollAnimation::none() } else { ui.style().scroll_animation };
        ui.scroll_to_rect_animation(area, Some(align), animation);
    }
    // It stays for the first half and fades in the second.
    let left = ((MARKED - since) / (MARKED * 0.5)).clamp(0.0, 1.0) as f32;
    let strength = if motion::reduce_motion() { left.ceil() } else { left };
    let accent = palette().accent;
    let (area, corner) = (rect.expand2(vec2(8.0, 2.0)), metrics::corner(8));
    let line = Stroke::new(1.0, with_alpha(accent, 0.6 * strength));
    ui.painter().set(below, egui::epaint::RectShape::new(area, corner, with_alpha(accent, 0.22 * strength), line, StrokeKind::Inside));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{card_header, setting_row};

    /// A page of two cards that share a line's title, `frames` tenths of a
    /// second long.  Returns the last result and the heights that were marked.
    fn page(mut spot: Spot, frames: u32) -> (Search, Vec<f32>) {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let (mut last, mut marks) = (Search::Going(spot), Vec::new());
        for frame in 0..frames {
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 300.0)));
            let input = egui::RawInput { screen_rect, time: Some(1.0 + f64::from(frame) * 0.1), ..Default::default() };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    last = spot.show(ui, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for (card, rows) in [("First", 12), ("Second", 12)] {
                                card_header(ui, "", card, None, |_| {});
                                (0..rows).for_each(|i| setting_row(ui, &format!("Line {i}"), "", |_| {}));
                                setting_row(ui, "Size", "", |_| {});
                            }
                        });
                    });
                });
            });
            let line = |shape: &egui::Shape| matches!(shape, egui::Shape::Rect(r) if r.stroke.color.a() > 0 && r.fill.a() > 0);
            marks = output.shapes.iter().filter(|s| line(&s.shape)).map(|s| s.shape.visual_bounding_rect().center().y).collect();
            match last {
                Search::Going(next) => spot = next,
                _ => break,
            }
        }
        (last, marks)
    }

    #[test]
    fn a_line_far_down_is_scrolled_to_and_marked() {
        let (last, marks) = page(Spot::row("Second", "Size"), 12);
        assert!(matches!(last, Search::Going(spot) if spot.is_reached()), "{last:?}");
        assert!(matches!(marks[..], [y] if (0.0..300.0).contains(&y)), "one mark that can be seen: {marks:?}");
        // The other one of that name is on another card, and may be meant.
        let (_, other) = page(Spot::row("First", "Size"), 12);
        assert!(matches!(other[..], [y] if (0.0..300.0).contains(&y)), "{other:?}");
    }

    #[test]
    fn the_mark_is_gone_after_a_moment() {
        assert_eq!(page(Spot::row("Second", "Size"), 40).0, Search::Over);
    }

    #[test]
    fn a_line_that_isnt_there_leads_to_its_card() {
        let (last, marks) = page(Spot::row("Second", "Nobody"), 18);
        assert!(matches!(last, Search::Going(spot) if spot.is_reached()), "{last:?}");
        assert_eq!(marks.len(), 1);
    }

    #[test]
    fn what_isnt_on_the_page_is_given_up() {
        assert_eq!(page(Spot::row("Nobody", "Size"), 40).0, Search::Missing);
        assert_eq!(page(Spot::row("", "Nobody"), 40).0, Search::Missing);
        assert_eq!(page(Spot::card("Nobody"), 40).0, Search::Missing);
    }
}
