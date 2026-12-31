//! What the app's windows cost beside a game.  Run by hand, against the
//! `sample_runtime` example, with the same `OPENVRX_INSTANCE` as that one and
//! an `OPENVRX_HOME` of its own:
//!
//! ```text
//! cargo test --release -p openvrx-ui --lib windows_beside_a_game -- --ignored --nocapture
//! ```
//!
//! `OPENVRX_COST_WINDOWS`: `status` (the default), `minimized`, or `view` for
//! the VR View as well.  `OPENVRX_COST_SECONDS`: how long they stay.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::{ViewportBuilder, WindowLevel};
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;
use crate::app::Args;
use crate::prefs::{EyeMode, Loaded, Prefs, VrViewPrefs, WindowPlace};
use crate::Programs;

struct Counted {
    app: App,
    frames: Rc<Cell<u32>>,
    /// Why they were drawn, and how often.
    causes: Rc<RefCell<BTreeMap<String, u32>>>,
    started: Instant,
    stays: Duration,
    minimized: bool,
}

impl eframe::App for Counted {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.frames.get() == 0 && self.minimized {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        self.frames.set(self.frames.get() + 1);
        let minimized = if ctx.input(|i| i.viewport().minimized == Some(true)) { " (minimized)" } else { "" };
        for cause in ctx.repaint_causes() {
            *self.causes.borrow_mut().entry(format!("{cause}{minimized}")).or_default() += 1;
        }
        // Below the user's windows, and without their keyboard.
        if let Some((_, view)) = self.app.open.get_mut(WindowKind::VrView.key()) {
            view.builder = view.builder.clone().with_active(false).with_taskbar(false).with_window_level(WindowLevel::AlwaysOnBottom);
        }
        self.app.update(ctx, frame);
        if self.started.elapsed() > self.stays {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

#[test]
#[ignore = "opens windows; run by hand"]
fn windows_beside_a_game() {
    assert!(!openvrx_ipc::protocol::instance_suffix().is_empty(), "set OPENVRX_INSTANCE first: this must not talk to the real runtime");
    let what = std::env::var("OPENVRX_COST_WINDOWS").unwrap_or_default();
    let stays = Duration::from_secs(std::env::var("OPENVRX_COST_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(10));
    let mut prefs = Prefs { vr_view: VrViewPrefs { open: what == "view", eyes: EyeMode::Right, ..VrViewPrefs::default() }, guide_seen: true, ..Prefs::default() };
    prefs.windows.insert(WindowKind::VrView.key().to_owned(), WindowPlace { pos: [0.0, 0.0], size: [1920.0, 1000.0] });
    let frames = Rc::new(Cell::new(0));
    let counter = Rc::clone(&frames);
    let causes = Rc::new(RefCell::new(BTreeMap::new()));
    let noted = Rc::clone(&causes);
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("OpenVRX cost")
            .with_inner_size([325.0, 178.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_active(false)
            .with_taskbar(false)
            .with_window_level(WindowLevel::AlwaysOnBottom),
        renderer: eframe::Renderer::Glow,
        multisampling: 4,
        depth_buffer: 24,
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    let started = Instant::now();
    let create = Box::new(move |cc: &eframe::CreationContext<'_>| {
        let args = Args { background: true, no_runtime: true, ..Args::default() };
        let loaded = Loaded { prefs, notice: None, save: false };
        let mut app = App::talking_to(openvrx_ipc::protocol::endpoint(), cc.egui_ctx.clone(), args, Programs::default(), loaded, None, false);
        // It would open the room setup in front of the user's windows.
        app.first_room = crate::app::first_room::FirstRoom::new(true);
        let counted = Counted { app, frames: counter, causes: noted, started: Instant::now(), stays, minimized: what == "minimized" };
        Ok(Box::new(counted) as Box<dyn eframe::App>)
    });
    eframe::run_native("OpenVRX cost", options, create).expect("windows can be opened here");
    println!("{:.1} frames a second", f64::from(frames.get()) / started.elapsed().as_secs_f64());
    for (cause, count) in &*causes.borrow() {
        println!("{count:5} because of {cause}");
    }
}
