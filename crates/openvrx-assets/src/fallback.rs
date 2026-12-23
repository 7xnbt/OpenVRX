//! Simple device models for tests of the renderers; devices are never shown
//! with them.  They are built procedurally from rounded primitives and colored
//! per vertex with the brand palette, so nothing has to be shipped.
//!
//! Coordinates follow OpenVR: metres, +Y up, -Z forward.

use crate::model::{fill_missing_normals, normalize, Material, ModelMesh, RenderModel};

/// Which fallback model to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FallbackModel {
    /// Head-mounted display.
    Headset,
    /// Left controller.
    LeftController,
    /// Right controller.
    RightController,
    /// Tracker puck.
    Tracker,
    /// Base station.
    BaseStation,
}

impl FallbackModel {
    /// Stable name (`openvrx_headset`, ...).
    pub fn name(self) -> &'static str {
        match self {
            FallbackModel::Headset => "openvrx_headset",
            FallbackModel::LeftController => "openvrx_controller_left",
            FallbackModel::RightController => "openvrx_controller_right",
            FallbackModel::Tracker => "openvrx_tracker",
            FallbackModel::BaseStation => "openvrx_basestation",
        }
    }

    /// Parse a name produced by [`FallbackModel::name`].
    pub fn from_name(name: &str) -> Option<FallbackModel> {
        [
            FallbackModel::Headset,
            FallbackModel::LeftController,
            FallbackModel::RightController,
            FallbackModel::Tracker,
            FallbackModel::BaseStation,
        ]
        .into_iter()
        .find(|m| m.name() == name)
    }
}

/// Colors used by the fallback models (linear RGB).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FallbackColors {
    /// Main shell.
    pub body: [f32; 3],
    /// Secondary parts (straps, grips).
    pub trim: [f32; 3],
    /// Highlights (rings, buttons).
    pub accent: [f32; 3],
    /// Warm detail.
    pub warm: [f32; 3],
    /// Dark glass/plastic.
    pub dark: [f32; 3],
}

fn srgb(hex: u32) -> [f32; 3] {
    let f = |c: u32| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [f((hex >> 16) & 255), f((hex >> 8) & 255), f(hex & 255)]
}

impl Default for FallbackColors {
    fn default() -> Self {
        FallbackColors {
            body: srgb(0x6D929B),
            trim: srgb(0xB7AFA3),
            accent: srgb(0xACD1E9),
            warm: srgb(0xE8D0A9),
            dark: srgb(0x23302F),
        }
    }
}

#[derive(Default)]
struct Builder {
    mesh: ModelMesh,
}

type Mat3 = [[f32; 3]; 3];

fn rot_x(deg: f32) -> Mat3 {
    let (s, c) = deg.to_radians().sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}

fn rot_y(deg: f32) -> Mat3 {
    let (s, c) = deg.to_radians().sin_cos();
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

fn mul(m: &Mat3, v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl Builder {
    fn grid(
        &mut self,
        rows: u32,
        cols: u32,
        closed_u: bool,
        color: [f32; 3],
        at: impl Fn(f32, f32) -> [f32; 3],
    ) {
        let base = self.mesh.positions.len() as u32;
        let ucount = if closed_u { cols } else { cols + 1 };
        for j in 0..=rows {
            for i in 0..ucount {
                let p = at(i as f32 / cols as f32, j as f32 / rows as f32);
                self.mesh.positions.push(p);
                self.mesh.normals.push([0.0; 3]);
                self.mesh.uvs.push([0.0; 2]);
                self.mesh.colors.push(color);
            }
        }
        for j in 0..rows {
            for i in 0..cols {
                let i1 = if closed_u { (i + 1) % cols } else { i + 1 };
                let a = base + j * ucount + i;
                let b = base + j * ucount + i1;
                let c = base + (j + 1) * ucount + i;
                let d = base + (j + 1) * ucount + i1;
                self.mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
    }

    /// Superellipsoid: a box with rounded edges (`round` 0 = sharp, 1 = ellipsoid).
    fn rounded_box(
        &mut self,
        center: [f32; 3],
        half: [f32; 3],
        round: f32,
        rot: &Mat3,
        color: [f32; 3],
    ) {
        let e = round.clamp(0.05, 1.0);
        let spow = |x: f32, p: f32| x.signum() * x.abs().powf(p);
        self.grid(16, 32, true, color, |u, v| {
            let theta = u * std::f32::consts::TAU;
            let phi = (v - 0.5) * std::f32::consts::PI;
            let x = spow(phi.cos(), e) * spow(theta.cos(), e);
            let y = spow(phi.sin(), e);
            let z = spow(phi.cos(), e) * spow(theta.sin(), e);
            let p = mul(rot, [x * half[0], y * half[1], z * half[2]]);
            [center[0] + p[0], center[1] + p[1], center[2] + p[2]]
        });
    }

    /// Torus around the local Y axis (radii `rx`, `rz`), tube radius `r`.
    #[allow(clippy::too_many_arguments)]
    fn torus(&mut self, center: [f32; 3], rx: f32, rz: f32, r: f32, rot: &Mat3, color: [f32; 3]) {
        self.grid(12, 40, true, color, |u, v| {
            let a = u * std::f32::consts::TAU;
            let b = v * std::f32::consts::TAU;
            let ring = [a.cos(), 0.0, a.sin()];
            let p = [
                ring[0] * (rx + r * b.cos()),
                r * b.sin(),
                ring[2] * (rz + r * b.cos()),
            ];
            let p = mul(rot, p);
            [center[0] + p[0], center[1] + p[1], center[2] + p[2]]
        });
    }

    fn finish(mut self, name: &str) -> RenderModel {
        // Seams of closed grids duplicate nothing, but the poles do: compute
        // smooth normals from the faces.
        fill_missing_normals(&mut self.mesh);
        for n in &mut self.mesh.normals {
            *n = normalize(*n);
        }
        let mut model = RenderModel {
            name: name.to_owned(),
            folder: None,
            meshes: vec![self.mesh],
            materials: vec![Material {
                name: "openvrx".into(),
                diffuse: [1.0; 3],
                specular: 0.35,
                shininess: 32.0,
                ..Material::default()
            }],
            textures: Vec::new(),
            bounds: ([0.0; 3], [0.0; 3]),
            warnings: Vec::new(),
        };
        model.update_bounds();
        model
    }
}

/// Build a fallback model.
pub fn build(which: FallbackModel, colors: &FallbackColors) -> RenderModel {
    let mut b = Builder::default();
    match which {
        FallbackModel::Headset => {
            b.rounded_box(
                [0.0, 0.0, -0.045],
                [0.095, 0.058, 0.045],
                0.28,
                &IDENTITY,
                colors.body,
            );
            b.rounded_box(
                [0.0, 0.0, -0.088],
                [0.08, 0.045, 0.006],
                0.22,
                &IDENTITY,
                colors.warm,
            );
            b.rounded_box(
                [0.0, -0.004, -0.002],
                [0.088, 0.05, 0.012],
                0.4,
                &IDENTITY,
                colors.dark,
            );
            b.torus(
                [0.0, 0.01, 0.06],
                0.092,
                0.11,
                0.011,
                &rot_x(-12.0),
                colors.trim,
            );
            b.torus(
                [0.0, 0.07, 0.02],
                0.012,
                0.09,
                0.008,
                &rot_y(90.0),
                colors.trim,
            );
        }
        FallbackModel::LeftController | FallbackModel::RightController => {
            let side = if which == FallbackModel::LeftController {
                -1.0
            } else {
                1.0
            };
            let tilt = rot_x(-24.0);
            b.rounded_box(
                [0.0, -0.045, 0.05],
                [0.019, 0.062, 0.022],
                0.45,
                &tilt,
                colors.trim,
            );
            b.rounded_box(
                [0.0, 0.006, 0.0],
                [0.03, 0.014, 0.038],
                0.4,
                &IDENTITY,
                colors.body,
            );
            b.torus(
                [side * 0.012, 0.012, -0.006],
                0.05,
                0.046,
                0.007,
                &rot_x(-35.0),
                colors.accent,
            );
            b.rounded_box(
                [0.0, 0.026, -0.004],
                [0.009, 0.009, 0.009],
                0.9,
                &IDENTITY,
                colors.warm,
            );
            b.rounded_box(
                [0.0, -0.012, -0.028],
                [0.008, 0.016, 0.01],
                0.5,
                &rot_x(30.0),
                colors.dark,
            );
        }
        FallbackModel::Tracker => {
            b.rounded_box(
                [0.0, 0.0, 0.0],
                [0.048, 0.016, 0.048],
                0.62,
                &IDENTITY,
                colors.body,
            );
            b.rounded_box(
                [0.0, 0.016, 0.0],
                [0.021, 0.004, 0.021],
                0.9,
                &IDENTITY,
                colors.warm,
            );
            for k in 0..3 {
                let a = (k as f32 * 120.0 - 90.0).to_radians();
                let (s, c) = a.sin_cos();
                b.rounded_box(
                    [c * 0.052, 0.004, s * 0.052],
                    [0.012, 0.009, 0.012],
                    0.7,
                    &IDENTITY,
                    colors.trim,
                );
            }
            b.rounded_box(
                [0.0, -0.02, 0.0],
                [0.01, 0.006, 0.01],
                0.9,
                &IDENTITY,
                colors.dark,
            );
        }
        FallbackModel::BaseStation => {
            b.rounded_box(
                [0.0, 0.0, 0.0],
                [0.042, 0.042, 0.036],
                0.32,
                &IDENTITY,
                colors.trim,
            );
            b.rounded_box(
                [0.0, 0.0, -0.034],
                [0.034, 0.034, 0.004],
                0.3,
                &IDENTITY,
                colors.dark,
            );
            b.rounded_box(
                [0.0, -0.046, 0.012],
                [0.012, 0.008, 0.012],
                0.8,
                &IDENTITY,
                colors.body,
            );
        }
    }
    b.finish(which.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_models_are_sane() {
        for which in [
            FallbackModel::Headset,
            FallbackModel::LeftController,
            FallbackModel::RightController,
            FallbackModel::Tracker,
            FallbackModel::BaseStation,
        ] {
            let m = build(which, &FallbackColors::default());
            assert_eq!(FallbackModel::from_name(&m.name), Some(which));
            let mesh = &m.meshes[0];
            assert_eq!(mesh.positions.len(), mesh.normals.len());
            assert_eq!(mesh.positions.len(), mesh.colors.len());
            assert!(mesh
                .indices
                .iter()
                .all(|i| (*i as usize) < mesh.positions.len()));
            assert!(mesh
                .normals
                .iter()
                .all(|n| (n[0] * n[0] + n[1] * n[1] + n[2] * n[2] - 1.0).abs() < 1e-3));
            let (min, max) = m.bounds;
            let size = (0..3).map(|i| max[i] - min[i]).fold(0.0f32, f32::max);
            assert!(size > 0.05 && size < 0.35, "{which:?}: {size}");
        }
    }
}
