//! Programs that draw with Direct3D 11 (`XR_KHR_D3D11_enable`).

use openvrx_client::graphics::d3d11::Direct3D11;
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::{adapter, Api};
use crate::border::{guard, output};
use crate::extensions::Extension;
use crate::sys::*;

/// The device a program passed.
///
/// # Safety
/// The device must be null or live.
pub unsafe fn open(binding: &XrGraphicsBindingD3D11KHR) -> Result<Box<dyn GraphicsDevice>, ClientError> {
    // SAFETY: passed on to the caller.
    let device = unsafe { ID3D11Device::from_raw_borrowed(&binding.device) };
    let device = device.ok_or_else(|| ClientError::Graphics("the program passed no Direct3D 11 device".into()))?;
    Ok(Box::new(Direct3D11::new(device)?))
}

/// `xrGetD3D11GraphicsRequirementsKHR`
pub unsafe extern "system" fn requirements(instance: XrInstance, system: XrSystemId, requirements: *mut XrGraphicsRequirementsD3D11KHR) -> XrResult {
    guard("xrGetD3D11GraphicsRequirementsKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::D3d11)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        let requirements = unsafe { output(requirements, "xrGetD3D11GraphicsRequirementsKHR", "graphicsRequirements") }?;
        requirements.adapter_luid = adapter(&instance)?.into();
        requirements.min_feature_level = D3D_FEATURE_LEVEL_11_0.0;
        instance.asked_requirements(Api::Direct3D11);
        Ok(XrResult::SUCCESS)
    })
}
