//! The colours of the whole picture as the user wants them: brightness,
//! contrast and so on.
//!
//! They are changed once, in the program that shows a finished eye image
//! somewhere: on the panel, in a driver's texture, in the VR View.  The eye
//! images themselves stay as they were drawn, so whatever looks at them, such
//! as the search for their ends or the closeness of things, isn't misled.
//!
//! Each of these programs is there twice.  Without a grade the plain one runs,
//! which knows nothing of all this.
//!
//! The eye images and every target are eight bits per colour and
//! gamma-encoded, and the views of both undo that: a program reads and writes
//! linear light.  White balance, brightness and saturation are done in that.
//! Gamma and contrast are about what the eye sees, so they work on its square
//! root, which is close to the steps of the encoding.

use openvrx_config::ColorConfig;

use super::shaders::Program;
use super::tools::Tools;
use crate::renderer::backend::Result;

/// What a warmth of 1, one of -1, and a tint of 1 do to red, green and blue, as
/// logarithms.  Warm is a white of 5000 K, cool one of 10000 K.
const WARM: [f32; 3] = [0.24, 0.0, -0.24];
const COOL: [f32; 3] = [-0.13, 0.0, 0.35];
const MAGENTA: [f32; 3] = [0.0, -0.12, 0.0];
/// How much of the brightness is in red, green and blue (Rec. 709).  As in the
/// program.
const LIGHT: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// The byte 128, as the root of its light: what contrast turns around.
const MIDDLE: f32 = 0.4646;
/// Below about this the gamma curve is a straight line.  A plain power has no
/// end to its slope at black: it would make steps of five out of those of one,
/// and a haze out of the noise there.
const TOE: f32 = 0.05;

/// `cbuffer Grade` of `common.hlsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grade {
    /// What red, green and blue are multiplied with, and how much of that is
    /// taken back where it is bright.
    light: [f32; 4],
    /// The gamma curve: its power, what is added before it, and what is taken
    /// away and multiplied with after it so that black and white stay.
    curve: [f32; 4],
    /// Contrast, its middle, and the saturation.
    shape: [f32; 4],
}

impl Grade {
    /// `None` when the picture stays as it is.
    pub fn of(color: &ColorConfig) -> Option<Self> {
        let color = color.checked();
        if color.is_neutral() {
            return None;
        }
        let white = if color.warmth > 0.0 { WARM } else { COOL };
        let balance: [f32; 3] = std::array::from_fn(|i| (color.warmth.abs() * white[i] + color.tint * MAGENTA[i]).exp());
        // White stays about as bright.
        let bright: f32 = balance.iter().zip(LIGHT).map(|(part, light)| part * light).sum();
        let [red, green, blue] = balance.map(|part| part / bright * color.brightness);
        // What goes beyond white comes back to it, and the more the brighter it
        // is, so that clouds and a warm white keep their colours.
        let most = red.max(green).max(blue).max(1.0);
        let power = 1.0 / color.gamma;
        let black = TOE.powf(power);
        Some(Self {
            light: [red, green, blue, (most - 1.0) / most],
            curve: [power, TOE, black, 1.0 / ((1.0 + TOE).powf(power) - black)],
            shape: [(color.contrast - 1.0) / (MIDDLE * (1.0 - MIDDLE)), MIDDLE, color.saturation, 0.0],
        })
    }

    /// What the program makes of a colour in linear light, but for the grain
    /// that hides the steps.
    #[cfg(test)]
    pub fn applied_to(&self, color: [f32; 3]) -> [f32; 3] {
        let [red, green, blue, roll] = self.light;
        let [power, toe, black, scale] = self.curve;
        let [contrast, middle, saturation, _] = self.shape;
        let lit = [color[0] * red, color[1] * green, color[2] * blue];
        let most = lit[0].max(lit[1]).max(lit[2]);
        let curved = lit.map(|c| {
            let seen = (c / (1.0 + roll * most)).sqrt();
            let seen = ((seen + toe).powf(power) - black) * scale;
            (seen + contrast * seen * (1.0 - seen) * (seen - middle)).powi(2)
        });
        let grey: f32 = curved.iter().zip(LIGHT).map(|(c, light)| c * light).sum();
        curved.map(|c| (grey + (c - grey) * saturation).clamp(0.0, 1.0))
    }
}

/// Which of the two programs shows a finished image: the plain one, or the one
/// with these colours, whose numbers are on the card then.
pub fn program(tools: &Tools, grade: Option<&Grade>, [plain, graded]: [Program; 2]) -> Result<Program> {
    match grade {
        None => Ok(plain),
        Some(grade) => tools.grade(grade).map(|()| graded),
    }
}
