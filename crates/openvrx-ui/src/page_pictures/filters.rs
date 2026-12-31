//! The Tracking page with devices and filters.  What it shows as measured
//! comes from the real filter, which gets the made-up poses of a device that
//! rests, moves, and rests again.

use glam::{Quat, Vec3};
use openvrx_core::device::{DeviceClass, Handedness};
use openvrx_core::pose::{Pose, TrackingResult};
use openvrx_core::time::Timestamp;
use openvrx_core::DeviceSnapshot;
use openvrx_tracking::filters::{FilterConfig, FilterKind, FilterPreset, FilterSettings, FilterTarget};
use openvrx_tracking::ReportedPoseFilter;

use super::*;
use crate::model::test_device;

fn device(id: u32, class: DeviceClass, name: &str, hand: Option<Handedness>) -> DeviceSnapshot {
    let mut device = test_device(id, class);
    (device.descriptor.serial, device.descriptor.model, device.descriptor.handedness) = (format!("LHR-0000000{id}"), name.into(), hand);
    device
}

/// Run the filter a device has over poses with some noise.
fn measure(device: &mut DeviceSnapshot, filters: &FilterConfig) {
    let Some(kind) = FilterKind::of(device.descriptor.class) else { return };
    let Some(numbers) = filters.effective(kind, &device.descriptor.serial).numbers() else { return };
    let mut filter = ReportedPoseFilter::new(numbers.params());
    let mut seed = u64::from(device.descriptor.id.0) + 5;
    let mut noise = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    };
    for n in 0..1500u32 {
        let t = n as f32 / 250.0;
        let turned = ((t - 2.0) * 3.0).clamp(0.0, std::f32::consts::TAU);
        let moving = if turned > 0.0 && turned < std::f32::consts::TAU { 3.0 } else { 0.0 };
        let off = Vec3::new(noise(), noise(), noise());
        let pose = Pose {
            position: Vec3::new(0.3 * turned.sin(), 1.0, 0.0) + off * 1.2e-3,
            orientation: Quat::from_rotation_y(turned * 0.5) * Quat::from_scaled_axis(off * 2e-3),
            linear_velocity: Vec3::new(0.3 * turned.cos() * moving, 0.0, 0.0) + off * 1e-2,
            angular_velocity: Vec3::new(0.0, 0.5 * moving, 0.0) + off * 2e-2,
            timestamp: Timestamp::from_ns(u64::from(n) * 4_000_000),
            result: TrackingResult::Valid,
            confidence: 1.0,
        };
        filter.filter(pose, pose.timestamp);
    }
    device.quality = Some(filter.quality_info());
}

#[test]
#[ignore = "only makes pictures"]
fn filter_pictures() {
    let folder = PathBuf::from(std::env::var_os("OVX_PAGE_PICTURES").expect("OVX_PAGE_PICTURES names a folder"));
    let gpu = Gpu::new(Adapter::Software).unwrap();
    let mut filters = FilterConfig::all(FilterSettings::of(FilterPreset::Balanced));
    filters.set_device("LHR-00000003", "Tracker", FilterKind::Trackers, FilterSettings::of(FilterPreset::Strong));
    filters.set_device("LHR-00000009", "Old tracker", FilterKind::Trackers, FilterSettings::of(FilterPreset::Off));
    let mut own = FilterSettings::of(FilterPreset::Strong);
    own.choose(FilterPreset::Custom);
    filters.set_device("LHR-00000002", "Right controller", FilterKind::Controllers, own);
    let mut model = Model::default();
    model.devices = vec![
        device(0, DeviceClass::HeadMountedDisplay, "Sample headset", None),
        device(1, DeviceClass::Controller, "Controller", Some(Handedness::Left)),
        device(2, DeviceClass::Controller, "Controller", Some(Handedness::Right)),
        device(3, DeviceClass::GenericTracker, "Sample tracker", None),
        device(4, DeviceClass::GenericTracker, "Sample tracker", None),
    ];
    for device in &mut model.devices {
        measure(device, &filters);
    }
    let mut config = openvrx_config::RuntimeConfig::default();
    config.tracking.filters = filters;
    (model.conn, model.config) = (Conn::Connected, Some(config));
    let mut prefs = Prefs { advanced: true, ..Prefs::default() };
    let show = |ui: &mut egui::Ui, ctx: &mut PageCtx<'_>| crate::pages::show(Page::Tracking, ui, ctx, 2000.0);
    for (name, target) in [
        ("all", FilterTarget::All),
        ("headset", FilterTarget::Kind(FilterKind::Headset)),
        ("strong", FilterTarget::Device("LHR-00000003".into())),
        ("custom", FilterTarget::Device("LHR-00000002".into())),
    ] {
        picture(&gpu, &mut prefs, &model, Of::Filter(&target, show), &folder.join(format!("pc-filter-{name}.png")));
    }
    picture(&gpu, &mut prefs, &model, Of::Page(Page::Tracking, 0.0), &folder.join("pc-filter-page.png"));
}
