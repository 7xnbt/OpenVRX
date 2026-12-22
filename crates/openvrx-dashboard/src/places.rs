//! Where things are that a hand can point at, and what it meets first.

use egui::Rect;
use glam::Vec2;

use crate::geometry::{Ray, Surface};
use crate::pointer::{Part, Touch};

struct Place {
    part: Part,
    surface: Surface,
    /// The parts of it that can be touched, in 0..1; a pointer goes through
    /// the others.
    solid: Vec<Rect>,
}

/// Everything that can be pointed at in one frame.
#[derive(Default)]
pub struct Places {
    /// Parts of the dashboard, the frontmost first.
    own: Vec<Place>,
    /// Other programs' overlays in the world.
    world: Vec<(u32, Surface)>,
}

impl Places {
    /// Add a part of the dashboard, behind those that are there.
    pub fn add(&mut self, part: Part, surface: Surface) {
        self.own.push(Place { part, surface, solid: vec![Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))] });
    }

    /// Add a part of which only some areas can be touched.  They are given in
    /// points, like the `size` of all of it.
    pub fn add_areas(&mut self, part: Part, surface: Surface, size: egui::Vec2, areas: &[Rect]) {
        let solid = areas.iter().map(|area| Rect::from_min_max((area.min.to_vec2() / size).to_pos2(), (area.max.to_vec2() / size).to_pos2()));
        self.own.push(Place { part, surface, solid: solid.collect() });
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
    /// this part counts, and it goes on beyond its edges.
    pub fn find(&self, ray: &Ray, only: Option<Part>) -> Option<Touch> {
        if let Some(part) = only {
            return Some(Touch { part, hit: self.surface(part)?.meet(ray)? });
        }
        let on = |solid: &[Rect], uv: Vec2| solid.iter().any(|area| area.contains(egui::pos2(uv.x, uv.y)));
        let own = self.own.iter().find_map(|place| {
            let hit = place.surface.hit(ray).filter(|hit| on(&place.solid, hit.uv))?;
            Some(Touch { part: place.part, hit })
        });
        own.or_else(|| {
            let hits = self.world.iter().filter_map(|(overlay, surface)| Some(Touch { part: Part::World(*overlay), hit: surface.hit(ray)? }));
            hits.min_by(|a, b| a.hit.distance.total_cmp(&b.hit.distance))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};
    use openvrx_ipc::shared::Placement;

    fn panel(distance: f32) -> Surface {
        Surface { placement: Placement::new(Vec3::new(0.0, 0.0, -distance), Quat::IDENTITY), size: Vec2::new(1.0, 1.0), curvature: 0.0 }
    }

    fn at(x: f32, y: f32) -> Ray {
        Ray { origin: Vec3::new(x, y, 0.0), direction: Vec3::NEG_Z }
    }

    #[test]
    fn the_pointer_goes_through_empty_parts() {
        let mut places = Places::default();
        let upper = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 50.0));
        places.add_areas(Part::Popover, panel(1.0), egui::vec2(200.0, 100.0), &[upper]);
        places.add(Part::Panel, panel(2.0));
        assert_eq!(places.find(&at(0.0, 0.3), None).unwrap().part, Part::Popover);
        let through = places.find(&at(0.0, -0.3), None).unwrap();
        assert_eq!((through.part, through.hit.distance), (Part::Panel, 2.0));
        assert!(places.find(&at(0.9, 0.0), None).is_none());
        // What is held goes on beyond its edge.
        let beyond = places.find(&at(0.9, 0.0), Some(Part::Popover)).unwrap();
        assert!((beyond.hit.uv.x - 1.4).abs() < 1e-5);
    }

    #[test]
    fn the_dashboard_covers_the_world_and_near_overlays_cover_far_ones() {
        let mut places = Places::default();
        places.add_world(7, panel(3.0));
        places.add_world(8, panel(1.5));
        assert_eq!(places.find(&at(0.0, 0.0), None).unwrap().part, Part::World(8));
        places.add(Part::Panel, panel(5.0));
        assert_eq!(places.find(&at(0.0, 0.0), None).unwrap().part, Part::Panel);
    }
}
