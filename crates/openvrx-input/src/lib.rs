//! Actions and bindings, the way OpenVR has them.
//!
//! A program lists its *actions* ("grab", "teleport") in a manifest and
//! brings *bindings*: files that say, for each kind of controller, which
//! button does what.  This crate reads both and turns what controllers report
//! into the state of actions.
//!
//! * [`ActionManifest`], [`Binding`]: the files.
//! * [`InputEngine`]: what actions are like at the moment.
//! * [`OldDevice`]: buttons and axes for programs that know no actions.
//! * [`nearest_binding`]: which binding to take when a program has none for a
//!   controller.
//! * [`unsupported`]: what OpenVRX doesn't do of what a file asks for.
//! * [`editing`]: making and changing bindings by hand, and writing them.
//! * [`skeleton`]: calculations with the bones of a hand.
//!
//! It knows nothing of the runtime or of Windows.  Whoever uses it passes
//! what the devices say and gets numbers back; names of paths are text in
//! lower case, because OpenVR doesn't tell upper from lower case.

mod binding;
pub mod editing;
mod engine;
mod json;
mod legacy;
mod manifest;
mod modes;
mod parts;
pub mod skeleton;
mod support;

pub use binding::{nearest_binding, Binding, Chord, Link, Mode, Parameters, SetBindings, Source};
pub use engine::{
    ActiveSet, Analog, BindingInfo, Controller, Digital, InputEngine, MotorSource, OriginId, OriginInfo, PoseSource, SkeletonSource, Values,
};
pub use json::{parse as parse_json, JsonError};
pub use legacy::{OldButtons, OldDevice};
pub use manifest::{Action, ActionKind, ActionManifest, ActionSet, DefaultBinding};
pub use parts::{Reading, EMPTY_READING};
pub use support::{unsupported, Unsupported};

/// Why a file can't be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    /// It isn't JSON, not even roughly.
    #[error("it can't be read: {0}")]
    Json(#[from] JsonError),
    /// It is something else.
    #[error("it has no \"{0}\"")]
    Missing(&'static str),
}
