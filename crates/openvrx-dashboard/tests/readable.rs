//! Everything that is written on the dashboard can be read, in looks of all
//! kinds.  A program of its own, because the look is one for a whole process.

#![cfg(windows)]

use egui::{Color32, Pos2, Rect, Shape, Vec2};
use openvrx_brand::color::{contrast_ratio, Mode, Rgb, Swatches};
use openvrx_brand::look::{Appearance, DashboardColors, Look};
use openvrx_brand::theme::{palette, rgb};
use openvrx_dashboard::easel::Panel;
use openvrx_dashboard::state::{Action, DesktopView, LibraryOrder, Page, Popover, Section, State};
use openvrx_dashboard::{sample, ui};
use openvrx_ipc::headset_tracker::sample::headset_tracker;

type Draw = fn(&egui::Context, &State, &mut Vec<Action>);
/// A panel with something to see: its name, and what sets it up.
type View = (&'static str, Draw, Panel, fn(&mut State));

/// The look is one for the whole process: only one test at a time.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Every shape in the order it is painted.
fn flatten(shape: &Shape, all: &mut Vec<Shape>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| flatten(s, all)),
        shape => all.push(shape.clone()),
    }
}

fn over(back: Color32, color: Color32) -> Color32 {
    let rest = 1.0 - f32::from(color.a()) / 255.0;
    let part = |c: u8, b: u8| (f32::from(c) + f32::from(b) * rest).min(255.0) as u8;
    Color32::from_rgb(part(color.r(), back.r()), part(color.g(), back.g()), part(color.b(), back.b()))
}

/// Something to draw on in a look, which is that of the process from now on.
fn paper(look: &Look) -> egui::Context {
    let ctx = egui::Context::default();
    ui::prepare(&ctx, &Appearance { look: look.clone(), reduce_motion: true, ..Appearance::default() }, true);
    ctx
}

/// Something that is written.
#[derive(Debug)]
struct Written {
    words: String,
    color: Color32,
    /// To what is behind it.
    contrast: f32,
    /// It didn't fit.
    is_cut: bool,
}

/// All text, except for what stands on a picture.
fn written(ctx: &egui::Context, draw: Draw, size: Vec2, state: &State) -> Vec<Written> {
    let mut shapes = Vec::new();
    for pass in 0..4 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(f64::from(pass)), ..Default::default() };
        let output = ctx.run(input, |ctx| draw(ctx, state, &mut Vec::new()));
        shapes.clear();
        output.shapes.iter().for_each(|s| flatten(&s.shape, &mut shapes));
    }
    let mut found = Vec::new();
    for (index, shape) in shapes.iter().enumerate() {
        let Shape::Text(text) = shape else { continue };
        let words = text.galley.text();
        // Icons are larger and have less to tell.
        if !words.chars().any(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let at = text.pos + text.galley.size() / 2.0;
        let mut back = Some(palette().bg0);
        for behind in &shapes[..index] {
            match behind {
                Shape::Rect(rect) if rect.rect.contains(at) => {
                    let is_picture = rect.brush.is_some();
                    back = if is_picture { None } else if rect.fill.a() == 255 { Some(rect.fill) } else { back.map(|b| over(b, rect.fill)) };
                }
                Shape::Mesh(mesh) if mesh.calc_bounds().contains(at) => back = None,
                _ => {}
            }
        }
        let Some(back) = back else { continue };
        let color = text.override_text_color.unwrap_or_else(|| {
            let color = text.galley.job.sections[0].format.color;
            if color == Color32::PLACEHOLDER { text.fallback_color } else { color }
        });
        let contrast = contrast_ratio(rgb(over(back, color)), rgb(back));
        found.push(Written { words: words.to_owned(), color, contrast, is_cut: text.galley.elided });
    }
    found
}

fn looks() -> Vec<(&'static str, Look)> {
    let own = |mode, [sage, ice, sky, slate]: [u32; 4]| Look {
        mode,
        swatches: Swatches { sage: Rgb::hex(sage), ice: Rgb::hex(ice), sky: Rgb::hex(sky), slate: Rgb::hex(slate), ..Swatches::COASTAL },
        ..Look::default()
    };
    let sand = own(Mode::Light, [0xE4DFD7, 0xFAF9F6, 0xDCC19A, 0x80613B]);
    vec![
        ("stock", Look::default().in_headset(DashboardColors::Theme)),
        ("stock, light", Look::default().in_headset(DashboardColors::Light)),
        ("sand", sand.in_headset(DashboardColors::Theme)),
        ("sand, dark", sand.in_headset(DashboardColors::Dark)),
        ("ember", own(Mode::Dark, [0xD5CDC8, 0xFAF6F3, 0xEFA37A, 0x6E6560]).in_headset(DashboardColors::Theme)),
    ]
}

#[test]
fn small_text_in_the_colors_of_states_can_be_read() {
    let _turn = turn();
    for (name, look) in looks() {
        let ctx = paper(&look);
        let mut state = sample::state(&ctx);
        state.config.dashboard.layout.shelf = false;
        // One in the first row has a problem with few words.
        state.applications.iter_mut().flatten().nth(1).unwrap().problem = Some("Something is missing".into());
        state.popover = Some(Popover::Menu);
        let library = written(&ctx, ui::panel, Panel::Main.size(), &state);
        let menu = written(&ctx, ui::popover, Panel::Popover.size(), &state);
        for (words, all) in [("Running", &library), ("Something is missing", &library), ("Close OpenVRX", &menu)] {
            let Written { contrast, .. } = all.iter().find(|text| text.words == words).unwrap_or_else(|| panic!("{words} isn't in {all:?}"));
            assert!(*contrast >= 4.4, "{words} in {name}: {contrast:.2}");
        }
    }
}

#[test]
fn everything_that_is_written_can_be_read() {
    let views: [View; 14] = [
        ("library", ui::panel, Panel::Main, |_| {}),
        ("what runs", ui::panel, Panel::Main, |s| s.page = Page::Playing),
        ("a favorite", ui::panel, Panel::Main, |s| (s.favorites, s.order) = (vec!["sample.app.2".into()], LibraryOrder::Favorites)),
        ("room", ui::panel, Panel::Main, |s| s.page = Page::Room),
        ("settings", ui::panel, Panel::Main, |s| s.page = Page::Settings(Section::Dashboard)),
        ("customize", ui::panel, Panel::Main, |s| s.page = Page::Settings(Section::Customize)),
        ("devices", ui::panel, Panel::Main, |s| s.page = Page::Settings(Section::Devices)),
        ("headset tracker", ui::panel, Panel::Main, |s| (s.advanced, s.page) = (true, Page::Settings(Section::Tracking))),
        ("a calibration", ui::panel, Panel::Main, |s| {
            s.page = Page::Settings(Section::Tracking);
            s.headset_tracker = Some(Ok(headset_tracker("calibrating")));
        }),
        ("bar", ui::bar, Panel::Bar, |_| {}),
        ("quick settings", ui::popover, Panel::Popover, |s| s.popover = Some(Popover::Quick)),
        ("message", ui::notice, Panel::Notice, |s| s.notice = Some(sample::notice())),
        // The last ones: what they change of the sample stays.
        ("what closes", ui::panel, Panel::Main, |s| sample::closing(s, true, true)),
        ("whether to end it", ui::panel, Panel::Main, |s| {
            sample::closing(s, true, true);
            s.ending = Some(s.closing[0].pid);
        }),
    ];
    let _turn = turn();
    let mut problems = Vec::new();
    for (name, look) in looks() {
        let ctx = paper(&look);
        let mut state = sample::state(&ctx);
        for (view, draw, panel, set) in views {
            (state.page, state.popover, state.notice, state.order) = (Page::Library, None, None, LibraryOrder::Recent);
            set(&mut state);
            let all = written(&ctx, draw, panel.size(), &state);
            assert!(!all.is_empty(), "{view} is empty");
            for Written { words, color, contrast, is_cut } in all {
                // The words of the settings are OpenVRX's own.
                if is_cut && ["settings", "customize", "a calibration", "whether to end it"].contains(&view) {
                    problems.push(format!("{words:?} in {view}, {name}: doesn't fit"));
                }
                // What can't be used now is faint on purpose, such as the way
                // back from the first page.  3.9 is what the stock look's
                // light accent has with its text, a decision of its own.
                let is_off = color == palette().text_faint || words == "Back";
                if !is_off && contrast < 3.85 {
                    problems.push(format!("{words:?} in {view}, {name}: {contrast:.2}"));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn why_there_is_no_picture_of_the_desktop_is_told_wherever_that_is() {
    // The longest reason there is.
    let reason = "Windows shows a page that can't be captured, such as the lock screen or a question of the administrator.";
    let _turn = turn();
    let ctx = paper(&Look::default());
    let mut state = sample::state(&ctx);
    state.page = Page::Desktop;
    state.desktop.problem = Some(reason.into());
    for view in [DesktopView::Theater, DesktopView::Detached, DesktopView::LeftHand, DesktopView::RightHand] {
        state.desktop.view = view;
        let all = written(&ctx, ui::panel, Panel::Main.size(), &state);
        // With the buttons that put it somewhere else.
        for words in ["The desktop can't be shown", reason, "Back to the dashboard", "Theater"] {
            assert!(all.iter().any(|text| text.words == words && !text.is_cut), "{words} with {view:?}: {all:#?}");
        }
    }
    // Without the controller it is on, that is what is missing.
    state.devices.clear();
    let all = written(&ctx, ui::panel, Panel::Main.size(), &state);
    assert!(all.iter().any(|text| text.words == "The desktop is on a controller that isn't there") && all.iter().all(|text| text.words != reason));
}
