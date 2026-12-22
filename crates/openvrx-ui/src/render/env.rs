//! Geometry of the default environment, generated on the CPU once: the
//! floor.  The look comes from the shaders and the palette.

use std::f32::consts::TAU;

/// Interleaved model vertices: position, normal, uv, color (11 floats).
pub const MODEL_STRIDE: usize = 11;

/// Floor disc (positions only).
pub fn floor(radius: f32, segments: u32) -> (Vec<f32>, Vec<u32>) {
    let mut v = vec![0.0, 0.0, 0.0];
    let mut i = Vec::new();
    for s in 0..segments {
        let a = s as f32 / segments as f32 * TAU;
        v.extend_from_slice(&[a.cos() * radius, 0.0, a.sin() * radius]);
        let next = (s + 1) % segments;
        i.extend_from_slice(&[0, 1 + s, 1 + next]);
    }
    (v, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_fan() {
        let (v, i) = floor(10.0, 8);
        assert_eq!(v.len(), 9 * 3);
        assert_eq!(i.len(), 8 * 3);
    }
}
