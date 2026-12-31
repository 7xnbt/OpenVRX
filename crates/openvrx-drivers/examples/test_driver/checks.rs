//! What the test driver expects of its host.
//!
//! Where the headers say what a function answers, that's what is checked
//! here; where they don't, what SteamVR 2.19.7 does.

use std::fmt::Debug;
use std::path::Path;

use crate::devices::Components;
use crate::sdk::{Answer, Host};

/// `Prop_VendorSpecific_Reserved_Start`
const MINE: i32 = 10_000;
/// The header's tags for types of values.
const FLOAT: u32 = 1;
const INT32: u32 = 2;
/// `TrackedProp_BufferTooSmall`
const TOO_SMALL: i32 = 3;
/// `TrackedProp_UnknownProperty`
const UNKNOWN: i32 = 4;

/// Writes a line for everything that is checked.
pub struct Checks<'a>(&'a Host);

impl<'a> Checks<'a> {
    pub fn new(host: &'a Host) -> Self {
        Self(host)
    }

    pub fn equal<T: Debug + PartialEq>(&self, what: &str, got: T, expected: T) {
        if got == expected {
            self.0.log(&format!("ok: {what}"));
        } else {
            self.0.log(&format!("wrong: {what}: {got:?} instead of {expected:?}"));
        }
    }
}

fn nothing(error: i32) -> Answer {
    Answer { tag: 0, data: Vec::new(), needed: 0, error }
}

/// Everything that doesn't need a device.
pub fn driver(host: &Host, name: &str, section: &str) {
    interfaces(host);
    others(host, name);
    container(host, host.handle(), name);
    folders(host);
    settings(host, section);
    paths(host, name);
    mailbox(host, name);
    if host.bool(section, "steam_link").0 {
        steam_link(host);
    }
}

/// What Steam Link's driver (`vrlink`) needs of the host besides the usual,
/// as it calls it.  Only when the setting `steam_link` is on: it tells the
/// program that a headset can connect.
fn steam_link(host: &Host) {
    use std::ffi::c_char;
    use crate::sdk::Object;
    /// The function at a place of the object's table.
    unsafe fn slot<F: Copy>(object: Object, place: usize) -> F {
        let table = *object.cast::<*const usize>();
        std::mem::transmute_copy(&*table.add(place))
    }
    let checks = Checks::new(host);
    // `IVRApplications_008`, which it calls in every `Present`.
    match host.interface("IVRApplications_008") {
        Ok(applications) => {
            type SceneFn = unsafe extern "system" fn(Object) -> u32;
            type KeyFn = unsafe extern "system" fn(Object, u32, *mut c_char, u32) -> i32;
            let (scene, key): (SceneFn, KeyFn) = unsafe { (slot(applications, 30), slot(applications, 5)) };
            checks.equal("no application shows the scene", unsafe { scene(applications) }, 0);
            let mut buffer = [1u8; 16];
            // `VRApplicationError_UnknownApplication`
            let error = unsafe { key(applications, 1234, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
            checks.equal("no application has that process", (error, buffer[0]), (104, 0));
        }
        Err(error) => checks.equal("the applications", error, 0),
    }
    // Sets of capabilities in `IVRServerInternal_XXX`.  52 answers like a
    // structure, on Windows with the place it wrote to.
    match host.interface("IVRServerInternal_XXX") {
        Ok(internal) => {
            type TestFn = unsafe extern "system" fn(Object, u32, i32, u8) -> u8;
            type SetFn = unsafe extern "system" fn(Object, i32, *const u64) -> u8;
            // On Linux a structure of 8 bytes comes back in a register.
            #[cfg(windows)]
            type GetFn = unsafe extern "system" fn(Object, *mut u64, i32) -> *mut u64;
            #[cfg(not(windows))]
            type GetFn = unsafe extern "system" fn(Object, i32) -> u64;
            let (test, set, get): (TestFn, SetFn, GetFn) = unsafe { (slot(internal, 50), slot(internal, 51), slot(internal, 52)) };
            checks.equal("nothing said yet: the default", unsafe { (test(internal, 0x2D, 2, 1), test(internal, 0x2D, 2, 0)) }, (1, 0));
            let mask: u64 = (1 << 0x2D) | 1;
            checks.equal("saying what the headset can", unsafe { (set(internal, 2, &mask), set(internal, 2, &mask)) }, (1, 0));
            checks.equal("a set that can't be said", unsafe { set(internal, 4, &mask) }, 0);
            #[cfg(windows)]
            let read = |set| {
                let mut out = 0u64;
                let answer = unsafe { get(internal, &mut out, set) };
                (answer == &raw mut out, out)
            };
            #[cfg(not(windows))]
            let read = |set| (true, unsafe { get(internal, set) });
            checks.equal("reading it", read(2), (true, mask));
            checks.equal("its bits", unsafe { (test(internal, 0x2D, 2, 0), test(internal, 0x2E, 2, 1)) }, (1, 0));
            checks.equal("in common with nothing", read(5), (true, 0));
        }
        Err(error) => checks.equal("the internal interface", error, 0),
    }
    // How a headset reaches it, for the Steam client, and whether Steam runs.
    const STRING: u32 = 5;
    const BOOL: u32 = 4;
    let (ready, error) = host.path("/steam/vr_connection_ready");
    checks.equal("the path for Steam", error, 0);
    checks.equal("filing the connection", host.set_path_value(0x6_0000_0000, ready, STRING, b"~test~\0"), (0, true));
    let (running, _) = host.path("/steam/is_running");
    let answer = host.path_value(0x6_0000_0000, running, "", 4);
    checks.equal("whether Steam runs", (answer.tag, answer.needed, answer.error), (BOOL, 1, 0));
}

fn interfaces(host: &Host) {
    let checks = Checks::new(host);
    // Those in `Host` are there, or `Init` would have failed.
    for name in [
        "IVRServerDriverHost_005",
        "IVRSettings_002",
        "IVRDriverInput_003",
        "IVRDriverInput_004",
        "IVRPaths_001",
        "IVRServerInternal_XXX",
    ] {
        checks.equal(name, host.interface(name).is_ok(), true);
    }
    // `VRInitError_Init_InterfaceNotFound`
    for name in ["IVRServerDriverHost_004", "IVRNothing_001", "", "IVRServerDriverHost_006 "] {
        checks.equal("an interface that doesn't exist", host.interface(name), Err(105));
    }
    checks.equal("the same question again", host.interface("IVRServerDriverHost_006"), Ok(host.server));
}

/// The other drivers, and the resources.
fn others(host: &Host, name: &str) {
    let checks = Checks::new(host);
    let names = host.driver_names();
    let number = names.iter().position(|other| other == name);
    checks.equal("it's in the list of drivers", number.is_some(), true);
    checks.equal("it's enabled", host.is_enabled(number.unwrap_or_default() as u32), true);
    checks.equal("there is an end to the list", host.is_enabled(names.len() as u32), false);
    checks.equal("its handle", host.handle_of(name), host.handle());
    checks.equal("the handle of nobody", host.handle_of("nobody"), 0);

    let file = format!("{{{name}}}/greeting.txt");
    checks.equal("a resource", host.resource(&file, 8), (b"good day".to_vec(), 8));
    checks.equal("its size", host.resource(&file, 4), (vec![0; 4], 8));
    checks.equal("a resource that doesn't exist", host.resource("{nobody}/greeting.txt", 4).1, 0);
    let path = host.resource_path(&format!("{{{name}}}greeting.txt"), "texts");
    checks.equal("a resource's path", std::fs::read_to_string(path).ok().as_deref(), Some("good morning"));
    // `VRRenderModelError_InvalidModel`, and room for an empty text.
    checks.equal("the path of a model that isn't there", host.model_path_size("{nobody}nothing"), Ok((1, 301)));
}

/// The properties of a driver, or of a device, which has this name too.
pub fn container(host: &Host, container: u64, name: &str) {
    let checks = Checks::new(host);
    let is_device = container != host.handle();
    checks.equal("its name", host.text_property(container, if is_device { 1002 } else { 1000 }), name.to_owned());
    checks.equal("a property nobody set", host.property(container, MINE, 16), nothing(UNKNOWN));
    checks.equal("setting one", host.set_property(container, MINE, INT32, &7i32.to_le_bytes()), 0);
    let seven = Answer { tag: INT32, data: 7i32.to_le_bytes().to_vec(), needed: 4, error: 0 };
    checks.equal("reading it", host.property(container, MINE, 16), seven);
    for room in [0, 3] {
        let answer = Answer { tag: INT32, data: vec![0; room], needed: 4, error: TOO_SMALL };
        checks.equal("too little room", host.property(container, MINE, room), answer);
    }
    // `TrackedProp_NotYetAvailable`
    checks.equal("setting an error", host.set_property_error(container, MINE, 9), 0);
    checks.equal("reading it", host.property(container, MINE, 16), nothing(9));
    checks.equal("erasing it", host.erase_property(container, MINE), 0);
    checks.equal("reading nothing", host.property(container, MINE, 16), nothing(UNKNOWN));
    checks.equal("a text without its zero", host.set_property(container, MINE, 5, b"abc"), 0);
    checks.equal("reading it", host.property(container, MINE, 16).data, b"abc\0".to_vec());
    // Or the driver's devices would seem to have it as well.
    checks.equal("erasing it", host.erase_property(container, MINE), 0);
    if is_device {
        // `Prop_ParentDriver_Uint64`
        checks.equal("whose it is", host.property(container, 1034, 8).data, host.handle().to_le_bytes().to_vec());
        // What isn't set is looked for in the driver's container.
        let path = host.text_property(host.handle(), 6001);
        checks.equal("what it has from its driver", host.text_property(container, 6001), path);
    } else {
        checks.equal("a container that doesn't exist", host.property(0x9_0000_0000, 1000, 16).error, 5);
        checks.equal("an error's name", host.property_error_name(UNKNOWN), "TrackedProp_UnknownProperty".to_owned());
    }
}

fn folders(host: &Host) {
    let checks = Checks::new(host);
    // `Prop_InstallPath_String` and `Prop_UserConfigPath_String`
    let (install, config) = (host.text_property(host.handle(), 6001), host.text_property(host.handle(), 6000));
    checks.equal("its folder", Path::new(&install).join("driver.vrdrivermanifest").is_file(), true);
    checks.equal("a folder for its files", std::fs::write(Path::new(&config).join("mine.txt"), "x").is_ok(), true);
}

fn settings(host: &Host, section: &str) {
    let checks = Checks::new(host);
    checks.equal("a default of its own", host.string(section, "greeting"), ("hello".to_owned(), 0));
    // Or it wouldn't have been loaded.
    checks.equal("it's enabled in the settings", host.bool(section, "enable"), (true, 0));
    // `VRSettingsError_UnsetSettingHasNoDefault`
    checks.equal("a setting nobody knows", host.float(section, "unknown"), (0.0, 5));
    checks.equal("its name", host.settings_error_name(5), "VRSettingsError_UnsetSettingHasNoDefault".to_owned());
    checks.equal("a text nobody knows", host.string(section, "unknown"), (String::new(), 5));
    checks.equal("setting a number", host.set_float(section, "number", 0.25), 0);
    checks.equal("reading it", host.float(section, "number"), (0.25, 0));
    checks.equal("setting a text", host.set_string(section, "text", "Grüße"), 0);
    checks.equal("reading it", host.string(section, "text"), ("Grüße".to_owned(), 0));
    checks.equal("removing it", host.remove_setting(section, "text"), 0);
    checks.equal("reading nothing", host.string(section, "text"), (String::new(), 5));
    // `VRSettingsError_AccessDenied`
    checks.equal("what is up to the user", host.set_float("steamvr", "supersampleScale", 2.0), 6);
}

/// As `lighthouse` pairs controllers: a mailbox of its own, and messages in
/// and out (`IVRMailbox_002`, as that driver calls it).
fn mailbox(host: &Host, name: &str) {
    use std::ffi::c_char;
    use crate::sdk::{c, Object};
    type OpenFn = unsafe extern "system" fn(Object, *const c_char, *mut u64, *mut c_char, u32) -> u32;
    type CloseFn = unsafe extern "system" fn(Object, u64) -> u32;
    type SendFn = unsafe extern "system" fn(Object, u64, *const c_char, *const c_char) -> u32;
    type ReadFn = unsafe extern "system" fn(Object, u64, *mut c_char, u32, *mut u32) -> u32;
    /// The function at a place of the object's table.
    unsafe fn slot<F: Copy>(object: Object, place: usize) -> F {
        let table = *object.cast::<*const usize>();
        std::mem::transmute_copy(&*table.add(place))
    }
    let checks = Checks::new(host);
    let mailbox = match host.interface("IVRMailbox_002") {
        Ok(mailbox) => mailbox,
        Err(error) => return checks.equal("the mailboxes", error, 0),
    };
    let (open, close, send, read): (OpenFn, CloseFn, SendFn, ReadFn) = unsafe { (slot(mailbox, 0), slot(mailbox, 1), slot(mailbox, 2), slot(mailbox, 3)) };
    let open = |wanted: &str| {
        let (mut handle, mut actual) = (0u64, [1u8; 0x55]);
        let error = unsafe { open(mailbox, c(wanted).as_ptr(), &mut handle, actual.as_mut_ptr().cast(), 0x55) };
        let end = actual.iter().position(|&byte| byte == 0).unwrap_or(0);
        (error, handle, String::from_utf8_lossy(&actual[..end]).into_owned())
    };
    let send = |from: u64, to: &str, text: &str| unsafe { send(mailbox, from, c(to).as_ptr(), c(text).as_ptr()) };
    let read = |handle: u64, room: u32| {
        let (mut buffer, mut needed) = (vec![1u8; room as usize], 99u32);
        let error = unsafe { read(mailbox, handle, buffer.as_mut_ptr().cast(), room, &mut needed) };
        let end = buffer.iter().position(|&byte| byte == 0).unwrap_or(0);
        (error, needed, if error == 0 { String::from_utf8_lossy(&buffer[..end]).into_owned() } else { String::new() })
    };
    let (mine, theirs) = (format!("test_{name}"), format!("test_{name}_answers"));
    let (error, own, actual) = open(&mine);
    checks.equal("a mailbox", (error, own != 0, actual), (0, true, mine.clone()));
    let (_, other, _) = open(&theirs);
    checks.equal("a message", send(other, &mine, r#"{"type":"hello"}"#), 0);
    checks.equal("a message to nobody", send(other, "nobody", "{}") != 0, true);
    checks.equal("too little room", read(own, 4), (2, 17, String::new()));
    checks.equal("reading it", read(own, 64), (0, 17, r#"{"type":"hello"}"#.to_owned()));
    checks.equal("nothing more", read(own, 64).0 != 0, true);
    let closed = unsafe { (close(mailbox, own), close(mailbox, other)) };
    checks.equal("closing them", closed, (0, 0));
    checks.equal("a closed one", send(other, &mine, "{}") != 0, true);
}

/// As `lighthouse` does it: values filed under a queue.
fn paths(host: &Host, name: &str) {
    let checks = Checks::new(host);
    let (queue, error) = host.create_queue(&format!("/test/{name}/samples"), 0x40, 0x200, 4);
    checks.equal("a queue", (queue != 0, error), (true, 0));
    // `EBlockQueueError_BlockQueueError_QueueAlreadyExists`
    checks.equal("the same again", host.create_queue(&format!("/test/{name}/samples"), 0x40, 0x200, 4), (0, 1));
    let (scale, error) = host.path("/Factory_Scale");
    checks.equal("a path", (scale != 0, error), (true, 0));
    checks.equal("the same in small letters", host.path("/factory_scale"), (scale, 0));
    checks.equal("its name", host.path_name(scale), ("/factory_scale".to_owned(), 15, 0));
    let value = 1.5f32.to_le_bytes();
    checks.equal("filing a value", host.set_path_value(queue, scale, FLOAT, &value), (0, true));
    checks.equal("filing the same", host.set_path_value(queue, scale, FLOAT, &value), (0, false));
    let filed = || Answer { tag: FLOAT, data: value.to_vec(), needed: 4, error: 0 };
    checks.equal("reading it", host.path_value(queue, scale, "", 16), filed());
    checks.equal("by its name", host.path_value(queue, 0, "/factory_scale", 16), filed());
    checks.equal("somewhere else", host.path_value(host.handle(), scale, "", 16), nothing(UNKNOWN));
    checks.equal("its own values", host.set_path_value(host.handle(), scale, FLOAT, &value), (0, true));
    // As Oasis does; another driver may have filed the same before.
    checks.equal("values of nobody in particular", host.set_path_value(0x6_0000_0000, scale, FLOAT, &value).0, 0);
    checks.equal("reading one", host.path_value(0x6_0000_0000, scale, "", 16), filed());
    if let Ok(old) = host.interface("IVRPaths_001") {
        let [one, two] = ["/old/one", "/old/two"].map(|name| host.path(name).0);
        let values = [(one, &value[..]), (u64::MAX, &value[..]), (two, &[1, 2, 3, 4][..])];
        checks.equal("filing three the old way", host.set_path_values(old, queue, FLOAT, &values), vec![0, UNKNOWN, 0]);
        checks.equal("reading the first", host.path_value(queue, one, "", 16), filed());
        checks.equal("reading the last", host.path_value(queue, two, "", 16).data, vec![1, 2, 3, 4]);
    }

    let blocks: Vec<_> = (0..5)
        .map(|_| {
            let (block, place, error) = host.write_block(queue);
            if error == 0 && !place.is_null() {
                // SAFETY: a block has as much room as was asked for.
                unsafe { place.write_bytes(0xAB, 0x40) };
            }
            (block, place as usize, error, host.finish_block(queue, block))
        })
        .collect();
    checks.equal("blocks to write", blocks.iter().all(|block| block.0 != 0 && block.1 != 0 && block.2 == 0 && block.3 == 0), true);
    checks.equal("they come again", (blocks[4] == blocks[0], blocks[1] == blocks[0]), (true, false));
    checks.equal("nobody reads them", host.has_reader(queue), (false, 0));
    checks.equal("the end of a queue", host.destroy_queue(queue), 0);
    checks.equal("its values are gone", host.path_value(queue, scale, "", 16).error != 0, true);
    checks.equal("there are no more blocks", host.write_block(queue).1.is_null(), true);

    // This one is never destroyed.  The next start wants it again.
    let (kept, error) = host.create_queue(&format!("/test/{name}/kept"), 0x40, 0x200, 4);
    checks.equal("a queue from an earlier start", (kept != 0, error), (true, 0));
}

/// Make a controller's components.
pub fn components(host: &Host, container: u64) -> Components {
    let checks = Checks::new(host);
    let made = [
        host.create_boolean(container, "/input/a/click"),
        host.create_scalar(container, "/input/trigger/value", false),
        host.create_scalar(container, "/input/joystick/x", true),
        host.create_haptic(container, "/output/haptic"),
        host.create_skeleton(container, "/input/skeleton/left", "/skeleton/hand/left"),
        host.create_pose(container, "/pose/tip"),
    ];
    checks.equal("components", made.iter().all(|(handle, error)| *handle != 0 && *error == 0), true);
    let [button, trigger, stick, motor, hand, tip] = made.map(|(handle, _)| handle);
    checks.equal("the same component again", host.create_boolean(container, "/input/a/click"), (button, 0));
    // `VRInputError_WrongType`, `_InvalidHandle` and `_InvalidBoneCount`
    checks.equal("a button that is a trigger", host.update_boolean(trigger, true, 0.0), 2);
    checks.equal("a component that doesn't exist", host.update_scalar(0x1234, 1.0, 0.0), 3);
    checks.equal("a hand with five bones", host.update_skeleton(hand, 0, &[[0.0; 8]; 5]), 11);
    checks.equal("what isn't a number", host.update_scalar(trigger, f32::NAN, 0.0) != 0, true);
    checks.equal("a component of nobody", host.create_boolean(host.container(60), "/input/a/click").0, 0);
    Components { button, trigger, stick, motor, hand, tip }
}
