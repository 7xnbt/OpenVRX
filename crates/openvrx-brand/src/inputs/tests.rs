//! Tests of the module above.

use egui::{pos2, vec2, Align, Event, Key, Layout, Modifiers, PointerButton, Pos2, Rect};

use super::{control_line, handle_height, segmented, setting_row, slider, toggle, CONTROL_COLUMN};
use crate::widgets::Btn;

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    ctx
}

/// One frame of an otherwise empty 600×200 window.
fn frame(ctx: &egui::Context, events: Vec<Event>, mut add: impl FnMut(&mut egui::Ui)) {
    let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 200.0)));
    let _ = ctx.run(egui::RawInput { screen_rect, events, ..Default::default() }, |ctx| {
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, &mut add);
    });
}

/// The frames of a mouse click at `pos`.
fn click(pos: Pos2) -> [Vec<Event>; 3] {
    let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    [vec![Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]]
}

/// A point at `t` of a control's width.
fn along(rect: Rect, t: f32) -> Pos2 {
    pos2(egui::lerp(rect.left()..=rect.right(), t), rect.center().y)
}

/// Where a slider's handle is with the value at `t` of the range.
fn handle(rect: Rect, t: f32) -> Pos2 {
    along(rect.shrink2(vec2(handle_height(&crate::styled::of(crate::elements::Element::Slider), true) * 0.5, 0.0)), t)
}

#[test]
fn several_controls_stay_on_the_line_of_their_setting() {
    let ctx = context();
    for _ in 0..2 {
        frame(&ctx, Vec::new(), |ui| {
            let top = ui.cursor().top();
            let button = setting_row(ui, "Title", "", |ui| {
                control_line(ui, |ui| {
                    ui.add(Btn::secondary("One"));
                    ui.add(Btn::secondary("Two")).rect
                })
            });
            assert!(button.top() >= top && button.bottom() < top + 60.0, "{button:?}");
            assert!(ui.cursor().top() < top + 80.0, "the row has no more height than its controls");
        });
    }
}

#[test]
fn sliders_have_the_width_they_are_given() {
    let ctx = context();
    for (mut value, decimals, suffix) in [(0.0f32, 0, "°"), (-12.5, 3, " m")] {
        frame(&ctx, Vec::new(), |ui| {
            ui.spacing_mut().slider_width = 150.0;
            let row = ui.max_rect();
            assert_eq!(ui.add(slider(&mut value, -20.0..=20.0).decimals(decimals).suffix(suffix)).rect.width(), 150.0);
            assert_eq!(ui.add(slider(&mut value, -20.0..=20.0).decimals(decimals).suffix(suffix).fill()).rect.width(), row.width());
            ui.with_layout(Layout::top_down_justified(Align::Max), |ui| {
                assert_eq!(ui.add(slider(&mut value, -20.0..=20.0)).rect.width(), row.width());
            });
        });
    }
}

#[test]
fn percentages_can_be_typed_the_way_they_are_shown() {
    for (typed, expected) in [("110", 1.1), ("95%", 0.95), ("105,0", 1.05), ("400", 1.3), ("abc", 1.0)] {
        let ctx = context();
        let mut scale = 1.0f32;
        let mut show = |events: Vec<Event>| {
            let mut out = (Rect::NOTHING, false);
            frame(&ctx, events, |ui| {
                let resp = ui.add(slider(&mut scale, 0.85..=1.3).percent().fill());
                out = (resp.rect, resp.lost_focus());
            });
            out
        };
        let (rect, _) = show(Vec::new());
        for events in click(handle(rect, 0.15 / 0.45)) {
            show(events);
        }
        show(Vec::new());
        show(vec![Event::Text(typed.into())]);
        let enter = Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let (_, finished) = show(vec![enter]);
        assert!(finished, "a page saves when the slider loses the focus");
        show(vec![Event::PointerGone]);
        assert!((scale - expected).abs() < 1e-4, "typed {typed}: {scale}");
    }
}

#[test]
fn pressing_the_track_moves_the_handle_there() {
    let ctx = context();
    let mut value = 0.0f32;
    let mut show = |events: Vec<Event>| {
        let mut out = (Rect::NOTHING, false);
        frame(&ctx, events, |ui| {
            let resp = ui.add(slider(&mut value, 0.0..=10.0).step_by(2.5).fill());
            out = (resp.rect, resp.changed());
        });
        (out, value)
    };
    let ((rect, _), _) = show(Vec::new());
    // Seven tenths along: 7.5 is the nearest step.
    let [moved, pressed, released] = click(handle(rect, 0.7));
    show(moved);
    assert_eq!(show(pressed).1, 7.5);
    assert_eq!(show(released), ((rect, false), 7.5));
}

#[test]
fn a_slider_leaves_shown_values_alone() {
    let ctx = context();
    let stored = 1.0f32 / 180.0 * 1000.0; // 5.5555… ms, shown as 5.6
    let mut value = stored;
    for _ in 0..3 {
        frame(&ctx, Vec::new(), |ui| {
            let changed = ui.add(slider(&mut value, 0.0..=40.0).decimals(1)).changed();
            assert!(!changed, "displaying a slider must not report an edit");
        });
    }
    assert_eq!(value, stored);
}

#[test]
fn a_switch_takes_the_half_that_is_clicked() {
    let ctx = context();
    let mut on = false;
    let mut show = |events: Vec<Event>| {
        let mut rect = Rect::NOTHING;
        frame(&ctx, events, |ui| rect = toggle(ui, &mut on).rect);
        (rect, on)
    };
    let (rect, _) = show(Vec::new());
    for (spot, expected) in [(along(rect, 0.75), true), (along(rect, 0.75), true), (along(rect, 0.25), false)] {
        for events in click(spot) {
            show(events);
        }
        assert_eq!(show(Vec::new()).1, expected);
    }
}

#[test]
fn a_long_explanation_stands_above_the_control_where_there_is_little_room() {
    let ctx = context();
    for (width, help, beside) in [
        (600.0, "In games too, while the dashboard is closed", true),
        (330.0, "In games too, while the dashboard is closed", false),
        (330.0, "In games too", true),
    ] {
        let mut row = (0.0, Rect::NOTHING);
        for _ in 0..3 {
            frame(&ctx, Vec::new(), |ui| {
                let page = Rect::from_min_size(ui.cursor().min, vec2(width, 200.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
                    row = (page.top(), setting_row(ui, "In view", help, |ui| toggle(ui, &mut false).rect));
                });
            });
        }
        // Beside the text it starts as high as that, below it lower.
        assert_eq!(row.1.top() - row.0 < 20.0, beside, "{width} {help}: {row:?}");
    }
}

#[test]
fn controls_stand_in_one_column() {
    let ctx = context();
    let (mut on, mut pick, mut level) = (false, 0, 0.5f32);
    let mut rects = Vec::new();
    for _ in 0..2 {
        rects.clear();
        frame(&ctx, Vec::new(), |ui| {
            rects.push(setting_row(ui, "Switch", "", |ui| toggle(ui, &mut on).rect));
            rects.push(setting_row(ui, "Choice", "Explained", |ui| segmented(ui, "pick", &mut pick, &[(0, "A"), (1, "B")]).rect));
            let many = [(0, "Everything"), (1, "Warnings"), (2, "Errors only")];
            rects.push(setting_row(ui, "Long choice", "", |ui| segmented(ui, "many", &mut pick, &many).rect));
            rects.push(setting_row(ui, "Slider", "", |ui| ui.add(slider(&mut level, 0.0..=1.0).percent()).rect));
            rects.push(setting_row(ui, "Button", "", |ui| ui.add(Btn::secondary("Do it")).rect));
        });
    }
    for r in &rects {
        assert_eq!((r.right(), r.width()), (600.0, CONTROL_COLUMN), "{rects:?}");
    }
}
