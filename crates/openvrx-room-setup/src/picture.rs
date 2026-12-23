//! Pictures of the room for the PC app and the dashboard, so that both show
//! the same: the room from above, the heights in it from the side, and the
//! two kinds of play area to pick from.

use egui::epaint::{Mesh, PathShape, Shape};
use egui::{pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Stroke, Vec2 as Size};
use glam::Vec2;
use openvrx_brand::theme::{font, mix, palette, with_alpha};
use openvrx_brand::{icons, metrics};

use crate::rectangle::{extent, turned};
use crate::wizard::AREA_FOR_GAMES;
use crate::{length_text, RoomSetup, SpaceKind, Wizard};

/// The least that a map shows, in metres: an empty room isn't a speck.
const LEAST_M: f32 = 2.6;
/// Space around everything on a map, in points.
const AROUND: f32 = 44.0;
/// A second line of the legend takes so much of the height, in points.
const LEGEND: f32 = 28.0;
/// How far beside the edge its sizes are, in points.
const BESIDE: f32 = 26.0;

/// The room from above.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Map {
    /// The boundary's corners.
    pub edge: Vec<Vec2>,
    /// That is a circle, as wide as it is deep.
    pub round: bool,
    /// The rectangle programs get, when it is shown on its own.
    pub area: Option<[Vec2; 4]>,
    /// That rectangle reaches past the boundary.
    pub area_wrong: bool,
    /// Where the front is: the middle of the play area, how far the edge is
    /// from there, and its heading.
    pub front: Option<(Vec2, f32, f32)>,
    /// A line that is being drawn.
    pub line: Vec<Vec2>,
    /// The line can't be used.
    pub wrong: bool,
    /// Corners that were marked.
    pub marks: Vec<Vec2>,
    /// Where the user is and the heading.
    pub user: Option<(Vec2, f32)>,
    /// Where the controllers are.
    pub hands: Vec<Vec2>,
    /// Write how long the sides are.
    pub sizes: bool,
}

impl Map {
    /// A room that is set up, or an empty one.
    pub fn of(room: &RoomSetup) -> Self {
        let edge = room.shown_boundary();
        if edge.is_empty() {
            return Self::default();
        }
        let middle = Vec2::new(room.play_area_center.x, room.play_area_center.z);
        let round = room.stationary_radius().is_some();
        let own_area = room.chaperone.len() >= 3 && !round;
        Self {
            edge,
            round,
            area: own_area.then(|| room.play_area_corners()),
            area_wrong: !room.play_area_fits(),
            front: Some((middle, room.stationary_radius().unwrap_or(room.play_area_size.y / 2.0), room.play_area_yaw)),
            ..Self::default()
        }
    }

    /// What a setup has so far.  `pointed` is the place on the floor that a
    /// controller means.
    pub fn of_wizard(wizard: &Wizard, pointed: Option<Vec2>) -> Self {
        if wizard.has_edge() {
            return Self { sizes: true, ..Self::of(&wizard.preview()) };
        }
        Self { line: wizard.outline(pointed), wrong: wizard.is_wrong(), marks: wizard.marks().to_vec(), ..Self::default() }
    }

    /// Paint it.  Text is `text` points large.
    pub fn paint(&self, painter: &Painter, rect: Rect, text: f32) {
        let p = palette();
        painter.rect_filled(rect, metrics::corner(6), p.well);
        let painter = &painter.with_clip_rect(rect.shrink(2.0).intersect(painter.clip_rect()));
        let view = self.view(rect);
        let grid = Stroke::new(1.0, with_alpha(p.stroke, 0.7));
        // A line every metre of the room.
        let reach = |points: f32| (points / view.scale / 2.0).ceil() as i32 + 1;
        for i in -reach(rect.width()).min(60)..=reach(rect.width()).min(60) {
            painter.vline(view.at(Vec2::new(view.middle.x.round() + i as f32, 0.0)).x, rect.y_range(), grid);
        }
        for i in -reach(rect.height()).min(60)..=reach(rect.height()).min(60) {
            painter.hline(rect.x_range(), view.at(Vec2::new(0.0, view.middle.y.round() + i as f32)).y, grid);
        }
        let edge: Vec<Pos2> = self.edge.iter().map(|c| view.at(*c)).collect();
        if edge.len() >= 3 {
            fill(painter, &edge, with_alpha(p.accent, 0.12));
            painter.add(Shape::closed_line(edge, Stroke::new(3.0, p.accent)));
        }
        if let Some([a, b, c, d]) = self.area.map(|area| area.map(|corner| view.at(corner))) {
            let color = if self.area_wrong { p.warn } else { with_alpha(p.text_strong, 0.55) };
            painter.extend(Shape::dashed_line(&[a, b, c, d, a], Stroke::new(2.0, color), 9.0, 7.0));
        }
        if let Some((middle, half, yaw)) = self.front {
            let ahead = Vec2::new(-yaw.sin(), -yaw.cos());
            // Above the middle of the front edge, outside.
            arrow(painter, view.at(middle + ahead * half) + vec2(ahead.x, ahead.y) * 24.0, yaw, 13.0, p.accent);
        }
        self.paint_line(painter, &view);
        for hand in &self.hands {
            painter.circle(view.at(*hand), 7.0, p.text_dim, Stroke::new(2.0, p.well));
        }
        if let Some((at, yaw)) = self.user {
            person(painter, view.at(at), yaw);
        }
        if self.sizes {
            self.paint_sizes(painter, &view, text);
        }
        if self.edge.is_empty() && self.line.is_empty() && self.marks.is_empty() && self.hands.is_empty() && self.user.is_none() {
            label(painter, rect.center(), Align2::CENTER_CENTER, "Nothing is tracked yet", text, p.text_dim);
        }
        let legend = pos2(rect.left() + 14.0, rect.bottom() - 12.0);
        let legend = label(painter, legend, Align2::LEFT_BOTTOM, "One square is 1 m (3.3 ft)", text, p.text_dim);
        if self.area.is_some() {
            label(painter, legend.left_top() - vec2(0.0, 5.0), Align2::LEFT_BOTTOM, &format!("Dashed: {}", AREA_FOR_GAMES.to_lowercase()), text, p.text_dim);
        }
    }

    fn paint_line(&self, painter: &Painter, view: &View) {
        let p = palette();
        let color = if self.wrong { p.bad } else { p.accent };
        if self.line.len() >= 2 {
            painter.add(Shape::line(self.line.iter().map(|at| view.at(*at)).collect(), Stroke::new(4.0, color)));
        }
        if let Some(start) = self.line.first().filter(|_| self.marks.is_empty()) {
            painter.circle(view.at(*start), 8.0, p.well, Stroke::new(3.0, color));
        }
        for (index, mark) in self.marks.iter().enumerate() {
            painter.circle(view.at(*mark), 12.0, p.accent, Stroke::new(3.0, p.well));
            painter.text(view.at(*mark), Align2::CENTER_CENTER, index + 1, font::semibold(13.0), p.accent_ink);
        }
    }

    /// How wide and deep it is, along lines beside the edge that are turned
    /// like the play area.
    fn paint_sizes(&self, painter: &Painter, view: &View, text: f32) {
        let p = palette();
        // A circle is as wide in every direction.
        let yaw = self.front.filter(|_| !self.round).map_or(0.0, |(_, _, yaw)| yaw);
        let Some((min, max)) = extent(&self.edge, yaw) else { return };
        let away = BESIDE / view.scale;
        let line = Stroke::new(1.5, p.text_dim);
        let size = |from: Vec2, to: Vec2, out: Vec2| {
            let [from, to] = [from, to].map(|end| view.at(turned(end + out * away, yaw)));
            let across = (to - from).normalized().rot90() * 5.0;
            painter.line_segment([from, to], line);
            for end in [from, to] {
                painter.line_segment([end - across, end + across], line);
            }
            let metres = format!("{:.1} m", from.distance(to) / view.scale);
            label(painter, from + (to - from) / 2.0, Align2::CENTER_CENTER, &metres, text, p.text);
        };
        size(Vec2::new(min.x, max.y), max, Vec2::Y);
        if !self.round {
            size(Vec2::new(max.x, min.y), max, Vec2::X);
        }
    }

    /// Which part of the room is shown, and how large.
    fn view(&self, rect: Rect) -> View {
        let points = || self.edge.iter().chain(&self.line).chain(&self.marks).copied().chain(self.user.map(|(at, _)| at));
        let min = points().reduce(Vec2::min).unwrap_or_default();
        let max = points().reduce(Vec2::max).unwrap_or_default();
        let around = AROUND + if self.sizes { 22.0 } else { 0.0 };
        let rect = if self.area.is_some() { rect.with_max_y(rect.max.y - LEGEND) } else { rect };
        let size = (max - min).max(Vec2::splat(LEAST_M));
        let scale = ((rect.width() - 2.0 * around) / size.x).min((rect.height() - 2.0 * around) / size.y).max(1.0);
        View { center: rect.center(), middle: (min + max) / 2.0, scale }
    }
}

struct View {
    center: Pos2,
    middle: Vec2,
    scale: f32,
}

impl View {
    /// Negative z is ahead, which is up.
    fn at(&self, place: Vec2) -> Pos2 {
        let away = (place - self.middle) * self.scale;
        self.center + vec2(away.x, away.y)
    }
}

/// Text on a ground of its own, or lines would run through it.  Returns
/// where it is.
fn label(painter: &Painter, at: Pos2, align: Align2, text: &str, size: f32, color: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_owned(), font::regular(size), color);
    let place = align.anchor_size(at, galley.size());
    painter.rect_filled(place.expand2(vec2(6.0, 2.0)), metrics::corner(4), palette().well);
    painter.galley(place.min, galley, color);
    place
}

/// An arrow head that points along a heading.
fn arrow(painter: &Painter, at: Pos2, yaw: f32, size: f32, color: Color32) {
    let ahead = vec2(-yaw.sin(), -yaw.cos());
    let side = vec2(-ahead.y, ahead.x);
    // Clearly longer than wide, or nobody sees which corner is its tip.
    let corners = vec![at + ahead * size, at - ahead * size * 0.8 + side * size * 0.62, at - ahead * size * 0.8 - side * size * 0.62];
    painter.add(Shape::convex_polygon(corners, color, Stroke::NONE));
}

/// Somebody from above, with a nose where they look.
fn person(painter: &Painter, at: Pos2, yaw: f32) {
    let p = palette();
    arrow(painter, at + vec2(-yaw.sin(), -yaw.cos()) * 20.0, yaw, 13.0, p.text_strong);
    painter.circle(at, 14.0, p.text_strong, Stroke::new(3.0, p.well));
    painter.text(at, Align2::CENTER_CENTER, icons::USER, font::icon(17.0), p.well);
}

/// The heights in the room, from the side: this is where a wrong floor is
/// noticed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heights {
    /// The floor, once it is known.
    pub floor: Option<f32>,
    /// The headset.
    pub head: Option<f32>,
    /// The controllers.
    pub hands: Vec<f32>,
    /// How far measuring is, from 0 to 1.
    pub part: Option<f32>,
}

impl Heights {
    /// Paint it.  Text is `text` points large.
    pub fn paint(&self, painter: &Painter, rect: Rect, text: f32) {
        let p = palette();
        painter.rect_filled(rect, metrics::corner(6), p.well);
        let painter = &painter.with_clip_rect(rect.shrink(2.0).intersect(painter.clip_rect()));
        let ground = rect.bottom() - 64.0;
        let top = rect.top() + 44.0;
        // Until it is known, the lowest thing is taken for the floor.
        let lowest = self.hands.iter().copied().reduce(f32::min);
        let floor = self.floor.or(lowest).unwrap_or(0.0);
        let highest = self.head.unwrap_or(floor + 1.6).max(floor + 1.2);
        let scale = (ground - top) / (highest - floor);
        let y = |height: f32| (ground - (height - floor) * scale).clamp(top - 14.0, ground + 24.0);

        let known = self.floor.is_some();
        let (from, to) = (rect.left() + 28.0, rect.right() - 28.0);
        if known {
            painter.rect_filled(Rect::from_min_max(pos2(from, ground), pos2(to, ground + 10.0)), 0.0, with_alpha(p.accent, 0.2));
            painter.hline(from..=to, ground, Stroke::new(3.0, p.accent));
        } else {
            painter.extend(Shape::dashed_line(&[pos2(from, ground), pos2(to, ground)], Stroke::new(2.0, p.text_faint), 9.0, 7.0));
        }
        let word = if known { "Floor" } else { "Floor, not known yet" };
        painter.text(pos2(from, ground + 18.0), Align2::LEFT_TOP, word, font::regular(text), if known { p.text } else { p.text_dim });

        let head_x = rect.left() + rect.width() * 0.4;
        if let Some(head) = self.head {
            let at = pos2(head_x, y(head));
            painter.vline(head_x, at.y + 22.0..=ground - 4.0, Stroke::new(1.5, p.text_faint));
            painter.text(at, Align2::CENTER_CENTER, icons::VIRTUAL_REALITY, font::icon(38.0), p.text_strong);
            if known {
                label(painter, pos2(head_x, (at.y + ground) / 2.0), Align2::CENTER_CENTER, &length_text(head - floor), text, p.text_strong);
            }
        }
        for (index, hand) in self.hands.iter().enumerate() {
            let at = pos2(rect.left() + rect.width() * (0.66 + 0.14 * index.min(2) as f32), y(*hand) - 13.0);
            painter.text(at, Align2::CENTER_CENTER, icons::GAME_CONTROLLER, font::icon(28.0), p.text);
        }
        if let Some(part) = self.part {
            let bar = Rect::from_min_size(rect.left_top() + vec2(14.0, 14.0), vec2(rect.width() - 28.0, 8.0));
            openvrx_brand::widgets::paint_meter(painter, bar, part, p.accent);
        }
    }
}

/// A play area of this kind with somebody in it, seen from a little above.
/// `on`: from 0 to 1, it is the one that was picked.
pub fn paint_kind(painter: &Painter, rect: Rect, kind: SpaceKind, on: f32) {
    let p = palette();
    let center = pos2(rect.center().x, rect.bottom() - rect.height() * 0.3);
    let unit = (rect.height() * 0.30).min(rect.width() * 0.19);
    // The floor leans away from the one who looks at it.
    let at = |x: f32, z: f32| center + vec2(x + z * 0.32, z * 0.46) * unit;
    let ink = mix(p.text_dim, p.accent, on);
    let outline: Vec<Pos2> = match kind {
        SpaceKind::RoomScale => [(-1.9, -1.15), (1.9, -1.15), (1.9, 1.15), (-1.9, 1.15)].map(|(x, z)| at(x, z)).to_vec(),
        SpaceKind::Stationary => crate::circle(Vec2::ZERO, 1.05).into_iter().map(|c| center + vec2(c.x, c.y * 0.46) * unit).collect(),
    };
    // The boundary stands on its edge, behind and in front of the person.
    let tall = vec2(0.0, -unit * 0.62);
    let wall = |a: Pos2, b: Pos2, part: f32| Shape::convex_polygon(vec![a, b, b + tall, a + tall], with_alpha(ink, part), Stroke::NONE);
    let sides = || outline.iter().copied().zip(outline.iter().copied().cycle().skip(1));
    let is_behind = |(a, b): &(Pos2, Pos2)| (a.y + b.y) / 2.0 < center.y;
    fill(painter, &outline, with_alpha(ink, 0.16));
    painter.extend(sides().filter(is_behind).map(|(a, b)| wall(a, b, 0.14)));
    painter.add(Shape::Path(PathShape::closed_line(outline.clone(), Stroke::new(2.5, ink))));
    let figure = |x: f32, z: f32, glyph: &str, size: f32, color: Color32| {
        painter.text(at(x, z) + vec2(0.0, unit * 0.1), Align2::CENTER_BOTTOM, glyph, font::icon(unit * size), color);
    };
    match kind {
        SpaceKind::RoomScale => {
            // Where they have been.
            for (x, z) in [(-1.35, 0.55), (-0.95, 0.3), (-0.55, 0.45), (-0.15, 0.15)] {
                painter.add(Shape::ellipse_filled(at(x, z), Size::new(4.0, 2.4) * (unit / 40.0), with_alpha(ink, 0.9)));
            }
            figure(0.5, 0.1, icons::PERSON_SIMPLE_WALK, 2.3, p.text_strong);
        }
        SpaceKind::Stationary => figure(0.0, 0.1, icons::PERSON_ARMS_SPREAD, 2.3, p.text_strong),
    }
    painter.extend(sides().filter(|side| !is_behind(side)).map(|(a, b)| wall(a, b, 0.08)));
}

/// Fill a room that may have inner corners, which egui's polygons can't.
fn fill(painter: &Painter, outline: &[Pos2], color: Color32) {
    let mut mesh = Mesh::default();
    for point in outline {
        mesh.colored_vertex(*point, color);
    }
    for [a, b, c] in triangles(outline) {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    painter.add(mesh);
}

/// Cut a polygon into triangles, ear by ear.
fn triangles(outline: &[Pos2]) -> Vec<[usize; 3]> {
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let area: f32 = (0..outline.len()).map(|i| (outline[i], outline[(i + 1) % outline.len()])).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
    let turn = area.signum();
    let mut left: Vec<usize> = (0..outline.len()).collect();
    let mut triangles = Vec::new();
    while left.len() > 2 {
        let count = left.len();
        let ear = (0..count).find(|&i| {
            let [a, b, c] = [left[(i + count - 1) % count], left[i], left[(i + 1) % count]];
            let inside = |q: usize| [(a, b), (b, c), (c, a)].iter().all(|(m, n)| cross(outline[*m], outline[*n], outline[q]) * turn >= 0.0);
            cross(outline[a], outline[b], outline[c]) * turn > 0.0 && !left.iter().any(|&q| q != a && q != b && q != c && inside(q))
        });
        // Walls that cross each other have no ears left at some point.
        let Some(i) = ear else { break };
        triangles.push([left[(i + count - 1) % count], left[i], left[(i + 1) % count]]);
        left.remove(i);
    }
    triangles
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::CalibrationQuality;

    #[test]
    fn a_room_with_a_corner_is_filled() {
        let room: Vec<Pos2> = [(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (2.0, 2.0), (2.0, 4.0), (0.0, 4.0)].map(Pos2::from).to_vec();
        let area = |room: &[Pos2]| -> f32 {
            let of = |[a, b, c]: [usize; 3]| {
                let (u, v) = (room[b] - room[a], room[c] - room[a]);
                (u.x * v.y - u.y * v.x).abs() / 2.0
            };
            triangles(room).into_iter().map(of).sum()
        };
        assert!((area(&room) - 12.0).abs() < 1e-4);
        let reversed: Vec<Pos2> = room.iter().rev().copied().collect();
        assert!((area(&reversed) - 12.0).abs() < 1e-4, "also the other way around");
        assert!(triangles(&room[..2]).is_empty());
    }

    #[test]
    fn all_of_a_room_is_on_its_map_with_the_front_up() {
        let mut room = RoomSetup::default();
        assert_eq!(Map::of(&room), Map::default(), "nothing is made up for a room that isn't set up");
        room.make_stationary(Vec3::new(5.0, 0.0, -3.0), 0.0, 1.0, 0.0, CalibrationQuality::Good);
        let map = Map { user: Some((Vec2::new(8.0, 0.0), 0.0)), ..Map::of(&room) };
        assert_eq!(map.area, None, "a circle says enough");
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 300.0));
        let view = map.view(rect);
        assert!(map.edge.iter().all(|c| rect.contains(view.at(*c))) && rect.contains(view.at(Vec2::new(8.0, 0.0))));
        assert!(view.at(Vec2::new(0.0, -1.0)).y < view.at(Vec2::ZERO).y);
    }

    #[test]
    fn the_sizes_of_drawn_walls_stay_above_the_legend() {
        let mut room = RoomSetup { floor_height: Some(0.0), ..RoomSetup::default() };
        room.chaperone = [(-1.0, -2.0), (1.0, -2.0), (1.0, 2.0), (-1.0, 2.0)].map(Vec2::from).to_vec();
        assert!(room.fit_play_area());
        let map = Map { sizes: true, ..Map::of(&room) };
        assert!(map.area.is_some());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(390.0, 380.0));
        let lowest = map.edge.iter().map(|c| map.view(rect).at(*c).y).fold(0.0, f32::max) + BESIDE + 10.0;
        // Two lines, with what is between and below them.
        let legend = rect.bottom() - 12.0 - 2.0 * 18.0 - 5.0;
        assert!(lowest <= legend, "{lowest} {legend}");
    }
}
