//! One frame: where everything is, what the hands point at, what is drawn
//! again, and what is shown.

use std::time::{Duration, Instant};

use egui::{Color32, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};
use openvrx_brand::color::Swatches;
use openvrx_brand::elements::Element;
use openvrx_brand::look::Look;
use openvrx_brand::styled;
use openvrx_brand::theme::palette_of;
use glam::{Quat, Vec2, Vec3};
use openvrx_client::space::{Space, TrackingSpace};
use openvrx_core::components::HapticEvent;
use openvrx_ipc::session::{AppRequest, OverlayState};
use openvrx_ipc::shared::{Placement, RoomOrigins, DEVICE_POSE_VALID};

use super::{typing, App, APPEARING};
use crate::easel::Panel;
use crate::geometry::Surface;
use crate::placement::{Arrangement, Drag, Follower, Stand, BAR, BAR_TOP, KEYBOARD, METRES_PER_POINT, POPOVER};
use crate::places::Places;
use crate::pointer::{Change, Part, Pointing};
use crate::remote::surface_of;
use crate::stage::{beam, hang_on, lay_on, order, Stage, Trouble};
use crate::state::{Action, DesktopView, Page, Popover};
use crate::ui::{has_controls, CONTROLS_PLACE, HANDLE, KEYBOARD_PLACE, PAGE_AREA, POPOVER_PLACE, RAIL_PLACE};

/// The whole of a picture.
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Without tracking the dashboard appears in the middle of the room after
/// this time.
const LOST: f32 = 0.5;
/// The cursor's size for every metre it is away from the eye.
const CURSOR: f32 = 0.013;
/// How far a stick moves the dashboard while it is held, per second.
const PUSH: f32 = 1.1;
/// Colour of the beams with the stock colours.
const LIGHT: [f32; 3] = [0.72, 0.9, 0.96];
/// Opacity of the beam that isn't the mouse.
const ASIDE: f32 = 0.3;

/// Colour of the beams: light with some of the accent in it, the theme's or
/// the one the user picked.
fn light(look: &Look) -> [f32; 3] {
    if look.swatches == Swatches::default() && look.accent.is_none() {
        LIGHT
    } else {
        linear(palette_of(look).accent).map(|c| 0.5 + 0.5 * c)
    }
}

/// A color of the interface as the compositor multiplies with it: linear,
/// with its alpha taken into the channels.
fn linear(color: Color32) -> [f32; 3] {
    let [red, green, blue, alpha] = color.to_srgba_unmultiplied();
    let alpha = f32::from(alpha) / 255.0;
    openvrx_brand::color::Rgb(red, green, blue).to_linear().map(|c| c * alpha)
}

/// Felt when the pointer comes to a button, and when it clicks.
const TICK: HapticEvent = HapticEvent { duration_secs: 0.006, frequency_hz: 0.0, amplitude: 0.18 };
const CLICK: HapticEvent = HapticEvent { duration_secs: 0.018, frequency_hz: 0.0, amplitude: 0.45 };

/// Where everything is in a frame.
#[derive(Default)]
struct Scene {
    /// The panels that are shown.
    panels: Vec<(Panel, Surface)>,
    /// The desktop or the page of another program.
    page: Option<Surface>,
    places: Places,
    arrangement: Option<Arrangement>,
}

fn part_of(panel: Panel) -> Part {
    match panel {
        Panel::Main => Part::Panel,
        Panel::Bar => Part::Bar,
        Panel::Popover => Part::Popover,
        Panel::Keyboard => Part::Keyboard,
        Panel::Notice => Part::Notice,
        Panel::Rail => Part::Rail,
        Panel::Controls => Part::Controls,
    }
}

fn panel_of(part: Part) -> Option<Panel> {
    Panel::ALL.into_iter().find(|panel| part_of(*panel) == part)
}

fn order_of(panel: Panel) -> u32 {
    match panel {
        Panel::Main => order::PANEL,
        Panel::Bar => order::BAR,
        Panel::Popover => order::POPOVER,
        Panel::Keyboard => order::KEYBOARD,
        Panel::Notice => order::NOTICE,
        Panel::Rail => order::RAIL,
        Panel::Controls => order::CONTROLS,
    }
}

impl App {
    /// Draw and show a frame that is seen at `time`.
    pub(super) fn frame(&mut self, stage: &mut Stage, time: u64) -> Result<(), Trouble> {
        let now = Instant::now();
        let seconds = now.duration_since(self.last).as_secs_f32().clamp(5e-4, 0.1);
        self.last = now;
        let room = self.link.block().room.load();
        let pose = self.link.device_pose(0);
        self.view.head = pose.has(DEVICE_POSE_VALID).then(|| pose.predict(time)).filter(Placement::is_finite).or(self.view.head);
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

        let scene = self.arrange(stage, &room, seconds);
        let states = if scene.places.is_empty() { Vec::new() } else { self.hands.read(&self.link, time) };
        let pointing = self.pointer.update(&states, seconds, &|ray, only| scene.places.find(ray, only));
        self.point_at_desktop(&pointing, seconds);
        self.point_at_programs(&pointing);
        let mut events = self.point_at_panels(&pointing);
        self.drag(&scene, &pointing, seconds);
        self.follow_room(&states, &pointing, now);

        self.draw_desktop(stage)?;
        let mut wanted = Vec::new();
        self.draw(stage, &scene, &room, now, &mut events, &mut wanted)?;
        self.feel(stage, &pointing);
        self.place_page(stage, &scene, &room)?;
        self.show_hands(stage, &scene, &pointing, &room)?;
        if self.probe.is_some() {
            let parts = scene.panels.iter().map(|(panel, surface)| (part_of(*panel), *surface));
            self.publish_probe(Some(parts.chain(scene.page.map(|s| (Part::Page, s))).collect()), stage);
        }
        self.click_away(&pointing);
        for action in wanted {
            self.act(action);
        }
        Ok(())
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
    fn arrange(&mut self, stage: &Stage, room: &RoomOrigins, seconds: f32) -> Scene {
        let mut scene = Scene::default();
        let marks = |panel: Panel, name: &str| stage.easel.marks(panel).places.get(name).copied();
        let solid = |scene: &mut Scene, panel: Panel, surface: Surface, areas: &[Rect]| {
            scene.places.add_areas(part_of(panel), surface, panel.size(), areas);
            scene.panels.push((panel, surface));
        };
        let config = &self.state.config.dashboard;
        let eased = 1.0 - (1.0 - self.view.appearing).powi(3);
        let arrangement = self.view.stand.filter(|_| self.view.open).map(|stand| Arrangement::new(&stand, config, eased));
        scene.arrangement = arrangement;

        if self.state.notice.is_some() || self.state.ipd.is_some() {
            if let Some(arrangement) = &arrangement {
                let surface = arrangement.above();
                solid(&mut scene, Panel::Notice, surface, &[Rect::from_min_size(Pos2::ZERO, Panel::Notice.size())]);
            } else if let Some(head) = self.view.head.filter(|_| !self.view.open) {
                let surface = self.view.follower.get_or_insert_with(|| Follower::new(&head)).follow(&head, seconds);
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
        if self.state.keyboard.is_some() {
            if let Some(surface) = self.keyboard_place(room, arrangement.as_ref()) {
                let areas: Vec<Rect> = marks(Panel::Keyboard, KEYBOARD_PLACE).into_iter().collect();
                solid(&mut scene, Panel::Keyboard, surface, &areas);
            }
        } else if let Some(arrangement) = &arrangement {
            // Above it only names of buttons appear, and below it is nothing
            // but the handle.
            let row = Rect::from_min_max(egui::pos2(0.0, BAR_TOP), egui::pos2(BAR.x, HANDLE.top()));
            solid(&mut scene, Panel::Bar, arrangement.bar, &[row, HANDLE]);
        }
        let device = |index: u32| {
            let pose = self.link.device_pose(index);
            pose.has(DEVICE_POSE_VALID).then_some(pose.placement)
        };
        // The desktop away from the panel can be used while the dashboard
        // is open; while it is closed the hands belong to the game.
        let on_hand = self.desktop_on_hand().filter(|_| self.view.open).and_then(|(index, surface)| {
            let placement = device(index)?.then(&surface.placement);
            Some(Surface { placement, ..surface })
        });
        let out = self.pc.out.filter(|_| self.view.open && self.state.desktop.view.is_out());
        if let Some(arrangement) = &arrangement {
            let areas: Vec<Rect> = [RAIL_PLACE, "menu"].iter().filter_map(|name| marks(Panel::Rail, name)).collect();
            solid(&mut scene, Panel::Rail, arrangement.rail, &areas);
            if has_controls(&self.state) {
                let areas: Vec<Rect> = marks(Panel::Controls, CONTROLS_PLACE).into_iter().collect();
                solid(&mut scene, Panel::Controls, arrangement.controls, &areas);
            }
            // Like it is drawn: on a hand it is over the main panel.
            if let Some(surface) = on_hand {
                scene.places.add(Part::Desktop, surface);
            }
            scene.page = self.page_aspect().map(|aspect| arrangement.page(PAGE_AREA, aspect));
            // What went wrong lies over the page, and has to be reachable.
            if let Some(page) = scene.page.filter(|_| self.state.problem.is_none()) {
                scene.places.add(Part::Page, page);
            }
            scene.places.add(Part::Panel, arrangement.panel);
            scene.panels.insert(0, (Panel::Main, arrangement.panel));
        }
        // Anywhere else it is behind the dashboard.
        if let Some(surface) = out.filter(|_| on_hand.is_none()) {
            scene.places.add(Part::Desktop, surface);
        }
        for target in self.programs.targets.iter().filter(|t| self.view.open || t.input.always) {
            if let Some(surface) = surface_of(target, room, &device) {
                scene.places.add_world(target.overlay, surface);
            }
        }
        scene
    }

    /// Where the keyboard is: where the program wants it, in the bar's place,
    /// or in front of the user.
    fn keyboard_place(&mut self, room: &RoomOrigins, arrangement: Option<&Arrangement>) -> Option<Surface> {
        if let typing::For::Program(request) = &self.typing {
            if let Some(rows) = &request.transform {
                let placement = TrackingSpace::new(room, 1.0).from_app(Space::Standing, &Placement::from_rows(rows));
                return Some(Surface { placement, size: Vec2::new(KEYBOARD.x, KEYBOARD.y) * METRES_PER_POINT, curvature: 0.0 });
            }
        }
        if self.view.open {
            return arrangement.map(|a| a.keyboard);
        }
        // It stays where it was when it opened.
        let head = self.view.head?;
        let stand = *self.view.stand.get_or_insert_with(|| Stand::in_front_of(&head));
        Some(Arrangement::new(&stand, &self.state.config.dashboard, 1.0).keyboard)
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
    fn point_at_panels(&mut self, pointing: &Pointing) -> [Vec<Event>; Panel::ALL.len()] {
        let mut events: [Vec<Event>; Panel::ALL.len()] = Default::default();
        let on = pointing.touch.and_then(|touch| {
            let panel = panel_of(touch.part)?;
            let (uv, size) = (touch.hit.uv, panel.size());
            Some((panel, egui::pos2(uv.x * size.x, uv.y * size.y)))
        });
        if let Some((old, _)) = self.view.over.filter(|(old, _)| on.map(|(panel, _)| panel) != Some(*old)) {
            events[old as usize].push(Event::PointerGone);
        }
        let Some((panel, at)) = on else {
            self.view.over = None;
            return events;
        };
        let events_here = &mut events[panel as usize];
        if !self.view.over.is_some_and(|(old, before)| old == panel && before.distance(at) < 0.05) {
            events_here.push(Event::PointerMoved(at));
        }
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
            drag.push(pointing.stick.y * PUSH * seconds);
            let stand = drag.follow(&ray);
            self.view.moved = (stand.reach, stand.lift);
            self.view.stand = Some(stand);
        }
    }

    /// Draw the panels that need it, and show all that are there.
    fn draw(
        &mut self,
        stage: &mut Stage,
        scene: &Scene,
        room: &RoomOrigins,
        now: Instant,
        events: &mut [Vec<Event>; Panel::ALL.len()],
        act: &mut Vec<Action>,
    ) -> Result<(), Trouble> {
        let Stage { tools, easel, panels, .. } = stage;
        let opacity = if self.view.open { self.state.config.dashboard.opacity * self.view.appearing } else { 1.0 };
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
                let drawn = easel.draw(&tools.gpu, canvas, panel, time, events, &self.state, act)?;
                self.view.shown[index] = now.checked_add(drawn.good_for).or_else(|| now.checked_add(Duration::from_secs(3600)));
                if drawn.changed || !sheet.is_filled() {
                    sheet.publish(tools, canvas)?;
                }
            }
            if sheet.is_waiting() {
                sheet.publish(tools, canvas)?;
            }
            sheet.show(lay_on(surface, room, sheet.size(), WHOLE, opacity, order_of(panel)))?;
        }
        Ok(())
    }

    /// Let the hand feel buttons.
    fn feel(&mut self, stage: &Stage, pointing: &Pointing) {
        let hovered = self.view.over.and_then(|(panel, _)| Some((panel, stage.easel.marks(panel).hovered?)));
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
        let on_hand = self.desktop_on_hand();
        if let Some((sheet, _)) = &mut stage.desktop {
            let bounds = self.pc.bounds(self.state.desktop.zoom);
            // Away from the panel it is as clear as the dashboard is, also
            // while the dashboard is closed or still appearing.
            let out_opacity = self.state.config.dashboard.opacity;
            let state = match self.state.desktop.view {
                DesktopView::Panel => {
                    page.filter(|_| self.state.page == Page::Desktop).map(|surface| lay_on(&surface, room, sheet.size(), bounds, opacity, order::PAGE))
                }
                // Behind the dashboard, which would be covered otherwise:
                // a detached one is where the main panel was.
                DesktopView::Theater | DesktopView::Detached => {
                    self.pc.out.map(|surface| lay_on(&surface, room, sheet.size(), bounds, out_opacity, order::SCREEN))
                }
                DesktopView::LeftHand | DesktopView::RightHand => {
                    on_hand.map(|(device, surface)| hang_on(device, &surface, sheet.size(), bounds, out_opacity, order::PAGE))
                }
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

    /// Show the beams and the cursor.
    fn show_hands(&mut self, stage: &mut Stage, scene: &Scene, pointing: &Pointing, room: &RoomOrigins) -> Result<(), Trouble> {
        let own = self.view.open || self.state.keyboard.is_some();
        let eye = self.view.head.map_or(Vec3::new(0.0, 1.6, 0.0), |head| head.translation());
        let reach = self.state.config.dashboard.laser_length;
        let opacity = if self.view.open { self.view.appearing } else { 1.0 };
        let (beam_style, cursor_style) = (styled::of(Element::DashBeam), styled::of(Element::DashCursor));
        let light = if beam_style.has_accent() { linear(beam_style.accent(Color32::WHITE)) } else { light(&self.look.appearance().look) };
        for (index, sheet) in stage.beams.iter_mut().enumerate() {
            // In a game a beam is only seen when it points at something.
            match pointing.beams.get(index).filter(|b| own || b.touch.is_some()) {
                Some(hand) => {
                    let length = hand.touch.map_or(reach, |t| t.hit.distance);
                    let strength = opacity * beam_style.opacity() * if hand.leads { 1.0 } else { ASIDE };
                    let color = [light[0], light[1], light[2], strength];
                    let mut state = beam(hand.device, &hand.pose, &hand.ray, length, eye, color);
                    // A wider beam keeps its picture's proportions across.
                    state.width_m *= beam_style.scale();
                    state.texel_aspect *= beam_style.scale();
                    sheet.show(state)?;
                }
                None => sheet.hide()?,
            }
        }
        let touch = pointing.touch.filter(|t| !self.has_own_cursor(t.part));
        let place = touch.and_then(|t| Some(scene.places.surface(t.part)?.pose_at(t.hit.uv)));
        match place {
            Some(place) => {
                let placement = place.then(&Placement::new(Vec3::Z * 0.003, Quat::IDENTITY));
                let size = (eye.distance(placement.translation()) * CURSOR).clamp(0.006, 0.08) * cursor_style.scale();
                let surface = Surface { placement, size: Vec2::splat(size), curvature: 0.0 };
                let mut state = lay_on(&surface, room, stage.cursor.size(), WHOLE, opacity, order::CURSOR);
                if cursor_style.has_accent() {
                    let [red, green, blue] = linear(cursor_style.accent(Color32::WHITE));
                    state.color = [red, green, blue, opacity];
                }
                stage.cursor.show(state)
            }
            None => stage.cursor.hide(),
        }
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

#[cfg(test)]
mod tests {
    use openvrx_brand::color::Rgb;
    use openvrx_brand::look::DashboardColors;

    use super::*;

    #[test]
    fn the_beams_have_the_accent_the_user_sees() {
        let of = |look: Look, colors| light(&look.in_headset(colors));
        for colors in DashboardColors::ALL {
            assert_eq!(of(Look::default(), colors), LIGHT, "as ever with the stock colours, {colors:?}");
            // Only the accent is another one, or only the swatches are.
            let picked = of(Look { accent: Some(Rgb(220, 40, 40)), ..Look::default() }, colors);
            let sun = Rgb(0xEF, 0xA3, 0x7A);
            let themed = of(Look { swatches: Swatches { sky: sun, slate: sun, ..Swatches::COASTAL }, ..Look::default() }, colors);
            for [red, _, blue] in [picked, themed] {
                assert!(red > blue + 0.05, "{colors:?}: {red} {blue}");
            }
        }
    }
}
