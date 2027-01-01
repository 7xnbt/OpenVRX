//! Saves pictures of every page with made-up data, and one of the whole
//! dashboard as the user sees it:
//!
//! ```text
//! cargo run -p openvrx-dashboard --example pictures -- <folder> [part of a name, or =name]
//! ```
//!
//! With `OVX_README_ART` naming a folder of covers they show the library of the
//! README's pictures instead, see `pictures/readme.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2};
use glam::{Quat, Vec2, Vec3};
use openvrx_brand::color::{Mode, Rgb, Swatches};
use openvrx_brand::look::{Appearance, Corners, DashboardColors, Look};
use openvrx_brand::own_icon::{IconPlace, OwnIcon, OwnIcons, Shape};
use openvrx_config::{Covers, DashboardLayout, RailButton, RailSide, TileSize};
use openvrx_dashboard::desktop::keymap::Purpose;
use openvrx_dashboard::easel::{Easel, Panel};
use openvrx_dashboard::geometry::{Ray, Surface};
use openvrx_dashboard::gpu::{Adapter, Canvas, Gpu};
use openvrx_dashboard::placement::{Arrangement, Stand, PANEL};
use openvrx_dashboard::sample;
use openvrx_dashboard::screen::{on_hand, strip_on_hand, Screen, STRIP, STRIP_USED};
use openvrx_dashboard::stage::{corner_pixels, CORNER};
use openvrx_dashboard::state::{DesktopView, Floor, IpdView, LibraryOrder, Page, Popover, Section, State, Typing};
use openvrx_ipc::headset_tracker::sample::headset_tracker;
use openvrx_ipc::shared::Placement;
use openvrx_room_setup::{CalibrationQuality, HeadsetTracking, Lying, Method, SetupPlace, SpaceKind, Stage, Wizard};

#[path = "pictures/readme.rs"]
mod readme;

type Failed = Box<dyn std::error::Error>;

/// One picture: its name, its panel, and what is different from the sample.
struct Shot {
    name: &'static str,
    panel: Panel,
    set: fn(&mut State),
    /// What the pointer is on, and whether it is pressed.
    pointer: Option<(&'static str, bool)>,
    /// How far the page is scrolled down, in points.
    scroll: f32,
    /// What is clicked before, such as the folds to open.
    open: &'static [&'static str],
}

const fn shot(name: &'static str, panel: Panel, set: fn(&mut State)) -> Shot {
    Shot { name, panel, set, pointer: None, scroll: 0.0, open: &[] }
}

const fn pointed(name: &'static str, panel: Panel, set: fn(&mut State), on: &'static str) -> Shot {
    Shot { name, panel, set, pointer: Some((on, false)), scroll: 0.0, open: &[] }
}

/// A part of the settings, scrolled down by `scroll` points.
const fn down(name: &'static str, set: fn(&mut State), scroll: f32) -> Shot {
    Shot { name, panel: Panel::Main, set, pointer: None, scroll, open: &[] }
}

/// The same with folds that are open.
const fn unfolded(name: &'static str, set: fn(&mut State), open: &'static [&'static str], scroll: f32) -> Shot {
    Shot { name, panel: Panel::Main, set, pointer: None, scroll, open }
}

fn section(state: &mut State, section: Section) {
    state.page = Page::Settings(section);
}

/// The headset has a camera that can be shown.
fn with_camera(state: &mut State) {
    state.camera = Some(openvrx_ipc::protocol::CameraStatus { present: true, allowed: true, ..Default::default() });
}

/// The tracking section, there only with the advanced settings.
fn advanced_tracking(state: &mut State) {
    state.advanced = true;
    section(state, Section::Tracking);
}

/// The same with a filter for all devices, and one of its own for a
/// controller.
fn filtered(state: &mut State) {
    use openvrx_tracking::filters::{FilterConfig, FilterKind, FilterPreset, FilterSettings};
    advanced_tracking(state);
    let mut filters = FilterConfig::all(FilterSettings::of(FilterPreset::Balanced));
    let left = &state.devices.iter().find(|device| device.role == openvrx_dashboard::state::Role::Left).expect("the sample has one").serial;
    filters.set_device(left, "Left controller", FilterKind::Controllers, FilterSettings::of(FilterPreset::Strong));
    state.config.tracking.filters = filters;
}

/// The settings of the headset tracker in one of the sample's states.
fn tracker(state: &mut State, name: &str) {
    advanced_tracking(state);
    state.headset_tracker = Some(Ok(headset_tracker(name)));
}

/// The boundary with everything that can be set about it.
fn advanced_boundary(state: &mut State) {
    state.advanced = true;
    state.config.boundary.style = openvrx_config::BoundaryStyle::Hexagons;
    section(state, Section::Boundary);
}

fn text(state: &mut State, description: &str, text: &str, password: bool) {
    state.keyboard = Some(Typing {
        purpose: Purpose::Text { multiline: false, done: true },
        description: description.into(),
        text: text.into(),
        password,
        most: 64,
        search: false,
    });
}

/// The layout, to change it.
fn layout(state: &mut State) -> &mut DashboardLayout {
    &mut state.config.dashboard.layout
}

const SHOTS: &[Shot] = &[
    down("video-smoothing", |state| {
        section(state, Section::Video);
        state.config.compositor.set_smoothing(openvrx_config::MotionSmoothing::WhenLate);
    }, 300.0),
    pointed("library", Panel::Main, |_| {}, "app:sample.app.2"),
    pointed("library-star", Panel::Main, |s| s.favorites = vec!["sample.app.1".into(), "sample.app.7".into()], "star:app:sample.app.3"),
    shot("library-favorites", Panel::Main, |s| {
        s.favorites = ["sample.app.3", "sample.app.7", "sample.app.2", "sample.app.5", "sample.app.9"].map(Into::into).into();
        s.order = LibraryOrder::Favorites;
    }),
    shot("library-closing", Panel::Main, |s| {
        sample::closing(s, true, false);
        s.page = Page::Library;
    }),
    shot("library-starting", Panel::Main, sample::starting),
    shot("library-empty", Panel::Main, |s| s.applications = Some(Vec::new())),
    shot("library-problem", Panel::Main, |s| {
        s.applications = None;
        s.library_problem = Some("this runtime does not look for applications".into());
    }),
    shot("library-failed", Panel::Main, |s| s.problem = Some(sample::PROBLEM.into())),
    pointed("playing", Panel::Main, |s| s.page = Page::Playing, "resume"),
    shot("closing", Panel::Main, |s| sample::closing(s, true, false)),
    pointed("closing-can-end", Panel::Main, |s| sample::closing(s, true, true), "end"),
    shot("closing-on-the-pc", Panel::Main, |s| sample::closing(s, false, true)),
    pointed(
        "closing-sure",
        Panel::Main,
        |s| {
            sample::closing(s, true, true);
            s.ending = Some(s.closing[0].pid);
        },
        "keep-waiting",
    ),
    shot("bar-closing", Panel::Bar, |s| sample::closing(s, true, false)),
    shot("playing-limited", Panel::Main, |s| {
        s.page = Page::Playing;
        let profile = s.config.applications.entry("sample.app.1".into()).or_default();
        (profile.render_scale, profile.frame_rate_cap) = (Some(1.35), Some(45.0));
    }),
    unfolded("playing-more", |s| s.page = Page::Playing, &["fold:playing"], 1000.0),
    shot("playing-limited-for-all", Panel::Main, |s| {
        s.page = Page::Playing;
        // From a settings file: between two steps.
        s.config.compositor.frame_rate_cap = 53.0;
    }),
    shot("settings-video-limited", Panel::Main, |s| {
        section(s, Section::Video);
        s.config.compositor.frame_rate_cap = 53.0;
    }),
    shot("playing-nothing", Panel::Main, |s| {
        s.page = Page::Playing;
        s.sessions.clear();
    }),
    shot("desktop-waiting", Panel::Main, |s| s.page = Page::Desktop),
    shot("desktop-problem", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.problem = Some("Another program shows a protected picture on this monitor.".into());
    }),
    shot("desktop-no-monitor", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.monitors.clear();
    }),
    shot("desktop-theater", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::Theater;
    }),
    shot("desktop-detached", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::Detached;
    }),
    shot("desktop-detached-problem", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::Detached;
        s.desktop.problem = Some("Windows shows a page that can't be captured, such as the lock screen or a question of the administrator.".into());
    }),
    shot("desktop-left-hand", Panel::Main, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::LeftHand;
    }),
    shot("other-empty", Panel::Main, |s| s.page = Page::Other(102)),
    shot("room", Panel::Main, |s| s.page = Page::Room),
    down("room-lower", |s| s.page = Page::Room, 400.0),
    shot("room-measuring", Panel::Main, |s| {
        s.page = Page::Room;
        s.room.floor = Floor::Measuring(0.4);
    }),
    shot("room-unsure", Panel::Main, |s| {
        s.page = Page::Room;
        s.room.floor = Floor::Unsure(on_a_desk());
    }),
    shot("room-spot", Panel::Main, |s| {
        s.page = Page::Room;
        s.room.setup.as_mut().unwrap().make_stationary(Vec3::new(-0.3, 0.0, 0.2), 0.5, 1.0, 0.0, CalibrationQuality::Good);
    }),
    shot("setup-elsewhere", Panel::Main, |s| {
        set_up(s, Stage::Welcome, |_| {});
        s.room.elsewhere = Some(SetupPlace::Pc);
    }),
    shot("setup-1-welcome", Panel::Main, |s| set_up(s, Stage::Welcome, |_| {})),
    shot("setup-1-missing", Panel::Main, |s| {
        set_up(s, Stage::Welcome, |_| {});
        (s.room.seen.head, s.room.seen.controllers, s.room.seen.controllers_on) = (None, 0, 0);
        s.room.hands.clear();
    }),
    shot("setup-1-itself", Panel::Main, |s| {
        set_up(s, Stage::Welcome, |_| {});
        s.room.seen.tracking = HeadsetTracking::Itself;
    }),
    pointed("setup-2-space", Panel::Main, |s| set_up(s, Stage::Space, |_| {}), "kind-room"),
    shot("setup-2-chosen", Panel::Main, |s| set_up(s, Stage::Space, |w| w.choose(SpaceKind::Stationary))),
    shot("setup-3-floor", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.floor = Floor::Measuring(0.55);
        s.room.heights = vec![0.0, 0.98];
    }),
    shot("setup-3-headset", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.floor = Floor::LayDown(11);
        s.room.seen.controllers = 0;
        s.room.heights.clear();
    }),
    shot("setup-3-headset-unsure", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        let question = "The headset lay only 0.85 m (2.8 ft) below where you wore it. Was it on the floor, and not on a table?";
        s.room.floor = Floor::UnsureHeadset(0.7, question.into());
        s.room.heights.clear();
    }),
    shot("setup-3-unsure", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.floor = Floor::Unsure(on_a_desk());
        s.room.heights = vec![0.75, 0.98];
    }),
    shot("setup-3-failed", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.setup.as_mut().unwrap().floor_height = Some(0.0);
        s.room.wizard = Some(at(s, Stage::Floor));
        s.room.floor = Floor::Failed(openvrx_room_setup::FloorFlaw::TooHigh(0.6).advice());
    }),
    shot("setup-3-poor", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.floor = Floor::Failed(openvrx_room_setup::FloorFlaw::PoorlyTracked.advice());
    }),
    shot("setup-3-guess", Panel::Main, |s| {
        set_up(s, Stage::Floor, |_| {});
        s.room.floor = Floor::Unsure(Lying { place: Vec3::ZERO, below_head: Some(1.6), unsure: 0.016, ..on_a_desk() });
        s.room.heights = vec![0.0, 0.98];
    }),
    shot("setup-3-found", Panel::Main, |s| {
        set_up(s, Stage::Floor, |w| w.set_floor(0.0, CalibrationQuality::Good));
        s.room.heights = vec![0.0, 0.98];
    }),
    shot("setup-4-begin", Panel::Main, |s| {
        set_up(s, Stage::Area, |_| {});
        with_camera(s);
    }),
    shot("setup-4-drawing", Panel::Main, |s| set_up(s, Stage::Area, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2), (0.6, -1.3)]))),
    shot("setup-4-crossed", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| draw(w, &[(1.6, 0.4), (-1.0, 0.4), (-1.0, 1.6), (0.4, 1.6), (0.4, -1.0)]));
    }),
    shot("setup-4-small", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| draw(w, &[(0.4, 1.4), (1.6, 1.4), (1.6, 1.9), (0.4, 1.9), (0.4, 1.42)]));
        with_camera(s);
    }),
    shot("setup-4-corners", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| mark(w, &[(-1.7, -1.2), (1.5, -1.3)]));
        s.room.pointed = Some(Vec2::new(1.4, 1.1));
    }),
    shot("setup-4-size", Panel::Main, |s| set_up(s, Stage::Area, |w| w.use_method(Method::Size))),
    shot("setup-4-spot", Panel::Main, |s| set_up(s, Stage::Area, |w| w.choose(SpaceKind::Stationary))),
    shot("setup-4-spot-fixed", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| {
            w.choose(SpaceKind::Stationary);
            w.fix();
        });
    }),
    shot("setup-4-size-fixed", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| {
            w.use_method(Method::Size);
            w.fix();
        });
    }),
    shot("setup-4-again", Panel::Main, |s| {
        s.page = Page::Room;
        let room = s.room.setup.as_ref().expect("the sample has a room");
        s.room.wizard = Some(Wizard::edge_again(room));
    }),
    shot("setup-4-lost", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2)]));
        (s.room.seen.head, s.room.seen.controllers) = (None, 0);
        s.room.hands.clear();
    }),
    shot("setup-5-check", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| draw(w, &[(1.6, 1.4), (-1.7, 1.3), (-1.8, -1.2), (0.6, -1.3), (0.6, 0.1), (1.6, 0.1), (1.6, 1.35)]));
        go_on(s);
    }),
    shot("setup-5-small", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| {
            w.use_method(Method::Size);
            w.set_size(Vec2::new(1.8, 1.2));
        });
        go_on(s);
    }),
    shot("setup-5-spot", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| w.choose(SpaceKind::Stationary));
        go_on(s);
    }),
    shot("setup-6-done", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| w.choose(SpaceKind::Stationary));
        go_on(s);
        let saved = s.room.setup.clone().unwrap_or_default();
        s.room.setup = s.room.wizard.as_mut().and_then(|wizard| wizard.finish(&saved));
    }),
    shot("setup-6-done-off", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| w.choose(SpaceKind::Stationary));
        go_on(s);
        let saved = s.room.setup.clone().unwrap_or_default();
        s.room.setup = s.room.wizard.as_mut().and_then(|wizard| wizard.finish(&saved));
        s.config.boundary.enabled = false;
    }),
    shot("setup-6-done-never", Panel::Main, |s| {
        set_up(s, Stage::Area, |w| w.choose(SpaceKind::Stationary));
        go_on(s);
        let saved = s.room.setup.clone().unwrap_or_default();
        s.room.setup = s.room.wizard.as_mut().and_then(|wizard| wizard.finish(&saved));
        (s.config.boundary.headset, s.config.boundary.controllers) = (false, false);
    }),
    pointed("settings-video", Panel::Main, |s| section(s, Section::Video), "section:3"),
    unfolded("settings-video-more", |s| section(s, Section::Video), &["fold:video"], 1000.0),
    down("settings-video-everything", |s| {
        section(s, Section::Video);
        s.config.ipd.manual = true;
        s.config.compositor.set_smoothing(openvrx_config::MotionSmoothing::HalfRate);
        s.config.applications.entry("sample.app.1".into()).or_default().frame_rate_cap = Some(45.0);
    }, 1000.0),
    down("settings-output-monitor", |s| {
        section(s, Section::Video);
        s.config.output = openvrx_config::OutputChoice::Monitor("2".into());
    }, 1000.0),
    unfolded("settings-video-color", |s| {
        section(s, Section::Video);
        s.config.compositor.color = openvrx_config::ColorLook::Warm.config();
    }, &["fold:color"], 400.0),
    shot("settings-dashboard", Panel::Main, |s| section(s, Section::Dashboard)),
    down("settings-dashboard-lower", |s| section(s, Section::Dashboard), 1000.0),
    unfolded("settings-dashboard-pointer", |s| section(s, Section::Dashboard), &["fold:pointer"], 520.0),
    unfolded("settings-dashboard-desktop", |s| section(s, Section::Dashboard), &["fold:detached", "fold:hand"], 1000.0),
    shot("settings-customize", Panel::Main, |s| section(s, Section::Customize)),
    down("settings-customize-end", |s| section(s, Section::Customize), 1000.0),
    unfolded("settings-customize-rail", |s| section(s, Section::Customize), &["fold:rail"], 100.0),
    unfolded("settings-customize-bar", |s| section(s, Section::Customize), &["fold:bar"], 160.0),
    shot("settings-surroundings", Panel::Main, |s| section(s, Section::Surroundings)),
    down("settings-surroundings-scaled", |s| {
        s.config.environment.dome.enabled = true;
        section(s, Section::Surroundings);
    }, 1000.0),
    down("settings-surroundings-scaled-no-floor", |s| {
        s.config.environment.dome = openvrx_config::DomeConfig { enabled: true, size: 24.0, ..Default::default() };
        s.room.setup = Some(Default::default());
        section(s, Section::Surroundings);
    }, 1000.0),
    unfolded("settings-surroundings-colors", |s| {
        s.config.environment.background = String::new();
        section(s, Section::Surroundings);
    }, &["fold:surroundings-colors"], 1000.0),
    shot("settings-surroundings-off", Panel::Main, |s| {
        s.config.environment.enabled = false;
        section(s, Section::Surroundings);
    }),
    shot("settings-boundary", Panel::Main, |s| section(s, Section::Boundary)),
    down("settings-boundary-lower", |s| section(s, Section::Boundary), 440.0),
    down("settings-boundary-end", |s| section(s, Section::Boundary), 1500.0),
    unfolded("settings-boundary-walls", |s| section(s, Section::Boundary), &["fold:walls"], 300.0),
    unfolded("settings-boundary-appears", |s| section(s, Section::Boundary), &["fold:boundary-appears"], 440.0),
    unfolded("settings-boundary-floor", |s| section(s, Section::Boundary), &["fold:boundary-floor", "fold:boundary-markers"], 740.0),
    unfolded("settings-boundary-advanced", advanced_boundary, &["fold:walls"], 420.0),
    shot("settings-boundary-floor-only", Panel::Main, |s| {
        section(s, Section::Boundary);
        s.config.boundary.style = openvrx_config::BoundaryStyle::Floor;
    }),
    shot("settings-boundary-never", Panel::Main, |s| {
        section(s, Section::Boundary);
        (s.config.boundary.headset, s.config.boundary.controllers, s.config.boundary.floor_outline) = (false, false, true);
    }),
    shot("settings-devices", Panel::Main, |s| section(s, Section::Devices)),
    shot("settings-devices-tabs", Panel::Main, |s| {
        s.advanced = true;
        section(s, Section::Devices);
    }),
    shot("settings-devices-none", Panel::Main, |s| {
        section(s, Section::Devices);
        s.devices.clear();
    }),
    down("settings-devices-lower", |s| section(s, Section::Devices), 1000.0),
    unfolded("settings-devices-power", |s| {
        section(s, Section::Devices);
        (s.config.power.idle_off_minutes, s.config.power.headset_idle_seconds) = (5.0, 90.0);
    }, &["fold:power"], 480.0),
    unfolded("settings-devices-models", |s| section(s, Section::Devices), &["fold:models"], 1500.0),
    shot("settings-sound", Panel::Main, |s| section(s, Section::Sound)),
    down("settings-sound-end", |s| section(s, Section::Sound), 1000.0),
    unfolded("settings-sound-devices", |s| {
        section(s, Section::Sound);
        s.config.audio.mirror_to_desktop = true;
    }, &["fold:audio-output"], 280.0),
    shot("settings-camera", Panel::Main, |s| section(s, Section::Camera)),
    down("settings-camera-lower", |s| section(s, Section::Camera), 1000.0),
    unfolded("settings-camera-more", |s| section(s, Section::Camera), &["fold:camera"], 1000.0),
    shot("settings-tracking", Panel::Main, advanced_tracking),
    down("settings-tracking-filters", filtered, 400.0),
    down("settings-tracking-devices", filtered, 1000.0),
    pointed("settings-tracker-new", Panel::Main, |s| tracker(s, "new"), "headset-tracker-device:1"),
    down("settings-tracker-new-lower", |s| tracker(s, "new"), 200.0),
    shot("settings-tracker-no-device", Panel::Main, |s| tracker(s, "no-device")),
    shot("settings-tracker-calibrating", Panel::Main, |s| tracker(s, "calibrating")),
    shot("settings-tracker-calibrating-enough", Panel::Main, |s| tracker(s, "calibrating-enough")),
    shot("settings-tracker-failed", Panel::Main, |s| tracker(s, "failed")),
    unfolded("settings-tracker-working", |s| tracker(s, "working"), &["fold:headset-tracker"], 0.0),
    shot("settings-tracker-loose", Panel::Main, |s| tracker(s, "loose")),
    shot("settings-tracker-other-driver", Panel::Main, |s| tracker(s, "other-driver")),
    shot("settings-steamvr", Panel::Main, |s| section(s, Section::SteamVr)),
    unfolded("settings-steamvr-drivers", |s| section(s, Section::SteamVr), &["fold:drivers"], 330.0),
    unfolded("settings-steamvr-more", |s| section(s, Section::SteamVr), &["fold:steamvr"], 1500.0),
    shot("settings-status", Panel::Main, |s| section(s, Section::Status)),
    pointed("bar", Panel::Bar, with_camera, "recenter"),
    shot("bar-few", Panel::Bar, |s| {
        with_camera(s);
        let layout = layout(s);
        (layout.programs, layout.game, layout.recenter) = (false, false, false);
    }),
    shot("bar-least", Panel::Bar, |s| {
        let config = &mut s.config.dashboard;
        (config.clock, config.batteries) = (false, false);
        let layout = layout(s);
        (layout.monitors, layout.programs, layout.game, layout.recenter, layout.sound) = (false, false, false, false, false);
    }),
    shot("bar-desktop", Panel::Bar, |s| s.page = Page::Desktop),
    shot("bar-hidden-desktop", Panel::Bar, |s| {
        s.page = Page::Desktop;
        s.desktop.selected = 1;
        let layout = layout(s);
        (layout.monitors, layout.programs, layout.game) = (false, false, false);
    }),
    shot("rail", Panel::Rail, |_| {}),
    pointed("rail-settings", Panel::Rail, |s| section(s, Section::Video), "room"),
    pointed("rail-right", Panel::Rail, |s| layout(s).rail_side = RailSide::Right, "surroundings"),
    shot("rail-few", Panel::Rail, |s| layout(s).rail = vec![RailButton::Settings, RailButton::Status, RailButton::Library]),
    pointed("controls-desktop", Panel::Controls, |s| s.page = Page::Desktop, "dock-theater"),
    pointed("strip-detached", Panel::Strip, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::Detached;
    }, "click-right"),
    pointed("strip-alone", Panel::Strip, |s| {
        s.desktop.view = DesktopView::Detached;
        s.desktop.alone = true;
    }, "strip-bring"),
    pointed("strip-theater", Panel::Strip, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::Theater;
        s.desktop.click = openvrx_dashboard::state::Click::Hold;
    }, "strip-handle"),
    pointed("strip-hand", Panel::Strip, |s| {
        s.page = Page::Desktop;
        s.desktop.view = DesktopView::LeftHand;
    }, "strip-keyboard"),
    shot("controls-page", Panel::Controls, |s| s.page = Page::Other(102)),
    shot("library-search", Panel::Main, |s| s.search = "to".into()),
    shot("library-search-nothing", Panel::Main, |s| s.search = "zzz".into()),
    down("library-below", |_| {}, 300.0),
    down("library-below-small", |s| layout(s).tiles = TileSize::Small, 300.0),
    down("library-below-large", |s| layout(s).tiles = TileSize::Large, 300.0),
    down("library-below-upright", |s| layout(s).covers = Covers::Upright, 300.0),
    shot("library-no-shelf", Panel::Main, |s| layout(s).shelf = false),
    shot("library-few", Panel::Main, |s| s.applications.iter_mut().for_each(|a| a.truncate(3))),
    pointed("bar-starting", Panel::Bar, sample::starting, "handle"),
    shot("bar-idle", Panel::Bar, |s| {
        s.sessions.clear();
        s.others.truncate(2);
        s.popover = Some(Popover::Quick);
    }),
    pointed("menu", Panel::Popover, |s| s.popover = Some(Popover::Menu), "menu-quit"),
    Shot { name: "menu-sure", panel: Panel::Popover, set: |s| s.popover = Some(Popover::Sure), pointer: None, scroll: 0.0, open: &[] },
    shot("quick", Panel::Popover, |s| s.popover = Some(Popover::Quick)),
    shot("quick-silent", Panel::Popover, |s| {
        s.popover = Some(Popover::Quick);
        s.sound = Default::default();
    }),
    shot("pages", Panel::Popover, |s| {
        s.popover = Some(Popover::Pages);
        s.page = Page::Other(102);
    }),
    shot("pages-with-game", Panel::Popover, |s| {
        s.popover = Some(Popover::Pages);
        layout(s).game = false;
    }),
    pointed("keyboard-desktop", Panel::Keyboard, |s| s.keyboard = Some(Typing::desktop()), "key:36"),
    shot("keyboard-text", Panel::Keyboard, |s| text(s, "Name of your world", "The quiet valley", false)),
    shot("keyboard-password", Panel::Keyboard, |s| text(s, "", "secret", true)),
    shot("keyboard-direct", Panel::Keyboard, |s| {
        s.keyboard = Some(Typing { purpose: Purpose::Direct { arrows: true, done: true }, ..Typing::desktop() });
    }),
    shot("ipd", Panel::Notice, |s| s.ipd = Some(IpdView { millimetres: 63.5, drawn_at: None })),
    shot("ipd-override", Panel::Notice, |s| s.ipd = Some(IpdView { millimetres: 63.5, drawn_at: Some(68.0) })),
    shot("notice", Panel::Notice, |s| s.notice = Some(sample::notice())),
];

struct Studio {
    gpu: Gpu,
    easel: Easel,
    /// Each panel keeps its canvas, because only changes are painted.
    canvases: HashMap<Panel, Rc<Canvas>>,
    time: f64,
    /// The look has pictures, which take a moment to be read.
    waits: bool,
}

impl Studio {
    fn new(look: &Look, colors: DashboardColors) -> Result<Self, Failed> {
        // Windows' software renderer: the same pictures on every PC.
        let gpu = Gpu::new(Adapter::Software)?;
        // As the dashboard itself does it.
        let appearance = Appearance { look: look.in_headset(colors), ..Appearance::default() };
        let easel = Easel::new(&gpu, &appearance)?;
        Ok(Self { gpu, easel, canvases: HashMap::new(), time: 1.0, waits: !look.icons.is_empty() })
    }

    fn pass(&mut self, canvas: &Canvas, panel: Panel, state: &State, events: Vec<Event>) -> Result<(), Failed> {
        self.time += 0.1;
        self.easel.draw(&self.gpu, canvas, panel, self.time, events, state, &mut Vec::new())?;
        Ok(())
    }

    /// Draw a panel until nothing moves any more.
    fn draw(&mut self, panel: Panel, state: &State, pointer: Option<(&str, bool)>) -> Result<Image, Failed> {
        self.draw_scrolled(panel, state, pointer, 0.0, &[])
    }

    /// Click something on the main panel that has to be scrolled to.
    fn open(&mut self, canvas: &Canvas, state: &State, name: &str) -> Result<(), Failed> {
        let over = Pos2::new(PANEL.x - 200.0, PANEL.y / 2.0);
        for _ in 0..40 {
            for _ in 0..3 {
                self.pass(canvas, Panel::Main, state, Vec::new())?;
            }
            let place = self.easel.marks(Panel::Main).places.get(name).copied();
            if let Some(place) = place.filter(|place| place.height() > 30.0) {
                let pos = place.center();
                self.pass(canvas, Panel::Main, state, vec![Event::PointerMoved(pos)])?;
                for pressed in [true, false] {
                    let event = Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
                    self.pass(canvas, Panel::Main, state, vec![event])?;
                }
                return Ok(());
            }
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: egui::vec2(0.0, -120.0), modifiers: Modifiers::NONE };
            self.pass(canvas, Panel::Main, state, vec![Event::PointerMoved(over), wheel])?;
        }
        Err(format!("there is no {name}").into())
    }

    /// The same, with the page scrolled down by `scroll` points after `open`
    /// was clicked.
    fn draw_scrolled(&mut self, panel: Panel, state: &State, pointer: Option<(&str, bool)>, scroll: f32, open: &[&str]) -> Result<Image, Failed> {
        let [width, height] = panel.pixels();
        if !self.canvases.contains_key(&panel) {
            self.canvases.insert(panel, Rc::new(Canvas::new(&self.gpu, width, height)?));
        }
        let canvas = Rc::clone(&self.canvases[&panel]);
        for _ in 0..3 {
            self.pass(&canvas, panel, state, Vec::new())?;
            if self.waits {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        if panel == Panel::Main {
            // Over the right part of the panel, where pages scroll: back to
            // the top, which the shot before may have left, then down.
            let over = Pos2::new(PANEL.x - 200.0, PANEL.y / 2.0);
            let wheel = |by: f32| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: egui::vec2(0.0, by), modifiers: Modifiers::NONE };
            self.pass(&canvas, panel, state, vec![Event::PointerMoved(over), wheel(100_000.0)])?;
            for _ in 0..8 {
                self.pass(&canvas, panel, state, Vec::new())?;
            }
            for name in open {
                self.open(&canvas, state, name)?;
            }
            self.pass(&canvas, panel, state, vec![Event::PointerMoved(over), wheel(100_000.0)])?;
            for _ in 0..8 {
                self.pass(&canvas, panel, state, Vec::new())?;
            }
            self.pass(&canvas, panel, state, vec![wheel(-scroll)])?;
            for _ in 0..8 {
                self.pass(&canvas, panel, state, Vec::new())?;
            }
            self.pass(&canvas, panel, state, vec![Event::PointerGone])?;
        }
        if let Some((name, click)) = pointer {
            let place = self.easel.marks(panel).places.get(name).copied().ok_or_else(|| format!("there is no {name}"))?;
            let at = place.center();
            self.pass(&canvas, panel, state, vec![Event::PointerMoved(at)])?;
            if click {
                for pressed in [true, false] {
                    let event = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
                    self.pass(&canvas, panel, state, vec![event])?;
                }
            }
        }
        for _ in 0..8 {
            self.pass(&canvas, panel, state, Vec::new())?;
        }
        let pixels = canvas.read(&self.gpu)?;
        let gone = vec![Event::PointerGone];
        self.pass(&canvas, panel, state, gone)?;
        Ok(Image { size: [width, height], pixels })
    }
}

/// Colours multiplied by alpha, as egui makes them.
struct Image {
    size: [u32; 2],
    pixels: Vec<u8>,
}

impl Image {
    /// Put it on a background and save it.
    fn save(&self, path: &Path, behind: [u8; 3]) -> Result<(), Failed> {
        let pixels: Vec<u8> = self
            .pixels
            .chunks_exact(4)
            .flat_map(|p| [0, 1, 2].map(|i| (u32::from(p[i]) + u32::from(behind[i]) * (255 - u32::from(p[3])) / 255).min(255) as u8))
            .collect();
        image::save_buffer(path, &pixels, self.size[0], self.size[1], image::ExtendedColorType::Rgb8)?;
        Ok(())
    }

    /// The colour at a place from 0 to 1, between pixels too.
    fn sample(&self, uv: Vec2) -> [f32; 4] {
        let [width, height] = self.size;
        let at = uv * Vec2::new(width as f32, height as f32) - 0.5;
        let part = at - at.floor();
        let pixel = |x: i32, y: i32| {
            let (x, y) = (x.clamp(0, width as i32 - 1) as usize, y.clamp(0, height as i32 - 1) as usize);
            let start = (y * width as usize + x) * 4;
            [0, 1, 2, 3].map(|i| f32::from(self.pixels[start + i]) / 255.0)
        };
        let (x, y) = (at.x.floor() as i32, at.y.floor() as i32);
        let corners = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)].map(|(x, y)| pixel(x, y));
        [0, 1, 2, 3].map(|i| {
            let above = corners[0][i] * (1.0 - part.x) + corners[1][i] * part.x;
            let below = corners[2][i] * (1.0 - part.x) + corners[3][i] * part.x;
            above * (1.0 - part.y) + below * part.y
        })
    }
}

/// What the pictures show before a shot changes something.
fn sample_state(ctx: &egui::Context) -> Result<State, Failed> {
    match std::env::var_os("OVX_README_ART") {
        Some(covers) => readme::state(ctx, Path::new(&covers)),
        None => Ok(sample::state(ctx)),
    }
}

/// A controller that lies too high for the floor.
fn on_a_desk() -> Lying {
    Lying { device: 1, place: Vec3::new(0.3, 0.75, 0.0), below_head: Some(0.86), unsure: 0.0 }
}

/// The setup for walking around, on this page and with nothing done there.
fn at(state: &State, stage: Stage) -> Wizard {
    let mut wizard = Wizard::new(state.room.setup.as_ref().expect("the sample has a room"));
    while wizard.stage() < stage {
        match wizard.stage() {
            Stage::Space => wizard.choose(SpaceKind::RoomScale),
            Stage::Floor => wizard.set_floor(0.0, CalibrationQuality::Good),
            _ => {}
        }
        assert!(wizard.next(&state.room.seen));
    }
    wizard
}

/// The setup of a room that has none, after somebody did something.
fn set_up(state: &mut State, stage: Stage, act: fn(&mut Wizard)) {
    state.page = Page::Room;
    state.room.setup = Some(Default::default());
    let mut wizard = at(state, stage);
    wizard.follow(&state.room.seen);
    act(&mut wizard);
    wizard.follow(&state.room.seen);
    state.room.wizard = Some(wizard);
}

fn go_on(state: &mut State) {
    let seen = state.room.seen;
    let wizard = state.room.wizard.as_mut().expect("it goes on");
    assert!(wizard.next(&seen), "{:?}", wizard.obstacle(&seen));
}

/// Draw along these corners.
fn draw(wizard: &mut Wizard, corners: &[(f32, f32)]) {
    wizard.trigger(None, false);
    for pair in corners.windows(2) {
        let (from, to) = (Vec2::from(pair[0]), Vec2::from(pair[1]));
        (0..=40).for_each(|i| {
            wizard.trigger(Some(from.lerp(to, i as f32 / 40.0)), true);
        });
    }
}

/// Mark these corners.
fn mark(wizard: &mut Wizard, corners: &[(f32, f32)]) {
    wizard.use_method(Method::Corners);
    for corner in corners {
        wizard.trigger(None, false);
        wizard.trigger(Some(Vec2::from(*corner)), true);
    }
}

/// What is behind the panels in this direction: hills around a wide floor,
/// calm enough that the panels stay the brightest thing.
fn surroundings(direction: Vec3, light: bool) -> [f32; 3] {
    let (zenith, horizon, far, near, floor) = if light {
        (Vec3::new(0.50, 0.70, 0.84), Vec3::new(0.95, 0.90, 0.80), Vec3::new(0.70, 0.79, 0.82), Vec3::new(0.55, 0.67, 0.70), Vec3::new(0.80, 0.80, 0.76))
    } else {
        (Vec3::new(0.10, 0.16, 0.25), Vec3::new(0.62, 0.58, 0.57), Vec3::new(0.30, 0.38, 0.45), Vec3::new(0.20, 0.27, 0.34), Vec3::new(0.15, 0.20, 0.26))
    };
    let (up, around) = (direction.y, direction.x.atan2(-direction.z));
    let ridge = |base: f32, high: f32, shift: f32| {
        base + high * ((around * 3.1 + shift).sin() + 0.5 * (around * 7.3 + shift * 2.0).sin() + 0.25 * (around * 17.0 + shift).sin())
    };
    // An edge as soft as a pixel, so hills don't have steps.
    let above = |line: f32| ((up - line) * 500.0 + 0.5).clamp(0.0, 1.0);
    let sky = horizon.lerp(zenith, (up.max(0.0) * 2.2).min(1.0).powf(0.6));
    let hills = near.lerp(far.lerp(sky, above(ridge(0.085, 0.022, 0.6))), above(ridge(0.035, 0.014, 2.4)));
    let ground = floor.lerp(near.lerp(horizon, 0.18), (1.0 + up * 3.2).clamp(0.0, 1.0).powi(3));
    ground.lerp(hills, above(0.0)).to_array()
}

/// The dashboard in a room, seen by somebody who has it open.
fn room(panels: &[(Surface, Image)], light: bool) -> Image {
    const SIZE: [u32; 2] = [2000, 1375];
    let eye = Placement::new(Vec3::new(0.0, 1.65, 0.0), Quat::from_rotation_x(-0.22));
    let half = Vec2::new(0.95, 0.95 * SIZE[1] as f32 / SIZE[0] as f32);
    let color = |x: f32, y: f32| {
        let at = Vec2::new((x / SIZE[0] as f32 * 2.0 - 1.0) * half.x, (1.0 - y / SIZE[1] as f32 * 2.0) * half.y);
        let direction = (eye.rotation() * Vec3::new(at.x, at.y, -1.0)).normalize();
        let ray = Ray { origin: eye.translation(), direction };
        let mut seen = surroundings(direction, light);
        // Later panels are drawn over earlier ones, as the compositor does.
        for (hit, image) in panels.iter().filter_map(|(surface, image)| surface.hit(&ray).map(|hit| (hit, image))) {
            let [r, g, b, a] = image.sample(hit.uv);
            seen = [r, g, b].iter().zip(seen).map(|(c, s)| c + s * (1.0 - a)).collect::<Vec<_>>().try_into().unwrap_or(seen);
        }
        seen
    };
    let row = |y: usize, pixels: &mut [u8]| {
        for (x, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let offsets = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
            let colors = offsets.map(|(dx, dy)| color(x as f32 + dx, y as f32 + dy));
            for (i, value) in pixel.iter_mut().enumerate() {
                *value = if i == 3 { 255 } else { (colors.iter().map(|c| c[i]).sum::<f32>() / 4.0 * 255.0).clamp(0.0, 255.0) as u8 };
            }
        }
    };
    // Without a graphics card this takes a while; a few rows for each core,
    // but not for all of them.
    let mut pixels = vec![0; (SIZE[0] * SIZE[1] * 4) as usize];
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    let (wide, rows) = (SIZE[0] as usize * 4, (SIZE[1] as usize).div_ceil(threads));
    std::thread::scope(|scope| {
        for (part, pixels) in pixels.chunks_mut(rows * wide).enumerate() {
            let row = &row;
            scope.spawn(move || pixels.chunks_exact_mut(wide).enumerate().for_each(|(y, pixels)| row(part * rows + y, pixels)));
        }
    });
    Image { size: SIZE, pixels }
}

/// Something like a desktop of that size: a window with lines of text, and a
/// bar below.
fn desktop([wide, high]: [u32; 2]) -> Image {
    let color = |x: u32, y: u32| -> [u8; 3] {
        if y >= high - 30 {
            return if x % 48 < 28 && x.abs_diff(wide / 2) < 180 && (high - 24..high - 6).contains(&y) { [150, 170, 185] } else { [32, 40, 48] };
        }
        if !(150..wide - 170).contains(&x) || !(60..high - 100).contains(&y) {
            return [70, 105, 140];
        }
        let is_text = y > 110 && y % 22 < 7 && x > 180 && x < 500 + (y / 22 * 97) % 260 && x < wide - 200;
        match y {
            ..=90 => [208, 214, 220],
            _ if is_text => [105, 112, 120],
            _ => [240, 242, 244],
        }
    };
    let pixels = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).flat_map(|(x, y)| {
        let [red, green, blue] = color(x, y);
        [red, green, blue, 255]
    });
    Image { size: [wide, high], pixels: pixels.collect() }
}

/// The desktop away from the dashboard with what is right under it: "away"
/// is without the dashboard, "before" and "behind" are one where the
/// dashboard is, "hand" is one on the left hand, "upright" is a monitor that
/// stands upright.
fn away(studio: &mut Studio, light: bool, what: &str) -> Result<Image, Failed> {
    let mut state = sample_state(studio.easel.context())?;
    with_camera(&mut state);
    state.page = Page::Desktop;
    let eye = Vec3::new(0.0, 1.65, 0.0);
    let head = Placement::new(eye, Quat::IDENTITY);
    // Beside the dashboard it is turned away from, both can be seen.
    let mut ahead = 0.72;
    let detached = &mut state.config.dashboard.desktop.detached;
    let place = |turn: f32, lift: f32, away: f32| Some(openvrx_config::desktop::DetachedPlace { turn, lift, away });
    if what.contains("before") || what.contains("behind") {
        (detached.width, detached.place) = (1.5, place(-22.0, 0.05, 1.7));
        ahead = 0.0;
    } else if what.contains("small") {
        (detached.width, detached.place) = (0.4, place(-41.0, -0.1, 1.15));
    } else if what.contains("large") {
        (detached.width, detached.place) = (2.6, place(-41.0, -0.1, 2.2));
    }
    state.desktop.view = match what {
        _ if what.contains("hand") => DesktopView::LeftHand,
        _ if what.contains("theater") => DesktopView::Theater,
        _ => DesktopView::Detached,
    };
    let monitor = if what.contains("upright") { [540, 960] } else { [960, 540] };
    let config = &state.config.dashboard;
    let (surface, strip, corner) = if state.desktop.view == DesktopView::LeftHand {
        let hand = Placement::new(Vec3::new(-0.06, 1.38, -0.42), Quat::from_rotation_y(0.12));
        let local = on_hand(16.0 / 9.0, &config.desktop);
        let surface = Surface { placement: hand.then(&local.placement), ..local };
        (surface, strip_on_hand(&surface), None)
    } else {
        let (screen, bend) = match state.desktop.view {
            DesktopView::Theater => (Screen::theater(&head, &config.desktop), config.desktop.theater.curvature),
            _ => (Screen::detached(eye, ahead, config), config.desktop.detached.curvature),
        };
        let surface = screen.surface(monitor[0] as f32 / monitor[1] as f32, bend);
        (surface, screen.strip(&surface), Some(screen.corner(&surface)))
    };
    // What was used last is in front, and so is what is on a hand.
    state.desktop.covers = what.contains("before") || what.contains("hand");
    state.keyboard = what.contains("typing").then(Typing::desktop);
    let mut own = vec![(surface, desktop(monitor)), (strip, studio.draw(Panel::Strip, &state, None)?)];
    own.extend(corner.map(|corner| (corner, Image { size: [CORNER; 2], pixels: corner_pixels() })));
    // It covers everything else.
    let mut keyboard = Vec::new();
    if state.keyboard.is_some() {
        let end = strip.point(Vec2::new(0.5, STRIP_USED / STRIP.y));
        let stand = Stand::to_type_on(surface.placement.translation(), end, &head, &state.config.dashboard);
        keyboard.push((Arrangement::new(&stand, &state.config.dashboard, 1.0).keyboard, studio.draw(Panel::Keyboard, &state, None)?));
    }
    if what.contains("away") {
        own.append(&mut keyboard);
        return Ok(room(&own, light));
    }
    let stand = Stand { heading: ahead, ..Stand::in_front_of(&head) };
    let places = Arrangement::new(&stand, &state.config.dashboard, 1.0);
    let mut panels = Vec::new();
    for (panel, surface) in [(Panel::Main, places.panel), (Panel::Rail, places.rail), (Panel::Controls, places.controls), (Panel::Bar, places.bar)] {
        panels.push((surface, studio.draw(panel, &state, None)?));
    }
    let (mut behind, mut front) = if state.desktop.covers { (panels, own) } else { (own, panels) };
    behind.append(&mut front);
    behind.append(&mut keyboard);
    Ok(room(&behind, light))
}

/// The whole dashboard, with something open: "whole" and what it is.
fn whole(studio: &mut Studio, light: bool, what: &str) -> Result<Image, Failed> {
    if ["out", "away"].iter().any(|part| what.contains(part)) {
        return away(studio, light, what);
    }
    let [keyboard, desktop, menu, leave] = ["keyboard", "desktop", "quick", "leave"].map(|part| what.contains(part));
    let mut state = sample_state(studio.easel.context())?;
    with_camera(&mut state);
    if what.contains("right") {
        layout(&mut state).rail_side = RailSide::Right;
    }
    let stand = Stand::in_front_of(&Placement::new(Vec3::new(0.0, 1.65, 0.0), Quat::IDENTITY));
    let places = Arrangement::new(&stand, &state.config.dashboard, 1.0);
    let mut panels = vec![(places.panel, studio.draw(Panel::Main, &state, None)?), (places.rail, studio.draw(Panel::Rail, &state, None)?)];
    if desktop {
        state.page = Page::Desktop;
        panels[0].1 = studio.draw(Panel::Main, &state, None)?;
        panels[1].1 = studio.draw(Panel::Rail, &state, None)?;
        panels.push((places.controls, studio.draw(Panel::Controls, &state, None)?));
        panels.push((places.bar, studio.draw(Panel::Bar, &state, None)?));
    } else if keyboard {
        text(&mut state, "Name of your world", "The quiet valley", false);
        panels.push((places.keyboard, studio.draw(Panel::Keyboard, &state, None)?));
    } else {
        state.popover = menu.then_some(Popover::Quick);
        panels.push((places.bar, studio.draw(Panel::Bar, &state, None)?));
        if leave {
            state.popover = Some(Popover::Menu);
            panels[1].1 = studio.draw(Panel::Rail, &state, None)?;
            let button = studio.easel.marks(Panel::Rail).places.get("menu").map_or(egui::Pos2::ZERO, |place| place.center());
            panels.push((places.popover_beside(button), studio.draw(Panel::Popover, &state, None)?));
        }
        if !menu {
            return Ok(room(&panels, light));
        }
        let button = studio.easel.marks(Panel::Bar).places.get("quick").map_or(Pos2::ZERO, |r| r.center());
        panels.push((places.popover(button), studio.draw(Panel::Popover, &state, None)?));
    }
    Ok(room(&panels, light))
}

const WHOLES: [&str; 18] = [
    "whole-out",
    "whole-out-typing",
    "whole-out-upright",
    "whole-away-theater-upright",
    "whole-out-behind",
    "whole-out-before",
    "whole-out-hand",
    "whole-away",
    "whole-away-small",
    "whole-away-large",
    "whole-away-theater",
    "whole-away-typing",
    "whole",
    "whole-quick",
    "whole-leave",
    "whole-keyboard",
    "whole-desktop",
    "whole-right-leave",
];

/// A look to take pictures in.
struct Style {
    name: &'static str,
    look: Look,
    colors: DashboardColors,
    /// The pictures of it; none are all.
    only: &'static [&'static str],
}

/// The stock look dark and light with everything, and a few pictures with
/// colours like those of themes.
fn styles(folder: &Path) -> Result<Vec<Style>, Failed> {
    let themed = |name, mode, [sage, ice, sky, slate]: [u32; 4], corners| Style {
        name,
        look: Look {
            mode,
            corners,
            swatches: Swatches { sage: Rgb::hex(sage), ice: Rgb::hex(ice), sky: Rgb::hex(sky), slate: Rgb::hex(slate), ..Swatches::COASTAL },
            ..Look::default()
        },
        colors: DashboardColors::Theme,
        only: &["library", "library-below", "settings-dashboard", "quick", "menu", "whole", "whole-leave"],
    };
    let own = |name, colors| -> Result<Style, Failed> {
        Ok(Style {
            name,
            look: Look { icons: own_icons(folder)?, ..Look::default() },
            colors,
            only: &["rail", "rail-settings", "bar", "bar-desktop", "whole"],
        })
    };
    Ok(vec![
        own("own-icons", DashboardColors::Theme)?,
        own("own-icons-light", DashboardColors::Light)?,
        Style { name: "dark", look: Look::default(), colors: DashboardColors::Theme, only: &[] },
        Style { name: "light", look: Look::default(), colors: DashboardColors::Light, only: &[] },
        Style { name: "gray", look: Look::default(), colors: DashboardColors::Dark, only: &["settings-video", "settings-dashboard", "settings-boundary", "settings-devices"] },
        themed("ember", Mode::Dark, [0xD5CDC8, 0xFAF6F3, 0xEFA37A, 0x6E6560], Corners::Soft),
        themed("lagoon", Mode::Dark, [0xD8E2E0, 0xF7F9F9, 0x8FCBD0, 0x25797F], Corners::Round),
        themed("sandbar", Mode::Light, [0xE4DFD7, 0xFAF9F6, 0xDCC19A, 0x80613B], Corners::Soft),
    ])
}

/// Icons as somebody might choose them: a wide picture of many colors cut in
/// every way, a mark with a see-through ground, and other colors and sizes.
fn own_icons(folder: &Path) -> Result<OwnIcons, Failed> {
    let (photo, mark) = (folder.join("own-photo.png"), folder.join("own-mark.png"));
    let sky = |x: u32, y: u32| {
        let hill = 110.0 + 30.0 * (x as f32 / 40.0).sin();
        let ground = y as f32 > hill;
        image::Rgba(if ground { [60, 140, 80, 255] } else { [250, 120 + y as u8 / 2, 90 + y as u8 / 2, 255] })
    };
    image::RgbaImage::from_fn(240, 180, sky).save(&photo)?;
    let ring = |x: u32, y: u32| {
        let from = (x as f32 - 100.0).hypot(y as f32 - 100.0);
        image::Rgba([90, 60, 200, if (55.0..95.0).contains(&from) || from < 25.0 { 255 } else { 0 }])
    };
    image::RgbaImage::from_fn(200, 200, ring).save(&mark)?;
    let mut icons = OwnIcons::default();
    let with = |picture: &Path, shape| OwnIcon { picture: Some(picture.to_owned()), shape, ..OwnIcon::default() };
    icons.set(IconPlace::DashLibrary, with(&photo, Shape::Whole));
    icons.set(IconPlace::DashRoom, with(&photo, Shape::Rounded));
    icons.set(IconPlace::DashDevices, OwnIcon { scale: 1.5, ..with(&photo, Shape::Circle) });
    icons.set(IconPlace::DashSurroundings, with(&mark, Shape::Whole));
    icons.set(IconPlace::DashStatus, OwnIcon { recolor: true, ..with(&mark, Shape::Whole) });
    icons.set(IconPlace::DashSettings, OwnIcon { color: Some(Rgb::hex(0xFFB020)), ..OwnIcon::default() });
    // As dark as the panel, or as light: it still has to be seen.
    icons.set(IconPlace::DashPower, OwnIcon { color: Some(Rgb::hex(0x101418)), ..OwnIcon::default() });
    icons.set(IconPlace::DashMonitors, OwnIcon { recolor: true, color: Some(Rgb::hex(0xE05080)), ..with(&mark, Shape::Whole) });
    icons.set(IconPlace::DashPrograms, OwnIcon { scale: 0.5, ..OwnIcon::default() });
    icons.set(IconPlace::DashMore, OwnIcon { scale: 1.5, ..OwnIcon::default() });
    icons.set(IconPlace::DashRecenter, with(&photo, Shape::Circle));
    icons.set(IconPlace::DashCamera, OwnIcon { color: Some(Rgb::hex(0xF4F4F4)), ..OwnIcon::default() });
    Ok(icons)
}

fn run() -> Result<usize, Failed> {
    let mut arguments = std::env::args().skip(1);
    let folder = PathBuf::from(arguments.next().ok_or("name a folder for the pictures")?);
    let part = arguments.next().unwrap_or_default();
    std::fs::create_dir_all(&folder)?;
    let mut count = 0;
    for Style { name, look, colors, only } in styles(&folder)? {
        let wanted = |what: &str| {
            let file = format!("{name}-{what}");
            (only.is_empty() || only.contains(&what)) && part.strip_prefix('=').map_or(file.contains(&part), |whole| file == whole)
        };
        let mut studio = Studio::new(&look, colors)?;
        let light = look.in_headset(colors).mode == Mode::Light;
        let behind = if light { [172, 209, 233] } else { [52, 62, 74] };
        for shot in SHOTS.iter().filter(|s| wanted(s.name)) {
            let mut state = sample_state(studio.easel.context())?;
            (shot.set)(&mut state);
            let image = studio.draw_scrolled(shot.panel, &state, shot.pointer, shot.scroll, shot.open).map_err(|e| format!("{}: {e}", shot.name))?;
            if !shot.open.is_empty() {
                // They are closed for the next one.
                studio = Studio::new(&look, colors)?;
            }
            image.save(&folder.join(format!("{name}-{}.png", shot.name)), behind)?;
            count += 1;
        }
        for what in WHOLES.into_iter().filter(|what| wanted(what)) {
            whole(&mut studio, light, what)?.save(&folder.join(format!("{name}-{what}.png")), [0; 3])?;
            count += 1;
        }
    }
    Ok(count)
}

fn main() -> ExitCode {
    match run() {
        Ok(count) => {
            println!("{count} pictures");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
