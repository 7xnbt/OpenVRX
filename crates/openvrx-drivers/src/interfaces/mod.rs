//! What OpenVRX gives to a driver: the interfaces of [`crate::openvr::host_side`].
//!
//! Every driver gets objects of its own, so each call tells who makes it.
//! The tables of functions are shared by all drivers.  They are constants of
//! this program and not made at runtime, because several drivers replace
//! functions in them to see what other drivers do, and check beforehand that
//! the table belongs to a program or library.
//!
//! The functions are called from any thread, at any time after the driver
//! was loaded, and also after it was stopped, if it doesn't end its threads.
//! So none of them trusts what it's given further than a C++ program has to,
//! and none lets a panic out.

mod applications;
mod block_queue;
mod context;
mod input;
mod internal;
mod log;
mod mailbox;
mod manager;
mod paths;
mod properties;
mod render_models;
pub(crate) mod resources;
mod server_host;
mod settings;

use std::borrow::Cow;
use std::ffi::{c_char, c_void, CStr};
use std::hint::black_box;
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::AtomicPtr;
use std::sync::{Arc, Weak};

pub(crate) use block_queue::{forget_queues, Bell, Block as QueueBlock, Described, Reader as QueueReader};
pub(crate) use paths::{PathValues, Root as PathRoot};

use crate::driver::{Driver, Shared};
use crate::openvr::host_side::This;

/// One interface for one driver.  The driver only knows of the first field.
#[repr(C)]
pub(crate) struct HostObject {
    /// The interface's table of functions.  A driver may put another one
    /// here; OpenVRX never looks at it again.
    vtable: AtomicPtr<c_void>,
    /// The driver's number.
    number: usize,
    shared: Weak<Shared>,
}

/// How an interface's table is described here: its name, where it is, and
/// how many functions it has.
#[derive(Clone, Copy)]
struct Table {
    name: &'static CStr,
    vtable: *const c_void,
    /// Only for checks: whether a driver left something in the table.
    #[cfg_attr(not(windows), allow(dead_code))]
    functions: usize,
}

// SAFETY: it only describes constants.
unsafe impl Sync for Table {}

impl Table {
    const fn new<V>(name: &'static CStr, vtable: &'static V) -> Self {
        Self { name, vtable: std::ptr::from_ref(vtable).cast(), functions: size_of::<V>() / size_of::<usize>() }
    }
}

/// Every interface a driver can ask for by name.
static TABLES: [Table; 19] = [
    Table::new(c"IVRServerDriverHost_006", &server_host::TABLE_006),
    Table::new(c"IVRServerDriverHost_005", &server_host::TABLE_005),
    Table::new(c"IVRProperties_001", &properties::TABLE),
    Table::new(c"IVRSettings_003", &settings::TABLE_003),
    Table::new(c"IVRSettings_002", &settings::TABLE_002),
    Table::new(c"IVRDriverInput_005", &input::TABLE_005),
    Table::new(c"IVRDriverInput_004", &input::TABLE_004),
    Table::new(c"IVRDriverInput_003", &input::TABLE_003),
    Table::new(c"IVRDriverLog_001", &log::TABLE),
    Table::new(c"IVRDriverManager_001", &manager::TABLE),
    Table::new(c"IVRResources_001", &resources::TABLE),
    Table::new(c"IVRPaths_002", &paths::TABLE_002),
    Table::new(c"IVRPaths_001", &paths::TABLE_001),
    Table::new(c"IVRBlockQueue_005", &block_queue::TABLE),
    Table::new(c"IVRRenderModels_006", &render_models::TABLE),
    Table::new(c"IVRServerInternal_XXX", &internal::TABLE),
    Table::new(c"IVRMailbox_002", &mailbox::TABLE),
    Table::new(c"IVRApplications_008", &applications::TABLE),
    // Not to be had by name; a driver gets it handed.  It's last.
    Table::new(c"", &context::TABLE),
];

/// Everything one driver gets.
pub(crate) struct HostObjects([HostObject; TABLES.len()]);

impl HostObjects {
    /// Make the objects for a driver.  They stay forever: a driver keeps the
    /// pointers as long as it likes.
    pub fn leak(shared: &Arc<Shared>, number: usize) -> &'static Self {
        Box::leak(Box::new(Self(TABLES.each_ref().map(|table| HostObject {
            vtable: AtomicPtr::new(table.vtable.cast_mut()),
            number,
            shared: Arc::downgrade(shared),
        }))))
    }

    /// The object that `IServerTrackedDeviceProvider::Init` gets.
    pub fn context(&self) -> *mut c_void {
        std::ptr::from_ref(&self.0[TABLES.len() - 1]).cast_mut().cast()
    }

    /// The interface with this name.
    fn find(&self, name: &CStr) -> Option<*mut c_void> {
        let index = TABLES.iter().position(|table| !table.name.is_empty() && table.name == name)?;
        Some(std::ptr::from_ref(&self.0[index]).cast_mut().cast())
    }
}

/// Who calls a function of the host.
pub(crate) struct Call<'a> {
    pub shared: &'a Arc<Shared>,
    pub driver: &'a Driver,
    /// The function's name, for messages.
    pub function: &'static str,
}

impl Call<'_> {
    /// Log once that the driver did something wrong here.
    pub fn complain(&self, problem: impl FnOnce() -> String) {
        self.driver.complain(self.function, problem);
    }
}

/// Run the body of a function a driver called.
///
/// `refusal` is the answer when there is nobody to ask any more, or when
/// something goes wrong here.  `function` also keeps the functions apart:
/// compiler and linker make one out of two that are the same byte for byte,
/// and a driver that replaces one would then replace the other as well.
///
/// # Safety
/// `this` must be null or a pointer a driver got from [`HostObjects`].
unsafe fn serve<R: Clone>(this: This, function: &'static str, refusal: R, body: impl FnOnce(&Call) -> R) -> R {
    let function = black_box(function);
    if this.is_null() {
        return refusal;
    }
    // SAFETY: by the contract above it points to one of our objects, which
    // are never freed.
    let object = &*this.cast::<HostObject>();
    let Some(shared) = object.shared.upgrade() else {
        return refusal;
    };
    let Some(driver) = shared.drivers.get(object.number) else {
        return refusal;
    };
    let call = Call { shared: &shared, driver, function };
    catch_unwind(AssertUnwindSafe(|| body(&call))).unwrap_or_else(|_| {
        tracing::error!(driver = driver.name(), function, "OpenVRX made a mistake while it served a driver; please report this");
        refusal
    })
}

/// A text from a driver.  `None` for null.  What isn't UTF-8 is replaced.
///
/// # Safety
/// The pointer must be null or point to a text with a terminating zero that
/// stays as it is for `'a`.
unsafe fn text<'a>(pointer: *const c_char) -> Option<Cow<'a, str>> {
    (!pointer.is_null()).then(|| CStr::from_ptr(pointer).to_string_lossy())
}

/// Give a text to a driver.  It's written only if all of it fits, and the
/// buffer is empty otherwise.  Returns the room it takes with its zero.
///
/// # Safety
/// The buffer must be null or have room for `size` bytes.
unsafe fn give_text(text: &str, buffer: *mut c_char, size: u32) -> u32 {
    let needed = u32::try_from(text.len() + 1).unwrap_or(u32::MAX);
    if !buffer.is_null() && size > 0 {
        if needed <= size {
            std::ptr::copy_nonoverlapping(text.as_ptr().cast(), buffer, text.len());
            *buffer.add(text.len()) = 0;
        } else {
            *buffer = 0;
        }
    }
    needed
}

/// Write a value where a driver wants it, if it wants it.
///
/// # Safety
/// The pointer must be null or lead to a place for the value.
unsafe fn give<T>(place: *mut T, value: T) {
    if !place.is_null() {
        place.write(value);
    }
}

/// The host's functions that lead into a library, by interface and place.
///
/// Some drivers replace functions of the host, to see or change what other
/// drivers do.  One that forgets to put them back before its library is
/// unloaded would take all others down.  On Linux none is unloaded, so there
/// only the tests ask.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn functions_led_into(library: &Range<usize>) -> Vec<String> {
    let mut found = Vec::new();
    for table in &TABLES {
        for slot in 0..table.functions {
            // SAFETY: the table is a constant of this program with that many
            // addresses in it.  Volatile, because the compiler knows what it
            // put there and wouldn't look.
            let address = unsafe { table.vtable.cast::<usize>().add(slot).read_volatile() };
            // SAFETY: it's the address of a function that drivers call.
            if library.contains(&address) || library.contains(&unsafe { end_of_jumps(address) }) {
                found.push(format!("{} function {slot}", table.name.to_string_lossy()));
            }
        }
    }
    found
}

/// Where a function that begins with jumps leads in the end.  That's how a
/// function is replaced in place: a jump is written over its beginning, which
/// often leads to a second one that reaches further.
///
/// # Safety
/// There must be code at `address`.
#[cfg_attr(not(windows), allow(dead_code))]
unsafe fn end_of_jumps(mut address: usize) -> usize {
    // Nobody stacks more, and a circle has to end somewhere.
    for _ in 0..16 {
        let code = address as *const u8;
        let byte = |offset: usize| code.add(offset).read_volatile();
        let relative = |offset: usize| code.add(offset).cast::<i32>().read_unaligned() as isize;
        address = match byte(0) {
            // jmp to an address next to here
            0xE9 => address.wrapping_add_signed(relative(1) + 5),
            // jmp to the address that is stored next to here
            0xFF if byte(1) == 0x25 => (address.wrapping_add_signed(relative(2) + 6) as *const usize).read_unaligned(),
            // mov rax, address; jmp rax
            0x48 if byte(1) == 0xB8 && byte(10) == 0xFF && byte(11) == 0xE0 => code.add(2).cast::<usize>().read_unaligned(),
            _ => break,
        };
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn no_two_functions_are_the_same() {
        let mut names: HashMap<usize, Vec<String>> = HashMap::new();
        for table in &TABLES {
            for slot in 0..table.functions {
                // SAFETY: the table has that many addresses in it.
                let address = unsafe { table.vtable.cast::<usize>().add(slot).read_volatile() };
                names.entry(address).or_default().push(format!("{:?} {slot}", table.name));
            }
        }
        assert!(names.len() > 150, "{}", names.len());
        let shared: Vec<_> = names.values().filter(|names| names.len() > 1).collect();
        assert!(shared.is_empty(), "a driver that replaces one of these replaces the others too: {shared:?}");
    }

    #[test]
    fn the_tables_are_found_by_their_exact_names() {
        let names: Vec<&CStr> = TABLES.iter().map(|table| table.name).collect();
        for name in &names {
            assert_eq!(names.iter().filter(|other| *other == name).count(), 1);
        }
    }

    #[test]
    fn replaced_functions_are_found_by_where_they_lead() {
        // A function that jumps to a place that jumps to an address far away.
        let mut code = [0x90u8; 64];
        let start = code.as_ptr() as usize;
        code[0] = 0xE9;
        code[1..5].copy_from_slice(&27i32.to_le_bytes());
        code[32..38].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        code[38..46].copy_from_slice(&(start + 50).to_le_bytes());
        // SAFETY: every jump stays in the array.
        assert_eq!(unsafe { end_of_jumps(start) }, start + 50);
        code[50..52].copy_from_slice(&[0x48, 0xB8]);
        code[52..60].copy_from_slice(&(start + 63).to_le_bytes());
        code[60..62].copy_from_slice(&[0xFF, 0xE0]);
        // SAFETY: as above.
        assert_eq!(unsafe { end_of_jumps(start) }, start + 63);

        assert!(functions_led_into(&(0..0x1000)).is_empty());
        let one = TABLES[2].vtable as usize;
        // SAFETY: there is an address there.
        let first = unsafe { (one as *const usize).read_volatile() };
        assert_eq!(functions_led_into(&(first..first + 1)), ["IVRProperties_001 function 0"]);
    }

    #[test]
    fn texts_are_given_completely_or_not_at_all() {
        let mut buffer = [1 as c_char; 8];
        // SAFETY: the sizes are those of the buffer or less.
        unsafe {
            assert_eq!(give_text("lighthouse", buffer.as_mut_ptr(), 8), 11);
            assert_eq!(buffer[0], 0);
            assert_eq!(give_text("null", buffer.as_mut_ptr(), 5), 5);
            assert_eq!(text(buffer.as_ptr()).unwrap(), "null");
            assert_eq!(buffer[5], 1);
            assert_eq!(give_text("null", std::ptr::null_mut(), 0), 5);
            assert!(text(std::ptr::null()).is_none());
        }
    }
}
