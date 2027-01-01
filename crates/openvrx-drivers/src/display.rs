//! A headset's display, as its driver describes it.

use std::ffi::CStr;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;

use openvrx_core::device::DeviceClass;
use openvrx_core::display::{
    photon_delay_secs, DisplayGeometry, DistortionGrid, DistortionPoint, EdidId, EyeGeometry, Fov, HeadsetDisplay, HeadsetOutput,
    PixelRect, StreamCompression,
};
use openvrx_core::properties::{id as prop, tag, PropertyStore, PropertyValue};
use openvrx_core::time::Timestamp;

use crate::device::{display_modes, DriverDevice};
use crate::driver::{Driver, Run, Shared};
use crate::gaps;
use crate::openvr::driver_side::{call, DIRECT_MODE, DISPLAY, VIRTUAL_DISPLAY};
use crate::openvr::types::Matrix34;
use crate::openvr::{returned, DirectModeVtable, DisplayVtable, Pointer, ServerDeviceVtable, VirtualDisplayVtable};
use crate::output::{DirectMode, VirtualScreen};
use crate::status::HostEvent;
use crate::sync::{lock, read, write};

/// Cells across and down in which a lens is sampled, unless the driver asks
/// for another number.
const LENS_CELLS: i32 = 64;
/// `Prop_Hmd_EnableParallelRenderCameras_Bool`: programs draw as if the eyes
/// looked straight ahead, however much the panels are canted.  SteamVR's
/// driver sets it for the Valve Index.
const PARALLEL_CAMERAS: u32 = 2094;
/// `Prop_DSCVersion_Int32`, `Prop_DSCSliceCount_Int32` and
/// `Prop_DSCBPPx16_Int32`: how the picture has to be compressed on the cable.
/// SteamVR's compositor hands them to the graphics driver with the panel's
/// mode when the version isn't 0.
const DSC_VERSION: u32 = 2110;
const DSC_SLICES: u32 = 2111;
const DSC_BITS_PER_PIXEL_X16: u32 = 2112;

/// What is told about a headset whose driver shows the pictures itself.
#[cfg(not(windows))]
const NO_PICTURES_FOR_DRIVERS: &str =
    "its headset gets no picture: the driver wants to show the pictures itself, which isn't available on Linux yet";

/// What has to be looked at again.
pub(crate) mod dirty {
    use openvrx_core::properties::id as prop;

    /// Sizes, views, the places of the eyes, the refresh rate.
    pub const GEOMETRY: u8 = 1;
    /// The correction of the lenses.
    pub const LENSES: u8 = 2;
    /// The way pictures take to the panel.
    pub const OUTPUT: u8 = 4;
    /// The driver has thrown its textures away.
    pub const TEXTURES: u8 = 8;
    /// Everything.
    pub const ALL: u8 = 15;

    /// What the change of a property affects.
    pub fn by_property(property: u32) -> u8 {
        match property {
            prop::SECONDS_FROM_VSYNC_TO_PHOTONS
            | prop::SECONDS_FROM_PHOTONS_TO_VBLANK
            | prop::DISPLAY_FREQUENCY
            | prop::USER_IPD_METERS
            | prop::EDID_VENDOR_ID
            | prop::EDID_PRODUCT_ID
            | prop::USER_HEAD_TO_EYE_DEPTH_METERS
            | prop::DISPLAY_AVAILABLE_FRAME_RATES
            | super::PARALLEL_CAMERAS
            | super::DSC_VERSION
            | super::DSC_SLICES
            | super::DSC_BITS_PER_PIXEL_X16 => GEOMETRY,
            prop::DISTORTION_MESH_RESOLUTION => LENSES,
            first if first == prop::DISPLAY_HIDDEN_AREA_START || first == prop::DISPLAY_HIDDEN_AREA_START + 1 => GEOMETRY,
            // A driver may learn only later which card it works with.
            prop::GRAPHICS_ADAPTER_LUID => OUTPUT,
            _ => 0,
        }
    }
}

/// The interfaces a device has for showing pictures.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Parts {
    pub display: Option<(Pointer<DisplayVtable>, &'static CStr)>,
    pub direct_mode: Option<(Pointer<DirectModeVtable>, &'static CStr, u32)>,
    pub virtual_display: Option<Pointer<VirtualDisplayVtable>>,
}

impl Parts {
    /// The names of the interfaces, for the user.
    pub fn names(&self) -> Vec<String> {
        let names = [self.display.map(|d| d.1), self.direct_mode.map(|d| d.1), self.virtual_display.map(|_| VIRTUAL_DISPLAY)];
        names.into_iter().flatten().map(|name| name.to_string_lossy().into_owned()).collect()
    }
}

/// What a driver said with `SetDisplayEyeToHead` and the like.  It counts
/// instead of what the display component says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Overrides {
    /// Left and right eye.
    pub eye_to_head: Option<[Matrix34; 2]>,
    /// Left, right, top and bottom of each eye's view.
    pub projection: Option<[[f32; 4]; 2]>,
    /// Width and height to draw.
    pub render_size: Option<[u32; 2]>,
}

/// The part of a device that shows pictures.
#[derive(Default)]
pub(crate) struct Screen {
    /// What changed since the drivers' thread last looked; see [`dirty`].
    changed: Arc<AtomicU8>,
    overrides: Mutex<Overrides>,
    parts: OnceLock<Parts>,
    /// Only the drivers' thread uses these.
    lenses: Mutex<Option<[DistortionGrid; 2]>>,
    published: Mutex<Option<Arc<DriverDisplay>>>,
    /// The refresh rate without a choice of the user's: the one the driver
    /// named, or the one OpenVRX picks for a driver that names none.  And the
    /// one that was written in its place.
    named_hz: Mutex<Option<(f32, f32)>>,
}

impl Screen {
    /// Have the drivers' thread look again.
    pub fn look_again(&self, what: u8) {
        self.changed.fetch_or(what, Ordering::AcqRel);
    }

    /// OpenVRX has written the refresh rate `written` for a driver that names
    /// none; without the user's choice it would have been `own`.
    pub fn rate_chosen(&self, own: f32, written: f32) {
        *lock(&self.named_hz) = Some((own, written));
    }

    /// Change what the driver laid down for its display.
    pub fn change_overrides(&self, change: impl FnOnce(&mut Overrides)) {
        {
            let mut overrides = lock(&self.overrides);
            let before = *overrides;
            change(&mut overrides);
            // The places come from the same measurement as the IPD, with the
            // same noise.
            if before.eye_to_head.zip(overrides.eye_to_head).is_some_and(|(before, now)| crate::ipd::eyes_rest(&before, &now)) {
                overrides.eye_to_head = before.eye_to_head;
            }
            if *overrides == before {
                return;
            }
        }
        self.look_again(dirty::GEOMETRY);
    }

    /// Ask a device for its interfaces.
    ///
    /// # Safety
    /// The device must be alive, and no lock may be held.
    pub unsafe fn find_parts(&self, device: Pointer<ServerDeviceVtable>) -> Parts {
        let ask = |name: &CStr| call!(device, get_component, name.as_ptr());
        let parts = Parts {
            display: DISPLAY.into_iter().find_map(|name| Some((Pointer::new(ask(name))?, name))),
            direct_mode: DIRECT_MODE.into_iter().find_map(|(name, version)| Some((Pointer::new(ask(name))?, name, version))),
            virtual_display: Pointer::new(ask(VIRTUAL_DISPLAY)),
        };
        *self.parts.get_or_init(|| parts)
    }
}

/// A headset's display as the compositor sees it.
struct DriverDisplay {
    geometry: RwLock<Arc<DisplayGeometry>>,
    output: RwLock<HeadsetOutput>,
    last_vsync: Arc<AtomicU64>,
    /// The graphics card the driver asks for; 0 when it doesn't.
    card: AtomicU64,
    /// What the compositor found out about the panel when it opened it, until
    /// the drivers' thread takes it.
    running: Mutex<Option<Running>>,
    /// That of the [`Screen`].
    changed: Arc<AtomicU8>,
}

/// How fast a panel refreshes, and how fast it could.
struct Running {
    hz: f32,
    rates: Vec<f32>,
}

impl HeadsetDisplay for DriverDisplay {
    fn geometry(&self) -> Arc<DisplayGeometry> {
        Arc::clone(&read(&self.geometry))
    }

    fn output(&self) -> HeadsetOutput {
        read(&self.output).clone()
    }

    fn last_vsync(&self) -> Option<Timestamp> {
        match self.last_vsync.load(Ordering::Acquire) {
            0 => None,
            at => Some(Timestamp::from_ns(at)),
        }
    }

    fn graphics_card(&self) -> Option<u64> {
        Some(self.card.load(Ordering::Acquire)).filter(|luid| *luid != 0)
    }

    fn runs_at(&self, hz: f32, rates: &[f32]) {
        *lock(&self.running) = Some(Running { hz, rates: rates.to_vec() });
        self.changed.fetch_or(dirty::GEOMETRY, Ordering::AcqRel);
    }
}

/// Write down what the panel really does, as SteamVR's compositor does.
/// Many drivers name one rate and leave the choice to the compositor: that
/// for the Valve Index always says the same one.
fn note_running(run: &Run, device: &DriverDevice, running: Running) {
    let now = device.entry.properties();
    let events = run.context.events();
    let named = now.float(prop::DISPLAY_FREQUENCY);
    if running.hz.is_finite() && running.hz > 0.0 && named != Some(running.hz) {
        let mut kept = lock(&device.screen.named_hz);
        let own = kept.filter(|(_, written)| named == Some(*written)).map_or(named, |(own, _)| Some(own));
        *kept = own.map(|own| (own, running.hz));
        drop(kept);
        device.entry.set_property(prop::DISPLAY_FREQUENCY, PropertyValue::float(running.hz), events);
    }
    let known = now.get(prop::DISPLAY_AVAILABLE_FRAME_RATES).and_then(PropertyValue::as_floats);
    if !running.rates.is_empty() && known.as_ref() != Some(&running.rates) {
        device.entry.set_property(prop::DISPLAY_AVAILABLE_FRAME_RATES, PropertyValue::floats(&running.rates), events);
    }
}

/// Publish a headset's display, or what changed about it.  Does nothing
/// when nothing has.  Runs on the drivers' thread.
pub(crate) fn refresh(shared: &Shared, driver: &Driver, run: &Run, device: &DriverDevice) {
    let screen = &device.screen;
    if device.class != DeviceClass::HeadMountedDisplay || !device.active() {
        return;
    }
    if let Some(metres) = shared.ipd.look_after(Instant::now()) {
        shared.report(HostEvent::HeadsetIpd { metres });
    }
    let changed = screen.changed.swap(0, Ordering::AcqRel);
    let Some(parts) = screen.parts.get().filter(|_| changed != 0) else {
        return;
    };
    let Some((display, _)) = parts.display else {
        driver.set_problem(shared, "display", Some("its headset has no display that OpenVRX can use".into()));
        return;
    };

    let running = lock(&screen.published).as_ref().and_then(|published| lock(&published.running).take());
    if let Some(running) = running {
        note_running(run, device, running);
    }
    let properties = device.entry.properties();
    let overrides = *lock(&screen.overrides);
    let ipd_offset = shared.settings.float("steamvr", "ipdOffset").filter(|offset| offset.is_finite()).unwrap_or(0.0);
    let ipd = Ipd { offset: ipd_offset, wanted: shared.ipd.wanted() };
    let known = if changed & dirty::LENSES == 0 { lock(&screen.lenses).clone() } else { None };
    // SAFETY: the driver is running, so its display is alive, and no lock is
    // held.
    let lenses = known.unwrap_or_else(|| unsafe { sample_lenses(driver, display, &properties) });
    // SAFETY: as above.
    let mut geometry = unsafe { read_geometry(display, &properties, &overrides, ipd, &lenses) };
    geometry.wanted_hz = shared.settings.float("steamvr", "preferredRefreshRate").filter(|hz| hz.is_finite() && *hz > 0.0);
    if geometry.wanted_hz.is_none() {
        // The panel's own rate stands where the driver's was.  Without this
        // the one the user chose last would stay for good.
        let named = lock(&screen.named_hz).filter(|(_, written)| *written == geometry.refresh_hz);
        geometry.wanted_hz = named.map(|(own, _)| own);
    }
    if geometry.edid.is_none() {
        geometry.edid = panel_found(shared, properties.string(prop::SERIAL_NUMBER));
    }
    *lock(&screen.lenses) = Some(lenses);

    let (bus, published) = (run.context.events(), lock(&screen.published).clone());
    if let Err(problem) = geometry.validate() {
        driver.set_problem(shared, "display", Some(format!("its headset can't be used: it reports {problem}")));
        if lock(&screen.published).take().is_some() {
            device.entry.publish_display(None, bus);
        }
        return;
    }
    #[cfg(windows)]
    let problem = None;
    // The compositor hands no pictures to drivers on Linux yet.  The display is
    // there all the same: programs run with it, and the VR View shows them.
    #[cfg(not(windows))]
    let problem = (!matches!(output(shared, run, parts).0, HeadsetOutput::Display)).then(|| NO_PICTURES_FOR_DRIVERS.into());
    driver.set_problem(shared, "display", problem);
    let size = [geometry.eyes[0].viewport.width, geometry.eyes[0].viewport.height];
    device.entry.publish_display_modes(display_modes(&properties, size));

    // Eyes that only move are nothing to tell each time: a knob that is
    // turned moves them ten times a second, and the log says where it rests.
    let is_new = published.as_ref().is_none_or(|published| !geometry.is_same_but_for_places(&published.geometry()));
    if is_new {
        tell_geometry(properties.string(prop::SERIAL_NUMBER).unwrap_or_default(), &geometry, &overrides);
    }
    let card_of = |properties: &PropertyStore| properties.uint64(prop::GRAPHICS_ADAPTER_LUID).filter(|luid| *luid != 0);
    let find_output = || {
        let (output, redirect) = output(shared, run, parts);
        // Who takes the picture over knows which card it has to be on.
        let card = redirect.and_then(|redirect| redirect.entry.with_properties(card_of)).or_else(|| card_of(&properties));
        (output, card.unwrap_or(0))
    };
    let Some(published) = published else {
        let (output, card) = find_output();
        let display = Arc::new(DriverDisplay {
            geometry: RwLock::new(Arc::new(geometry)),
            output: RwLock::new(output),
            last_vsync: Arc::clone(&shared.last_vsync),
            card: AtomicU64::new(card),
            running: Mutex::default(),
            changed: Arc::clone(&screen.changed),
        });
        *lock(&screen.published) = Some(Arc::clone(&display));
        device.entry.publish_display(Some(display), bus);
        return;
    };
    let mut news = false;
    if *published.geometry() != geometry {
        *write(&published.geometry) = Arc::new(geometry);
        news = true;
    }
    if changed & (dirty::OUTPUT | dirty::TEXTURES) != 0 {
        let (output, card) = find_output();
        published.card.store(card, Ordering::Release);
        // A new object tells the compositor that its textures are gone.
        *write(&published.output) = output;
        news = true;
    }
    if news {
        device.entry.publish_display(Some(published), bus);
    }
}

/// Put what the headset's display is like into the log: when a picture looks
/// too large or too small in a headset, these are the numbers to look at.
fn tell_geometry(serial: &str, geometry: &DisplayGeometry, overrides: &Overrides) {
    let degrees = |tangent: f32| tangent.atan().to_degrees();
    for (eye, side) in geometry.eyes.iter().zip(["left", "right"]) {
        let m = eye.eye_to_head;
        // How far the eye is turned from straight ahead, about the vertical.
        let turned = m[0][2].atan2(m[2][2]).to_degrees();
        let lens = |u: f32, v: f32| {
            let green = eye.distortion.at([u, v]).green;
            format!("{:.3},{:.3}", green[0], green[1])
        };
        tracing::info!(
            serial,
            eye = side,
            panel = format!("{}x{} at {},{} of {}x{}", eye.viewport.width, eye.viewport.height, eye.viewport.x, eye.viewport.y, geometry.window.width, geometry.window.height),
            view = format!(
                "left {:.1}° right {:.1}° up {:.1}° down {:.1}°",
                degrees(eye.fov.left),
                degrees(eye.fov.right),
                degrees(eye.fov.up),
                degrees(eye.fov.down)
            ),
            view_from = if overrides.projection.is_some() { "SetDisplayProjectionRaw" } else { "GetProjectionRaw" },
            eye_at = format!("{:.4},{:.4},{:.4} m, turned {turned:.2}°", m[0][3], m[1][3], m[2][3]),
            lens = format!("middle {} left {} right {} top {} bottom {}", lens(0.5, 0.5), lens(0.0, 0.5), lens(1.0, 0.5), lens(0.5, 0.0), lens(0.5, 1.0)),
            draw = format!("{}x{}", geometry.recommended_size[0], geometry.recommended_size[1]),
            cameras = if geometry.straight_cameras { "straight ahead" } else { "as the eyes" },
            hz = geometry.refresh_hz,
            wanted_hz = geometry.wanted_hz,
            photons = format!("{:.1} ms after a refresh", geometry.vsync_to_photons_secs * 1000.0),
            "the headset's display, as its driver describes it"
        );
    }
    let edid = geometry.edid.map_or_else(|| "not said".to_owned(), |edid| edid.to_string());
    match geometry.dsc {
        Some(dsc) => tracing::info!(
            serial,
            %edid,
            dsc_version = format!("{}.{}", dsc.version >> 4, dsc.version & 15),
            slices = dsc.slices,
            bits_per_pixel = f64::from(dsc.bits_per_pixel_x16) / 16.0,
            "the headset's driver wants the picture compressed on the cable (Display Stream Compression)"
        ),
        None => tracing::info!(serial, %edid, "the headset's driver wants the picture uncompressed on the cable"),
    }
}

/// The identity of the headset's panel as hardware detection found it, for
/// drivers that don't say it, as SteamVR's driver for the first Vive in
/// direct mode.  The headset with the same serial number, else the only one.
fn panel_found(shared: &Shared, serial: Option<&str>) -> Option<EdidId> {
    let panels = lock(&shared.panels);
    let same = panels.iter().find(|(theirs, _)| theirs.is_some() && theirs.as_deref() == serial);
    let found = same.or_else(|| (panels.len() == 1).then(|| &panels[0])).map(|(_, edid)| *edid);
    if let Some(edid) = found {
        tracing::info!(%edid, "the headset's driver doesn't say which display is its own; it is the one hardware detection found");
    }
    found
}

/// Take a headset's display away from the compositor.
pub(crate) fn withdraw(run: &Run, device: &DriverDevice) {
    if lock(&device.screen.published).take().is_some() {
        device.entry.publish_display(None, run.context.events());
    }
}

/// How pictures get to the panel, and the device that takes them over from
/// the headset, if one does.
fn output(shared: &Shared, run: &Run, parts: &Parts) -> (HeadsetOutput, Option<Arc<DriverDevice>>) {
    if let Some((object, _, version)) = parts.direct_mode {
        return (HeadsetOutput::DriverDirect(Arc::new(DirectMode { object, version, gate: Arc::clone(&run.gate) })), None);
    }
    if let Some(object) = parts.virtual_display {
        return (HeadsetOutput::Virtual(Arc::new(VirtualScreen { object, gate: Arc::clone(&run.gate) })), None);
    }
    // Another driver may take over the picture, as wireless adapters do.
    for driver in &shared.drivers {
        let Some(run) = driver.run() else {
            continue;
        };
        for device in run.devices().iter().filter(|device| device.class == DeviceClass::DisplayRedirect && device.active()) {
            if let Some(object) = device.screen.parts.get().and_then(|parts| parts.virtual_display) {
                let screen = VirtualScreen { object, gate: Arc::clone(&run.gate) };
                return (HeadsetOutput::Virtual(Arc::new(screen)), Some(Arc::clone(device)));
            }
        }
    }
    (HeadsetOutput::Display, None)
}

/// Sample both lenses.
///
/// # Safety
/// The display must be alive, and no lock may be held.
unsafe fn sample_lenses(driver: &Driver, display: Pointer<DisplayVtable>, properties: &PropertyStore) -> [DistortionGrid; 2] {
    let cells = properties.int32(prop::DISTORTION_MESH_RESOLUTION).filter(|cells| *cells > 0).unwrap_or(LENS_CELLS).clamp(8, 128) as u32;
    let mut unusable = 0;
    let lenses = [0, 1].map(|eye| {
        DistortionGrid::sample(cells, cells, |[u, v]| {
            let point = returned::distortion(display, eye, u, v);
            let mut usable = |uv: [f32; 2]| {
                if uv.iter().all(|value| value.is_finite()) {
                    return uv;
                }
                unusable += 1;
                // Outside of the image, where it's black.
                [-1.0; 2]
            };
            DistortionPoint { red: usable(point.red), green: usable(point.green), blue: usable(point.blue) }
        })
    });
    if unusable > 0 {
        driver.complain("ComputeDistortion", || format!("{unusable} points of the lens correction aren't numbers; they stay black"));
    }
    lenses.map(|lens| {
        if !gaps::is_blank(&lens) {
            return lens;
        }
        driver.complain("the lens correction", || "it is the same everywhere, so the picture is shown without one".to_owned());
        DistortionGrid::identity()
    })
}

/// Ask a display for everything about it.
///
/// # Safety
/// The display must be alive, and no lock may be held.
unsafe fn read_geometry(
    display: Pointer<DisplayVtable>,
    properties: &PropertyStore,
    overrides: &Overrides,
    ipd: Ipd,
    lenses: &[DistortionGrid; 2],
) -> DisplayGeometry {
    let mut window = PixelRect::default();
    call!(display, get_window_bounds, &mut window.x, &mut window.y, &mut window.width, &mut window.height);
    let recommended_size = overrides.render_size.unwrap_or_else(|| {
        let [mut width, mut height] = [0, 0];
        call!(display, get_recommended_render_target_size, &mut width, &mut height);
        [width, height]
    });
    let eye_to_head = eye_positions(properties, overrides, ipd);
    let eyes = [0usize, 1].map(|eye| {
        let [mut x, mut y, mut width, mut height] = [0; 4];
        call!(display, get_eye_output_viewport, eye as i32, &mut x, &mut y, &mut width, &mut height);
        let [left, right, top, bottom] = overrides.projection.map_or_else(
            || {
                let mut edges = [0.0f32; 4];
                let [left, right, top, bottom] = &mut edges;
                call!(display, get_projection_raw, eye as i32, left, right, top, bottom);
                edges
            },
            |both| both[eye],
        );
        EyeGeometry {
            viewport: PixelRect { x: i32::try_from(x).unwrap_or(i32::MAX), y: i32::try_from(y).unwrap_or(i32::MAX), width, height },
            fov: Fov::from_openvr_raw(left, right, top, bottom),
            eye_to_head: eye_to_head[eye],
            distortion: lenses[eye].clone(),
            hidden_area: hidden_area(properties, eye as u32),
        }
    });
    let refresh_hz = properties.float(prop::DISPLAY_FREQUENCY).unwrap_or(0.0);
    let edid = |property| properties.int32(property).map(|number| number as u16).filter(|number| *number != 0);
    DisplayGeometry {
        window,
        // Only what the driver says: `lighthouse` answers yes even when
        // Windows has taken the panel off the desktop.  The compositor finds
        // a panel by its EDID.
        on_desktop: call!(display, is_display_on_desktop) != 0,
        real: call!(display, is_display_real_display) != 0,
        recommended_size,
        eyes,
        refresh_hz,
        wanted_hz: None,
        vsync_to_photons_secs: photon_delay_secs(
            properties.float(prop::SECONDS_FROM_VSYNC_TO_PHOTONS),
            properties.float(prop::SECONDS_FROM_PHOTONS_TO_VBLANK),
            refresh_hz,
        ),
        edid: edid(prop::EDID_VENDOR_ID).zip(edid(prop::EDID_PRODUCT_ID)).map(|(vendor, product)| EdidId { vendor, product }),
        dsc: stream_compression(properties),
        straight_cameras: properties.bool(PARALLEL_CAMERAS) == Some(true),
    }
}

/// How the driver wants the picture compressed on the cable, as SteamVR's
/// compositor reads it: not at all while the version is 0 or missing.
fn stream_compression(properties: &PropertyStore) -> Option<StreamCompression> {
    let number = |property| properties.int32(property).and_then(|value| u32::try_from(value).ok()).unwrap_or(0);
    let version = number(DSC_VERSION);
    (version != 0).then(|| StreamCompression {
        version,
        slices: number(DSC_SLICES),
        bits_per_pixel_x16: number(DSC_BITS_PER_PIXEL_X16),
    })
}

/// What the user wants of the distance between the eyes.
#[derive(Debug, Clone, Copy, Default)]
struct Ipd {
    /// SteamVR's `ipdOffset`, in metres, added to the headset's.
    offset: f32,
    /// The user's own, in metres, in place of the headset's.
    wanted: Option<f32>,
}

/// Where the eyes are in the head.  What the driver laid down counts;
/// without that they are half the pupil distance to either side, turned
/// nowhere.  The user's IPD, if set, puts them that far apart.
fn eye_positions(properties: &PropertyStore, overrides: &Overrides, ipd: Ipd) -> [Matrix34; 2] {
    let eyes = eyes_of_the_headset(properties, overrides, ipd.offset);
    match ipd.wanted {
        Some(wanted) => crate::ipd::spread_eyes(eyes, wanted),
        None => eyes,
    }
}

fn eyes_of_the_headset(properties: &PropertyStore, overrides: &Overrides, ipd_offset: f32) -> [Matrix34; 2] {
    let at = |x: f32, y: f32, z: f32| [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]];
    let finite = |m: &Matrix34| m.iter().flatten().all(|value| value.is_finite());
    if let Some(eyes) = overrides.eye_to_head.filter(|eyes| eyes.iter().all(finite)) {
        return eyes;
    }
    let number = |property| properties.float(property).filter(|value| value.is_finite()).unwrap_or(0.0);
    let half = (number(prop::USER_IPD_METERS) + ipd_offset) / 2.0;
    let depth = number(prop::USER_HEAD_TO_EYE_DEPTH_METERS);
    [at(-half, 0.0, depth), at(half, 0.0, depth)]
}

/// The triangles of an eye's image that the lens never shows.
///
/// No header says so, but v counts from the bottom of the image in these
/// meshes: SteamVR's driver for the Rift has Oculus make them with the origin
/// at the bottom left, and game engines turn them over.  In core it counts
/// from the top, like that of the distortion.
fn hidden_area(properties: &PropertyStore, eye: u32) -> Vec<[f32; 2]> {
    let Some(mesh) = properties.get(prop::DISPLAY_HIDDEN_AREA_START + eye).filter(|mesh| mesh.tag == tag::HIDDEN_AREA) else {
        return Vec::new();
    };
    let number = |bytes: &[u8]| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let points: Vec<[f32; 2]> = mesh.data.chunks_exact(8).map(|pair| [number(&pair[..4]), 1.0 - number(&pair[4..])]).collect();
    if points.len() % 3 != 0 || points.iter().flatten().any(|value| !value.is_finite()) {
        return Vec::new();
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use openvrx_core::properties::PropertyValue;

    fn offset(offset: f32) -> Ipd {
        Ipd { offset, wanted: None }
    }

    const TURNED: Matrix34 = [[0.0, 0.0, 1.0, -0.04], [0.0, 1.0, 0.0, 0.01], [-1.0, 0.0, 0.0, 0.02]];

    #[test]
    fn the_eyes_are_half_the_pupil_distance_apart_from_the_middle() {
        let mut properties = PropertyStore::new();
        properties.set(prop::USER_IPD_METERS, PropertyValue::float(0.064));
        properties.set(prop::USER_HEAD_TO_EYE_DEPTH_METERS, PropertyValue::float(0.015));
        let eyes = eye_positions(&properties, &Overrides::default(), offset(0.002));
        assert_eq!([eyes[0][0][3], eyes[1][0][3]], [-0.033, 0.033]);
        assert_eq!([eyes[0][2][3], eyes[1][2][3]], [0.015, 0.015]);
        assert_eq!(eyes[0][0][..3], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn the_users_ipd_moves_the_eyes_the_headset_laid_down_and_its_own() {
        let mut properties = PropertyStore::new();
        properties.set(prop::USER_IPD_METERS, PropertyValue::float(0.0629));
        let wanted = Ipd { offset: 0.002, wanted: Some(0.08) };
        let eyes = eye_positions(&properties, &Overrides::default(), wanted);
        assert!((eyes[1][0][3] - eyes[0][0][3] - 0.08).abs() < 1e-6, "the offset counts no more");
        let overrides = Overrides { eye_to_head: Some([TURNED, [[0.0, 0.0, 1.0, 0.03], [0.0, 1.0, 0.0, 0.01], [-1.0, 0.0, 0.0, 0.02]]]), ..Overrides::default() };
        let eyes = eye_positions(&properties, &overrides, wanted);
        assert!((eyes[1][0][3] - eyes[0][0][3] - 0.08).abs() < 1e-6);
        assert_eq!(eyes[0][2], TURNED[2], "the turn stays");
    }

    #[test]
    fn eye_positions_from_the_driver_win() {
        let mut properties = PropertyStore::new();
        properties.set(prop::USER_IPD_METERS, PropertyValue::float(0.064));
        let overrides = Overrides { eye_to_head: Some([TURNED; 2]), ..Overrides::default() };
        assert_eq!(eye_positions(&properties, &overrides, offset(0.5)), [TURNED; 2]);
        properties.set(PARALLEL_CAMERAS, PropertyValue::bool(true));
        assert_eq!(eye_positions(&properties, &overrides, offset(0.5)), [TURNED; 2], "the panels stay turned whatever programs draw with");
        let nonsense = Overrides { eye_to_head: Some([[[f32::NAN; 4]; 3]; 2]), ..Overrides::default() };
        assert_eq!(eye_positions(&properties, &nonsense, offset(0.0))[1][0][3], 0.032, "it can't be used");
    }

    #[test]
    fn noise_in_the_places_of_the_eyes_is_no_change() {
        let screen = Screen::default();
        let changes = |ipd: f32| {
            let mut eyes = [TURNED; 2];
            (eyes[0][0][3], eyes[1][0][3]) = (-ipd / 2.0, ipd / 2.0);
            screen.change_overrides(|display| display.eye_to_head = Some(eyes));
            screen.changed.swap(0, Ordering::AcqRel) != 0
        };
        assert!(changes(0.06142), "the first ones");
        // What an Index reports while nobody touches it.
        for ipd in [0.06141, 0.06143, 0.06144, 0.06142, 0.06141] {
            assert!(!changes(ipd), "{ipd}");
        }
        assert!(changes(0.06152) && !changes(0.06150), "a step counts, and noise around it doesn't");
        screen.change_overrides(|display| display.render_size = Some([1, 2]));
        assert_eq!(screen.changed.swap(0, Ordering::AcqRel), dirty::GEOMETRY);
    }

    #[test]
    fn a_hidden_area_is_made_of_whole_triangles_and_turned_over() {
        let mut properties = PropertyStore::new();
        let bytes = |values: &[f32]| values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        assert!(hidden_area(&properties, 0).is_empty());
        properties.set(5101, PropertyValue::raw(tag::HIDDEN_AREA, bytes(&[0.0, 0.0, 0.1, 0.0, 0.0, 0.25])));
        assert_eq!(hidden_area(&properties, 1), [[0.0, 1.0], [0.1, 1.0], [0.0, 0.75]], "the lower left corner");
        properties.set(5101, PropertyValue::raw(tag::HIDDEN_AREA, bytes(&[0.0, 0.0, 0.1, 0.0])));
        assert!(hidden_area(&properties, 1).is_empty());
        properties.set(5101, PropertyValue::raw(tag::FLOAT, bytes(&[0.0; 6])));
        assert!(hidden_area(&properties, 1).is_empty());
    }
}
