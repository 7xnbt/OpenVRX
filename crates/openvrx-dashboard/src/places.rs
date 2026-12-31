//! Where things are that a hand can point at, and what it meets first.

use egui::Rect;
use glam::{Vec2, Vec3};

use crate::geometry::{Hit, Ray, Surface};
use crate::pointer::{Part, Touch};

struct Place {
    /// What has a higher one is drawn over it.
    order: u32,
    part: Part,
    surface: Surface,
    /// The parts of it that can be touched, in 0..1; a pointer goes through
    /// the others.
    solid: Vec<Rect>,
    /// This far outside of them it still counts, where nothing else is.
    around: Vec2,
}

impl Place {
    /// Where the ray meets what can be touched of it.
    fn hit(&self, ray: &Ray) -> Option<Hit> {
        self.surface.hit(ray).filter(|hit| self.solid.iter().any(|area| area.contains(egui::pos2(hit.uv.x, hit.uv.y))))
    }
}

/// How far that is, in points of the panel, or as a part of the size of
/// something without points: edges and small buttons are hard to hit.
const AROUND: f32 = 9.0;
const AROUND_PICTURE: f32 = 0.015;

/// Everything that can be pointed at in one frame.
#[derive(Default)]
pub struct Places {
    /// Parts of the dashboard, the frontmost first.
    own: Vec<Place>,
    /// Other programs' overlays in the world.
    world: Vec<(u32, Surface)>,
}

impl Places {
    /// Add a part of the dashboard that is drawn with this `order` (see
    /// [`crate::stage::order`]).  A ray meets first what is drawn last; of
    /// parts with the same one, what was added first.
    pub fn add(&mut self, order: u32, part: Part, surface: Surface) {
        let solid = vec![Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))];
        self.put(Place { order, part, surface, solid, around: Vec2::splat(AROUND_PICTURE) });
    }

    /// Add a part of which only some areas can be touched.  They are given in
    /// points, like the `size` of all of it.
    pub fn add_areas(&mut self, order: u32, part: Part, surface: Surface, size: egui::Vec2, areas: &[Rect]) {
        let solid = areas.iter().map(|area| Rect::from_min_max((area.min.to_vec2() / size).to_pos2(), (area.max.to_vec2() / size).to_pos2()));
        self.put(Place { order, part, surface, solid: solid.collect(), around: Vec2::new(AROUND / size.x, AROUND / size.y) });
    }

    fn put(&mut self, place: Place) {
        let behind = self.own.partition_point(|there| there.order >= place.order);
        self.own.insert(behind, place);
    }

    /// Add an overlay of another program.
    pub fn add_world(&mut self, overlay: u32, surface: Surface) {
        self.world.push((overlay, surface));
    }

    /// Where something is.
    pub fn surface(&self, part: Part) -> Option<&Surface> {
        match part {
            Part::World(overlay) => self.world.iter().find(|(o, _)| *o == overlay).map(|(_, s)| s),
            _ => self.own.iter().find(|p| p.part == part).map(|p| &p.surface),
        }
    }

    /// Nobody can point at anything.
    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.world.is_empty()
    }

    /// What the ray meets: the frontmost part of the dashboard, which is
    /// drawn over the world, or else the closest overlay.  With `only` just
    /// this part counts, and it goes on beyond its edges.  What is just
    /// outside a part of the dashboard and meets nothing else is on that.
    /// For the hand not everything has to be there: `parts` tells what is.
    /// The user looks at all of it from `eye`.
    pub fn find(&self, ray: &Ray, eye: Vec3, only: Option<Part>, parts: &dyn Fn(Part) -> bool) -> Option<Touch> {
        if let Some(part) = only {
            return parts(part).then_some(Touch { part, hit: self.surface(part)?.meet(ray)? });
        }
        let own = || self.own.iter().filter(|place| parts(place.part));
        let inside = own().find_map(|place| Some(Touch { part: place.part, hit: place.hit(ray)? }));
        let inside = inside.map(|touch| self.seen_before(&touch, ray, eye).unwrap_or(touch));
        let world = || {
            let hits = self.world.iter().filter_map(|(overlay, surface)| Some(Touch { part: Part::World(*overlay), hit: surface.hit(ray)? }));
            hits.min_by(|a, b| a.hit.distance.total_cmp(&b.hit.distance))
        };
        let beside = || {
            own().find_map(|place| {
                let hit = place.surface.meet(ray)?;
                let near = place.solid.iter().any(|area| area.expand2(egui::vec2(place.around.x, place.around.y)).contains(egui::pos2(hit.uv.x, hit.uv.y)));
                near.then_some(Touch { part: place.part, hit })
            })
        };
        inside.or_else(world).or_else(beside)
    }

    /// What is below the panel, where the ray goes through it to the desktop
    /// and the eye sees it there.  The desktop may be drawn in front and yet be
    /// far behind, and a low hand would press it through the bar.  The panel
    /// itself isn't meant: it is right before such a picture, and would take a
    /// large part of it away.
    fn seen_before(&self, touch: &Touch, ray: &Ray, eye: Vec3) -> Option<Touch> {
        let below = |place: &Place| touch.part == Part::Desktop && matches!(place.part, Part::Bar | Part::Controls);
        self.own.iter().enumerate().filter(|(_, place)| below(place)).find_map(|(index, place)| {
            let hit = place.hit(ray).filter(|hit| hit.distance < touch.hit.distance)?;
            let look = Ray { origin: eye, direction: (ray.at(hit.distance) - eye).normalize() };
            let is_hidden = self.own[..index].iter().any(|over| over.hit(&look).is_some());
            (!is_hidden).then_some(Touch { part: place.part, hit })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::order;
    use glam::Quat;
    use openvrx_ipc::shared::Placement;

    fn panel(distance: f32) -> Surface {
        Surface { placement: Placement::new(Vec3::new(0.0, 0.0, -distance), Quat::IDENTITY), size: Vec2::new(1.0, 1.0), curvature: 0.0 }
    }

    fn at(x: f32, y: f32) -> Ray {
        Ray { origin: Vec3::new(x, y, 0.0), direction: Vec3::NEG_Z }
    }

    fn find(places: &Places, ray: &Ray, only: Option<Part>) -> Option<Touch> {
        places.find(ray, ray.origin, only, &|_| true)
    }

    #[test]
    fn the_pointer_goes_through_empty_parts() {
        let mut places = Places::default();
        let upper = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 50.0));
        places.add_areas(order::POPOVER, Part::Popover, panel(1.0), egui::vec2(200.0, 100.0), &[upper]);
        places.add(order::PANEL, Part::Panel, panel(2.0));
        assert_eq!(find(&places, &at(0.0, 0.3), None).unwrap().part, Part::Popover);
        let through = find(&places, &at(0.0, -0.3), None).unwrap();
        assert_eq!((through.part, through.hit.distance), (Part::Panel, 2.0));
        assert!(find(&places, &at(0.9, 0.0), None).is_none());
        // What is held goes on beyond its edge.
        let beyond = find(&places, &at(0.9, 0.0), Some(Part::Popover)).unwrap();
        assert!((beyond.hit.uv.x - 1.4).abs() < 1e-5);
    }

    #[test]
    fn an_edge_that_is_missed_by_a_hair_still_counts_where_nothing_else_is() {
        let mut places = Places::default();
        let left = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        places.add_areas(order::CONTROLS, Part::Controls, panel(1.0), egui::vec2(200.0, 100.0), &[left]);
        // 100 points are half a metre here.
        assert_eq!(find(&places, &at(0.03, 0.0), None).unwrap().part, Part::Controls);
        assert!(find(&places, &at(0.06, 0.0), None).is_none());
        places.add(order::PANEL, Part::Panel, panel(2.0));
        assert_eq!(find(&places, &at(0.03, 0.0), None).unwrap().part, Part::Panel, "what is really there comes first");
        assert_eq!(find(&places, &at(0.51, 0.0), None).unwrap().part, Part::Panel);
        assert!(find(&places, &at(0.53, 0.0), None).is_none());
    }

    #[test]
    fn the_dashboard_covers_the_world_and_near_overlays_cover_far_ones() {
        let mut places = Places::default();
        places.add_world(7, panel(3.0));
        places.add_world(8, panel(1.5));
        assert_eq!(find(&places, &at(0.0, 0.0), None).unwrap().part, Part::World(8));
        places.add(order::PANEL, Part::Panel, panel(5.0));
        assert_eq!(find(&places, &at(0.0, 0.0), None).unwrap().part, Part::Panel);
    }

    #[test]
    fn what_is_drawn_last_is_met_first_however_far_it_is_and_whenever_it_was_added() {
        let all = [(order::PANEL, Part::Panel, 1.0), (order::SCREEN, Part::Desktop, 0.5), (order::BAR, Part::Bar, 2.0), (order::NEAR_SCREEN, Part::Page, 3.0)];
        for first in 0..all.len() {
            let mut places = Places::default();
            for (order, part, distance) in all.iter().cycle().skip(first).take(all.len()) {
                places.add(*order, *part, panel(*distance));
            }
            for (_, part, _) in [all[3], all[2], all[0], all[1]] {
                assert_eq!(find(&places, &at(0.0, 0.0), None).unwrap().part, part, "added from {first} on");
                places.own.retain(|place| place.part != part);
            }
        }
        // Of two that are drawn together the first one.
        let mut places = Places::default();
        places.add(order::STRIP, Part::Strip, panel(2.0));
        places.add(order::STRIP, Part::Corner, panel(1.0));
        assert_eq!(find(&places, &at(0.0, 0.0), None).unwrap().part, Part::Strip);
    }

    #[test]
    fn a_hand_goes_through_what_is_not_there_for_it() {
        let mut places = Places::default();
        places.add(order::SCREEN, Part::Desktop, panel(1.0));
        places.add_world(7, panel(3.0));
        assert_eq!(find(&places, &at(0.0, 0.0), None).unwrap().part, Part::Desktop);
        let through = |only: Option<Part>| places.find(&at(0.0, 0.0), Vec3::ZERO, only, &|part| part != Part::Desktop).map(|touch| touch.part);
        assert_eq!(through(None), Some(Part::World(7)));
        assert!(places.find(&at(0.505, 0.0), Vec3::ZERO, None, &|part| part != Part::Desktop).is_none(), "nor beside it");
        assert_eq!((through(Some(Part::World(7))), through(Some(Part::Desktop))), (Some(Part::World(7)), None));
    }

    #[test]
    fn a_ray_to_a_far_picture_ends_at_what_the_eye_sees_below_the_panel() {
        // The hand points straight ahead, and the eye is that far above it.
        let met = |part: Part, distance: f32, eye: f32, over: Option<Surface>| {
            let mut places = Places::default();
            places.add(order::NEAR_SCREEN, Part::Desktop, panel(3.0));
            places.add(order::BAR, part, panel(distance));
            over.into_iter().for_each(|surface| places.add(order::NEAR_STRIP, Part::Strip, surface));
            places.find(&at(0.0, 0.0), Vec3::Y * eye, None, &|_| true).unwrap().part
        };
        // From high up the picture is seen above it, and not over it.
        assert_eq!((met(Part::Bar, 1.0, 2.0, None), met(Part::Controls, 1.0, 2.0, None)), (Part::Bar, Part::Controls));
        assert_eq!(met(Part::Bar, 1.0, 0.1, None), Part::Desktop, "the picture hides it");
        assert_eq!(met(Part::Bar, 4.0, 2.0, None), Part::Desktop, "it is behind the picture");
        assert_eq!(met(Part::Panel, 1.0, 2.0, None), Part::Desktop, "the picture is in front of the panel");
        // Two metres away and as far down the look goes on through this.
        let strip = Surface { placement: Placement::new(Vec3::new(0.0, -2.0, -2.0), Quat::IDENTITY), ..panel(2.0) };
        assert_eq!(met(Part::Bar, 1.0, 2.0, Some(strip)), Part::Desktop, "what belongs to the picture hides it");
    }
}
