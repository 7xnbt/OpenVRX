//! The graphics cards of this PC.

use std::ffi::CStr;

use ash::{ext, vk};

use crate::error::{Error, Result, Tried};
use crate::instance::Instance;

/// The lowest version everything here is written for.
pub const LOWEST_VERSION: u32 = vk::API_VERSION_1_1;

/// What a card is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One with memory of its own.
    Discrete,
    /// Part of the processor.
    Integrated,
    /// That of a virtual machine.
    Virtual,
    /// None: the processor draws.
    Software,
    /// Nobody knows.
    Other,
}

/// A device file, as its two numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFile {
    /// Which driver of the kernel.
    pub major: i64,
    /// Which of its devices.
    pub minor: i64,
}

/// A graphics card with one of its drivers.
#[derive(Debug, Clone)]
pub struct Card {
    /// Number by which every program finds the same card, made from its UUID.
    /// It takes the place of the LUID on Windows, and is never 0.
    pub number: u64,
    /// Its name.
    pub name: String,
    /// PCI number of its maker.
    pub vendor: u32,
    /// What it is.
    pub kind: Kind,
    /// Bytes of its own memory; for integrated graphics what they may take of
    /// the PC's.
    pub memory: u64,
    /// Name and version of the driver.
    pub driver: String,
    /// Two programs can share textures only if they have the same one.
    pub driver_id: [u8; vk::UUID_SIZE],
    /// The highest version of Vulkan it has.
    pub version: u32,
    /// `/dev/dri/card*`, where the card's displays are.  `None` when the driver
    /// doesn't say, or there is none.
    pub display_file: Option<DeviceFile>,
    /// `/dev/dri/renderD*`.
    pub render_file: Option<DeviceFile>,
    /// The device.
    pub raw: vk::PhysicalDevice,
}

/// Which card to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardChoice {
    /// The one the system puts first.
    First,
    /// A graphics card rather than the processor's graphics, and of two the one
    /// with more memory.
    Fastest,
    /// The one with this [`Card::number`].
    Number(u64),
    /// The one whose displays are behind this file: a headset's display can only
    /// show pictures of the card it is plugged into.
    WithDisplays(DeviceFile),
    /// The software renderer, for tests.
    Software,
}

/// One number of a UUID.  Folding the halves onto each other would do for random
/// ones, but some drivers write the place of the card into it.
pub fn number_of(uuid: &[u8; vk::UUID_SIZE]) -> u64 {
    let number = uuid.iter().fold(0xCBF2_9CE4_8422_2325u64, |number, byte| (number ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3));
    // 0 stands for no card.
    number.max(1)
}

fn text(name: &[std::ffi::c_char]) -> String {
    // SAFETY: `c_char` and `u8` have the same size, and the slice's length is
    // kept.
    let bytes = unsafe { std::slice::from_raw_parts(name.as_ptr().cast::<u8>(), name.len()) };
    CStr::from_bytes_until_nul(bytes).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Card {
    /// Its version as the user knows it.
    pub fn version_text(&self) -> String {
        format!("{}.{}", vk::api_version_major(self.version), vk::api_version_minor(self.version))
    }

    fn look_at(instance: &Instance, raw: vk::PhysicalDevice) -> Result<Self> {
        // SAFETY: `raw` is one of the instance's devices; Vulkan fills in
        // structures that outlive the calls.
        unsafe {
            let version = instance.raw().get_physical_device_properties(raw).api_version;
            let extensions = instance.raw().enumerate_device_extension_properties(raw).tried("asking a graphics card what it can do")?;
            let has = |name: &CStr| extensions.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
            let mut id = vk::PhysicalDeviceIDProperties::default();
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            let mut files = vk::PhysicalDeviceDrmPropertiesEXT::default();
            // An instance or a card of version 1.0 doesn't have the call.
            let (properties, named, filed) = if version >= LOWEST_VERSION && instance.version() >= LOWEST_VERSION {
                let named = version >= vk::API_VERSION_1_2 || has(ash::khr::driver_properties::NAME);
                let filed = has(ext::physical_device_drm::NAME);
                let mut all = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
                if named {
                    all = all.push_next(&mut driver);
                }
                if filed {
                    all = all.push_next(&mut files);
                }
                instance.raw().get_physical_device_properties2(raw, &mut all);
                (all.properties, named, filed)
            } else {
                (instance.raw().get_physical_device_properties(raw), false, false)
            };
            let heaps = instance.raw().get_physical_device_memory_properties(raw);
            let own = |heap: &&vk::MemoryHeap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL);
            let driver = if named {
                format!("{} {}", text(&driver.driver_name), text(&driver.driver_info)).trim().to_owned()
            } else {
                format!("{:#x}", properties.driver_version)
            };
            let file = |there: vk::Bool32, major, minor| (filed && there == vk::TRUE).then_some(DeviceFile { major, minor });
            Ok(Self {
                number: number_of(&id.device_uuid),
                name: text(&properties.device_name),
                vendor: properties.vendor_id,
                kind: match properties.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => Kind::Discrete,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => Kind::Integrated,
                    vk::PhysicalDeviceType::VIRTUAL_GPU => Kind::Virtual,
                    vk::PhysicalDeviceType::CPU => Kind::Software,
                    _ => Kind::Other,
                },
                memory: heaps.memory_heaps_as_slice().iter().filter(own).map(|heap| heap.size).sum(),
                driver,
                driver_id: id.driver_uuid,
                version,
                display_file: file(files.has_primary, files.primary_major, files.primary_minor),
                render_file: file(files.has_render, files.render_major, files.render_minor),
                raw,
            })
        }
    }
}

/// Which of the cards is meant.
fn choose(cards: &[Card], choice: CardChoice) -> Option<&Card> {
    // More than one driver can list the same card, and every program has to
    // take the same one of them: the first.
    let mut cards = cards.iter().filter(|card| card.version >= LOWEST_VERSION);
    let rank = |card: &Card| match card.kind {
        Kind::Discrete => 3,
        Kind::Integrated => 2,
        Kind::Virtual => 1,
        Kind::Other | Kind::Software => 0,
    };
    match choice {
        CardChoice::First => cards.find(|card| card.kind != Kind::Software),
        CardChoice::Fastest => {
            cards.filter(|card| card.kind != Kind::Software).reduce(|a, b| if (rank(b), b.memory) > (rank(a), a.memory) { b } else { a })
        }
        CardChoice::Number(number) => cards.find(|card| card.number == number),
        CardChoice::WithDisplays(file) => cards.find(|card| card.display_file == Some(file)),
        CardChoice::Software => cards.find(|card| card.kind == Kind::Software),
    }
}

impl Instance {
    /// The graphics cards of this PC, the software renderer included.
    pub fn cards(&self) -> Result<Vec<Card>> {
        // SAFETY: the instance is alive.
        let found = unsafe { self.raw().enumerate_physical_devices() }.tried("listing the graphics cards")?;
        found.into_iter().map(|raw| Card::look_at(self, raw)).collect()
    }

    /// The card that is meant.
    pub fn card(&self, choice: CardChoice) -> Result<Card> {
        let cards = self.cards()?;
        choose(&cards, choice).cloned().ok_or_else(|| {
            let known: Vec<_> = cards.iter().map(|card| format!("{} with Vulkan {}", card.name, card.version_text())).collect();
            let what = match choice {
                CardChoice::First | CardChoice::Fastest => "a graphics card".to_owned(),
                CardChoice::Number(number) => format!("the graphics card {number:#018x}"),
                CardChoice::WithDisplays(file) => format!("a graphics card whose displays are at {}:{}", file.major, file.minor),
                CardChoice::Software => "the software renderer".to_owned(),
            };
            Error::refused(format!(
                "Vulkan 1.1 doesn't find {what}. It is there with a driver such as Mesa's or NVIDIA's. Found: {}",
                if known.is_empty() { "nothing".to_owned() } else { known.join(", ") }
            ))
        })
    }

    /// The card behind a device that belongs to the program.
    ///
    /// # Safety
    /// `raw` belongs to this instance.
    pub unsafe fn card_of(&self, raw: vk::PhysicalDevice) -> Result<Card> {
        Card::look_at(self, raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;

    fn card(raw: u64, kind: Kind, gigabytes: u64) -> Card {
        Card {
            number: raw * 100,
            name: format!("Card {raw}"),
            vendor: 0,
            kind,
            memory: gigabytes << 30,
            driver: String::new(),
            driver_id: [0; 16],
            version: vk::API_VERSION_1_3,
            display_file: Some(DeviceFile { major: 226, minor: raw as i64 }),
            render_file: None,
            raw: vk::PhysicalDevice::from_raw(raw),
        }
    }

    #[test]
    fn the_right_card_is_chosen() {
        let mut cards =
            vec![card(1, Kind::Software, 64), card(2, Kind::Integrated, 32), card(3, Kind::Discrete, 8), card(4, Kind::Discrete, 12), card(5, Kind::Discrete, 12)];
        let chosen = |cards: &[Card], choice| choose(cards, choice).map(|card| card.raw.as_raw());
        assert_eq!(chosen(&cards, CardChoice::First), Some(2));
        assert_eq!(chosen(&cards, CardChoice::Fastest), Some(4), "the first of two equals");
        assert_eq!(chosen(&cards, CardChoice::Number(300)), Some(3));
        assert_eq!(chosen(&cards, CardChoice::Number(1)), None);
        assert_eq!(chosen(&cards, CardChoice::WithDisplays(DeviceFile { major: 226, minor: 2 })), Some(2));
        assert_eq!(chosen(&cards, CardChoice::Software), Some(1));
        // One that is too old isn't there.
        cards[3].version = vk::API_VERSION_1_0;
        assert_eq!(chosen(&cards, CardChoice::Fastest), Some(5));
        // Nobody gets the processor for a card.
        assert_eq!(chosen(&cards[..1], CardChoice::First), None);
        assert_eq!(chosen(&cards[..1], CardChoice::Fastest), None);
    }

    #[test]
    fn cards_beside_each_other_have_different_numbers() {
        // Domain, bus, device and function of the PCI bus, as Mesa has it.
        let place = |bus: u8, function: u8| {
            let mut uuid = [0; 16];
            (uuid[4], uuid[12]) = (bus, function);
            number_of(&uuid)
        };
        let mut numbers: Vec<_> = (0..16).flat_map(|bus| (0..8).map(move |function| place(bus, function))).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), 128);
        assert!(!numbers.contains(&0));
        assert_eq!(place(1, 0), 0x92DC_9C19_0631_2BB4, "programs of another version have to agree");
    }
}
