//! The host as a driver sees it, written down from Valve's public headers:
//! `openvr_driver.h` (2.18.4) and, for `IVRPaths` and `IVRBlockQueue`,
//! `openvr_capi.h` (2.15.6).
//!
//! `openvrx_drivers` describes the same things for the other side.  Nothing
//! here is taken from there: if both sides shared a mistake, no test would
//! find it.

use std::ffi::{c_char, c_void, CStr, CString};

/// An interface.  The first thing at this address is the address of its
/// table of functions, in the order of their declaration.
pub type Object = *mut c_void;

/// Call the function at this place of an object's table.
macro_rules! call {
    ($object:expr, $place:literal, fn($($type:ty),*) $(-> $result:ty)?, $($argument:expr),*) => {{
        let object: $crate::sdk::Object = $object;
        let table = *object.cast::<*const usize>();
        let function: unsafe extern "system" fn($crate::sdk::Object, $($type),*) $(-> $result)? = std::mem::transmute(*table.add($place));
        function(object, $($argument),*)
    }};
}

/// `DriverPose_t`
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Pose {
    pub time_offset: f64,
    pub world_from_driver_rotation: [f64; 4],
    pub world_from_driver_translation: [f64; 3],
    pub driver_from_head_rotation: [f64; 4],
    pub driver_from_head_translation: [f64; 3],
    pub position: [f64; 3],
    pub velocity: [f64; 3],
    pub acceleration: [f64; 3],
    pub rotation: [f64; 4],
    pub angular_velocity: [f64; 3],
    pub angular_acceleration: [f64; 3],
    pub result: i32,
    pub valid: bool,
    pub drifts: bool,
    pub head_model: bool,
    pub connected: bool,
}

/// `VREvent_t`, with as much data as the largest event has.  The header packs
/// it more tightly on Linux.
#[cfg_attr(windows, repr(C))]
#[cfg_attr(not(windows), repr(C, packed(4)))]
#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub kind: u32,
    pub device: u32,
    pub age: f32,
    pub data: [u64; 6],
}

/// `VREvent_HapticVibration_t`
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Vibration {
    pub container: u64,
    pub component: u64,
    pub seconds: f32,
    pub frequency: f32,
    pub amplitude: f32,
}

/// `TrackedDevicePose_t`
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TrackedPose {
    pub matrix: [[f32; 4]; 3],
    pub velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub result: i32,
    pub valid: bool,
    pub connected: bool,
}

/// `PropertyRead_t`
#[repr(C)]
struct PropertyRead {
    property: i32,
    buffer: *mut c_void,
    size: u32,
    tag: u32,
    needed: u32,
    error: i32,
}

/// `PropertyWrite_t`
#[repr(C)]
struct PropertyWrite {
    property: i32,
    change: i32,
    set_error: i32,
    buffer: *const c_void,
    size: u32,
    tag: u32,
    error: i32,
}

/// `PathRead_t`
#[repr(C)]
struct PathRead {
    path: u64,
    buffer: *mut c_void,
    size: u32,
    tag: u32,
    needed: u32,
    error: i32,
    name: *const c_char,
}

/// `PathWrite_t`
#[repr(C)]
struct PathWrite {
    path: u64,
    change: i32,
    set_error: i32,
    buffer: *const c_void,
    size: u32,
    tag: u32,
    error: i32,
    name: *const c_char,
    post_events: bool,
    changed: bool,
}

/// `PathWrite_t` as it was in version 1 of the interface.
#[repr(C)]
struct OldPathWrite {
    path: u64,
    change: i32,
    set_error: i32,
    buffer: *const c_void,
    size: u32,
    tag: u32,
    error: i32,
    name: *const c_char,
}

/// The functions of an interface that the driver implements, in the order of
/// the header.  An object of it begins with the address of this.
pub struct Functions<const N: usize>(pub [*const (); N]);

// SAFETY: these are the addresses of functions, which never change.
unsafe impl<const N: usize> Sync for Functions<N> {}

/// What came of reading a value: its type, its bytes, the room it needs and
/// an error.
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub tag: u32,
    pub data: Vec<u8>,
    pub needed: u32,
    pub error: i32,
}

/// Everything a driver uses, as the header's helper functions collect it.
#[derive(Debug, Clone, Copy)]
pub struct Host {
    pub context: Object,
    pub server: Object,
    pub properties: Object,
    pub settings: Object,
    pub input: Object,
    pub log: Object,
    pub manager: Object,
    pub resources: Object,
    pub paths: Object,
    pub queues: Object,
}

// SAFETY: the header allows calls to the host from any thread.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

/// Ask the context for an interface.
///
/// # Safety
/// `context` must be what `Init` got.
pub unsafe fn interface(context: Object, name: &CStr) -> Result<Object, i32> {
    let mut error = -1;
    let object = call!(context, 0, fn(*const c_char, *mut i32) -> Object, name.as_ptr(), &mut error);
    if object.is_null() || error != 0 {
        Err(error)
    } else {
        Ok(object)
    }
}

/// A text for the host.  The tests use none with a zero in it.
pub fn c(text: &str) -> CString {
    CString::new(text).unwrap_or_default()
}

/// The text a host wrote into a buffer.
fn text_in(buffer: &[u8]) -> String {
    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

// SAFETY, for all functions below: the objects come from the host, the places
// of functions from the headers, and every pointer leads to something that
// lives until the call returns.
impl Host {
    /// Collect the interfaces.
    ///
    /// # Safety
    /// `context` must be what `Init` got.
    pub unsafe fn new(context: Object) -> Result<Self, i32> {
        Ok(Self {
            context,
            server: interface(context, c"IVRServerDriverHost_006")?,
            properties: interface(context, c"IVRProperties_001")?,
            settings: interface(context, c"IVRSettings_003")?,
            input: interface(context, c"IVRDriverInput_005")?,
            log: interface(context, c"IVRDriverLog_001")?,
            manager: interface(context, c"IVRDriverManager_001")?,
            resources: interface(context, c"IVRResources_001")?,
            paths: interface(context, c"IVRPaths_002")?,
            queues: interface(context, c"IVRBlockQueue_005")?,
        })
    }

    pub fn interface(&self, name: &str) -> Result<Object, i32> {
        unsafe { interface(self.context, &c(name)) }
    }

    /// The driver's handle, which is also its property container.
    pub fn handle(&self) -> u64 {
        unsafe { call!(self.context, 1, fn() -> u64,) }
    }

    pub fn log(&self, line: &str) {
        unsafe { call!(self.log, 0, fn(*const c_char), c(line).as_ptr()) }
    }

    // IVRServerDriverHost

    pub fn add_device(&self, serial: &CStr, class: i32, device: Object) -> bool {
        unsafe { call!(self.server, 0, fn(*const c_char, i32, Object) -> bool, serial.as_ptr(), class, device) }
    }

    pub fn pose_updated(&self, device: u32, pose: &Pose) {
        unsafe { call!(self.server, 1, fn(u32, *const Pose, u32), device, pose, size_of::<Pose>() as u32) }
    }

    pub fn vsync(&self, seconds_from_now: f64) {
        unsafe { call!(self.server, 2, fn(f64), seconds_from_now) }
    }

    pub fn vendor_event(&self, device: u32, kind: i32, data: &[u64; 6], seconds_from_now: f64) {
        unsafe { call!(self.server, 3, fn(u32, i32, *const u64, f64), device, kind, data.as_ptr(), seconds_from_now) }
    }

    pub fn is_exiting(&self) -> bool {
        unsafe { call!(self.server, 4, fn() -> bool,) }
    }

    pub fn next_event(&self) -> Option<Event> {
        let mut event = Event { kind: 0, device: 0, age: 0.0, data: [0; 6] };
        let found = unsafe { call!(self.server, 5, fn(*mut Event, u32) -> bool, &mut event, size_of::<Event>() as u32) };
        found.then_some(event)
    }

    pub fn raw_poses(&self, seconds_from_now: f32, poses: &mut [TrackedPose]) {
        unsafe { call!(self.server, 6, fn(f32, *mut TrackedPose, u32), seconds_from_now, poses.as_mut_ptr(), poses.len() as u32) }
    }

    pub fn request_restart(&self, reason: &str, program: &str, arguments: &str, folder: &str) {
        let texts = [c(reason), c(program), c(arguments), c(folder)];
        unsafe {
            call!(
                self.server,
                7,
                fn(*const c_char, *const c_char, *const c_char, *const c_char),
                texts[0].as_ptr(),
                texts[1].as_ptr(),
                texts[2].as_ptr(),
                texts[3].as_ptr()
            )
        }
    }

    pub fn set_eye_to_head(&self, device: u32, left: &[[f32; 4]; 3], right: &[[f32; 4]; 3]) {
        unsafe { call!(self.server, 9, fn(u32, *const [[f32; 4]; 3], *const [[f32; 4]; 3]), device, left, right) }
    }

    /// The rectangles are `HmdRect2_t`: top left x and y, bottom right x and y.
    pub fn set_projection_raw(&self, device: u32, left: &[f32; 4], right: &[f32; 4]) {
        unsafe { call!(self.server, 10, fn(u32, *const [f32; 4], *const [f32; 4]), device, left, right) }
    }

    pub fn set_render_size(&self, device: u32, width: u32, height: u32) {
        unsafe { call!(self.server, 11, fn(u32, u32, u32), device, width, height) }
    }

    // IVRProperties

    pub fn container(&self, device: u32) -> u64 {
        unsafe { call!(self.properties, 3, fn(u32) -> u64, device) }
    }

    pub fn property(&self, container: u64, property: i32, room: usize) -> Answer {
        let mut data = vec![0u8; room];
        let buffer = if room == 0 { std::ptr::null_mut() } else { data.as_mut_ptr().cast() };
        let mut read = PropertyRead { property, buffer, size: room as u32, tag: 99, needed: 99, error: 99 };
        unsafe { call!(self.properties, 0, fn(u64, *mut PropertyRead, u32) -> i32, container, &mut read, 1) };
        data.truncate(read.needed as usize);
        Answer { tag: read.tag, data, needed: read.needed, error: read.error }
    }

    pub fn text_property(&self, container: u64, property: i32) -> String {
        text_in(&self.property(container, property, 4096).data)
    }

    /// Set a property.  Returns the error of the entry.
    pub fn set_property(&self, container: u64, property: i32, tag: u32, data: &[u8]) -> i32 {
        self.change_property(container, property, 0, 0, tag, data)
    }

    pub fn erase_property(&self, container: u64, property: i32) -> i32 {
        self.change_property(container, property, 1, 0, 0, &[])
    }

    pub fn set_property_error(&self, container: u64, property: i32, error: i32) -> i32 {
        self.change_property(container, property, 2, error, 0, &[])
    }

    fn change_property(&self, container: u64, property: i32, change: i32, set_error: i32, tag: u32, data: &[u8]) -> i32 {
        let buffer = data.as_ptr().cast();
        let mut write = PropertyWrite { property, change, set_error, buffer, size: data.len() as u32, tag, error: 99 };
        unsafe { call!(self.properties, 1, fn(u64, *mut PropertyWrite, u32) -> i32, container, &mut write, 1) };
        write.error
    }

    pub fn set_text(&self, container: u64, property: i32, text: &str) -> i32 {
        self.set_property(container, property, 5, c(text).as_bytes_with_nul())
    }

    pub fn property_error_name(&self, error: i32) -> String {
        unsafe { CStr::from_ptr(call!(self.properties, 2, fn(i32) -> *const c_char, error)) }.to_string_lossy().into_owned()
    }

    // IVRSettings: each returns the value and the error.

    pub fn settings_error_name(&self, error: i32) -> String {
        unsafe { CStr::from_ptr(call!(self.settings, 0, fn(i32) -> *const c_char, error)) }.to_string_lossy().into_owned()
    }

    pub fn set_float(&self, section: &str, key: &str, value: f32) -> i32 {
        let mut error = 99;
        let (section, key) = (c(section), c(key));
        unsafe { call!(self.settings, 3, fn(*const c_char, *const c_char, f32, *mut i32), section.as_ptr(), key.as_ptr(), value, &mut error) };
        error
    }

    pub fn set_string(&self, section: &str, key: &str, value: &str) -> i32 {
        let mut error = 99;
        let (section, key, value) = (c(section), c(key), c(value));
        unsafe {
            call!(
                self.settings,
                4,
                fn(*const c_char, *const c_char, *const c_char, *mut i32),
                section.as_ptr(),
                key.as_ptr(),
                value.as_ptr(),
                &mut error
            )
        };
        error
    }

    pub fn bool(&self, section: &str, key: &str) -> (bool, i32) {
        let mut error = 99;
        let (section, key) = (c(section), c(key));
        let value =
            unsafe { call!(self.settings, 5, fn(*const c_char, *const c_char, *mut i32) -> bool, section.as_ptr(), key.as_ptr(), &mut error) };
        (value, error)
    }

    pub fn int32(&self, section: &str, key: &str) -> (i32, i32) {
        let mut error = 99;
        let (section, key) = (c(section), c(key));
        let value = unsafe { call!(self.settings, 6, fn(*const c_char, *const c_char, *mut i32) -> i32, section.as_ptr(), key.as_ptr(), &mut error) };
        (value, error)
    }

    pub fn float(&self, section: &str, key: &str) -> (f32, i32) {
        let mut error = 99;
        let (section, key) = (c(section), c(key));
        let value = unsafe { call!(self.settings, 7, fn(*const c_char, *const c_char, *mut i32) -> f32, section.as_ptr(), key.as_ptr(), &mut error) };
        (value, error)
    }

    pub fn string(&self, section: &str, key: &str) -> (String, i32) {
        let (mut error, mut buffer) = (99, [1u8; 256]);
        let (section, key) = (c(section), c(key));
        unsafe {
            call!(
                self.settings,
                8,
                fn(*const c_char, *const c_char, *mut u8, u32, *mut i32),
                section.as_ptr(),
                key.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut error
            )
        };
        (text_in(&buffer), error)
    }

    pub fn remove_setting(&self, section: &str, key: &str) -> i32 {
        let mut error = 99;
        let (section, key) = (c(section), c(key));
        unsafe { call!(self.settings, 10, fn(*const c_char, *const c_char, *mut i32), section.as_ptr(), key.as_ptr(), &mut error) };
        error
    }

    // IVRDriverManager

    pub fn driver_names(&self) -> Vec<String> {
        let count = unsafe { call!(self.manager, 0, fn() -> u32,) };
        (0..count)
            .map(|number| {
                let mut buffer = [1u8; 256];
                unsafe { call!(self.manager, 1, fn(u32, *mut u8, u32) -> u32, number, buffer.as_mut_ptr(), buffer.len() as u32) };
                text_in(&buffer)
            })
            .collect()
    }

    pub fn handle_of(&self, driver: &str) -> u64 {
        unsafe { call!(self.manager, 2, fn(*const c_char) -> u64, c(driver).as_ptr()) }
    }

    pub fn is_enabled(&self, number: u32) -> bool {
        unsafe { call!(self.manager, 3, fn(u32) -> bool, number) }
    }

    // IVRResources

    /// What is in a file, and how large it is.
    pub fn resource(&self, name: &str, room: usize) -> (Vec<u8>, u32) {
        let mut buffer = vec![0u8; room];
        let needed = unsafe { call!(self.resources, 0, fn(*const c_char, *mut u8, u32) -> u32, c(name).as_ptr(), buffer.as_mut_ptr(), room as u32) };
        (buffer, needed)
    }

    /// Where a render model's file is, asked the way the `lighthouse` driver
    /// asks: with no room first, for the size.  The size and the error.
    pub fn model_path_size(&self, name: &str) -> Result<(u32, i32), i32> {
        let models = self.interface("IVRRenderModels_006")?;
        let mut error = -1i32;
        let name = c(name);
        let needed = unsafe {
            call!(models, 17, fn(*const c_char, *mut u8, u32, *mut i32) -> u32, name.as_ptr(), std::ptr::null_mut(), 0, &mut error)
        };
        Ok((needed, error))
    }

    pub fn resource_path(&self, name: &str, folder: &str) -> String {
        let mut buffer = [1u8; 1024];
        let (name, folder) = (c(name), c(folder));
        unsafe {
            call!(
                self.resources,
                1,
                fn(*const c_char, *const c_char, *mut u8, u32) -> u32,
                name.as_ptr(),
                folder.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32
            )
        };
        text_in(&buffer)
    }

    // IVRPaths

    pub fn path(&self, name: &str) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe { call!(self.paths, 2, fn(*mut u64, *const c_char) -> i32, &mut handle, c(name).as_ptr()) };
        (handle, error)
    }

    pub fn path_name(&self, handle: u64) -> (String, u32, i32) {
        let (mut buffer, mut needed) = ([1u8; 64], 99);
        let error = unsafe {
            call!(self.paths, 3, fn(u64, *mut u8, u32, *mut u32) -> i32, handle, buffer.as_mut_ptr(), buffer.len() as u32, &mut needed)
        };
        (text_in(&buffer), needed, error)
    }

    /// Read a value by the handle of its path or, if that is 0, by its name.
    pub fn path_value(&self, root: u64, path: u64, name: &str, room: usize) -> Answer {
        let (mut data, name) = (vec![0u8; room], c(name));
        let mut read = PathRead { path, buffer: data.as_mut_ptr().cast(), size: room as u32, tag: 99, needed: 99, error: 99, name: name.as_ptr() };
        unsafe { call!(self.paths, 0, fn(u64, *mut PathRead, u32) -> i32, root, &mut read, 1) };
        data.truncate(read.needed as usize);
        Answer { tag: read.tag, data, needed: read.needed, error: read.error }
    }

    /// Set a value.  Returns the error and whether it was another one before.
    pub fn set_path_value(&self, root: u64, path: u64, tag: u32, data: &[u8]) -> (i32, bool) {
        let mut write = PathWrite {
            path,
            change: 0,
            set_error: 0,
            buffer: data.as_ptr().cast(),
            size: data.len() as u32,
            tag,
            error: 99,
            name: std::ptr::null(),
            post_events: true,
            changed: false,
        };
        unsafe { call!(self.paths, 1, fn(u64, *mut PathWrite, u32) -> i32, root, &mut write, 1) };
        (write.error, write.changed)
    }

    /// Set several values at once with version 1 of the interface.  Returns
    /// the error of each.
    pub fn set_path_values(&self, old: Object, root: u64, tag: u32, values: &[(u64, &[u8])]) -> Vec<i32> {
        let entry = |(path, data): &(u64, &[u8])| OldPathWrite {
            path: *path,
            change: 0,
            set_error: 0,
            buffer: data.as_ptr().cast(),
            size: data.len() as u32,
            tag,
            error: 99,
            name: std::ptr::null(),
        };
        let mut batch: Vec<OldPathWrite> = values.iter().map(entry).collect();
        unsafe { call!(old, 1, fn(u64, *mut OldPathWrite, u32) -> i32, root, batch.as_mut_ptr(), batch.len() as u32) };
        batch.iter().map(|entry| entry.error).collect()
    }

    // IVRBlockQueue

    pub fn create_queue(&self, path: &str, data: u32, header: u32, blocks: u32) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe {
            call!(
                self.queues,
                0,
                fn(*mut u64, *const c_char, u32, u32, u32, u32) -> i32,
                &mut handle,
                c(path).as_ptr(),
                data,
                header,
                blocks,
                0
            )
        };
        (handle, error)
    }

    pub fn destroy_queue(&self, queue: u64) -> i32 {
        unsafe { call!(self.queues, 2, fn(u64) -> i32, queue) }
    }

    /// Get a block to write: its handle, its address and an error.
    pub fn write_block(&self, queue: u64) -> (u64, *mut u8, i32) {
        let (mut block, mut place) = (99, std::ptr::null_mut());
        let error = unsafe { call!(self.queues, 3, fn(u64, *mut u64, *mut *mut u8) -> i32, queue, &mut block, &mut place) };
        (block, place, error)
    }

    pub fn finish_block(&self, queue: u64, block: u64) -> i32 {
        unsafe { call!(self.queues, 4, fn(u64, u64) -> i32, queue, block) }
    }

    pub fn has_reader(&self, queue: u64) -> (bool, i32) {
        let mut answer = true;
        let error = unsafe { call!(self.queues, 8, fn(u64, *mut bool) -> i32, queue, &mut answer) };
        (answer, error)
    }

    // IVRDriverInput: those that create something return its handle and the
    // error, the others the error.

    pub fn create_boolean(&self, container: u64, name: &str) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe { call!(self.input, 0, fn(u64, *const c_char, *mut u64) -> i32, container, c(name).as_ptr(), &mut handle) };
        (handle, error)
    }

    pub fn update_boolean(&self, component: u64, value: bool, seconds_from_now: f64) -> i32 {
        unsafe { call!(self.input, 1, fn(u64, bool, f64) -> i32, component, value, seconds_from_now) }
    }

    pub fn create_scalar(&self, container: u64, name: &str, two_sided: bool) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe {
            call!(
                self.input,
                2,
                fn(u64, *const c_char, *mut u64, i32, i32) -> i32,
                container,
                c(name).as_ptr(),
                &mut handle,
                0,
                i32::from(two_sided)
            )
        };
        (handle, error)
    }

    pub fn update_scalar(&self, component: u64, value: f32, seconds_from_now: f64) -> i32 {
        unsafe { call!(self.input, 3, fn(u64, f32, f64) -> i32, component, value, seconds_from_now) }
    }

    pub fn create_haptic(&self, container: u64, name: &str) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe { call!(self.input, 4, fn(u64, *const c_char, *mut u64) -> i32, container, c(name).as_ptr(), &mut handle) };
        (handle, error)
    }

    pub fn create_skeleton(&self, container: u64, name: &str, skeleton: &str) -> (u64, i32) {
        let mut handle = 99;
        let (name, skeleton) = (c(name), c(skeleton));
        let error = unsafe {
            call!(
                self.input,
                5,
                fn(u64, *const c_char, *const c_char, *const c_char, i32, *const c_void, u32, *mut u64) -> i32,
                container,
                name.as_ptr(),
                skeleton.as_ptr(),
                c"/pose/raw".as_ptr(),
                1,
                std::ptr::null(),
                0,
                &mut handle
            )
        };
        (handle, error)
    }

    /// Each bone is `VRBoneTransform_t`: x, y, z, 1 and then w, x, y, z.
    pub fn update_skeleton(&self, component: u64, range: i32, bones: &[[f32; 8]]) -> i32 {
        unsafe { call!(self.input, 6, fn(u64, i32, *const [f32; 8], u32) -> i32, component, range, bones.as_ptr(), bones.len() as u32) }
    }

    pub fn create_pose(&self, container: u64, name: &str) -> (u64, i32) {
        let mut handle = 99;
        let error = unsafe { call!(self.input, 7, fn(u64, *const c_char, *mut u64) -> i32, container, c(name).as_ptr(), &mut handle) };
        (handle, error)
    }

    pub fn update_pose(&self, component: u64, offset: &[[f32; 4]; 3], seconds_from_now: f64) -> i32 {
        unsafe { call!(self.input, 8, fn(u64, *const [[f32; 4]; 3], f64) -> i32, component, offset, seconds_from_now) }
    }
}
