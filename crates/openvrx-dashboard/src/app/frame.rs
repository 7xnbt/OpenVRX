//! One frame: where everything is, what the hands point at, what is drawn
//! again, and what is shown.

use std::time::{Duration, Instant};

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};
use glam::{Quat, Vec2, Vec3};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_core::components::HapticEvent;
use openvrx_ipc::session::{AppRequest, OverlayState};
use openvrx_ipc::shared::{Placement, RoomOrigins, DEVICE_POSE_VALID};

use super::screens::Away;
use super::{typing, App, APPEARING};
use crate::aim::Eye;
use crate::cues::Click;
use crate::easel::Panel;
use crate::geometry::{Ray, Surface};
use crate::hands::HandState;
use crate::placement::{Arrangement, Drag, Follower, Stand, BAR, KEYBOARD, METRES_PER_POINT, POPOVER};
use crate::places::Places;
use crate::pointer::{Change, Part, Pointing, Touch};
use crate::screen::{STRIP, STRIP_USED};
use crate::remote::surface_of;
use crate::stage::{hang_on, lay_on, order, Stage, Trouble};
use crate::state::{Page, Popover};
use crate::ui::{has_controls, BAR_PLACE, CONTROLS_PLACE, HANDLE, KEYBOARD_PLACE, PAGE_AREA, POPOVER_PLACE, RAIL_PLACE, STRIP_HANDLE, STRIP_PLACE};

/// The whole of a picture.
pub(super) const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Without tracking the dashboard appears in the middle of the room after
/// this time.
const LOST: f32 = 0.5;
/// A pointer that moves by less than this, in points, is at rest, and
/// nothing has to be drawn again.
const STILL: f32 = 0.25;
/// How far a stick moves the dashboard while it is held, per second.
const PUSH: f32 = 1.1;
/// What is left of the light of a desktop whose picture stands still.
const FROZEN: f32 = 0.2;
/// Felt when the pointer comes to a button, and when it clicks.
pub(super) const TICK: HapticEvent = HapticEvent { duration_secs: 0.006, frequency_hz: 0.0, amplitude: 0.18 };
pub(super) const CLICK: HapticEvent = HapticEvent { duration_secs: 0.018, frequency_hz: 0.0, amplitude: 0.45 };

/// Where everything is in a frame.
#[derive(Default)]
pub(super) struct Scene {
    /// The panels that are shown.
    panels: Vec<(Panel, Surface)>,
    /// The desktop or the page of another program.
    page: Option<Surface>,
    /// The desktop away from the panel, whether that is in front of the
    /// dashboard, and the corner to pull it by.
    away: Option<Away>,
    pub(super) near: bool,
    pub(super) corner: Option<Surface>,
    pub(super) places: Places,
    arrangement: Option<Arrangement>,
}

pub(super) fn part_of(panel: Panel) -> Part {
    match panel {
        Panel::Main => Part::Panel,
        Panel::Bar => Part::Bar,
        Panel::Popover => Part::Popover,
        Panel::Keyboard => Part::Keyboard,
        Panel::Notice => Part::Notice,
        Panel::Rail => Part::Rail,
        Panel::Controls => Part::Controls,
        Panel::Strip => Part::Strip,
    }
}

fn panel_of(part: Part) -> Option<Panel> {
    Panel::ALL.into_iter().find(|panel| part_of(*panel) == part)
}

/// What is drawn over what, and so what a ray meets first too.  `near`: the
/// desktop away from the panel is in front of the dashboard.
fn order_of(part: Part, near: bool) -> u32 {
    match part {
        Part::Panel => order::PANEL,
        Part::Page => order::PAGE,
        Part::Rail => order::RAIL,
        Part::Controls => order::CONTROLS,
        Part::Bar => order::BAR,
        Part::Popover => order::POPOVER,
        Part::Keyboard => order::KEYBOARD,
        Part::Notice => order::NOTICE,
        Part::Desktop if near => order::NEAR_SCREEN,
        Part::Desktop => order::SCREEN,
        Part::Strip | Part::Corner if near => order::NEAR_STRIP,
        Part::Strip | Part::Corner => order::STRIP,
        // They have an order of their own, behind all of these.
        Part::World(_) => 0,
    }
}

impl App {
    /// Draw and show a frame that is seen at `time`.
    pub(super) fn frame(&mut self, stage: &mut Stage, time: u64) -> Result<(), Trouble> {
        let now = Instant::now();
        // The time between two pictures, not between two times this thread
        // woke up, which is never the same.
        let shown = time.checked_sub(self.last_shown).map(|passed| passed as f32 * 1e-9).filter(|passed| (1e-4..0.1).contains(passed));
        let seconds = shown.unwrap_or_else(|| now.duration_since(self.last).as_secs_f32()).clamp(5e-4, 0.1);
        (self.last, self.last_shown) = (now, time);
        let room = self.link.block().room.load();
        let pose = self.link.device_pose(0);
        self.view.head = pose.has(DEVICE_POSE_VALID).then(|| pose.predict(time)).filter(Placement::is_finite).or(self.view.head);
        if let Some(head) = &self.view.head {
            let eye = head.translation();
            self.view.eye = self.view.eyes.get_or_insert_with(|| Eye::at(eye)).next(eye, seconds);
        }
        self.settle(&room, pose.has(DEVICE_POSE_VALID), seconds);
        // The IPD stands in for the message meanwhile, which waits.
        let reading = self.state.notice.is_some() && self.state.ipd.is_none();
        self.notices.pass(self.view.open, if reading { seconds } else { 0.0 });
        for notice in self.notices.take_finished() {
            self.tell(AppRequest::RemoveNotice { notice });
        }
        if self.state.keyboard.is_some() {
            self.refresh_layout();
        }
        if self.view.open && self.look.refresh_sometimes(&self.state.config.dashboard) {
            stage.easel.restyle(self.look.appearance());
            self.view.dirty = true;
        }
        if self.state.advanced != self.look.advanced() {
            self.state.advanced = self.look.advanced();
            self.view.dirty = true;
        }

        self.settle_screen(seconds);
        self.hold_desktop(time, seconds);
        let scene = self.arrange(stage, &room, time, seconds);
        let needed = !scene.places.is_empty() || self.holds_inputs();
        let mut states = if needed { self.hands.read(&self.link, time) } else { Vec::new() };
        self.use_directly(&scene, &mut states, seconds);
        let mut pointing = self.point(&scene, &states, seconds);
        pointing.scroll *= self.scrolling();
        self.point_at_desktop(&pointing, seconds);
        self.point_at_programs(&pointing);
        let mut events = self.point_at_panels(stage, &pointing);
        self.type_with_hands(stage, &states, &pointing, now);
        self.drag(&scene, &pointing, seconds);
        self.bring_forward(&pointing);
        self.drag_screen(&pointing, seconds);
        // The room is only worked on with the dashboard.
        self.follow_room(if self.view.open { &states } else { &[] }, &pointing, now);

        self.draw_desktop(stage)?;
        let clicks = self.draw(stage, &scene, &room, now, &mut events)?;
        self.state.fingers.iter_mut().for_each(|finger| finger.tapped = false);
        self.feel(stage, &pointing);
        self.place_page(stage, &scene, &room)?;
        self.show_hands(stage, &scene, &pointing, &room)?;
        if self.probe.is_some() {
            let parts = scene.panels.iter().map(|(panel, surface)| (part_of(*panel), *surface));
            let desktop = scene.away.map(|away| (Part::Desktop, away.desktop));
            let others = [scene.page.map(|s| (Part::Page, s)), desktop, scene.corner.map(|s| (Part::Corner, s))];
            self.publish_probe(Some(parts.chain(others.into_iter().flatten()).collect()), stage);
        }
        self.click_away(&pointing);
        for click in clicks {
            let cue = click.cue();
            for action in click.actions {
                self.cues.changed_by(&action);
                self.act(action);
            }
            // What came of it counts more, and so do the settings as they
            // are now.
            self.hear_problem();
            self.cues.play(cue, &self.state.config.audio, now);
        }
        self.cues.let_go(pointing.held, &self.state.config.audio, now);
        Ok(())
    }

    /// What the ray of a hand meets: what is drawn in front, unless that isn't
    /// there for this hand.
    pub(super) fn touch(&self, scene: &Scene, device: u32, ray: &Ray, only: Option<Part>) -> Option<Touch> {
        scene.places.find(ray, self.view.eye, only, &|part| !self.carries(device, part))
    }

    /// Turn the hands into the pointer.
    fn point(&mut self, scene: &Scene, states: &[HandState], seconds: f32) -> Pointing {
        let mut pointer = std::mem::take(&mut self.pointer);
        let find = |device: u32, ray: &Ray, only: Option<Part>| self.touch(scene, device, ray, only).filter(|touch| self.may_use(device, touch.part));
        let mut pointing = pointer.update(states, seconds, self.state.config.dashboard.desktop.steadiness, &find);
        self.pointer = pointer;
        if !self.view.open && self.typing == typing::For::Desktop {
            // Whoever plays on isn't seen to point past the keyboard.
            pointing.beams.retain(|beam| beam.touch.is_some() || self.direct.who.takes_part(beam.device));
        }
        pointing
    }

    /// How much a stick scrolls, compared to what is usual.  While it moves
    /// something it doesn't.
    fn scrolling(&self) -> f32 {
        let desktop = &self.state.config.dashboard.desktop;
        match self.pc.grip.is_some() || self.view.drag.is_some() {
            true => 0.0,
            false if desktop.scroll_reversed => -desktop.scroll_speed,
            false => desktop.scroll_speed,
        }
    }

    /// Place the dashboard in front of the user once it is known where that
    /// is, and let it appear.
    fn settle(&mut self, room: &RoomOrigins, tracked: bool, seconds: f32) {
        if !self.view.open {
            return;
        }
        if self.view.stand.is_none() {
            self.view.lost = if tracked { 0.0 } else { self.view.lost + seconds };
            let head = match self.view.head {
                Some(head) if tracked || self.view.lost > LOST => head,
                None if self.view.lost > LOST => {
                    let eye = Placement::new(Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
                    TrackingSpace::new(room, 1.0).from_app(Space::Standing, &eye)
                }
                _ => return,
            };
            let (reach, lift) = self.view.moved;
            self.view.stand = Some(Stand { reach, lift, ..Stand::in_front_of(&head) });
        }
        self.view.appearing = (self.view.appearing + seconds / APPEARING).min(1.0);
    }

    /// Work out where everything is.
    fn arrange(&mut self, stage: &Stage, room: &RoomOrigins, time: u64, seconds: f32) -> Scene {
        // Like windows on a desk: what was used last is in front.  What is on
        // a hand always is, and without the dashboard there is nothing else.
        let near = !self.view.open || self.pc.front || self.pc.on_hand.is_some();
        let mut scene = Scene { near, away: self.desktop_away(), ..Scene::default() };
        let marks = |panel: Panel, name: &str| stage.easel.marks(panel).places.get(name).copied();
        let solid = |scene: &mut Scene, panel: Panel, surface: Surface, areas: &[Rect]| {
            let part = part_of(panel);
            scene.places.add_areas(order_of(part, near), part, surface, panel.size(), areas);
            scene.panels.push((panel, surface));
        };
        let add = |scene: &mut Scene, part: Part, surface: Surface| scene.places.add(order_of(part, near), part, surface);
        let config = &self.state.config.dashboard;
        let eased = 1.0 - (1.0 - self.view.appearing).powi(3);
        let arrangement = self.view.stand.filter(|_| self.view.open).map(|stand| Arrangement::new(&stand, config, eased));
        scene.arrangement = arrangement;
        // A hand is never still, and what is on it always looks the same.
        let around = if self.state.desktop.covers { 0.1 } else { 0.0 };
        let covers = arrangement.zip(scene.away).is_some_and(|(dashboard, away)| {
            near && (away.corner.is_none() || dashboard.is_in_line_with(&away.strip, self.view.eye, around))
        });
        let (desktop, alone) = (&mut self.state.desktop, !self.view.open);
        self.view.dirty |= (std::mem::replace(&mut desktop.covers, covers), std::mem::replace(&mut desktop.alone, alone)) != (covers, alone);

        if self.state.notice.is_some() || self.state.ipd.is_some() {
            if let Some(arrangement) = &arrangement {
                let surface = arrangement.above();
                solid(&mut scene, Panel::Notice, surface, &[Rect::from_min_size(Pos2::ZERO, Panel::Notice.size())]);
            } else if let Some(head) = self.view.head.filter(|_| !self.view.open) {
                let steady = Placement::new(self.view.eye, head.rotation());
                let surface = self.view.follower.get_or_insert_with(|| Follower::new(&head)).follow(&steady, seconds);
                // Only to be read: the hands belong to the game.
                scene.panels.push((Panel::Notice, surface));
            }
        }
        if let (Some(popover), Some(arrangement)) = (self.state.popover, &arrangement) {
            let surface = match popover {
                Popover::Menu | Popover::Sure => arrangement.popover_beside(self.view.popover_at),
                Popover::Quick | Popover::Pages => arrangement.popover(self.view.popover_at),
            };
            let areas: Vec<Rect> = marks(Panel::Popover, POPOVER_PLACE).into_iter().collect();
            debug_assert!(areas.iter().all(|a| a.width() <= POPOVER.x + 1.0));
            solid(&mut scene, Panel::Popover, surface, &areas);
        }
        if let Some(away) = scene.away {
            // While the dashboard is closed it can be pointed at if the user
            // wants that, and what belongs to it comes once it is selected.
            let (open, who) = (self.view.open, &self.direct.who);
            let usable = open || config.desktop.usable_in_games && stage.desktop.is_some();
            if usable {
                add(&mut scene, Part::Desktop, away.desktop);
            }
            if usable && (open || who.is_selected()) {
                let handle = self.state.desktop.view.is_screen().then_some(STRIP_HANDLE);
                let areas: Vec<Rect> = marks(Panel::Strip, STRIP_PLACE).into_iter().chain(handle).collect();
                solid(&mut scene, Panel::Strip, away.strip, &areas);
                if let Some(corner) = away.corner {
                    add(&mut scene, Part::Corner, corner);
                }
            } else if who.buttons() > 0.0 {
                scene.panels.push((Panel::Strip, away.strip));
            }
            scene.corner = away.corner.filter(|_| open || usable && who.is_near());
        }
        let typed_on = self.screen_to_type_on(arrangement.as_ref());
        if self.state.keyboard.is_some() {
            if let Some(surface) = self.keyboard_place(room, arrangement.as_ref(), typed_on.as_ref()) {
                let areas: Vec<Rect> = marks(Panel::Keyboard, KEYBOARD_PLACE).into_iter().collect();
                solid(&mut scene, Panel::Keyboard, surface, &areas);
            }
        }
        if let Some(arrangement) = arrangement.as_ref().filter(|_| self.state.keyboard.is_none() || typed_on.is_some()) {
            // Above it only names of buttons appear, and below it is nothing
            // but the handle.
            let areas: Vec<Rect> = marks(Panel::Bar, BAR_PLACE).into_iter().chain([HANDLE]).collect();
            solid(&mut scene, Panel::Bar, arrangement.bar, &areas);
        }
        let device = |index: u32| {
            let pose = self.link.device_pose(index);
            pose.has(DEVICE_POSE_VALID).then(|| pose.predict(time)).filter(Placement::is_finite)
        };
        if let Some(arrangement) = &arrangement {
            let areas: Vec<Rect> = [RAIL_PLACE, "menu"].iter().filter_map(|name| marks(Panel::Rail, name)).collect();
            solid(&mut scene, Panel::Rail, arrangement.rail, &areas);
            if has_controls(&self.state) {
                let areas: Vec<Rect> = marks(Panel::Controls, CONTROLS_PLACE).into_iter().collect();
                solid(&mut scene, Panel::Controls, arrangement.controls, &areas);
            }
            scene.page = self.page_aspect().map(|aspect| arrangement.page(PAGE_AREA, aspect));
            // What went wrong lies over the page, and has to be reachable.
            if let Some(page) = scene.page.filter(|_| self.state.problem.is_none()) {
                add(&mut scene, Part::Page, page);
            }
            add(&mut scene, Part::Panel, arrangement.panel);
            scene.panels.push((Panel::Main, arrangement.panel));
        }
        for target in self.programs.targets.iter().filter(|t| self.view.open || t.input.always) {
            if let Some(surface) = surface_of(target, room, &device) {
                scene.places.add_world(target.overlay, surface);
            }
        }
        scene
    }

    /// The desktop in the room, while the keyboard types there and belongs
    /// before it: beside the dashboard nobody would see the keyboard and what
    /// it writes.  Before and behind that the bar's place is as good.
    fn screen_to_type_on(&self, arrangement: Option<&Arrangement>) -> Option<Away> {
        let types = self.state.keyboard.is_some() && self.typing == typing::For::Desktop && self.state.desktop.view.is_screen();
        let screen = self.desktop_away().filter(|_| types)?;
        // While somebody moves it nobody knows where it will be.
        let is_beside = || self.pc.grip.is_none() && arrangement.is_none_or(|all| all.is_beside(&screen.desktop, self.view.eye));
        (self.view.keys.is_some() || is_beside()).then_some(screen)
    }

    /// Where the keyboard is: where the program wants it, before the `screen`
    /// it types on, in the bar's place, or in front of the user.
    fn keyboard_place(&mut self, room: &RoomOrigins, arrangement: Option<&Arrangement>, screen: Option<&Away>) -> Option<Surface> {
        if let typing::For::Program(request) = &self.typing {
            if let Some(rows) = &request.transform {
                let placement = TrackingSpace::new(room, 1.0).from_app(Space::Standing, &Placement::from_rows(rows));
                return Some(Surface { placement, size: Vec2::new(KEYBOARD.x, KEYBOARD.y) * METRES_PER_POINT, curvature: 0.0 });
            }
        }
        if self.view.open && screen.is_none() {
            return arrangement.map(|a| a.keyboard);
        }
        // It stays where it was when it opened.
        let head = self.view.head?;
        let config = &self.state.config.dashboard;
        let stand = self.view.keys.unwrap_or_else(|| match screen {
            Some(screen) => {
                let end = screen.strip.point(Vec2::new(0.5, STRIP_USED / STRIP.y));
                Stand::to_type_on(screen.desktop.placement.translation(), end, &head, config)
            }
            None => Stand::in_front_of(&head),
        });
        self.view.keys = Some(stand);
        Some(Arrangement::new(&stand, config, 1.0).keyboard)
    }

    /// Width relative to height of what lies over the main panel.
    fn page_aspect(&self) -> Option<f32> {
        match self.state.page {
            Page::Desktop if self.state.desktop.shown && !self.state.desktop.view.is_out() => {
                let [width, height] = self.monitor()?.size();
                Some(width as f32 / height.max(1) as f32)
            }
            Page::Other(_) => self.state.other()?.aspect.map(|height| 1.0 / height),
            _ => None,
        }
    }

    /// The pointer as egui's mouse.
    fn point_at_panels(&mut self, stage: &Stage, pointing: &Pointing) -> [Vec<Event>; Panel::ALL.len()] {
        let mut events: [Vec<Event>; Panel::ALL.len()] = Default::default();
        // Nobody needs a mouse to type.
        let on = pointing.touch.filter(|touch| touch.part != Part::Keyboard).and_then(|touch| {
            let panel = panel_of(touch.part)?;
            let (uv, size) = (touch.hit.uv, panel.size());
            let at = egui::pos2(uv.x * size.x, uv.y * size.y);
            Some((panel, at, stage.easel.marks(panel).buttons))
        });
        if let Some((old, _)) = self.view.over.filter(|(old, _)| on.as_ref().map(|(panel, ..)| panel) != Some(old)) {
            events[old as usize].push(Event::PointerGone);
            self.view.snap.leave();
        }
        let Some((panel, at, buttons)) = on else {
            self.view.over = None;
            return events;
        };
        let events_here = &mut events[panel as usize];
        let at = self.view.snap.place(at, &buttons, pointing.held);
        let rests = self.view.over.filter(|(old, before)| *old == panel && before.distance(at) < STILL);
        if rests.is_none() {
            events_here.push(Event::PointerMoved(at));
        }
        let at = rests.map_or(at, |(_, before)| before);
        self.view.over = Some((panel, at));
        if let Some(change) = pointing.primary {
            let pressed = change == Change::Pressed;
            events_here.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
        if pointing.scroll != Vec2::ZERO && self.view.drag.is_none() {
            let delta = egui::vec2(pointing.scroll.x, pointing.scroll.y);
            events_here.push(Event::MouseWheel { unit: MouseWheelUnit::Point, delta, modifiers: Modifiers::NONE });
        }
        events
    }

    /// Every hand on the keyboard types on its own.
    fn type_with_hands(&mut self, stage: &Stage, states: &[HandState], pointing: &Pointing, now: Instant) {
        let size = Panel::Keyboard.size();
        let at = |device: u32| {
            let uv = pointing.beams.iter().find(|beam| beam.device == device && beam.types())?.touch?.hit.uv;
            Some(egui::pos2(uv.x * size.x, uv.y * size.y))
        };
        let typed = self.fingers.update(states, at, &stage.easel.marks(Panel::Keyboard).buttons);
        for (device, pressed) in typed.felt {
            self.hands.vibrate(&self.link, device, if pressed { CLICK } else { TICK });
        }
        self.state.fingers = typed.fingers;
        if typed.changed {
            if let Some(due) = &mut self.view.shown[Panel::Keyboard as usize] {
                *due = now;
            }
        }
    }

    /// Move the dashboard by its handle.
    fn drag(&mut self, scene: &Scene, pointing: &Pointing, seconds: f32) {
        let config = &self.state.config.dashboard;
        if let (Some(Change::Pressed), Some((Panel::Bar, at)), Some(touch), Some(ray), Some(stand), Some(_)) =
            (pointing.primary, self.view.over, pointing.touch, pointing.ray, self.view.stand, &scene.arrangement)
        {
            if HANDLE.contains(at) {
                self.view.drag = Some(Drag::begin(stand, &ray, touch.hit.distance, config));
            }
        }
        if !pointing.held {
            self.view.drag = None;
        }
        if let (Some(drag), Some(ray)) = (&mut self.view.drag, pointing.ray) {
            drag.push((pointing.stick.y * PUSH * seconds).exp_m1());
            let stand = drag.follow(&ray);
            self.view.moved = (stand.reach, stand.lift);
            self.view.stand = Some(stand);
        }
    }

    /// Draw the panels that need it, and show all that are there.  Returns
    /// what the user clicked.
    fn draw(
        &mut self,
        stage: &mut Stage,
        scene: &Scene,
        room: &RoomOrigins,
        now: Instant,
        events: &mut [Vec<Event>; Panel::ALL.len()],
    ) -> Result<Vec<Click>, Trouble> {
        let mut clicks = Vec::new();
        let Stage { tools, easel, panels, .. } = stage;
        let opacity = |panel: Panel| match panel {
            _ if self.view.open => self.state.config.dashboard.opacity * self.view.appearing,
            Panel::Strip => self.direct.who.buttons(),
            _ => 1.0,
        };
        let opacity = Panel::ALL.map(opacity);
        let dirty = std::mem::take(&mut self.view.dirty);
        let time = now.duration_since(self.start).as_secs_f64();
        for panel in Panel::ALL {
            let index = panel as usize;
            let (sheet, canvas) = &mut panels[index];
            let Some((_, surface)) = scene.panels.iter().find(|(p, _)| *p == panel) else {
                if self.view.shown[index].take().is_some() {
                    sheet.hide()?;
                }
                continue;
            };
            let events = std::mem::take(&mut events[index]);
            let due = self.view.shown[index].is_none_or(|due| due <= now);
            if dirty || due || !events.is_empty() {
                let mut actions = Vec::new();
                let drawn = easel.draw(&tools.gpu, canvas, panel, time, events, &self.state, &mut actions)?;
                if !actions.is_empty() {
                    clicks.push(Click { panel, switched: drawn.switched, actions });
                }
                self.view.shown[index] = now.checked_add(drawn.good_for).or_else(|| now.checked_add(Duration::from_secs(3600)));
                if drawn.changed || !sheet.is_filled() {
                    sheet.publish(tools, canvas)?;
                }
            }
            if sheet.is_waiting() {
                sheet.publish(tools, canvas)?;
            }
            let (opacity, order) = (opacity[index], order_of(part_of(panel), scene.near));
            // What is below the desktop on a hand moves with that.
            let hung = scene.away.and_then(|away| away.hung).filter(|_| panel == Panel::Strip);
            sheet.show(match hung {
                Some((device, _, strip)) => hang_on(device, &strip, sheet.size(), WHOLE, opacity, order),
                None => lay_on(surface, room, sheet.size(), WHOLE, opacity, order),
            })?;
        }
        Ok(clicks)
    }

    /// Let the hand feel buttons.
    fn feel(&mut self, stage: &Stage, pointing: &Pointing) {
        let on_corner = pointing.touch.is_some_and(|touch| touch.part == Part::Corner).then(|| (Panel::Strip, "corner".to_owned()));
        let hovered = self.view.over.and_then(|(panel, _)| Some((panel, stage.easel.marks(panel).hovered?))).or(on_corner);
        let is_new = hovered.is_some() && hovered != self.view.hovered;
        // Pages and overlays of others are felt only when they are clicked.
        let on_other = matches!(pointing.touch.map(|t| t.part), Some(Part::Page | Part::Desktop | Part::World(_)));
        let clicked = pointing.primary == Some(Change::Pressed) && (hovered.is_some() || on_other);
        if let Some(device) = pointing.device {
            if clicked {
                self.hands.vibrate(&self.link, device, CLICK);
            } else if is_new && !pointing.held {
                self.hands.vibrate(&self.link, device, TICK);
            }
        }
        self.view.hovered = hovered;
    }

    /// Show the desktop or another program's page over the main panel, and
    /// programs' icons on the bar.
    fn place_page(&mut self, stage: &mut Stage, scene: &Scene, room: &RoomOrigins) -> Result<(), Trouble> {
        let opacity = self.state.config.dashboard.opacity * self.view.appearing;
        let page = scene.page.filter(|_| self.state.problem.is_none());
        if let Some((sheet, _)) = &mut stage.desktop {
            let bounds = self.pc.bounds(self.state.desktop.zoom);
            let state = match scene.away {
                // Away from the panel it is there also while the dashboard is
                // closed or still appearing.
                Some(away) => {
                    let (opacity, order) = (self.state.config.dashboard.desktop.opacity, order_of(Part::Desktop, scene.near));
                    let state = match away.hung {
                        Some((device, desktop, _)) => hang_on(device, &desktop, sheet.size(), bounds, opacity, order),
                        None => lay_on(&away.desktop, room, sheet.size(), bounds, opacity, order),
                    };
                    // Nobody is to take its last picture for the desktop.
                    let light = if self.state.desktop.problem.is_some() { FROZEN } else { 1.0 };
                    Some(OverlayState { color: [light, light, light, state.color[3]], ..state })
                }
                None => page.filter(|_| self.state.page == Page::Desktop).map(|surface| lay_on(&surface, room, sheet.size(), bounds, opacity, order::PAGE)),
            };
            match state {
                Some(state) => sheet.show(state)?,
                None => sheet.hide()?,
            }
        }
        let mut shown = Vec::new();
        // Of other programs' pictures only the place is the dashboard's
        // business: the runtime keeps the rest as they want it.
        let placed = |surface: &Surface, order: u32| OverlayState { premultiplied: false, ..lay_on(surface, room, [1, 1], WHOLE, opacity, order) };
        if let (Page::Other(overlay), Some(surface)) = (self.state.page, page) {
            self.programs.place(&self.link, overlay, placed(&surface, order::PAGE));
            shown.push(overlay);
        }
        if let Some((_, bar)) = scene.panels.iter().find(|(panel, _)| *panel == Panel::Bar) {
            let marks = stage.easel.marks(Panel::Bar);
            let icons = self.state.others.iter().filter_map(|page| Some((page.icon?, marks.places.get(&format!("page:{}", page.overlay))?)));
            let icons: Vec<(u32, Surface)> = icons
                .map(|(icon, place)| {
                    let square = Rect::from_center_size(place.center(), egui::Vec2::splat(34.0));
                    let corner = |p: Pos2| Vec2::new(p.x / BAR.x, p.y / BAR.y);
                    (icon, bar.part(corner(square.min), corner(square.max), 0.001))
                })
                .collect();
            for (icon, surface) in icons {
                self.programs.place(&self.link, icon, placed(&surface, order::ICON));
                shown.push(icon);
            }
        }
        self.programs.keep_only(&self.link, &shown);
        Ok(())
    }

    /// Clicking somewhere else closes menus, and a keyboard that wants it.
    fn click_away(&mut self, pointing: &Pointing) {
        let part = pointing.touch.map(|t| t.part);
        if pointing.primary == Some(Change::Pressed) && !matches!(part, Some(Part::Popover | Part::Bar | Part::Rail)) && self.state.popover.take().is_some() {
            self.view.dirty = true;
        }
        let modal = matches!(&self.typing, typing::For::Program(request) if request.modal);
        if modal && pointing.pulled && part != Some(Part::Keyboard) {
            self.close_keyboard(false);
        }
    }
}
