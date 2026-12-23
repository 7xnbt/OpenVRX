//! The meshes that undo what the lenses do to the picture.
//!
//! Lenses stretch the picture and bend the three colours by different
//! amounts.  A headset's driver says, for points of the panel, where in the
//! undistorted image each colour has to come from
//! ([`openvrx_core::display::DistortionGrid`]).  Drawing the panel as a mesh of
//! those points with three texture coordinates applies it.

use openvrx_core::display::{DisplayGeometry, DistortionGrid, PixelRect};

/// A point of the mesh.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LensVertex {
    /// Place in the eye's viewport, 0..1 from its upper left.
    pub position: [f32; 2],
    /// Where red is in the eye's image.
    pub red: [f32; 2],
    /// Where green is.
    pub green: [f32; 2],
    /// Where blue is.
    pub blue: [f32; 2],
}

/// The mesh of one eye.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LensMesh {
    /// The points, row by row.
    pub vertices: Vec<LensVertex>,
    /// Triangles.
    pub indices: Vec<u32>,
}

/// Build the mesh of a lens correction.  Empty when the grid can't be right,
/// which [`DisplayGeometry::validate`] refuses earlier.
pub fn mesh(grid: &DistortionGrid) -> LensMesh {
    if !grid.is_valid() {
        return LensMesh::default();
    }
    let (columns, rows) = (grid.columns, grid.rows);
    let vertices = (0..=rows)
        .flat_map(|row| (0..=columns).map(move |column| (column, row)))
        .zip(&grid.points)
        .map(|((column, row), point)| LensVertex {
            position: [column as f32 / columns as f32, row as f32 / rows as f32],
            red: point.red,
            green: point.green,
            blue: point.blue,
        })
        .collect();
    let stride = columns + 1;
    let indices = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| row * stride + column))
        .flat_map(|a| {
            let (b, c, d) = (a + 1, a + stride, a + stride + 1);
            // The diagonals point to the middle, where lenses are centred, so
            // that all four quarters are cut alike.
            let (column, row) = (a % stride, a / stride);
            if (column * 2 < columns) == (row * 2 < rows) {
                [a, b, d, a, d, c]
            } else {
                [a, b, c, b, d, c]
            }
        })
        .collect();
    LensMesh { vertices, indices }
}

/// Where an eye's part of the panel is in an output of `size` pixels that
/// shows the whole panel: x, y, width and height in pixels.
pub fn viewport(geometry: &DisplayGeometry, eye: usize, size: [u32; 2]) -> [f32; 4] {
    let PixelRect { x, y, width, height } = geometry.eyes[eye].viewport;
    let scale = [size[0] as f32 / geometry.window.width.max(1) as f32, size[1] as f32 / geometry.window.height.max(1) as f32];
    [x as f32 * scale[0], y as f32 * scale[1], width as f32 * scale[0], height as f32 * scale[1]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::display::{DistortionPoint, EyeGeometry, Fov};

    #[test]
    fn the_mesh_covers_the_viewport_without_gaps() {
        let mesh = mesh(&DistortionGrid::sample(7, 4, DistortionPoint::identity));
        assert_eq!(mesh.vertices.len(), 8 * 5);
        assert_eq!(mesh.indices.len(), 7 * 4 * 6);
        let area: f32 = mesh
            .indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize].position);
                let twice = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                assert!(twice > 0.0, "every triangle turns the same way");
                twice / 2.0
            })
            .sum();
        assert!((area - 1.0).abs() < 1e-5);
    }

    #[test]
    fn every_point_keeps_its_three_colours() {
        let grid = DistortionGrid::sample(2, 2, |[u, v]| DistortionPoint { red: [u * 0.9, v], green: [u, v], blue: [u * 1.1, v + 0.5] });
        let mesh = mesh(&grid);
        let last = mesh.vertices[8];
        assert_eq!((last.position, last.red, last.green, last.blue), ([1.0, 1.0], [0.9, 1.0], [1.0, 1.0], [1.1, 1.5]));
        let mut broken = grid;
        broken.points.pop();
        assert!(super::mesh(&broken).indices.is_empty());
    }

    #[test]
    fn viewports_scale_with_the_output() {
        let eye = |x| EyeGeometry {
            viewport: PixelRect { x, y: 0, width: 1080, height: 1200 },
            fov: Fov::symmetric(50.0),
            eye_to_head: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
            distortion: DistortionGrid::identity(),
            hidden_area: Vec::new(),
        };
        let geometry = DisplayGeometry {
            // Where the panel is on the desktop doesn't matter here.
            window: PixelRect { x: 2560, y: 100, width: 2160, height: 1200 },
            on_desktop: true,
            real: true,
            recommended_size: [1512, 1680],
            eyes: [eye(0), eye(1080)],
            refresh_hz: 90.0,
            vsync_to_photons_secs: 0.011,
            edid: None,
            dsc: None,
            straight_cameras: false,
            wanted_hz: None,
        };
        assert_eq!(viewport(&geometry, 1, [2160, 1200]), [1080.0, 0.0, 1080.0, 1200.0]);
        assert_eq!(viewport(&geometry, 1, [1080, 600]), [540.0, 0.0, 540.0, 600.0]);
    }
}
