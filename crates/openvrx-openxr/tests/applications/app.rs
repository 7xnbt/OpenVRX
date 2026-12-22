//! A program that does everything right, for scenes that are about something
//! else than making mistakes.

use std::ffi::{c_char, c_void, CString};
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use openvrx_ipc::formats;
use openvrx_ipc::shared::{LayerView, Placement};
use openvrx_openxr::sys::*;

use crate::call;
use crate::painter::{self, Drawing, Painter, Part};
use crate::world::World;
use crate::xr::{fixed, list, load, ok, text, Functions, Global};

/// How long anything may take.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// What a program wants from an instance.
#[derive(Debug, Clone, Copy)]
pub struct Wants<'a> {
    /// Its name.
    pub name: &'a str,
    /// Version of OpenXR it was written for.
    pub version: XrVersion,
    /// Extensions besides the one for drawing.
    pub extensions: &'a [&'a str],
    /// Who wants to hear what goes wrong while the instance is created.
    pub listener: Option<&'a XrDebugUtilsMessengerCreateInfoEXT>,
}

impl Default for Wants<'_> {
    /// Like most programs there are.
    fn default() -> Self {
        Self { name: "Test program", version: make_version(1, 0, 34), extensions: &[], listener: None }
    }
}

/// Wants of a program for OpenXR 1.1.
pub const NEW: Wants = Wants { name: "Test program", version: make_version(1, 1, 36), extensions: &[], listener: None };

/// Create an instance.
pub fn create_instance(get: PFN_xrGetInstanceProcAddr, wants: &Wants, drawing: Drawing) -> Result<XrInstance, XrResult> {
    let names: Vec<_> = drawing.extension().iter().chain(wants.extensions).map(|name| CString::new(*name).unwrap()).collect();
    let pointers: Vec<*const c_char> = names.iter().map(|name| name.as_ptr()).collect();
    let info = XrInstanceCreateInfo {
        next: wants.listener.map_or(std::ptr::null_mut(), link),
        application_info: XrApplicationInfo {
            application_name: fixed(wants.name),
            application_version: 7,
            engine_name: fixed("None"),
            engine_version: 1,
            api_version: wants.version,
        },
        enabled_extension_count: pointers.len() as u32,
        enabled_extension_names: pointers.as_ptr(),
        ..Default::default()
    };
    let (global, mut instance) = (Global::of(get, XrInstance::NULL), XrInstance::NULL);
    match call!(global.xrCreateInstance(&info, &mut instance)) {
        XrResult::SUCCESS => Ok(instance),
        error => Err(error),
    }
}

/// Swapchain images to paint on.
#[derive(Debug, Clone)]
pub struct Canvas {
    /// The swapchain.
    pub swapchain: XrSwapchain,
    /// Its images, as the program's API names them.
    pub images: Vec<u64>,
    /// Its format.
    pub format: i64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Canvas {
    /// The whole of a slice.
    pub fn sub_image(&self, slice: u32) -> XrSwapchainSubImage {
        self.part_of(slice, [0, 0, self.width, self.height])
    }

    /// A rectangle of a slice: x, y, width and height, in the order of the
    /// rows in memory.
    pub fn part_of(&self, slice: u32, [x, y, width, height]: [u32; 4]) -> XrSwapchainSubImage {
        XrSwapchainSubImage {
            swapchain: self.swapchain,
            image_rect: XrRect2Di {
                offset: XrOffset2Di { x: x as i32, y: y as i32 },
                extent: XrExtent2Di { width: width as i32, height: height as i32 },
            },
            image_array_index: slice,
        }
    }

    /// The bytes of what is seen at a place of a layer: 0, 0 is the upper
    /// left corner.
    pub fn seen_at(&self, world: &World, view: &LayerView, [across, down]: [f32; 2]) -> Vec<u8> {
        let [u0, v0, u1, v1] = view.bounds;
        let place = |from: f32, to: f32, at: f32, size: u32| {
            let edges = [from, to].map(|edge| (edge * size as f32).round());
            let pixel = (edges[0] + (edges[1] - edges[0]) * at).floor();
            // The pixel behind the last edge isn't seen any more.
            pixel.clamp(edges[0].min(edges[1]), edges[0].max(edges[1]) - 1.0) as u32
        };
        world.pixel(view.image, place(u0, u1, across, self.width), place(v0, v1, down, self.height))
    }
}

/// A program.
pub struct App {
    /// Its functions.
    pub xr: Functions,
    /// Its instance.
    pub instance: XrInstance,
    /// The headset.
    pub system: XrSystemId,
    /// Its session.
    pub session: XrSession,
    /// How it draws.
    pub painter: Option<Box<dyn Painter>>,
    /// The state it was told last.
    pub state: XrSessionState,
    /// Every event so far.
    pub events: Vec<XrEventDataBuffer>,
    /// Between `xrBeginSession` and `xrEndSession`.
    pub running: bool,
}

impl App {
    /// A program with an instance that hasn't asked for a headset yet.
    pub fn without_system(wants: &Wants, drawing: Drawing) -> Self {
        let get = load();
        let instance = create_instance(get, wants, drawing).unwrap_or_else(|error| panic!("xrCreateInstance: {error}"));
        Self {
            xr: Functions::of(get, instance),
            instance,
            system: XR_NULL_SYSTEM_ID,
            session: XrSession::NULL,
            painter: None,
            state: XrSessionState::UNKNOWN,
            events: Vec::new(),
            running: false,
        }
    }

    /// Find the headset, and make the graphics device that it needs.
    #[track_caller]
    pub fn find_system(&mut self, drawing: Drawing) {
        let info = XrSystemGetInfo { form_factor: XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY, ..Default::default() };
        ok(call!(self.xr.xrGetSystem(self.instance, &info, &mut self.system)));
        self.painter = painter::open(drawing, &self.xr, self.instance, self.system);
    }

    /// A program with an instance, and no session yet.
    pub fn without_session(wants: &Wants, drawing: Drawing) -> Self {
        let mut app = Self::without_system(wants, drawing);
        app.find_system(drawing);
        app
    }

    /// A program with a session that has not begun.
    pub fn start(wants: &Wants, drawing: Drawing) -> Self {
        let mut app = Self::without_session(wants, drawing);
        app.open_session();
        app
    }

    /// A program that the user sees and uses.
    pub fn focused(wants: &Wants, drawing: Drawing) -> Self {
        let mut app = Self::start(wants, drawing);
        app.until(XrSessionState::FOCUSED);
        app
    }

    /// Create the session.
    pub fn open_session(&mut self) {
        let next = self.painter.as_ref().map_or(std::ptr::null(), |painter| painter.binding());
        let info = XrSessionCreateInfo { next: next.cast_mut(), system_id: self.system, ..Default::default() };
        ok(call!(self.xr.xrCreateSession(self.instance, &info, &mut self.session)));
        self.state = XrSessionState::UNKNOWN;
        self.running = false;
    }

    /// What it draws with.
    pub fn painter(&self) -> &dyn Painter {
        self.painter.as_deref().expect("a program that draws")
    }

    /// Fetch all events, and begin and end the session when asked to.
    pub fn poll(&mut self) {
        loop {
            let mut event = XrEventDataBuffer::default();
            match call!(self.xr.xrPollEvent(self.instance, &mut event)) {
                XrResult::SUCCESS => {}
                XrResult::EVENT_UNAVAILABLE => return,
                error => panic!("xrPollEvent: {error}"),
            }
            self.events.push(event);
            let Some(change) = read_event::<XrEventDataSessionStateChanged>(&event) else { continue };
            assert_eq!(change.session, self.session);
            self.state = change.state;
            match change.state {
                XrSessionState::READY => {
                    let info =
                        XrSessionBeginInfo { primary_view_configuration_type: XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO, ..Default::default() };
                    ok(call!(self.xr.xrBeginSession(self.session, &info)));
                    self.running = true;
                }
                XrSessionState::STOPPING => {
                    ok(call!(self.xr.xrEndSession(self.session)));
                    self.running = false;
                }
                _ => {}
            }
        }
    }

    /// Every state it was told, in order.
    pub fn states(&self) -> Vec<XrSessionState> {
        self.heard::<XrEventDataSessionStateChanged>().iter().map(|change| change.state).collect()
    }

    /// Every event of a kind so far.
    pub fn heard<T: Structure>(&self) -> Vec<T> {
        self.events.iter().filter_map(read_event).collect()
    }

    /// Go on, with empty frames if frames are wanted, until something is the
    /// case.
    #[track_caller]
    pub fn go_on(&mut self, what: &str, mut condition: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.poll();
            if condition(self) {
                return;
            }
            assert!(Instant::now() < deadline, "waited in vain for: {what} (the session is {})", self.state);
            if self.running {
                self.empty_frame();
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    /// Go on until the session is in this state.
    #[track_caller]
    pub fn until(&mut self, state: XrSessionState) {
        self.go_on(&format!("{state}"), |app| app.state == state);
    }

    /// Wait for the next frame and begin it.
    #[track_caller]
    pub fn begin_frame(&self) -> XrFrameState {
        let mut state = XrFrameState::default();
        ok(call!(self.xr.xrWaitFrame(self.session, &XrFrameWaitInfo::default(), &mut state)));
        ok(call!(self.xr.xrBeginFrame(self.session, &XrFrameBeginInfo::default())));
        state
    }

    /// End a frame with these layers.
    pub fn try_end_frame(&self, time: XrTime, layers: &[*const XrCompositionLayerBaseHeader]) -> XrResult {
        let info = XrFrameEndInfo {
            display_time: time,
            environment_blend_mode: XR_ENVIRONMENT_BLEND_MODE_OPAQUE,
            layer_count: layers.len() as u32,
            layers: if layers.is_empty() { std::ptr::null() } else { layers.as_ptr() },
            ..Default::default()
        };
        call!(self.xr.xrEndFrame(self.session, &info))
    }

    /// End a frame with these layers.
    #[track_caller]
    pub fn end_frame(&self, frame: &XrFrameState, layers: &[*const XrCompositionLayerBaseHeader]) {
        ok(self.try_end_frame(frame.predicted_display_time, layers));
    }

    /// A frame without anything in it.
    #[track_caller]
    pub fn empty_frame(&self) {
        let frame = self.begin_frame();
        self.end_frame(&frame, &[]);
    }

    /// The formats it can use.
    pub fn formats(&self) -> Vec<i64> {
        list(0, |capacity, count, room| call!(self.xr.xrEnumerateSwapchainFormats(self.session, capacity, count, room)))
    }

    /// What to ask for to get a canvas for colour or depth.
    pub fn canvas_info(&self, [width, height, slices]: [u32; 3], format: i64) -> XrSwapchainCreateInfo {
        let usage = if formats::find(self.painter().dxgi(format)).is_some_and(|format| format.depth) {
            XR_SWAPCHAIN_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT
        } else {
            XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT
        };
        XrSwapchainCreateInfo {
            usage_flags: usage | XR_SWAPCHAIN_USAGE_SAMPLED_BIT,
            format,
            sample_count: 1,
            width,
            height,
            face_count: 1,
            array_size: slices,
            mip_count: 1,
            ..Default::default()
        }
    }

    /// Create a swapchain.
    #[track_caller]
    pub fn create(&self, info: &XrSwapchainCreateInfo) -> Canvas {
        let mut swapchain = XrSwapchain::NULL;
        ok(call!(self.xr.xrCreateSwapchain(self.session, info, &mut swapchain)));
        let images = self.painter().images(&self.xr, swapchain);
        Canvas { swapchain, images, format: info.format, width: info.width, height: info.height }
    }

    /// Images for colour as most programs use them.
    pub fn canvas(&self, size: [u32; 3]) -> Canvas {
        self.create(&self.canvas_info(size, self.painter().colour_format()))
    }

    /// Get the next image to draw into.
    #[track_caller]
    pub fn acquire(&self, canvas: &Canvas) -> u32 {
        let mut index = u32::MAX;
        ok(call!(self.xr.xrAcquireSwapchainImage(canvas.swapchain, &XrSwapchainImageAcquireInfo::default(), &mut index)));
        let info = XrSwapchainImageWaitInfo { timeout: PATIENCE.as_nanos() as i64, ..Default::default() };
        ok(call!(self.xr.xrWaitSwapchainImage(canvas.swapchain, &info)));
        index
    }

    /// Give it back.
    #[track_caller]
    pub fn release(&self, canvas: &Canvas) {
        ok(call!(self.xr.xrReleaseSwapchainImage(canvas.swapchain, &XrSwapchainImageReleaseInfo::default())));
    }

    /// Fill rectangles of the next image: slice, rectangle (x, y, width and
    /// height; rows as in memory) and colour.
    #[track_caller]
    pub fn paint(&self, canvas: &Canvas, parts: &[(u32, [u32; 4], [f32; 4])]) {
        let image = canvas.images[self.acquire(canvas) as usize];
        for (slice, rect, colour) in parts {
            self.painter().fill(&Part { image, format: canvas.format, slice: *slice, mip: 0, rect: *rect }, *colour);
        }
        self.release(canvas);
    }

    /// The rows in memory of the upper and the lower half of what is seen,
    /// as rectangles over the whole width.
    pub fn halves(&self, canvas: &Canvas) -> [[u32; 4]; 2] {
        let half = canvas.height / 2;
        let (first, second) = ([0, 0, canvas.width, half], [0, half, canvas.width, canvas.height - half]);
        if self.painter().is_bottom_up() {
            [second, first]
        } else {
            [first, second]
        }
    }

    /// A reference space.
    #[track_caller]
    pub fn space(&self, kind: XrReferenceSpaceType) -> XrSpace {
        self.space_at(kind, XrPosef::IDENTITY)
    }

    /// A space at a place in a reference space.
    #[track_caller]
    pub fn space_at(&self, kind: XrReferenceSpaceType, pose: XrPosef) -> XrSpace {
        let info = XrReferenceSpaceCreateInfo { reference_space_type: kind, pose_in_reference_space: pose, ..Default::default() };
        let mut space = XrSpace::NULL;
        ok(call!(self.xr.xrCreateReferenceSpace(self.session, &info, &mut space)));
        space
    }

    /// Where a space is, and how it moves.
    #[track_caller]
    pub fn locate(&self, space: XrSpace, base: XrSpace, time: XrTime) -> (XrSpaceLocation, XrSpaceVelocity) {
        let mut velocity = XrSpaceVelocity::default();
        let mut location = XrSpaceLocation { next: (&raw mut velocity).cast(), ..Default::default() };
        ok(call!(self.xr.xrLocateSpace(space, base, time, &mut location)));
        location.next = std::ptr::null_mut();
        (location, velocity)
    }

    /// The eyes at a time.
    #[track_caller]
    pub fn eyes(&self, space: XrSpace, time: XrTime) -> (XrViewState, [XrView; 2]) {
        let info =
            XrViewLocateInfo { view_configuration_type: XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO, display_time: time, space, ..Default::default() };
        let (mut state, mut count, mut views) = (XrViewState::default(), 0, [XrView::default(); 2]);
        ok(call!(self.xr.xrLocateViews(self.session, &info, &mut state, 2, &mut count, views.as_mut_ptr())));
        assert_eq!(count, 2);
        (state, views)
    }

    /// What the runtime recommends for each eye.
    pub fn view_sizes(&self) -> Vec<XrViewConfigurationView> {
        list(XrViewConfigurationView::default(), |capacity, count, room| {
            let stereo = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
            call!(self.xr.xrEnumerateViewConfigurationViews(self.instance, self.system, stereo, capacity, count, room))
        })
    }

    /// A path as a number.
    #[track_caller]
    pub fn path(&self, path: &str) -> XrPath {
        let text = CString::new(path).unwrap();
        let mut number = XR_NULL_PATH;
        let result = call!(self.xr.xrStringToPath(self.instance, text.as_ptr(), &mut number));
        assert_eq!(result, XrResult::SUCCESS, "{path}");
        number
    }

    /// The path of a number; nothing for `XR_NULL_PATH`.
    #[track_caller]
    pub fn path_text(&self, path: XrPath) -> String {
        if path == XR_NULL_PATH {
            return String::new();
        }
        let bytes = list(0 as c_char, |capacity, count, room| call!(self.xr.xrPathToString(self.instance, path, capacity, count, room)));
        text(&bytes.iter().map(|c| *c as u8).collect::<Vec<_>>())
    }

    /// End the session as a program that quits, and destroy everything.
    pub fn leave(mut self) {
        if self.running {
            ok(call!(self.xr.xrRequestExitSession(self.session)));
            self.until(XrSessionState::EXITING);
        }
        if let Some(painter) = &self.painter {
            painter.finish();
        }
        if self.session != XrSession::NULL {
            ok(call!(self.xr.xrDestroySession(self.session)));
        }
        let complaints = self.painter.as_ref().map(|painter| painter.complaints()).unwrap_or_default();
        assert!(complaints.is_empty(), "the graphics API complains:\n{}", complaints.join("\n"));
        ok(call!(self.xr.xrDestroyInstance(self.instance)));
    }
}

/// An event as what it is, if it is a `T`.
pub fn read_event<T: Structure>(event: &XrEventDataBuffer) -> Option<T> {
    assert!(std::mem::size_of::<T>() <= std::mem::size_of_val(event));
    // SAFETY: the type says which structure it is, and the buffer is large
    // enough and aligned for every event.
    (event.ty == T::TYPE).then(|| unsafe { (&raw const *event).cast::<T>().read() })
}

/// A layer as `xrEndFrame` wants it.
pub fn layer<T: Structure>(layer: &T) -> *const XrCompositionLayerBaseHeader {
    (&raw const *layer).cast()
}

/// A structure as the next one in a chain.
pub fn link<T: Structure>(structure: &T) -> *mut c_void {
    (&raw const *structure).cast_mut().cast()
}

/// A pose as a placement.
pub fn placement(pose: &XrPosef) -> Placement {
    let (o, p) = (pose.orientation, pose.position);
    Placement { position: [p.x, p.y, p.z], orientation: [o.x, o.y, o.z, o.w] }
}

/// A pose from its parts.
pub fn pose(position: [f32; 3], rotation: Quat) -> XrPosef {
    let [x, y, z] = position;
    XrPosef { orientation: XrQuaternionf { x: rotation.x, y: rotation.y, z: rotation.z, w: rotation.w }, position: XrVector3f { x, y, z } }
}

/// Fails unless two poses are the same within a tenth of a millimetre and
/// a few hundredths of a degree.
#[track_caller]
pub fn same_pose(found: &Placement, wanted: &Placement, what: &str) {
    let distance = Vec3::from(found.position).distance(wanted.position.into());
    let angle = found.rotation().angle_between(wanted.rotation());
    assert!(distance < 2e-4 && angle < 2e-3, "{what}: {found:?} instead of {wanted:?} ({distance} m, {angle} rad apart)");
}
