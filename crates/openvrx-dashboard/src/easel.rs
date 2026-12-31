//! Runs egui for the panels, without a window, and paints them.

use std::collections::HashMap;
use std::time::Duration;

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::epaint::Primitive;
use egui::{ClippedPrimitive, Event, RawInput, Rect, Vec2, ViewportId, ViewportInfo};
use egui::{FontData, Shape};
use openvrx_brand::look::Appearance;
use openvrx_brand::theme::font;

use crate::gpu::{Canvas, Gpu, GpuError, Painter};
use crate::placement::{BAR, CONTROLS, KEYBOARD, NOTICE, PANEL, PIXELS_PER_POINT, POPOVER, RAIL};
use crate::screen::STRIP;
use crate::state::{Action, State};
use crate::ui::{self, Marks};

/// One of the dashboard's panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Panel {
    /// The large one with the pages.
    Main,
    /// The bar below it.
    Bar,
    /// A menu above the bar.
    Popover,
    /// The keyboard.
    Keyboard,
    /// A short message.
    Notice,
    /// The pages and the power button, beside the large one.
    Rail,
    /// The buttons for what the large one shows, right below it.
    Controls,
    /// The handle and the buttons below a desktop that stands in the room.
    Strip,
}

impl Panel {
    /// All of them.
    pub const ALL: [Panel; 8] =
        [Panel::Main, Panel::Bar, Panel::Popover, Panel::Keyboard, Panel::Notice, Panel::Rail, Panel::Controls, Panel::Strip];

    /// Its size in points.
    pub fn size(self) -> Vec2 {
        match self {
            Panel::Main => PANEL,
            Panel::Bar => BAR,
            Panel::Popover => POPOVER,
            Panel::Keyboard => KEYBOARD,
            Panel::Notice => NOTICE,
            Panel::Rail => RAIL,
            Panel::Controls => CONTROLS,
            Panel::Strip => STRIP,
        }
    }

    /// Its size in pixels.
    pub fn pixels(self) -> [u32; 2] {
        let size = self.size() * PIXELS_PER_POINT;
        [size.x.round() as u32, size.y.round() as u32]
    }

    /// To egui every panel is a window.  None of them is the main one, which
    /// egui expects to own all the others.
    fn view(self) -> ViewportId {
        ViewportId::from_hash_of(self)
    }

    fn draw(self, ctx: &egui::Context, state: &State, act: &mut Vec<Action>) {
        match self {
            Panel::Main => ui::panel(ctx, state, act),
            Panel::Bar => ui::bar(ctx, state, act),
            Panel::Popover => ui::popover(ctx, state, act),
            Panel::Keyboard => ui::keyboard(ctx, state, act),
            Panel::Notice => ui::notice(ctx, state, act),
            Panel::Rail => ui::rail(ctx, state, act),
            Panel::Controls => ui::controls(ctx, state, act),
            Panel::Strip => ui::strip(ctx, state, act),
        }
    }
}

/// Draws the panels.  They share fonts, pictures and the state of their
/// animations.
pub struct Easel {
    ctx: egui::Context,
    painter: Painter,
    fonts: String,
    /// Fonts of Windows that were needed as well.
    scripts: Vec<Script>,
    /// What was painted last on each panel.
    painted: HashMap<Panel, Vec<ClippedPrimitive>>,
}

/// What came of drawing a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drawn {
    /// It looks different from before.
    pub changed: bool,
    /// How long it stays right if nothing happens.
    pub good_for: Duration,
}

/// Whether two drawings are the same.
fn is_same(a: &[ClippedPrimitive], b: &[ClippedPrimitive]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let same = match (&a.primitive, &b.primitive) {
                (Primitive::Mesh(a), Primitive::Mesh(b)) => a == b,
                _ => false,
            };
            same && a.clip_rect == b.clip_rect
        })
}

/// Writing that the dashboard's own fonts don't have.  Games have such
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Chinese,
    Japanese,
    Korean,
    Thai,
    Other,
}

impl Script {
    fn of(letter: char) -> Option<Self> {
        Some(match u32::from(letter) {
            // Everything up to Cyrillic is there, and so are punctuation and
            // the icons.
            0..=0x052F | 0x1E00..=0x22FF | 0x2300..=0x27BF | 0xE000..=0xF8FF | 0xFE00..=0xFE0F => return None,
            0x0E00..=0x0E7F => Self::Thai,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Self::Korean,
            0x3040..=0x30FF => Self::Japanese,
            0x2E80..=0x312F | 0x3190..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF => Self::Chinese,
            _ => Self::Other,
        })
    }

    /// Files in Windows' folder of fonts, the best one first.
    fn files(self) -> &'static [&'static str] {
        match self {
            Self::Chinese => &["msyh.ttc", "simsun.ttc"],
            Self::Japanese => &["YuGothM.ttc", "msgothic.ttc"],
            Self::Korean => &["malgun.ttf"],
            Self::Thai => &["LeelawUI.ttf", "tahoma.ttf"],
            Self::Other => &["segoeui.ttf"],
        }
    }
}

impl Easel {
    /// Set it up with a look.
    pub fn new(gpu: &Gpu, appearance: &Appearance) -> Result<Self, GpuError> {
        let ctx = egui::Context::default();
        ui::prepare(&ctx, appearance, true);
        Ok(Self { ctx, painter: Painter::new(gpu)?, fonts: font_choice(appearance), scripts: Vec::new(), painted: HashMap::new() })
    }

    /// Change the look.
    pub fn restyle(&mut self, appearance: &Appearance) {
        let fonts = font_choice(appearance);
        ui::prepare(&self.ctx, appearance, fonts != self.fonts);
        if fonts != self.fonts {
            // They are read again when they are needed.
            self.scripts.clear();
        }
        self.fonts = fonts;
    }

    /// Read fonts for the letters in what was drawn.  Returns whether there
    /// are new ones, for the next drawing.
    fn cover(&mut self, shapes: &[egui::epaint::ClippedShape]) -> bool {
        let mut missing = Vec::new();
        shapes.iter().for_each(|clipped| note_scripts(&clipped.shape, &mut missing));
        let mut added = false;
        for script in missing {
            if self.scripts.contains(&script) {
                continue;
            }
            self.scripts.push(script);
            added |= self.add_font(script);
        }
        added
    }

    fn add_font(&self, script: Script) -> bool {
        let folder = std::env::var_os("WINDIR").map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from).join("Fonts");
        for file in script.files() {
            match std::fs::read(folder.join(file)) {
                Ok(bytes) => {
                    let mut families: Vec<InsertFontFamily> = Vec::new();
                    for font in [font::regular, font::semibold, font::bold, font::light, font::display] {
                        let family = font(13.0).family;
                        if families.iter().all(|f| f.family != family) {
                            families.push(InsertFontFamily { family, priority: FontPriority::Lowest });
                        }
                    }
                    self.ctx.add_font(FontInsert::new(file, FontData::from_owned(bytes), families));
                    tracing::debug!(file, ?script, "font read");
                    return true;
                }
                Err(error) => tracing::debug!(file, %error, "font not read"),
            }
        }
        tracing::warn!(?script, "Windows has no font for some letters; they show as boxes");
        false
    }

    /// The context that pictures belong to.
    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Where the things on a panel are.
    pub fn marks(&self, panel: Panel) -> Marks {
        ui::marks(&self.ctx, panel.view())
    }

    /// Draw a panel into its canvas, which has to be the same one every time:
    /// it is only painted when something changed.  `time` is in seconds and only goes
    /// forward.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        panel: Panel,
        time: f64,
        events: Vec<Event>,
        state: &State,
        act: &mut Vec<Action>,
    ) -> Result<Drawn, GpuError> {
        let view = panel.view();
        let info = ViewportInfo { native_pixels_per_point: Some(PIXELS_PER_POINT), focused: Some(true), ..Default::default() };
        let input = RawInput {
            viewport_id: view,
            viewports: std::iter::once((view, info)).collect(),
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, panel.size())),
            max_texture_side: Some(8192),
            time: Some(time),
            events,
            focused: true,
            ..Default::default()
        };
        // egui may draw it twice to get sizes right.
        let mut first = true;
        let output = self.ctx.run(input, |ctx| {
            let mut wanted = Vec::new();
            panel.draw(ctx, state, &mut wanted);
            if std::mem::take(&mut first) {
                act.append(&mut wanted);
            }
        });
        let new_font = self.cover(&output.shapes);
        self.painter.update(gpu, &output.textures_delta)?;
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        // Another picture under the same number would look the same here.
        let new_pictures = output.textures_delta.set.iter().any(|(_, delta)| delta.is_whole());
        let changed = new_pictures || !self.painted.get(&panel).is_some_and(|before| is_same(before, &shapes));
        let painted = if changed { self.painter.paint(gpu, canvas, &shapes, output.pixels_per_point) } else { Ok(()) };
        self.painter.forget(&output.textures_delta.free);
        painted?;
        if changed {
            self.painted.insert(panel, shapes);
        }
        let delay = output.viewport_output.get(&view).map_or(Duration::MAX, |v| v.repaint_delay);
        Ok(Drawn { changed, good_for: if new_font { Duration::ZERO } else { delay } })
    }
}

fn note_scripts(shape: &Shape, missing: &mut Vec<Script>) {
    match shape {
        Shape::Text(text) => {
            for script in text.galley.job.text.chars().filter_map(Script::of) {
                if !missing.contains(&script) {
                    missing.push(script);
                }
            }
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| note_scripts(shape, missing)),
        _ => {}
    }
}

/// Everything that decides which fonts are loaded; loading them takes a
/// while.
fn font_choice(appearance: &Appearance) -> String {
    format!("{:?}", appearance.look.font)
}
