//! The shader programs.
//!
//! There is one source for all of them, in HLSL.  Windows brings a compiler for
//! it, so there they are compiled when the compositor starts.  For Vulkan
//! `cargo shaders` compiles them beforehand, on a PC with the Vulkan SDK; the
//! results are beside the sources and a test sees to it that they fit.  That
//! command reads the table below, so its lines have to stay as they are.

#[cfg_attr(windows, path = "shaders/windows.rs")]
#[cfg_attr(target_os = "linux", path = "shaders/linux.rs")]
mod system;

pub use system::Compiled;

macro_rules! programs {
    ($($(#[$doc:meta])* $name:ident = $source:ident $entry:literal $profile:literal,)*) => {
        /// A shader program.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Program {
            $($(#[$doc])* $name,)*
        }

        impl Program {
            /// Program, source, and the names of the function and the profile
            /// with the zero byte the compiler wants.
            #[cfg(windows)]
            const ALL: &'static [(Program, &'static str, &'static str, &'static str)] =
                &[$((Program::$name, system::$source, concat!($entry, "\0"), concat!($profile, "\0")),)*];

            /// Program, the name of its function, and its code for Vulkan.
            #[cfg(target_os = "linux")]
            const ALL: &'static [(Program, &'static str, &'static [u8])] =
                &[$((Program::$name, $entry, include_bytes!(concat!("../shaders/spirv/", $entry, ".spv"))),)*];
        }
    };
}

programs! {
    /// One triangle over the whole target.
    FullVs = NOTHING "full_vs" "vs_5_0",
    /// A whole view of a program.
    ViewPs = LAYERS "view_ps" "ps_5_0",
    /// A flat or bent panel.
    PanelVs = LAYERS "panel_vs" "vs_5_0",
    /// Its picture.
    PanelPs = LAYERS "panel_ps" "ps_5_0",
    /// Part of a sphere.
    GlobePs = LAYERS "globe_ps" "ps_5_0",
    /// The headset's camera, all around.
    CameraPs = CAMERA "camera_ps" "ps_5_0",
    /// A flat screen for it.
    CameraScreenVs = CAMERA "camera_screen_vs" "vs_5_0",
    /// Its picture on that.
    CameraScreenPs = CAMERA "camera_screen_ps" "ps_5_0",
    /// A plain ground below a plain colour.
    GroundPs = SURROUNDINGS "ground_ps" "ps_5_0",
    /// One colour.
    EmptyPs = SURROUNDINGS "empty_ps" "ps_5_0",
    /// A picture of all directions.
    PanoramaPs = SURROUNDINGS "panorama_ps" "ps_5_0",
    /// One that has a size.
    DomePs = SURROUNDINGS "dome_ps" "ps_5_0",
    /// Walls and floor line of the boundary.
    BoundaryVs = BOUNDARY "boundary_vs" "vs_5_0",
    /// A wall.
    WallPs = BOUNDARY "wall_ps" "ps_5_0",
    /// The line on the floor.
    LinePs = BOUNDARY "line_ps" "ps_5_0",
    /// The floor beside that line.
    FloorPs = BOUNDARY "floor_ps" "ps_5_0",
    /// A render model's geometry.
    ModelVs = MODELS "model_vs" "vs_5_0",
    /// A render model's surface.
    ModelPs = MODELS "model_ps" "ps_5_0",
    /// The mesh of the lens correction.
    LensVs = LENS "lens_vs" "vs_5_0",
    /// The lens correction, colour by colour.
    LensPs = LENS "lens_ps" "ps_5_0",
    /// The same in the user's colours.
    LensGradedPs = LENS "lens_graded_ps" "ps_5_0",
    /// What the lens can't show.
    HiddenVs = LENS "hidden_vs" "vs_5_0",
    /// A copy in another size.
    CopyPs = LENS "copy_ps" "ps_5_0",
    /// The same in the user's colours.
    CopyGradedPs = LENS "copy_graded_ps" "ps_5_0",
    /// An eye image as a camera beside the eye would have it.
    CameraViewPs = VIEW "camera_view_ps" "ps_5_0",
    /// The same in the user's colours.
    CameraViewGradedPs = VIEW "camera_view_graded_ps" "ps_5_0",
    /// Both eyes' images as one.
    JoinedPs = VIEW "joined_ps" "ps_5_0",
    /// The same in the user's colours.
    JoinedGradedPs = VIEW "joined_graded_ps" "ps_5_0",
    /// How far apart these are where they meet, for every guess how close things
    /// are there.
    DifferencePs = VIEW "difference_ps" "ps_5_0",
    /// The best of these guesses.
    ClosenessPs = VIEW "closeness_ps" "ps_5_0",
    /// Where both eyes' images end.
    RimPs = RIM "rim_ps" "ps_5_0",
    /// An image of the same size with a weight.
    BlendPs = LENS "blend_ps" "ps_5_0",
    /// One colour over everything.
    ColorPs = LENS "color_ps" "ps_5_0",
    /// Motion smoothing: a small picture of the brightness.
    BrightnessPs = MOTION "brightness_ps" "ps_5_0",
    /// That of two frames beside each other.
    PairPs = MOTION "pair_ps" "ps_5_0",
    /// Half the size.
    HalfPs = MOTION "half_ps" "ps_5_0",
    /// How every place moved.
    SearchPs = MOTION "search_ps" "ps_5_0",
    /// How far that can be trusted.
    TrustPs = MOTION "trust_ps" "ps_5_0",
    /// The same without strays.
    AgreedPs = MOTION "agreed_ps" "ps_5_0",
    /// A net that moves on.
    MovedVs = MOTION "moved_vs" "vs_5_0",
    /// Where its places came from.
    MovedPs = MOTION "moved_ps" "ps_5_0",
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shader_compiles_without_a_warning() {
        let compiled = Compiled::get().expect("every shader");
        let kind: &[u8] = if cfg!(windows) { b"DXBC" } else { &0x0723_0203u32.to_le_bytes() };
        for (program, ..) in Program::ALL {
            assert!(compiled.code(*program).starts_with(kind), "{program:?}");
        }
    }
}
