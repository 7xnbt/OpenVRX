//! What the frame loop gets to draw the edge of the play area, and the line
//! of somebody who is drawing a new one.
//!
//! That line changes many times a second, and the edge doesn't meanwhile.
//! With many corners the floor beside the edge takes longer to work out than
//! the hand needs for the next piece of the line, so the edge's mesh is kept
//! for as long as its corners are the same.

use std::sync::Arc;

use super::backend::Result;
use super::paint::boundary::BoundaryMesh;
use super::plan::{Boundary, NewLine};
use super::workshop::Device;
use crate::api::BoundaryShape;

/// The mesh of the edge, and what it was made from.
struct Made {
    /// Number of the graphics device it is on.
    generation: u64,
    corners: Vec<[f32; 2]>,
    mesh: Arc<BoundaryMesh>,
}

/// Makes what is drawn of the boundary, no more often than needed.
#[derive(Default)]
pub struct Edge {
    made: Option<Made>,
}

fn logged(mesh: Result<BoundaryMesh>) -> Option<Arc<BoundaryMesh>> {
    mesh.map(Arc::new).inspect_err(|e| tracing::error!("the edge of the play area can't be drawn: {e}")).ok()
}

impl Edge {
    /// The boundary of this shape on a device; nothing while there is nothing
    /// to draw.
    pub fn boundary(&mut self, device: &Device, shape: &BoundaryShape) -> Option<Boundary> {
        let mesh = self.mesh(device, &shape.corners);
        let drawing = shape.drawing.as_ref().and_then(|line| {
            let mesh = logged(BoundaryMesh::of_line(&device.gpu, &line.points))?;
            Some(NewLine { floor: line.floor.unwrap_or(shape.floor), mesh, wrong: line.wrong })
        });
        let corners = if mesh.is_some() { shape.corners.clone() } else { Vec::new() };
        (mesh.is_some() || drawing.is_some()).then(|| Boundary { floor: shape.floor, corners, mesh, drawing })
    }

    fn mesh(&mut self, device: &Device, corners: &[[f32; 2]]) -> Option<Arc<BoundaryMesh>> {
        let still = self.made.take().filter(|made| made.generation == device.generation && made.corners == corners);
        self.made = still.or_else(|| {
            let mesh = if corners.len() >= 3 { logged(BoundaryMesh::new(&device.gpu, corners))? } else { return None };
            Some(Made { generation: device.generation, corners: corners.to_vec(), mesh })
        });
        self.made.as_ref().map(|made| Arc::clone(&made.mesh))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::DrawnLine;
    use crate::gpu::{AdapterChoice, Gpu};

    fn device(generation: u64) -> Device {
        Device { gpu: Gpu::new(AdapterChoice::Software, false).expect("the software renderer works everywhere"), generation }
    }

    fn shape(points: usize) -> BoundaryShape {
        let points = (0..points).map(|i| [i as f32 * 0.04, 0.5]).collect();
        let drawing = Some(DrawnLine { points, floor: Some(0.1), wrong: false });
        BoundaryShape { floor: 0.0, corners: vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]], drawing }
    }

    #[test]
    fn a_line_that_grows_leaves_the_mesh_of_the_edge_alone() {
        let (mut edge, device) = (Edge::default(), device(1));
        let first = edge.boundary(&device, &shape(2)).expect("a boundary");
        let second = edge.boundary(&device, &shape(3)).expect("a boundary");
        let same = |a: &Boundary, b: &Boundary| Arc::ptr_eq(a.mesh.as_ref().expect("an edge"), b.mesh.as_ref().expect("an edge"));
        assert!(same(&first, &second), "it was made again");
        let lines = [&first, &second].map(|b| b.drawing.as_ref().expect("a line"));
        assert!(!Arc::ptr_eq(&lines[0].mesh, &lines[1].mesh) && lines[1].floor == 0.1);
        // Another floor is no other mesh, and still counts.
        let lower = edge.boundary(&device, &BoundaryShape { floor: -0.2, drawing: None, ..shape(0) }).expect("a boundary");
        assert!(same(&first, &lower) && lower.floor == -0.2 && lower.drawing.is_none());
    }

    #[test]
    fn other_corners_and_another_device_need_a_new_mesh() {
        let mut edge = Edge::default();
        let (old, new) = (device(1), device(2));
        let mesh = |edge: &mut Edge, device: &Device, shape: &BoundaryShape| edge.boundary(device, shape).and_then(|b| b.mesh);
        let first = mesh(&mut edge, &old, &shape(0)).expect("a mesh");
        let mut other = shape(0);
        other.corners[0] = [-1.5, -1.0];
        let second = mesh(&mut edge, &old, &other).expect("a mesh");
        assert!(!Arc::ptr_eq(&first, &second));
        let third = mesh(&mut edge, &new, &other).expect("a mesh");
        assert!(!Arc::ptr_eq(&second, &third), "it is on a device that is gone");
        // Without corners there is only the line, or nothing.
        other.corners.clear();
        let line = edge.boundary(&new, &other).expect("the line");
        assert!(line.mesh.is_none() && line.drawing.is_some() && line.corners.is_empty());
        assert!(edge.boundary(&new, &BoundaryShape::default()).is_none());
    }
}
