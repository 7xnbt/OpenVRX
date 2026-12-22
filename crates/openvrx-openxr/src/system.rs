//! The system: the headset, and how to draw for it.

use std::sync::Arc;
use std::time::Duration;

use openvrx_client::{ClientError, ViewSetup};
use openvrx_core::properties::id;
use openvrx_ipc::session::{AppLimits, AppRequest, AppResponse, DeviceDetail};
use openvrx_ipc::shared::{SharedLimits, MAX_LAYERS};

use crate::border::{enumerate, enumerate_structures, find_mut, guard, input, output, truth, write_text, Out};
use crate::error::{advise, Failure, Outcome};
use crate::extensions::Extension;
use crate::instance::Instance;
use crate::sys::*;
use crate::RUNTIME_NAME;

/// The one system there is.
pub const SYSTEM: XrSystemId = 1;

/// Largest image the compositor shares.
pub const MAX_IMAGE_SIZE: u32 = 16384;

/// How long a program waits for the headset while the runtime is still
/// starting its drivers.
const HEADSET_TIMEOUT: Duration = Duration::from_secs(15);

impl Instance {
    /// Refuse a number that isn't the system's.
    pub fn check_system(&self, system: XrSystemId) -> Outcome<()> {
        if system == SYSTEM {
            return Ok(());
        }
        Err(Failure::new(XrResult::ERROR_SYSTEM_INVALID, format!("there is no system {system}")))
    }

    /// The limits of this program: its session's, or those a session would
    /// have now.
    fn limits(&self) -> SharedLimits {
        if let Some(session) = self.sessions().first() {
            return session.client.limits();
        }
        let link = self.link();
        if !link.is_alive() {
            return SharedLimits::default();
        }
        let problem = match link.app(AppRequest::GetLimits) {
            Ok(AppResponse::Limits(limits)) => return shared(&limits),
            Ok(other) => format!("the runtime answered with {other:?}"),
            Err(error) => error.to_string(),
        };
        // Some programs ask for their image size every frame.
        advise("xrEnumerateViewConfigurationViews", "limits", &format!("the program's limits are not known yet: {problem}"));
        SharedLimits::default()
    }

    /// What to draw, if there is or was a headset.
    pub fn views(&self) -> Option<ViewSetup> {
        let display = self.display()?;
        Some(ViewSetup::new(&display.geometry, &self.limits()))
    }

    /// Refuse anything but two views, also without a headset: then there is
    /// nothing to draw for.
    fn check_view_configuration(&self, kind: XrViewConfigurationType) -> Outcome<()> {
        if kind == XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO && self.display().is_some() {
            return Ok(());
        }
        let text = format!("the system has no view configuration {kind}");
        Err(Failure::new(XrResult::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED, text))
    }
}

/// As a session's shared memory holds them.
fn shared(limits: &AppLimits) -> SharedLimits {
    SharedLimits {
        render_scale: limits.render_scale,
        world_scale: limits.world_scale,
        field_of_view: limits.field_of_view,
        frame_rate_cap: limits.frame_rate_cap,
        fixed_foveated: limits.fixed_foveated,
        ..Default::default()
    }
}

/// What to call a device: its maker and its model.
pub fn device_name(device: &DeviceDetail) -> Option<String> {
    let maker = device.properties.string(id::MANUFACTURER_NAME).map(str::trim);
    let model = device.properties.string(id::MODEL_NUMBER).map(str::trim)?;
    Some(match maker {
        Some(maker) if !maker.is_empty() && !model.to_lowercase().starts_with(&maker.to_lowercase()) => format!("{maker} {model}"),
        _ => model.to_owned(),
    })
}

/// `xrGetSystem`
pub unsafe extern "system" fn get(instance: XrInstance, info: *const XrSystemGetInfo, system: *mut XrSystemId) -> XrResult {
    guard("xrGetSystem", || {
        let instance = instance.get()?;
        // SAFETY: the program passes pointers as the specification says.
        let (info, out) = unsafe { (input(info, "getInfo")?, Out::new(system, "systemId")?) };
        match info.form_factor {
            XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY => {}
            XR_FORM_FACTOR_HANDHELD_DISPLAY => {
                return Err(Failure::expected(XrResult::ERROR_FORM_FACTOR_UNSUPPORTED, "OpenVRX is for headsets only"));
            }
            other => return Err(Failure::invalid(format!("there is no form factor {other}"))),
        }
        let display = match instance.living_link() {
            Ok(link) => link.wait_for_display(HEADSET_TIMEOUT),
            Err(error @ ClientError::Incompatible(_)) => {
                let text = format!("the runtime was replaced while the program ran: {error}");
                return Err(Failure::new(XrResult::ERROR_INSTANCE_LOST, text));
            }
            Err(error) => {
                tracing::debug!(%error, "no connection to the runtime");
                None
            }
        };
        // Programs that don't draw can do without a headset.
        if display.is_none() && !instance.enabled.has(Extension::Headless) {
            return Err(Failure::expected(XrResult::ERROR_FORM_FACTOR_UNAVAILABLE, "no headset is connected"));
        }
        instance.remember_display(display);
        out.set(SYSTEM);
        Ok(XrResult::SUCCESS)
    })
}

/// `xrGetSystemProperties`
pub unsafe extern "system" fn properties(instance: XrInstance, system: XrSystemId, properties: *mut XrSystemProperties) -> XrResult {
    guard("xrGetSystemProperties", || {
        let instance = instance.get()?;
        instance.check_system(system)?;
        // SAFETY: the program passes pointers as the specification says.
        let properties = unsafe { output(properties, "xrGetSystemProperties", "properties") }?;
        let headset = instance.link().device(0);
        properties.system_id = SYSTEM;
        // A number of the USB consortium for the maker; drivers don't tell.
        properties.vendor_id = 0;
        let name = match headset.as_deref().and_then(device_name) {
            Some(name) => format!("{name} ({RUNTIME_NAME})"),
            None => format!("No headset ({RUNTIME_NAME})"),
        };
        write_text(&mut properties.system_name, &name);
        properties.graphics_properties = XrSystemGraphicsProperties {
            max_swapchain_image_height: MAX_IMAGE_SIZE,
            max_swapchain_image_width: MAX_IMAGE_SIZE,
            max_layer_count: MAX_LAYERS as u32,
        };
        properties.tracking_properties = XrSystemTrackingProperties { orientation_tracking: XR_TRUE, position_tracking: XR_TRUE };
        // SAFETY: as above.
        unsafe {
            if let (true, Some(hands)) =
                (instance.enabled.has(Extension::HandTracking), find_mut::<XrSystemHandTrackingPropertiesEXT>(properties.next))
            {
                // Controllers that know about fingers may come at any time.
                hands.supports_hand_tracking = XR_TRUE;
            }
            if let (true, Some(presence)) =
                (instance.enabled.has(Extension::UserPresence), find_mut::<XrSystemUserPresencePropertiesEXT>(properties.next))
            {
                presence.supports_user_presence = truth(has_proximity_sensor(headset.as_ref()));
            }
        }
        Ok(XrResult::SUCCESS)
    })
}

/// Whether the headset can tell that it is worn.
fn has_proximity_sensor(headset: Option<&Arc<DeviceDetail>>) -> bool {
    headset.and_then(|h| h.properties.bool(id::CONTAINS_PROXIMITY_SENSOR)).unwrap_or(false)
}

/// `xrEnumerateViewConfigurations`
pub unsafe extern "system" fn enumerate_view_configurations(
    instance: XrInstance,
    system: XrSystemId,
    capacity: u32,
    count: *mut u32,
    kinds: *mut XrViewConfigurationType,
) -> XrResult {
    guard("xrEnumerateViewConfigurations", || {
        let instance = instance.get()?;
        instance.check_system(system)?;
        let known: &[_] = if instance.display().is_some() { &[XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO] } else { &[] };
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate(known, capacity, count, kinds) }
    })
}

/// `xrGetViewConfigurationProperties`
pub unsafe extern "system" fn view_configuration_properties(
    instance: XrInstance,
    system: XrSystemId,
    kind: XrViewConfigurationType,
    properties: *mut XrViewConfigurationProperties,
) -> XrResult {
    guard("xrGetViewConfigurationProperties", || {
        let instance = instance.get()?;
        instance.check_system(system)?;
        instance.check_view_configuration(kind)?;
        // SAFETY: the program passes pointers as the specification says.
        let properties = unsafe { output(properties, "xrGetViewConfigurationProperties", "configurationProperties") }?;
        properties.view_configuration_type = kind;
        // The user may narrow the view while the program runs.
        properties.fov_mutable = XR_TRUE;
        Ok(XrResult::SUCCESS)
    })
}

/// `xrEnumerateViewConfigurationViews`
pub unsafe extern "system" fn enumerate_views(
    instance: XrInstance,
    system: XrSystemId,
    kind: XrViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    views: *mut XrViewConfigurationView,
) -> XrResult {
    guard("xrEnumerateViewConfigurationViews", || {
        let instance = instance.get()?;
        instance.check_system(system)?;
        instance.check_view_configuration(kind)?;
        let Some(setup) = instance.views() else {
            return Err(Failure::new(XrResult::ERROR_RUNTIME_FAILURE, "the headset's display is not known"));
        };
        let function = "xrEnumerateViewConfigurationViews";
        // SAFETY: the program passes pointers as the specification says.
        unsafe {
            enumerate_structures(&[setup.render_size; 2], (capacity, count, views), function, |size, view: &mut XrViewConfigurationView| {
                view.recommended_image_rect_width = size[0];
                view.recommended_image_rect_height = size[1];
                view.max_image_rect_width = MAX_IMAGE_SIZE;
                view.max_image_rect_height = MAX_IMAGE_SIZE;
                // Multisampled images can't be shared between programs.
                view.recommended_swapchain_sample_count = 1;
                view.max_swapchain_sample_count = 1;
            })
        }
    })
}

/// `xrEnumerateEnvironmentBlendModes`
pub unsafe extern "system" fn enumerate_blend_modes(
    instance: XrInstance,
    system: XrSystemId,
    kind: XrViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    modes: *mut XrEnvironmentBlendMode,
) -> XrResult {
    guard("xrEnumerateEnvironmentBlendModes", || {
        let instance = instance.get()?;
        instance.check_system(system)?;
        instance.check_view_configuration(kind)?;
        // SAFETY: the program passes pointers as the specification says.
        unsafe { enumerate(&[XR_ENVIRONMENT_BLEND_MODE_OPAQUE], capacity, count, modes) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::properties::PropertyValue;

    #[test]
    fn a_headset_is_called_by_maker_and_model_but_not_twice() {
        let name = |maker: Option<&str>, model: Option<&str>| {
            let maker = maker.map(|m| (id::MANUFACTURER_NAME, PropertyValue::string(m)));
            let model = model.map(|m| (id::MODEL_NUMBER, PropertyValue::string(m)));
            let properties = maker.into_iter().chain(model).collect();
            device_name(&DeviceDetail { index: 0, property_generation: 0, properties, components: Vec::new() })
        };
        assert_eq!(name(Some("HTC"), Some("Vive MV")).unwrap(), "HTC Vive MV");
        assert_eq!(name(Some("Valve"), Some("Valve Index")).unwrap(), "Valve Index");
        assert_eq!(name(None, Some("Quest 2")).unwrap(), "Quest 2");
        assert_eq!(name(Some("HTC"), None), None);
    }
}
