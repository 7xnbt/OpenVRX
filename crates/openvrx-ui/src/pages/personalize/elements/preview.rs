//! A live example of one element, drawn with its style as it is now.
//!
//! Elements of the settings are shown with the widgets themselves.  Those of
//! other windows and of the dashboard, which other code draws, are sketched
//! here with the same colors, corners and sizes.

use egui::epaint::Shadow;
use egui::{pos2, vec2, Align2, Color32, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui};
use openvrx_brand::elements::{Area, Element, Weight};
use openvrx_brand::look::{DashboardColors, Look};
use openvrx_brand::styled::{self, Styled};
use openvrx_brand::theme::{font, mix, palette, palette_of, with_alpha, Tone};
use openvrx_brand::widgets::{self, Btn};
use openvrx_brand::{icons, metrics};

/// Draw the example of `element` in the app's look; `colors` is what the
/// dashboard takes of it.
pub fn show(ui: &mut Ui, element: Element, look: &Look, colors: DashboardColors) {
    let p = palette();
    if element.info().area == Area::Dashboard {
        let own = look.in_headset(colors);
        dashboard_sketch(ui, element, &own);
        if own.elements.get(element) != look.elements.get(element) {
            let text = "The dashboard leaves out a color you picked here, because text couldn't be read with it.";
            ui.label(RichText::new(text).font(font::regular(12.5)).color(p.text_dim));
        }
        return;
    }
    Frame::new()
        .fill(p.bg0)
        .stroke(Stroke::new(1.0, p.stroke))
        .corner_radius(metrics::corner(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.push_id(("preview", element.info().key), |ui| example(ui, element));
        });
}

fn example(ui: &mut Ui, element: Element) {
    let p = palette();
    match element {
        Element::Background | Element::BodyText => {
            ui.label("Body text on the window's background.");
        }
        Element::Links => {
            ui.horizontal(|ui| {
                ui.label("Text with");
                // A link that leads nowhere: it is only shown.
                let _ = ui.link("a link");
                ui.label("in it.");
            });
        }
        Element::Selection | Element::Field => {
            let mut text = String::from("Select some of this text");
            ui.add(widgets::text_field(&mut text, "").desired_width(240.0));
            let mut choice = 1;
            egui::ComboBox::from_id_salt("preview-combo").selected_text("A list").show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, 1, "First");
                ui.selectable_value(&mut choice, 2, "Second");
            });
        }
        Element::Popups => {
            ui.label("Rest the pointer on the button for a hint.");
            ui.add(Btn::secondary("Hover here")).on_hover_text("A hint in the style of pop-ups.");
        }
        Element::Scrollbar => {
            egui::ScrollArea::vertical().max_height(70.0).auto_shrink([false, true]).show(ui, |ui| {
                for line in 1..=8 {
                    ui.label(format!("Line {line}"));
                }
            });
        }
        Element::Focus => {
            ui.label("Press Tab to move the focus here:");
            ui.add(Btn::secondary("A button"));
        }
        Element::Sidebar | Element::NavItem | Element::NavAdvanced => sidebar(ui),
        Element::PageTitle | Element::PageSubtitle => {
            let (title, sub) = (styled::of(Element::PageTitle), styled::of(Element::PageSubtitle));
            ui.label(RichText::new("Personalize").font(title.font(Weight::Semibold, 18.0)).color(title.text(p.text_strong)));
            if sub.shown() {
                ui.label(RichText::new("How OpenVRX looks").font(font::regular(sub.text_size(12.5))).color(sub.text(p.text_dim)));
            }
        }
        Element::PageChange => {
            let text = "Open another category in the sidebar to see it.";
            ui.label(RichText::new(text).color(p.text_dim));
        }
        Element::Card | Element::CardTitle | Element::CardSubtitle | Element::CardIcon | Element::SettingRow | Element::SettingDetail => {
            widgets::card(ui, |ui| {
                widgets::card_header(ui, icons::SWATCHES, "A card", Some("With a subtitle"), |_| {});
                let mut on = true;
                widgets::setting_row(ui, "A setting", "Its explanation", |ui| widgets::toggle(ui, &mut on));
            });
        }
        Element::Section => widgets::section(ui, "A section", "with a detail"),
        Element::Callout => widgets::callout(ui, icons::INFO, Tone::Info, "A note with something to know."),
        Element::EmptyState => widgets::empty_state(ui, icons::TRAY, "Nothing here", "What a list says while it is empty."),
        Element::ButtonPrimary | Element::ButtonSecondary | Element::ButtonGhost | Element::ButtonDanger => {
            ui.horizontal(|ui| {
                let button = match element {
                    Element::ButtonPrimary => Btn::primary("Main action"),
                    Element::ButtonGhost => Btn::ghost("Quiet"),
                    Element::ButtonDanger => Btn::danger("Delete"),
                    _ => Btn::secondary("Button"),
                };
                ui.add(button.icon(icons::STAR));
                let small = match element {
                    Element::ButtonPrimary => Btn::primary("Small"),
                    Element::ButtonGhost => Btn::ghost("Small"),
                    Element::ButtonDanger => Btn::danger("Small"),
                    _ => Btn::secondary("Small"),
                };
                ui.add(small.small());
            });
        }
        Element::Switch => {
            let mut on = true;
            widgets::toggle(ui, &mut on);
        }
        Element::Segmented => {
            let mut choice = 1;
            widgets::segmented(ui, "preview-segmented", &mut choice, &[(0, "Low"), (1, "Medium"), (2, "High")]);
        }
        Element::Chips => {
            let mut choice = 1;
            widgets::chips(ui, "preview-chips", &mut choice, &[(0, "Themes"), (1, "Colors"), (2, "Text and layout")]);
        }
        Element::Slider => {
            let mut value = 0.6_f32;
            ui.add(widgets::slider(&mut value, 0.0..=1.0).percent());
        }
        Element::Pill | Element::StatusDot => {
            ui.horizontal(|ui| {
                widgets::status_pill(ui, "Live", Tone::Ok, true);
                widgets::pill(ui, "Label", Tone::Info);
            });
        }
        Element::Meter => {
            widgets::meter(ui, 0.62, p.ok, vec2(200.0, 6.0));
        }
        Element::Chart => {
            let values: Vec<f32> = (0..40).map(|i| 6.0 + 3.0 * ((i as f32) * 0.4).sin()).collect();
            let series = [widgets::Series { values: &values, color: p.accent }];
            widgets::plot(ui, &series, (0.0, 12.0), vec2(ui.available_width().min(320.0), 90.0), " ms");
        }
        Element::Spinner => {
            widgets::spinner(ui, 24.0);
        }
        Element::StatusTitle | Element::StatusStart | Element::Splash => status_title(ui),
        Element::Menu | Element::MenuNote => menu(ui),
        Element::Toast => toast(ui),
        // Those of the dashboard are sketched in its own look.
        _ => {}
    }
}

/// A sidebar with three categories.
fn sidebar(ui: &mut Ui) {
    let p = palette();
    let bar = styled::of(Element::Sidebar);
    let width = bar.size(170.0).min(ui.available_width());
    Frame::new().fill(bar.fill(p.bg1)).corner_radius(metrics::corner(6)).show(ui, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        for (icon, label, selected) in [(icons::HOUSE, "General", false), (icons::PAINT_BRUSH, "Personalize", true), (icons::MONITOR, "Video", false)] {
            widgets::nav_item(ui, icon, label, selected, None);
        }
        if styled::of(Element::NavAdvanced).shown() {
            ui.add_space(6.0);
            ui.label(RichText::new("  Advanced settings").font(font::regular(13.0)).color(p.text_dim));
        }
    });
}

/// The status window's title row with its Start button.
fn status_title(ui: &mut Ui) {
    let p = palette();
    let (title, start) = (styled::of(Element::StatusTitle), styled::of(Element::StatusStart));
    ui.horizontal(|ui| {
        ui.label(RichText::new(icons::LIST).font(font::icon(16.0)).color(p.text));
        ui.label(RichText::new("OpenVRX").font(title.font(Weight::Semibold, 12.0)).color(p.text_strong));
        ui.add_space(20.0);
        let text = RichText::new("Start").font(start.font(Weight::Semibold, 12.0)).color(start.text(p.accent_ink));
        let size = vec2(64.0, font::grown(26.0));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, start.corner(8), start.fill(p.accent));
        let galley = ui.painter().layout_no_wrap(text.text().to_owned(), start.font(Weight::Semibold, 12.0), start.text(p.accent_ink));
        ui.painter().galley(rect.center() - galley.size() * 0.5, galley, start.text(p.accent_ink));
    });
    ui.label(RichText::new("The start-up animation plays when OpenVRX opens.").font(font::regular(12.0)).color(p.text_dim));
}

/// A menu with a greyed-out entry and its note.
fn menu(ui: &mut Ui) {
    let p = palette();
    let (menu, note) = (styled::of(Element::Menu), styled::of(Element::MenuNote));
    let size = menu.text_size(12.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(360.0), 96.0), Sense::hover());
    let painter = ui.painter_at(rect.expand(16.0));
    let box_rect = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(170.0, 3.0 * 27.0 + 2.0));
    let radius = menu.corner(8);
    let shadow = menu.shadow(Shadow { offset: [0, 5], blur: 14, spread: 0, color: p.shadow });
    if shadow.blur > 0 {
        painter.add(shadow.as_shape(box_rect, radius));
    }
    painter.rect(box_rect, radius, menu.fill(p.surface_top), Stroke::new(menu.border_width(1.0), menu.border(p.stroke_hi)), StrokeKind::Inside);
    for (i, (label, usable)) in [("Settings", true), ("Support", false), ("Exit", true)].into_iter().enumerate() {
        let row = Rect::from_min_size(box_rect.min + vec2(0.0, 1.0 + i as f32 * 27.0), vec2(box_rect.width(), 27.0));
        if i == 0 {
            painter.rect_filled(row.shrink2(vec2(4.0, 1.0)), metrics::corner(5), menu.accent(p.accent_soft));
        }
        let color = if usable { menu.text(p.text_strong) } else { p.text_faint };
        painter.text(pos2(row.left() + 28.0, row.center().y), Align2::LEFT_CENTER, label, font::regular(size), color);
    }
    let note_rect = Rect::from_min_size(pos2(box_rect.right() + 4.0, box_rect.top() + 27.0), vec2(150.0, 40.0));
    painter.rect(note_rect, radius, note.fill(menu.fill(p.surface_top)), Stroke::new(menu.border_width(1.0), menu.border(p.stroke_hi)), StrokeKind::Inside);
    let text = "Why it is greyed out";
    painter.text(note_rect.left_center() + vec2(9.0, 0.0), Align2::LEFT_CENTER, text, font::regular(note.text_size(12.0)), note.text(p.text));
}

/// A notification.
fn toast(ui: &mut Ui) {
    let p = palette();
    let s = styled::of(Element::Toast);
    let width = s.size(262.0).min(ui.available_width() - 16.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 60.0), Sense::hover());
    let painter = ui.painter_at(rect.expand(16.0));
    let radius = s.corner(12);
    let shadow = s.shadow(Shadow::NONE);
    if shadow.blur > 0 {
        painter.add(shadow.as_shape(rect, radius));
    }
    painter.rect(rect, radius, s.fill(p.surface_top), Stroke::new(s.border_width(1.0), s.border(p.stroke_hi)), StrokeKind::Inside);
    painter.text(rect.left_top() + vec2(21.0, 20.0), Align2::CENTER_CENTER, icons::CHECK_CIRCLE, font::icon(18.0), p.ok);
    let size = s.text_size(13.3);
    painter.text(rect.left_top() + vec2(38.0, 20.0), Align2::LEFT_CENTER, "Controller connected", font::semibold(size), s.text(p.text_strong));
    painter.text(rect.left_top() + vec2(38.0, 40.0), Align2::LEFT_CENTER, "Battery 80 %", font::regular(size * 12.0 / 13.3), p.text_dim);
}

/// A sketch of the dashboard's part in `look`, the one it has in the headset.
/// It is laid out 380 by 150 points and shrunk to fit narrower pages.
fn dashboard_sketch(ui: &mut Ui, element: Element, look: &Look) {
    let app = palette();
    let p = palette_of(look);
    let s = |e: Element| styled::in_look(e, look, &p);
    let around = 12.0;
    let k = ((ui.available_width() - 2.0 * around) / 380.0).clamp(0.1, 1.0);
    let (whole, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0 * k + 2.0 * around), Sense::hover());
    // In front of something neither light nor dark, which a dashboard of
    // either kind stands out from.
    ui.painter().rect_filled(whole, metrics::corner(10), mix(app.bg0, app.text_dim, 0.35));
    let area = Rect::from_center_size(whole.center(), vec2(380.0, 150.0) * k);
    let painter = ui.painter_at(area);
    let at = |x: f32, y: f32| area.min + vec2(x, y) * k;
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(at(x, y), vec2(w, h) * k);
    let line = |width: f32, color| Stroke::new(width * k, color);
    let text = |size: f32| font::regular(size * k);
    // Corners at half size, as the sketch is about half as large as the panels.
    let corner = |st: &Styled, points: u8| {
        let half = (f32::from(st.corner_points(points)) * 0.5 * k).round();
        egui::CornerRadius::same(half.clamp(0.0, 255.0) as u8)
    };

    // The panel with its status line.
    let panel = rect(10.0, 4.0, 360.0, 84.0);
    let ps = s(Element::DashPanel);
    painter.rect(panel, corner(&ps, 20), ps.fill(p.bg0), line(ps.border_width(1.5) * 0.5, ps.border(p.stroke)), StrokeKind::Inside);
    let header = s(Element::DashHeader);
    let size = header.text_size(19.0) * 0.45;
    painter.text(at(22.0, 16.0), Align2::LEFT_CENTER, "Library", text(size), header.text(p.text_strong));
    painter.text(at(190.0, 16.0), Align2::CENTER_CENTER, "12:00", text(size), header.text(p.text_strong));

    // A tile, a button and a switch on it.
    let tile = rect(22.0, 30.0, 70.0, 46.0);
    let ts = s(Element::DashTile);
    painter.rect(tile, corner(&ts, 12), p.surface_hi, line(ts.border_width(0.0) * 0.5, ts.border(p.stroke_hi)), StrokeKind::Inside);
    painter.text(at(57.0, 69.0), Align2::CENTER_CENTER, "Game", text(7.5), ts.text(p.text));
    let bs = s(Element::DashButton);
    let button = rect(104.0, 30.0, 70.0, 22.0);
    painter.rect_filled(button, corner(&bs, 12), bs.fill(p.surface_top));
    painter.text(button.center(), Align2::CENTER_CENTER, "Resume", font::semibold(8.0 * k), bs.text(p.text_strong));
    let control = s(Element::DashControl);
    let switch = rect(104.0, 60.0, 30.0, 14.0);
    painter.rect_filled(switch, egui::CornerRadius::same((7.0 * k) as u8), control.accent(p.accent));
    painter.circle_filled(at(127.0, 67.0), 5.0 * k, control.fill(p.accent_ink));

    // The keyboard and a notice.
    let kb = s(Element::DashKeyboard);
    painter.rect_filled(rect(186.0, 30.0, 96.0, 46.0), corner(&kb, 20), kb.fill(p.bg1));
    let key = s(Element::DashKey);
    for (i, letter) in ["Q", "W", "E"].into_iter().enumerate() {
        let cap = rect(192.0 + i as f32 * 30.0, 38.0, 26.0, 26.0);
        painter.rect_filled(cap, corner(&key, 9), key.fill(p.surface_top));
        painter.text(cap.center(), Align2::CENTER_CENTER, letter, text(key.text_size(20.0) * 0.5), key.text(p.text_strong));
    }
    let ns = s(Element::DashNotice);
    let notice = rect(292.0, 30.0, 66.0, 30.0);
    painter.rect(notice, corner(&ns, 18), ns.fill(p.surface_top), line(0.75, ns.border(p.stroke_hi)), StrokeKind::Inside);
    painter.text(notice.center(), Align2::CENTER_CENTER, "Battery low", text(7.5), ns.text(p.text));

    // The bar with its buttons, a menu above it, and the pointer.
    let bar_s = s(Element::DashBar);
    let bar = rect(40.0, 100.0, 300.0, 26.0);
    let pill = egui::CornerRadius::same((bar.height() / 2.0) as u8);
    let bar_corner = if bar_s.style.corner.is_some() { corner(&bar_s, 0) } else { pill };
    painter.rect(bar, bar_corner, bar_s.fill(p.bg0), line(bar_s.border_width(1.5) * 0.5, bar_s.border(p.stroke)), StrokeKind::Inside);
    let round = s(Element::DashBarButton);
    for i in 0..6 {
        let c = at(56.0 + i as f32 * 24.0, 113.0);
        painter.circle_filled(c, 9.0 * k, if i == 1 { round.accent(p.accent_soft) } else { round.fill(p.surface_top) });
        painter.circle_filled(c, 2.5 * k, round.text(p.text_strong));
    }
    if element == Element::DashPopover {
        let pop = s(Element::DashPopover);
        let menu = rect(270.0, 66.0, 64.0, 28.0);
        painter.rect(menu, corner(&pop, 20), pop.fill(p.bg0), line(pop.border_width(1.5) * 0.5, pop.border(p.stroke)), StrokeKind::Inside);
        painter.text(menu.center(), Align2::CENTER_CENTER, "Power", text(8.0), p.text);
    }
    // The stock beam and cursor are a pale light, as in the headset; a thin
    // edge keeps them visible on a light panel.
    let (beam, cursor) = (s(Element::DashBeam), s(Element::DashCursor));
    let (from, tip) = (at(4.0, 148.0), at(67.0, 53.0));
    let width = beam.size(2.0) * k;
    let beam_color = with_alpha(beam.accent(Color32::from_rgb(220, 243, 250)), beam.opacity());
    painter.line_segment([from, tip], Stroke::new(width + 1.5, with_alpha(p.text_dim, 0.6 * beam.opacity())));
    painter.line_segment([from, tip], Stroke::new(width, beam_color));
    painter.circle(tip, cursor.size(4.0) * k, cursor.accent(Color32::WHITE), Stroke::new(1.0, p.text_dim));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_element_can_be_shown() {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 4000.0)));
        // What is drawn isn't looked at, only that nothing fails.
        let _ = ctx.run(egui::RawInput { screen_rect, ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for element in Element::ALL {
                    show(ui, *element, &Look::default(), DashboardColors::Theme);
                }
            });
        });
    }

    /// The fills of all rectangles in an element's example.
    fn sketched(element: Element, look: &Look, colors: DashboardColors) -> Vec<Color32> {
        let ctx = egui::Context::default();
        openvrx_brand::theme::install_fonts(&ctx);
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, element, look, colors));
        });
        output.shapes.iter().filter_map(|shape| if let egui::Shape::Rect(rect) = &shape.shape { Some(rect.fill) } else { None }).collect()
    }

    #[test]
    fn the_dashboard_is_sketched_in_the_colors_it_has_in_the_headset() {
        let mut look = Look::default();
        for colors in DashboardColors::ALL {
            let p = palette_of(&look.in_headset(colors));
            let fills = sketched(Element::DashPanel, &look, colors);
            assert!(fills.contains(&p.bg0) && fills.contains(&p.surface_hi), "{colors:?}: {fills:?}");
        }
        // A color that is left out there isn't in the sketch either.
        look.elements.edit(Element::DashBar, |s| s.fill = Some(openvrx_brand::elements::Paint::fixed(openvrx_brand::color::Rgb(254, 254, 254))));
        let white = Color32::from_rgb(254, 254, 254);
        assert!(!sketched(Element::DashBar, &look, DashboardColors::Theme).contains(&white));
        assert!(sketched(Element::DashBar, &look, DashboardColors::Light).contains(&white));
    }
}
