//! SVG export of the logo and the app icon, generated from the same geometry
//! as every other rendering.

use std::fmt::Write as _;

use crate::color::{IconColors, Rgb};
use crate::logo::{sd_gear, LogoPose, LogoShape};

const VIEW: f32 = 512.0;

/// The logo on a transparent background: headset in `colors.glyph`, gear in
/// `colors.gear`.
pub fn logo_svg(colors: &IconColors) -> String {
    let shape = LogoShape::STANDARD;
    let mut out = header();
    out.push_str(&logo_defs(&shape, colors, 0.0, VIEW, None));
    out.push_str("  </defs>\n");
    out.push_str(&logo_body(&shape, 0.0, VIEW, None));
    out.push_str("</svg>\n");
    out
}

/// The application icon: rounded gradient tile and logo.
pub fn icon_svg(colors: &IconColors) -> String {
    let shape = LogoShape::STANDARD;
    let inset = (VIEW * 0.035).round();
    let tile = VIEW - 2.0 * inset;
    let unit = tile * 0.84;
    let offset = (VIEW - unit) * 0.5;
    let lens = colors.tile_b.shade(0.35).lerp(colors.tile_a.tint(0.35), 0.6);
    let mut out = header();
    let _ = write!(
        out,
        concat!(
            "    <linearGradient id=\"tile\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">\n",
            "      <stop offset=\"0\" stop-color=\"{a}\"/>\n",
            "      <stop offset=\"1\" stop-color=\"{b}\"/>\n",
            "    </linearGradient>\n",
            "    <radialGradient id=\"light\" cx=\"0.2\" cy=\"0.15\" r=\"0.75\">\n",
            "      <stop offset=\"0\" stop-color=\"#FFFFFF\" stop-opacity=\"0.16\"/>\n",
            "      <stop offset=\"1\" stop-color=\"#FFFFFF\" stop-opacity=\"0\"/>\n",
            "    </radialGradient>\n",
            "    <filter id=\"shadow\" x=\"-20%\" y=\"-20%\" width=\"140%\" height=\"140%\">\n",
            "      <feDropShadow dx=\"0\" dy=\"{dy:.1}\" stdDeviation=\"{blur:.1}\" flood-color=\"{shadow}\" flood-opacity=\"0.32\"/>\n",
            "    </filter>\n",
        ),
        a = colors.tile_a.to_hex_string(),
        b = colors.tile_b.to_hex_string(),
        dy = unit * 0.018,
        blur = unit * 0.022,
        shadow = colors.tile_b.shade(0.35).to_hex_string(),
    );
    out.push_str(&logo_defs(&shape, colors, offset, unit, Some(lens)));
    out.push_str("  </defs>\n");
    let r = tile * 0.225;
    let _ = writeln!(out, "  <rect x=\"{inset}\" y=\"{inset}\" width=\"{tile}\" height=\"{tile}\" rx=\"{r:.1}\" fill=\"url(#tile)\"/>");
    let _ = writeln!(out, "  <rect x=\"{inset}\" y=\"{inset}\" width=\"{tile}\" height=\"{tile}\" rx=\"{r:.1}\" fill=\"url(#light)\"/>");
    out.push_str("  <g filter=\"url(#shadow)\">\n");
    out.push_str(&logo_body(&shape, offset, unit, Some(lens)));
    out.push_str("  </g>\n</svg>\n");
    out
}

fn header() -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{v}\" height=\"{v}\" viewBox=\"0 0 {v} {v}\">\n  <title>OpenVRX</title>\n  <defs>\n",
        v = VIEW
    )
}

fn logo_defs(s: &LogoShape, colors: &IconColors, o: f32, unit: f32, lens: Option<Rgb>) -> String {
    let at = |v: f32| o + v * unit;
    let len = |v: f32| v * unit;
    let mut out = String::new();
    let _ = write!(
        out,
        concat!(
            "    <linearGradient id=\"visor\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"{y0:.2}\" x2=\"0\" y2=\"{y1:.2}\">\n",
            "      <stop offset=\"0\" stop-color=\"{top}\"/>\n",
            "      <stop offset=\"1\" stop-color=\"{bottom}\"/>\n",
            "    </linearGradient>\n",
            "    <linearGradient id=\"gear\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"{g0:.2}\" x2=\"0\" y2=\"{g1:.2}\">\n",
            "      <stop offset=\"0\" stop-color=\"{gtop}\"/>\n",
            "      <stop offset=\"1\" stop-color=\"{gbottom}\"/>\n",
            "    </linearGradient>\n",
        ),
        y0 = at(0.4),
        y1 = at(0.85),
        top = colors.glyph.to_hex_string(),
        bottom = if lens.is_some() { colors.glyph.mix(colors.tile_a, 0.28) } else { colors.glyph }.to_hex_string(),
        g0 = at(0.12),
        g1 = at(0.5),
        gtop = colors.gear.tint(0.18).to_hex_string(),
        gbottom = colors.gear.shade(0.1).to_hex_string(),
    );
    // Everything cut out of the visor: nose arch, lens windows, gear clearance.
    let _ = writeln!(out, "    <mask id=\"visor-cut\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{VIEW}\" height=\"{VIEW}\">");
    let _ = writeln!(out, "      <rect x=\"0\" y=\"0\" width=\"{VIEW}\" height=\"{VIEW}\" fill=\"#FFFFFF\"/>");
    let _ = writeln!(
        out,
        "      <circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{:.2}\" fill=\"#000000\"/>",
        at(s.notch_center[0]),
        at(s.notch_center[1]),
        len(s.notch_radius)
    );
    for side in [-1.0f32, 1.0] {
        out.push_str(&lens_rect(s, o, unit, side, "#000000"));
    }
    let _ = writeln!(
        out,
        "      <circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{:.2}\" fill=\"#000000\"/>",
        at(s.gear_center[0]),
        at(s.gear_center[1]),
        len(s.gear_outer() + s.gap)
    );
    out.push_str("    </mask>\n");
    out
}

fn lens_rect(s: &LogoShape, o: f32, unit: f32, side: f32, fill: &str) -> String {
    let cx = s.visor_center[0] + side * s.lens_dx;
    let cy = s.visor_center[1] - 0.008;
    format!(
        "      <rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\" fill=\"{fill}\"/>\n",
        o + (cx - s.lens_half[0]) * unit,
        o + (cy - s.lens_half[1]) * unit,
        2.0 * s.lens_half[0] * unit,
        2.0 * s.lens_half[1] * unit,
        s.lens_radius.min(s.lens_half[0]).min(s.lens_half[1]) * unit
    )
}

fn logo_body(s: &LogoShape, o: f32, unit: f32, lens: Option<Rgb>) -> String {
    let at = |v: f32| o + v * unit;
    let mut out = String::new();
    if let Some(lens) = lens {
        out.push_str("  <g opacity=\"0.9\">\n");
        for side in [-1.0f32, 1.0] {
            out.push_str(&lens_rect(s, o, unit, side, &lens.to_hex_string()));
        }
        out.push_str("  </g>\n");
    }
    out.push_str("  <g mask=\"url(#visor-cut)\" fill=\"url(#visor)\">\n");
    let r = s.visor_radius.min(s.visor_half[0]).min(s.visor_half[1]);
    let _ = writeln!(
        out,
        "    <rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\"/>",
        at(s.visor_center[0] - s.visor_half[0]),
        at(s.visor_center[1] - s.visor_half[1]),
        2.0 * s.visor_half[0] * unit,
        2.0 * s.visor_half[1] * unit,
        r * unit
    );
    if s.straps {
        for side in [-1.0f32, 1.0] {
            let cx = s.visor_center[0] + side * (s.visor_half[0] + s.strap_half[0] * 0.35);
            let _ = writeln!(
                out,
                "    <rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\"/>",
                at(cx - s.strap_half[0]),
                at(s.visor_center[1] - s.strap_half[1]),
                2.0 * s.strap_half[0] * unit,
                2.0 * s.strap_half[1] * unit,
                s.strap_half[0] * 0.9 * unit
            );
        }
    }
    out.push_str("  </g>\n");
    let _ = writeln!(out, "  <path fill=\"url(#gear)\" fill-rule=\"evenodd\" d=\"{}\"/>", gear_path(s, o, unit));
    out
}

/// The gear outline traced from its distance field (it is star-shaped
/// around its centre, so a bisection along each ray finds the edge).
fn gear_path(s: &LogoShape, o: f32, unit: f32) -> String {
    let pose = LogoPose::REST;
    let c = s.gear_center;
    let sd = |p: [f32; 2]| sd_gear(p, c, s.gear_body, s.tooth_len, s.tooth_half, s.teeth, 0.0, pose.gear_angle);
    let n = 720;
    let mut d = String::new();
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let dir = [a.cos(), a.sin()];
        let (mut lo, mut hi) = (s.gear_body * 0.5, s.gear_outer() * 1.2);
        for _ in 0..30 {
            let mid = 0.5 * (lo + hi);
            if sd([c[0] + dir[0] * mid, c[1] + dir[1] * mid]) < 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let r = 0.5 * (lo + hi);
        let _ = write!(d, "{}{:.2},{:.2} ", if i == 0 { "M" } else { "L" }, o + (c[0] + dir[0] * r) * unit, o + (c[1] + dir[1] * r) * unit);
    }
    d.push_str("Z ");
    let (cx, cy, h) = (o + c[0] * unit, o + c[1] * unit, s.gear_hole * unit);
    let _ = write!(d, "M{:.2},{cy:.2} A{h:.2},{h:.2} 0 1 0 {:.2},{cy:.2} A{h:.2},{h:.2} 0 1 0 {:.2},{cy:.2} Z", cx + h, cx - h, cx + h);
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svgs_are_well_formed_enough() {
        for svg in [icon_svg(&IconColors::default()), logo_svg(&IconColors::default())] {
            assert!(svg.starts_with("<svg"));
            assert!(svg.trim_end().ends_with("</svg>"));
            assert_eq!(svg.matches("<defs>").count(), svg.matches("</defs>").count());
            assert_eq!(svg.matches("<mask").count(), svg.matches("</mask>").count());
            assert_eq!(svg.matches("<path").count(), 1);
            assert!(!svg.contains("NaN") && !svg.contains("inf"));
        }
    }
}
