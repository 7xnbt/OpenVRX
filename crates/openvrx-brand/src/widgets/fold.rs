//! The part of a card that is folded away: settings that are rarely needed.

use egui::{pos2, vec2, Align2, Context, CursorIcon, Id, Sense, Ui, WidgetInfo, WidgetType};

use super::spot;
use crate::elements::Element;
use crate::theme::{font, palette};
use crate::{icons, metrics, styled};

/// "More": what `add` draws stays out of sight until it is asked for, or until
/// a search leads to a line in it.  `key` names it among all folds; it is
/// closed again when the program starts.
pub fn more(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui)) {
    fold(ui, key, ["More", "Less"], add);
}

/// The same with other words for when it is closed and when it is open.
pub fn fold(ui: &mut Ui, key: &str, words: [&str; 2], add: impl FnOnce(&mut Ui)) {
    let id = named(key);
    let all = ui.data(|d| d.get_temp::<bool>(every())).unwrap_or(false);
    let mut open = all || ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if !open && spot::is_hidden(ui) {
        open = true;
        ui.data_mut(|d| d.insert_temp(id, true));
    }
    let s = styled::of(Element::SettingRow);
    let words = words[usize::from(open)];
    let galley = ui.fonts(|f| f.layout_no_wrap(words.to_owned(), font::regular(s.text_size(13.0)), egui::Color32::PLACEHOLDER));
    let sign = font::grown(18.0);
    let (rect, line) = ui.allocate_exact_size(vec2(galley.size().x + sign + 8.0, metrics::height(32.0)), Sense::click());
    let line = line.on_hover_cursor(CursorIcon::PointingHand);
    line.widget_info(|| WidgetInfo::selected(WidgetType::CollapsingHeader, ui.is_enabled(), open, words));
    let p = palette();
    let color = if line.hovered() || line.has_focus() { p.text_strong } else { p.text_dim };
    let at = pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    let caret = if open { icons::CARET_UP } else { icons::CARET_DOWN };
    ui.painter().text(pos2(rect.left() + galley.size().x + 4.0 + sign * 0.5, rect.center().y), Align2::CENTER_CENTER, caret, font::icon(font::grown(12.0)), color);
    ui.painter().galley_with_override_text_color(at, galley, color);
    if line.clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if open {
        add(ui);
    }
}

/// Open or close the fold with this `key`.
pub fn set_fold(ctx: &Context, key: &str, open: bool) {
    ctx.data_mut(|d| d.insert_temp(named(key), open));
}

fn named(key: &str) -> Id {
    Id::new(("openvrx-fold", key))
}

/// Open every fold from now on, for pictures and tests of whole pages.
pub fn open_folds(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(every(), true));
}

fn every() -> Id {
    Id::new("openvrx-folds-open")
}

#[cfg(test)]
mod tests {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    use super::*;
    use crate::widgets::{card_header, setting_row, spot::Search, spot::Spot};

    /// A page with two cards that have a fold each.  Returns the lines drawn.
    fn page(ctx: &Context, events: Vec<Event>, time: f64, spot: &mut Option<Spot>) -> Vec<&'static str> {
        let (mut drawn, mut next) = (Vec::new(), None);
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 500.0))), time: Some(time), events, ..RawInput::default() };
        let _ = ctx.run(input, |ctx| {
            drawn.clear();
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let mut cards = |ui: &mut Ui| {
                    for (card, seen, hidden) in [("First", "One", "Two"), ("Second", "Three", "Four")] {
                        more(ui, card, |_| {});
                        card_header(ui, "", card, None, |_| {});
                        setting_row(ui, seen, "", |_| drawn.push(seen));
                        more(ui, seen, |ui| setting_row(ui, hidden, "", |_| drawn.push(hidden)));
                    }
                };
                match *spot {
                    Some(wanted) => next = Some(wanted.show(ui, cards)),
                    None => cards(ui),
                }
            });
        });
        if let Some(Search::Going(going)) = next {
            *spot = Some(going);
        }
        drawn
    }

    fn context() -> Context {
        let ctx = Context::default();
        crate::theme::install_fonts(&ctx);
        ctx
    }

    #[test]
    fn it_is_closed_until_it_is_clicked() {
        let ctx = context();
        assert_eq!(page(&ctx, Vec::new(), 1.0, &mut None), ["One", "Three"]);
        // The first line of the page is a fold.
        let pos = pos2(10.0, 14.0);
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for (i, events) in [vec![Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]].into_iter().enumerate() {
            page(&ctx, events, 1.1 + i as f64 * 0.1, &mut None);
        }
        let first = named("First");
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(first)), Some(true));
    }

    #[test]
    fn a_search_opens_the_one_that_hides_the_line() {
        for (spot, expected) in [
            (Spot::row("Second", "Four"), vec!["One", "Three", "Four"]),
            (Spot::row("First", "One"), vec!["One", "Three"]),
            (Spot::card("Second"), vec!["One", "Three"]),
        ] {
            let ctx = context();
            let mut spot = Some(spot);
            let drawn: Vec<_> = (0..4).map(|i| page(&ctx, Vec::new(), 1.0 + f64::from(i) * 0.1, &mut spot)).collect();
            assert_eq!(drawn[3], expected);
            assert!(spot.is_some_and(|spot| spot.is_reached()));
        }
    }

    #[test]
    fn all_of_them_can_be_opened() {
        let ctx = context();
        open_folds(&ctx);
        assert_eq!(page(&ctx, Vec::new(), 1.0, &mut None), ["One", "Two", "Three", "Four"]);
    }
}
