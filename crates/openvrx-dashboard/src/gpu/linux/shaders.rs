//! The shader programs, compiled beforehand.
//!
//! `cargo shaders` makes the files out of `shaders/dashboard.hlsl`, on a PC with
//! the Vulkan SDK, and a test sees to it that they fit.  That command reads the
//! table below, so its lines have to stay as they are.

macro_rules! programs {
    ($($(#[$doc:meta])* $name:ident = $source:ident $entry:literal $profile:literal,)*) => {
        $($(#[$doc])* pub const $name: (&str, &[u8]) = ($entry, include_bytes!(concat!("../shaders/spirv/", $entry, ".spv")));)*
    };
}

programs! {
    /// Corners of egui's shapes.
    SHAPE_VERTEX = DASHBOARD "shape_vertex" "vs_5_0",
    /// Their colours.
    SHAPE_PIXEL = DASHBOARD "shape_pixel" "ps_5_0",
    /// One triangle over the whole target.
    FULL_VERTEX = DASHBOARD "full_vertex" "vs_5_0",
    /// A canvas in linear light.
    TO_LINEAR_PIXEL = DASHBOARD "to_linear_pixel" "ps_5_0",
}
