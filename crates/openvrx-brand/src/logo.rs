//! The OpenVRX logo: a VR headset with a gear set into its top-left corner.
//!
//! The headset is seen from the front: a rounded visor with strap tabs, a
//! nose arch and two lens windows.  The gear says "runtime": the machinery
//! that makes the headset work.  Every rendering (rasterized icons, SVG,
//! the animated in-app logo) evaluates the signed distance fields below, so
//! they all agree to the pixel.
//!
//! Coordinates are in the unit square, `y` pointing down.

use std::f32::consts::TAU;

/// A point in the unit square.
pub type Point = [f32; 2];

/// Proportions of the logo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogoShape {
    /// Centre of the visor.
    pub visor_center: Point,
    /// Half extents of the visor.
    pub visor_half: Point,
    /// Corner radius of the visor.
    pub visor_radius: f32,
    /// Centre of the nose arch (cut from the bottom of the visor).
    pub notch_center: Point,
    /// Radius of the nose arch.
    pub notch_radius: f32,
    /// Whether the lens windows are cut out.
    pub lenses: bool,
    /// Horizontal distance of each lens from the visor centre.
    pub lens_dx: f32,
    /// Half extents of a lens.
    pub lens_half: Point,
    /// Corner radius of a lens.
    pub lens_radius: f32,
    /// Whether strap tabs are drawn at the sides.
    pub straps: bool,
    /// Half extents of a strap tab.
    pub strap_half: Point,
    /// Centre of the gear.
    pub gear_center: Point,
    /// Radius of the gear body (without teeth).
    pub gear_body: f32,
    /// Length of a tooth beyond the body.
    pub tooth_len: f32,
    /// Half width of a tooth.
    pub tooth_half: f32,
    /// Number of teeth.
    pub teeth: u32,
    /// Radius of the gear's centre hole.
    pub gear_hole: f32,
    /// Clearance between the gear and the visor.
    pub gap: f32,
}

impl LogoShape {
    /// The full logo (icons from 32 px up, in-app use).
    pub const STANDARD: LogoShape = LogoShape {
        visor_center: [0.525, 0.625],
        visor_half: [0.345, 0.2],
        visor_radius: 0.15,
        notch_center: [0.525, 0.862],
        notch_radius: 0.112,
        lenses: true,
        lens_dx: 0.158,
        lens_half: [0.098, 0.078],
        lens_radius: 0.068,
        straps: true,
        strap_half: [0.046, 0.082],
        gear_center: [0.232, 0.298],
        gear_body: 0.118,
        tooth_len: 0.052,
        tooth_half: 0.034,
        teeth: 8,
        gear_hole: 0.047,
        gap: 0.034,
    };

    /// Bolder proportions for 16–24 px icons.
    pub const SMALL: LogoShape = LogoShape {
        visor_center: [0.53, 0.64],
        visor_half: [0.39, 0.215],
        visor_radius: 0.16,
        notch_center: [0.53, 0.9],
        notch_radius: 0.125,
        lenses: true,
        lens_dx: 0.18,
        lens_half: [0.085, 0.07],
        lens_radius: 0.06,
        straps: false,
        strap_half: [0.0, 0.0],
        gear_center: [0.25, 0.29],
        gear_body: 0.14,
        tooth_len: 0.062,
        tooth_half: 0.05,
        teeth: 6,
        gear_hole: 0.052,
        gap: 0.05,
    };

    /// Outer radius of the gear (body plus teeth).
    pub fn gear_outer(&self) -> f32 {
        self.gear_body + self.tooth_len
    }

    /// Shape to use for an icon of `px` pixels.
    pub fn for_size(px: f32) -> LogoShape {
        if px <= 26.0 {
            LogoShape::SMALL
        } else {
            LogoShape::STANDARD
        }
    }
}

/// Animated state of the logo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogoPose {
    /// Gear rotation in radians.
    pub gear_angle: f32,
    /// Scale of the gear around its centre (boot "pop").
    pub gear_scale: f32,
    /// Brightness of the lens glow (0 = dark, 1 = lit).
    pub lens_glow: f32,
    /// Vertical offset of the visor (boot slide), in unit-square units.
    pub visor_offset: f32,
}

impl LogoPose {
    /// The logo at rest.
    pub const REST: LogoPose = LogoPose { gear_angle: 0.0, gear_scale: 1.0, lens_glow: 0.0, visor_offset: 0.0 };
    /// At rest with the lenses lit.
    pub const LIT: LogoPose = LogoPose { gear_angle: 0.0, gear_scale: 1.0, lens_glow: 1.0, visor_offset: 0.0 };
}

impl Default for LogoPose {
    fn default() -> Self {
        LogoPose::REST
    }
}

fn length(p: Point) -> f32 {
    (p[0] * p[0] + p[1] * p[1]).sqrt()
}

/// Signed distance to a rounded box.
pub fn sd_round_box(p: Point, center: Point, half: Point, radius: f32) -> f32 {
    let r = radius.min(half[0]).min(half[1]);
    let q = [(p[0] - center[0]).abs() - half[0] + r, (p[1] - center[1]).abs() - half[1] + r];
    let outside = length([q[0].max(0.0), q[1].max(0.0)]);
    outside + q[0].max(q[1]).min(0.0) - r
}

/// Signed distance to a circle.
pub fn sd_circle(p: Point, center: Point, radius: f32) -> f32 {
    length([p[0] - center[0], p[1] - center[1]]) - radius
}

/// Signed distance to a gear (approximate near the teeth, exact enough for
/// one-pixel anti-aliasing).
#[allow(clippy::too_many_arguments)]
pub fn sd_gear(p: Point, center: Point, body: f32, tooth_len: f32, tooth_half: f32, teeth: u32, hole: f32, angle: f32) -> f32 {
    let q = [p[0] - center[0], p[1] - center[1]];
    let r = length(q);
    let sector = TAU / teeth.max(3) as f32;
    let a = q[1].atan2(q[0]) - angle;
    let folded = (a + sector * 0.5).rem_euclid(sector) - sector * 0.5;
    let local = [r * folded.cos(), r * folded.sin()];
    // Teeth taper slightly toward their tips.
    let along = ((local[0] - body) / tooth_len.max(1e-4)).clamp(0.0, 1.0);
    let half_w = tooth_half * (1.0 - 0.22 * along);
    let tooth = sd_round_box(local, [body + tooth_len * 0.5 - 0.01, 0.0], [tooth_len * 0.5 + 0.01, half_w], half_w * 0.5);
    let gear = tooth.min(r - body);
    gear.max(hole - r)
}

/// The logo's distance fields for one pose.
#[derive(Debug, Clone, Copy)]
pub struct LogoField {
    shape: LogoShape,
    pose: LogoPose,
}

impl LogoField {
    /// Fields for `shape` in `pose`.
    pub fn new(shape: &LogoShape, pose: &LogoPose) -> Self {
        LogoField { shape: *shape, pose: *pose }
    }

    fn visor_point(&self, p: Point) -> Point {
        [p[0], p[1] - self.pose.visor_offset]
    }

    /// Body of the headset (lens windows cut out, gear clearance removed).
    pub fn visor(&self, p: Point) -> f32 {
        let s = &self.shape;
        let v = self.visor_point(p);
        let mut d = sd_round_box(v, s.visor_center, s.visor_half, s.visor_radius);
        if s.straps {
            for side in [-1.0f32, 1.0] {
                let c = [s.visor_center[0] + side * (s.visor_half[0] + s.strap_half[0] * 0.35), s.visor_center[1]];
                d = d.min(sd_round_box(v, c, s.strap_half, s.strap_half[0] * 0.9));
            }
        }
        d = d.max(-sd_circle(v, s.notch_center, s.notch_radius));
        if s.lenses {
            d = d.max(-self.lenses(p));
        }
        let clearance = (s.gear_outer() + s.gap) * self.pose.gear_scale.max(0.0);
        if clearance > 0.0 {
            d = d.max(-sd_circle(p, s.gear_center, clearance));
        }
        d
    }

    /// The two lens windows (for the glow fill).
    pub fn lenses(&self, p: Point) -> f32 {
        let s = &self.shape;
        let v = self.visor_point(p);
        let cy = s.visor_center[1] - 0.008;
        let left = sd_round_box(v, [s.visor_center[0] - s.lens_dx, cy], s.lens_half, s.lens_radius);
        let right = sd_round_box(v, [s.visor_center[0] + s.lens_dx, cy], s.lens_half, s.lens_radius);
        left.min(right)
    }

    /// The gear.
    pub fn gear(&self, p: Point) -> f32 {
        let s = &self.shape;
        let k = self.pose.gear_scale;
        if k <= 1e-3 {
            return 1.0;
        }
        // Scale about the gear centre: evaluate in unscaled space.
        let q = [s.gear_center[0] + (p[0] - s.gear_center[0]) / k, s.gear_center[1] + (p[1] - s.gear_center[1]) / k];
        sd_gear(q, s.gear_center, s.gear_body, s.tooth_len, s.tooth_half, s.teeth, s.gear_hole, self.pose.gear_angle) * k
    }

    /// Everything that is filled.
    pub fn union(&self, p: Point) -> f32 {
        self.visor(p).min(self.gear(p))
    }

    /// Axis-aligned bounds of the filled shape (sampled), `(min, max)`.
    pub fn bounds(&self) -> (Point, Point) {
        let n = 256;
        let (mut min, mut max) = ([1.0f32, 1.0f32], [0.0f32, 0.0f32]);
        for y in 0..n {
            for x in 0..n {
                let p = [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32];
                if self.union(p) <= 0.0 {
                    min = [min[0].min(p[0]), min[1].min(p[1])];
                    max = [max[0].max(p[0]), max[1].max(p[1])];
                }
            }
        }
        (min, max)
    }
}

/// Easing used by the logo animations (exposed so every front-end animates
/// the logo identically, egui or not).
pub mod easing {
    /// Cubic ease-out.
    pub fn out_cubic(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// Cubic ease-in-out.
    pub fn in_out_cubic(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t < 0.5 {
            4.0 * t * t * t
        } else {
            1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
        }
    }

    /// Ease-out with a small overshoot (for "pops").
    pub fn out_back(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let c1 = 1.70158;
        let c3 = c1 + 1.0;
        1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    }

    /// Exponential ease-out.
    pub fn out_expo(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t >= 1.0 {
            1.0
        } else {
            1.0 - 2f32.powf(-10.0 * t)
        }
    }

    /// Sine ease-in-out.
    pub fn in_out_sine(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        -((std::f32::consts::PI * t).cos() - 1.0) / 2.0
    }
}

/// Named animation sequences, evaluated at a time in seconds.
pub mod sequence {
    use super::{easing, LogoPose};
    use std::f32::consts::TAU;

    /// Duration of the boot animation.
    pub const BOOT_SECS: f32 = 1.4;
    /// Gear revolutions per second while the runtime starts or stops.
    pub const BUSY_RPS: f32 = 0.45;
    /// Period of the lens "breathing" while running.
    pub const BREATHE_SECS: f32 = 4.0;

    /// Boot: the visor rises into place, the gear pops in spinning and the
    /// lenses light up.
    pub fn boot(t: f32) -> LogoPose {
        let rise = easing::out_expo((t / 0.6).clamp(0.0, 1.0));
        let pop = easing::out_back(((t - 0.3) / 0.45).clamp(0.0, 1.0));
        let spin = easing::out_cubic(((t - 0.3) / 0.9).clamp(0.0, 1.0));
        let glow = easing::out_cubic(((t - 0.85) / 0.45).clamp(0.0, 1.0));
        LogoPose { gear_angle: -TAU * 0.5 * (1.0 - spin), gear_scale: pop, lens_glow: glow, visor_offset: 0.12 * (1.0 - rise) }
    }

    /// Opacity during the boot animation.
    pub fn boot_opacity(t: f32) -> f32 {
        easing::out_cubic((t / 0.35).clamp(0.0, 1.0))
    }

    /// Busy (starting or stopping): the gear turns, the lenses pulse.
    pub fn busy(t: f32) -> LogoPose {
        let pulse = 0.5 - 0.5 * (t * TAU / 1.6).cos();
        LogoPose { gear_angle: t * TAU * BUSY_RPS, gear_scale: 1.0, lens_glow: 0.25 + 0.45 * pulse, visor_offset: 0.0 }
    }

    /// Running: lenses lit with a slow breath; the gear rests.
    pub fn running(t: f32) -> LogoPose {
        let breath = 0.5 - 0.5 * (t * TAU / BREATHE_SECS).cos();
        LogoPose { gear_angle: 0.0, gear_scale: 1.0, lens_glow: 0.82 + 0.18 * breath, visor_offset: 0.0 }
    }

    /// Stopped: everything at rest, lenses dark.
    pub fn stopped() -> LogoPose {
        LogoPose::REST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_fits_the_unit_square_with_a_margin() {
        for shape in [LogoShape::STANDARD, LogoShape::SMALL] {
            let (min, max) = LogoField::new(&shape, &LogoPose::REST).bounds();
            assert!(min[0] > 0.02 && min[1] > 0.02, "{min:?}");
            assert!(max[0] < 0.98 && max[1] < 0.98, "{max:?}");
        }
    }

    #[test]
    fn gear_and_visor_never_touch() {
        for shape in [LogoShape::STANDARD, LogoShape::SMALL] {
            let f = LogoField::new(&shape, &LogoPose::REST);
            let n = 300;
            for y in 0..n {
                for x in 0..n {
                    let p = [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32];
                    assert!(!(f.visor(p) < 0.0 && f.gear(p) < 0.0), "overlap at {p:?}");
                }
            }
        }
    }

    #[test]
    fn lenses_and_hole_are_empty() {
        let s = LogoShape::STANDARD;
        let f = LogoField::new(&s, &LogoPose::REST);
        let lens = [s.visor_center[0] - s.lens_dx, s.visor_center[1] - 0.008];
        assert!(f.visor(lens) > 0.0 && f.lenses(lens) < 0.0);
        assert!(f.gear(s.gear_center) > 0.0);
        assert!(f.visor([s.visor_center[0], s.visor_center[1] - 0.15]) < 0.0);
    }

    #[test]
    fn rotating_the_gear_moves_teeth_not_the_body() {
        let s = LogoShape::STANDARD;
        let rest = LogoField::new(&s, &LogoPose::REST);
        let turned = LogoField::new(&s, &LogoPose { gear_angle: TAU / (2.0 * s.teeth as f32), ..LogoPose::REST });
        let tip = [s.gear_center[0] + s.gear_body + s.tooth_len * 0.6, s.gear_center[1]];
        assert!(rest.gear(tip) < 0.0 && turned.gear(tip) > 0.0);
        let body = [s.gear_center[0] + s.gear_body * 0.8, s.gear_center[1]];
        assert!(rest.gear(body) < 0.0 && turned.gear(body) < 0.0);
    }

    #[test]
    fn sequences_settle() {
        let end = sequence::boot(sequence::BOOT_SECS + 0.2);
        assert!((end.gear_scale - 1.0).abs() < 1e-3 && end.visor_offset.abs() < 1e-3 && end.lens_glow > 0.99);
        assert!(end.gear_angle.abs() < 1e-3);
    }
}
