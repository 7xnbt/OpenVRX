//! Made-up data, to look at the panels without a runtime.

use std::time::Instant;

use egui::{Color32, ColorImage, TextureOptions};
use glam::Vec2;
use openvrx_brand::icons;
use openvrx_brand::theme::Tone;
use openvrx_ipc::protocol::{NativeDriverSummary, ProviderSummary, RuntimeInfo};
use openvrx_ipc::session::{AppApi, AppKind, DashboardPage, PageOptions};
use openvrx_ipc::shared::SessionState;
use openvrx_ipc::status::{ApplicationEntry, ApplicationSource, CompositorStatus, RefreshTiming, SessionSummary};
use openvrx_ipc::headset_tracker::sample::headset_tracker;
use openvrx_ipc::switching::Closing;
use openvrx_room_setup::{HeadsetTracking, RoomSetup, Seen};

use crate::state::{Device, Endpoint, Monitor, Notice, Page, Picture, Role, Room, Sound, Starting, State};

/// Applications with all kinds of names; some have no picture, and some
/// can't be started.
pub fn applications() -> Vec<ApplicationEntry> {
    let entry = |number: u32, name: &str, problem: Option<&str>| ApplicationEntry {
        key: format!("sample.app.{number}"),
        name: name.into(),
        source: if number % 5 == 0 { ApplicationSource::User } else { ApplicationSource::Steam },
        executable: None,
        image: None,
        hero: None,
        poster: None,
        logo: None,
        apis: vec![if number % 3 == 0 { AppApi::OpenXr } else { AppApi::OpenVr }],
        auto_launch: false,
        notes: Vec::new(),
        running: false,
        problem: problem.map(Into::into),
    };
    vec![
        entry(1, "Lantern Keepers", None),
        entry(2, "The Extraordinarily Long Expedition to the Far Side of the Moon: Director's Cut", None),
        entry(3, "Paddle & Ball", None),
        entry(4, "Skyreach Station", Some("Its files are missing; repair it in Steam")),
        entry(5, "Clay", None),
        entry(6, "Deep Current", None),
        entry(7, "Grand Orchestra Simulator 2026 Anniversary Edition", None),
        entry(8, "Rooftops", None),
        entry(9, "Übermorgenland", None),
        entry(10, "月の庭園", None),
        entry(11, "Tiny Trains", None),
        entry(12, "Archery Field", Some("Needs a headset by another maker")),
        entry(13, "Night Market", None),
        entry(14, "Cloud Painter", None),
        entry(15, "Workshop 7", None),
    ]
}

/// Pages of other programs, more than the bar has room for.
pub fn pages() -> Vec<DashboardPage> {
    let page = |overlay: u32, name: &str, unlisted: bool| DashboardPage {
        overlay,
        icon: None,
        key: format!("sample.page.{overlay}"),
        name: name.into(),
        session: 40 + overlay,
        mouse_scale: [1920.0, 1080.0],
        aspect: None,
        input: Default::default(),
        options: PageOptions { unlisted, keyboard_button: true, close_button: overlay % 2 == 0 },
    };
    vec![page(101, "Music Player", false), page(102, "Stream Chat and Alerts", false), page(103, "Comfort Tools", false), page(104, "Hidden", true)]
}

/// A picture that could be a game's: hills under a sky.
fn landscape(seed: u32, size: [usize; 2]) -> ColorImage {
    let hue = (seed as f32 * 0.381_966).fract();
    let sky = egui::ecolor::Hsva::new(hue, 0.55, 0.85, 1.0);
    let ground = egui::ecolor::Hsva::new((hue + 0.45).fract(), 0.6, 0.35, 1.0);
    let sun = egui::vec2(0.25 + 0.5 * (seed as f32 * 0.73).fract(), 0.35);
    let [width, height] = size;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let hill = |base: f32, waves: f32, shift: f32| base + 0.08 * (u * waves + shift).sin() + 0.04 * (u * waves * 2.3 + shift).sin();
            let shift = seed as f32;
            let from_sun = egui::vec2((u - sun.x) * width as f32 / height as f32, v - sun.y).length();
            let color = if v > hill(0.8, 5.0, shift) {
                egui::ecolor::Hsva::new(ground.h, ground.s, ground.v * 0.55, 1.0)
            } else if v > hill(0.62, 8.0, shift * 2.0) {
                ground
            } else if from_sun < 0.16 {
                egui::ecolor::Hsva::new(sky.h, 0.12, 1.0, 1.0)
            } else {
                egui::ecolor::Hsva::new(sky.h, sky.s * (1.0 - 0.6 * v), sky.v, 1.0)
            };
            pixels.push(Color32::from(color));
        }
    }
    ColorImage { size, pixels }
}

/// A picture made from `seed`, for the panels.
pub fn picture(ctx: &egui::Context, seed: u32, size: [usize; 2]) -> Picture {
    let image = landscape(seed, size);
    let count = image.pixels.len().max(1) as u32;
    let sum = image.pixels.iter().fold([0_u32; 3], |s, c| [s[0] + u32::from(c.r()), s[1] + u32::from(c.g()), s[2] + u32::from(c.b())]);
    let [r, g, b] = sum.map(|s| (s / count) as u8);
    let options = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    Picture::Ready { texture: ctx.load_texture(format!("sample {seed}"), image, options), average: Color32::from_rgb(r, g, b) }
}

/// A program that runs.
pub fn session() -> SessionSummary {
    SessionSummary {
        session: 7,
        api: AppApi::OpenVr,
        kind: AppKind::Scene,
        name: "keepers.exe".into(),
        app_key: "sample.app.1".into(),
        pid: 1,
        state: SessionState::Visible,
        fps: 89.7,
        render_size: [2016, 2240],
    }
}

pub fn devices() -> Vec<Device> {
    let device = |id, role, model: &str, tracked, battery| Device {
        id,
        role,
        model: model.into(),
        serial: format!("LHR-{id:08}"),
        connected: true,
        tracked,
        battery,
        charging: false,
        can_power_off: matches!(role, Role::Left | Role::Right),
        ipd: (role == Role::Headset).then_some(0.0635),
        icon: openvrx_assets::IconRequest {
            driver: None,
            key: None,
            kind: openvrx_assets::IconKind::Other,
            state: openvrx_assets::IconState::Ready,
            named: Vec::new(),
            own: None,
        },
    };
    vec![
        device(0, Role::Headset, "Sample Headset Pro", true, None),
        device(1, Role::Left, "Sample Controller", true, Some(0.82)),
        device(2, Role::Right, "Sample Controller", false, Some(0.17)),
        Device { charging: true, ..device(3, Role::Tracker, "A tracker with a remarkably long model name, third edition", true, Some(0.6)) },
        Device { connected: false, ..device(4, Role::Tracker, "Tracker", false, None) },
        device(5, Role::Station, "Base station", true, None),
    ]
}

fn refreshes() -> impl Iterator<Item = RefreshTiming> {
    (0..180_u32).map(|i| {
        let wave = (i as f32 * 0.21).sin() + (i as f32 * 0.057).sin();
        let slow = i % 61 == 30;
        RefreshTiming {
            seq: u64::from(i),
            at_ms: f64::from(i) * 11.1,
            session: 7,
            fresh: !slow,
            missed: 0,
            mistimed: 0,
            app_cpu_ms: 3.1 + wave * 0.4,
            app_gpu_ms: if slow { 14.5 } else { 7.2 + wave },
            compositor_cpu_ms: 0.3,
            compositor_gpu_ms: 0.8 + wave * 0.05,
            pose_age_ms: 14.0,
        }
    })
}

/// A small problem with much to read.
pub const PROBLEM: &str = "Skyreach Station could not be started: Windows can't find the file it is started with. \
                           Let Steam check the game's files, and then try again.";

/// Everything there can be, with an application that runs.
pub fn state(ctx: &egui::Context) -> State {
    let applications = applications();
    let mut state = State { sessions: vec![session()], others: pages(), devices: devices(), clock: "20:47".into(), ..State::default() };
    for (index, entry) in applications.iter().enumerate() {
        // A few have none, and one is as high as posters are.
        let size = if index == 8 { [300, 450] } else { [460, 215] };
        let picture = if index % 5 == 4 { Picture::Missing } else { picture(ctx, index as u32 + 3, size) };
        state.pictures.insert(entry.key.clone(), picture);
    }
    // The first ones have covers, and the first of all a wide picture.
    for (index, entry) in applications.iter().enumerate().take(4) {
        state.pictures.insert(crate::state::poster_key(&entry.key), picture(ctx, index as u32 + 3, [300, 450]));
    }
    state.pictures.insert(crate::state::hero_key(&applications[0].key), picture(ctx, 3, [1600, 516]));
    // The one that `starting` starts has the wide picture as well.
    state.pictures.insert(crate::state::hero_key(&applications[2].key), picture(ctx, 5, [1600, 516]));
    state.applications = Some(applications);
    state.compositor = CompositorStatus {
        presenting: true,
        output: "Monitor 3".into(),
        adapter: "Sample Graphics 4000".into(),
        refresh_hz: 90.0,
        render_size: [2016, 2240],
        problem: None,
    };
    state.refresh_rates = vec![72, 80, 90, 120, 144];
    state.runtime = Some(runtime());
    state.headset_tracker = Some(Ok(headset_tracker("working")));
    state.refreshes = refreshes().collect();
    state.desktop.monitors = vec![
        Monitor { device: "1".into(), area: [0, 0, 2560, 1440], primary: true },
        Monitor { device: "2".into(), area: [2560, 0, 4480, 1080], primary: false },
    ];
    let endpoint = |name: &str, level| Endpoint { name: name.into(), level, muted: false };
    state.sound = Sound {
        output: Some(endpoint("Headphones (Sample Headset Pro Audio Device)", 0.64)),
        input: Some(Endpoint { muted: true, ..endpoint("Microphone", 0.9) }),
        outputs: vec!["Headphones (Sample Headset Pro Audio Device)".into(), "Speakers (Desk)".into()],
        inputs: vec!["Microphone".into(), "Headset Microphone (Sample Headset Pro Audio Device)".into()],
    };
    state.room = Room {
        setup: Some(RoomSetup {
            play_area_size: Vec2::new(3.4, 2.2),
            play_area_center: glam::Vec3::new(-0.1, 0.0, -0.3),
            floor_height: Some(0.0),
            chaperone: [(-1.8, -1.4), (-1.8, 1.5), (0.4, 1.5), (0.4, 0.8), (1.6, 0.8), (1.6, -1.4)].map(Vec2::from).to_vec(),
            ..RoomSetup::default()
        }),
        seen: Seen {
            headset: true,
            head: Some((glam::Vec3::new(-0.3, 1.66, 0.2), 0.5)),
            controllers_on: 2,
            controllers: 2,
            tracking: HeadsetTracking::BaseStations,
        },
        hands: vec![Vec2::new(-0.65, -0.1), Vec2::new(0.0, -0.15)],
        heights: vec![1.04, 0.98],
        ..Room::default()
    };
    state
}

/// What the runtime runs: SteamVR's drivers, one that works, one that waits
/// for its hardware and one that failed.
fn runtime() -> RuntimeInfo {
    let driver = |name: &str, loaded, selected, error: Option<&str>| NativeDriverSummary {
        name: name.into(),
        binary: format!("driver_{name}.dll"),
        loaded,
        selected,
        error: error.map(Into::into),
        ..NativeDriverSummary::default()
    };
    RuntimeInfo {
        providers: vec![ProviderSummary { id: "native".into(), name: "SteamVR drivers".into(), devices: 4, ..ProviderSummary::default() }],
        native_drivers: vec![
            driver("lighthouse", true, true, None),
            driver("oculus", false, false, Some("it isn't running: nothing it is for is connected")),
            driver("sample_tracker", false, true, Some("it crashed while it started")),
        ],
        native_drivers_enabled: true,
        ..RuntimeInfo::default()
    }
}

/// The same while an application starts.
pub fn starting(state: &mut State) {
    state.sessions.clear();
    if let Some(entry) = state.applications.iter().flatten().nth(2) {
        state.starting = Some(Starting { key: entry.key.clone(), name: entry.name.clone(), since: Instant::now() });
    }
}

/// The same after the user made the application quit, which still uses VR or
/// has left it, and has had its time to quit or not.
pub fn closing(state: &mut State, in_vr: bool, can_end: bool) {
    let mut session = session();
    session.state = SessionState::Stopping;
    let name = state.applications.iter().flatten().find(|e| e.key == session.app_key).map_or(session.name.clone(), |e| e.name.clone());
    let seconds = if can_end { 12 } else { 3 };
    state.closing = vec![Closing { pid: session.pid, key: session.app_key.clone(), name, seconds, in_vr, can_end }];
    state.sessions = if in_vr { vec![session] } else { Vec::new() };
    state.page = Page::Playing;
}

/// A message.
pub fn notice() -> Notice {
    Notice {
        id: 1,
        icon: icons::BATTERY_LOW,
        tone: Tone::Warn,
        title: "Right controller".into(),
        text: "Its battery is at 17 %. Charge it soon, or change the batteries.".into(),
        lasting: false,
    }
}
