//! Programs that draw with Direct3D 12 (`XR_KHR_D3D12_enable`).

use openvrx_client::graphics::d3d12::Direct3D12;
use openvrx_client::graphics::GraphicsDevice;
use openvrx_client::ClientError;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;

use super::{adapter, Api};
use crate::border::{guard, output};
use crate::extensions::Extension;
use crate::sys::*;

/// The device and queue a program passed.
///
/// # Safety
/// Both must be null or live.
pub unsafe fn open(binding: &XrGraphicsBindingD3D12KHR) -> Result<Box<dyn GraphicsDevice>, ClientError> {
    if binding.device.is_null() || binding.queue.is_null() {
        return Err(ClientError::Graphics("the program passed no Direct3D 12 device, or no queue".into()));
    }
    // SAFETY: neither is null, and the caller vouches for the rest.
    Ok(Box::new(unsafe { Direct3D12::new(binding.device, binding.queue) }?))
}

/// `xrGetD3D12GraphicsRequirementsKHR`
pub unsafe extern "system" fn requirements(instance: XrInstance, system: XrSystemId, requirements: *mut XrGraphicsRequirementsD3D12KHR) -> XrResult {
    guard("xrGetD3D12GraphicsRequirementsKHR", || {
        let instance = instance.get()?;
        instance.need(Extension::D3d12)?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        let requirements = unsafe { output(requirements, "xrGetD3D12GraphicsRequirementsKHR", "graphicsRequirements") }?;
        requirements.adapter_luid = adapter(&instance)?.into();
        requirements.min_feature_level = D3D_FEATURE_LEVEL_11_0.0;
        instance.asked_requirements(Api::Direct3D12);
        Ok(XrResult::SUCCESS)
    })
}
