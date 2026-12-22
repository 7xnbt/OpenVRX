//! Programs that draw with OpenGL (`XR_KHR_opengl_enable`).

use openvrx_client::graphics::opengl::OpenGl;
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;

use super::Api;
use crate::border::{guard, output};
use crate::extensions::Extension;
use crate::sys::*;

/// The context a program passed.
///
/// # Safety
/// Both handles must be null or live.
pub unsafe fn open(binding: &XrGraphicsBindingOpenGLWin32KHR) -> Result<Box<dyn GraphicsDevice>, ClientError> {
    if binding.h_dc.is_null() || binding.h_glrc.is_null() {
        return Err(ClientError::Graphics("the program passed no OpenGL context, or no device context".into()));
    }
    // SAFETY: neither is null, and the caller vouches for the rest.
    Ok(Box::new(unsafe { OpenGl::new(binding.h_dc, binding.h_glrc) }?))
}

/// `xrGetOpenGLGraphicsRequirementsKHR`
pub unsafe extern "system" fn requirements(instance: XrInstance, system: XrSystemId, requirements: *mut XrGraphicsRequirementsOpenGLKHR) -> XrResult {
    guard("xrGetOpenGLGraphicsRequirementsKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::OpenGl)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        let requirements = unsafe { output(requirements, "xrGetOpenGLGraphicsRequirementsKHR", "graphicsRequirements") }?;
        requirements.min_api_version_supported = make_version(4, 2, 0);
        // The last version there will be.  Programs compare with their
        // whole version, so the patch number must not be in the way.
        requirements.max_api_version_supported = make_version(4, 6, 0xffff);
        instance.asked_requirements(Api::OpenGl);
        Ok(XrResult::SUCCESS)
    })
}
