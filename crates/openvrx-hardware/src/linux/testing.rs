//! Made-up trees like the kernel's `/sys`, with the links in them that count.

use std::fs;
use std::io;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::Tree;

/// The USB controller of the made-up PC. Bus 1 is for USB 2, bus 2 for USB 3.
const CONTROLLER: &str = "sys/devices/pci0000:00/0000:00:14.0";

pub(crate) struct FakeSys {
    folder: PathBuf,
    inputs: u32,
}

/// Like the real check, but goes by what everybody may do, because the tests
/// can be run by the administrator, who may do everything.
fn open_to_everybody(file: &Path) -> io::Result<()> {
    let mode = fs::metadata(file)?.permissions().mode();
    (mode & 0o006 == 0o006).then_some(()).ok_or_else(|| io::ErrorKind::PermissionDenied.into())
}

impl FakeSys {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let sys = Self { folder: std::env::temp_dir().join(format!("openvrx-hardware-sys-{}-{number}", std::process::id())), inputs: 0 };
        for folder in ["sys/class/drm", "sys/bus/usb/devices", "sys/bus/hid/devices", "dev/dri"] {
            fs::create_dir_all(sys.folder.join(folder)).unwrap();
        }
        for (bus, version) in [(1, " 2.00"), (2, " 3.10")] {
            let hub = format!("{CONTROLLER}/usb{bus}");
            sys.write(&hub, &[("idVendor", "1d6b"), ("idProduct", "0002"), ("bDeviceClass", "09"), ("version", version)]);
            sys.link(&format!("sys/bus/usb/devices/usb{bus}"), &hub);
        }
        sys
    }

    pub fn tree(&self) -> Tree {
        Tree { sys: self.folder.join("sys"), dev: self.folder.join("dev"), access: open_to_everybody }
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.folder.join(path)
    }

    /// Write some of the kernel's files, each with the end of a line.
    pub fn write(&self, folder: &str, files: &[(&str, &str)]) {
        fs::create_dir_all(self.path(folder)).unwrap();
        for (name, content) in files {
            fs::write(self.path(folder).join(name), format!("{content}\n")).unwrap();
        }
    }

    fn link(&self, link: &str, target: &str) {
        fs::create_dir_all(self.path(link).parent().unwrap()).unwrap();
        symlink(self.path(target), self.path(link)).unwrap();
    }

    /// The real folder of a USB device: `1-6.1` is in `1-6`, in `usb1`.
    pub fn usb_folder(name: &str) -> String {
        let (bus, ports) = name.split_once('-').unwrap();
        let mut folder = format!("{CONTROLLER}/usb{bus}");
        let mut device = format!("{bus}-");
        for (i, port) in ports.split('.').enumerate() {
            device += &if i == 0 { port.to_owned() } else { format!(".{port}") };
            folder += &format!("/{device}");
        }
        folder
    }

    /// Plug in a USB device. An empty serial number is none.
    pub fn usb(&mut self, name: &str, id: (u16, u16), serial: &str, product: &str) {
        self.inputs += 1;
        let folder = Self::usb_folder(name);
        let (vid, pid, number) = (format!("{:04x}", id.0), format!("{:04x}", id.1), self.inputs.to_string());
        self.write(&folder, &[("idVendor", &vid), ("idProduct", &pid), ("bDeviceClass", "00"), ("product", product), ("devnum", &number)]);
        self.write(&folder, &[("authorized", "1"), ("removable", "unknown"), ("version", " 2.00")]);
        if !serial.is_empty() {
            self.write(&folder, &[("serial", serial)]);
        }
        self.link(&format!("sys/bus/usb/devices/{name}"), &folder);
    }

    pub fn hub(&mut self, name: &str, id: (u16, u16)) {
        self.usb(name, id, "", "USB2.0 HUB");
        self.write(&Self::usb_folder(name), &[("bDeviceClass", "09")]);
    }

    /// Say that two hubs are in ports of the PC that are one socket.
    pub fn peers(&self, one: &str, other: &str) {
        for (hub, peer) in [(one, other), (other, one)] {
            let port = |name: &str| format!("{CONTROLLER}/port-of-{name}");
            self.link(&format!("{}/port", Self::usb_folder(hub)), &port(hub));
            self.link(&format!("{}/peer", port(hub)), &port(peer));
            self.link(&format!("{}/device", port(hub)), &Self::usb_folder(hub));
        }
    }

    pub fn unplug(&self, name: &str) {
        fs::remove_file(self.path(&format!("sys/bus/usb/devices/{name}"))).unwrap();
        fs::remove_dir_all(self.path(&Self::usb_folder(name))).unwrap();
    }

    /// Make a function of a USB device an input device. Returns its node,
    /// which everybody may use.
    pub fn input(&mut self, name: &str, function: u8, id: (u16, u16)) -> PathBuf {
        self.inputs += 1;
        let number = self.inputs;
        let input = format!("{}/{name}:1.{function}/0003:{:04X}:{:04X}.{number:04X}", Self::usb_folder(name), id.0, id.1);
        self.node(&input, number)
    }

    /// Connect an input device by Bluetooth.
    pub fn bluetooth(&mut self, id: (u16, u16), name: &str, address: &str) -> PathBuf {
        self.inputs += 1;
        let number = self.inputs;
        let kernels = format!("0005:{:04X}:{:04X}.{number:04X}", id.0, id.1);
        let folder = format!("sys/devices/virtual/misc/uhid/{kernels}");
        let told = format!("DRIVER=hid-generic\nHID_ID=0005:{:08X}:{:08X}\nHID_NAME={name}\nHID_PHYS=00:00:00:00:00:01\nHID_UNIQ={address}", id.0, id.1);
        self.write(&folder, &[("uevent", &told)]);
        self.link(&format!("sys/bus/hid/devices/{kernels}"), &folder);
        self.node(&folder, number)
    }

    fn node(&self, input: &str, number: u32) -> PathBuf {
        fs::create_dir_all(self.path(input).join(format!("hidraw/hidraw{number}"))).unwrap();
        let node = self.path("dev").join(format!("hidraw{number}"));
        fs::write(&node, "").unwrap();
        self.allow(&node, true);
        node
    }

    pub fn allow(&self, node: &Path, everybody: bool) {
        fs::set_permissions(node, fs::Permissions::from_mode(if everybody { 0o666 } else { 0o600 })).unwrap();
    }

    /// Put in a graphics card, `card1` at `0000:01:00.0`.
    pub fn card(&self, name: &str, place: &str, driver: &str) {
        let number: u32 = name.trim_start_matches("card").parse().unwrap();
        let device = format!("sys/devices/pci0000:00/{place}");
        let (card, render) = (format!("{device}/drm/{name}"), format!("{device}/drm/renderD{}", 128 + number));
        self.write(&card, &[("dev", &format!("226:{number}"))]);
        self.write(&render, &[("dev", &format!("226:{}", 128 + number))]);
        self.link(&format!("{card}/device"), &device);
        self.link(&format!("sys/class/drm/{name}"), &card);
        self.link(&format!("sys/class/drm/renderD{}", 128 + number), &render);
        let folder = format!("sys/bus/pci/drivers/{driver}");
        self.link(&format!("{folder}/{place}"), &device);
        self.link(&format!("{device}/driver"), &folder);
    }

    /// Give a card a connector, `card1-DP-1`, with a display or without.
    pub fn connector(&self, name: &str, id: Option<u32>, edid: Option<&[u8]>, in_use: bool) {
        let folder = format!("sys/devices/connectors/{name}");
        let status = if edid.is_some() { "connected" } else { "disconnected" };
        self.write(&folder, &[("status", status), ("enabled", if in_use { "enabled" } else { "disabled" })]);
        fs::write(self.path(&folder).join("edid"), edid.unwrap_or_default()).unwrap();
        if let Some(id) = id {
            self.write(&folder, &[("connector_id", &id.to_string())]);
        }
        let link = format!("sys/class/drm/{name}");
        if !self.path(&link).exists() {
            self.link(&link, &folder);
        }
    }

    /// An HTC Vive with its link box, at the PC's port 6. Returns the node of
    /// the part that its driver needs.
    pub fn vive(&mut self) -> PathBuf {
        self.hub("1-6", (0x0bb4, 0x2210));
        self.hub("1-6.1", (0x0bb4, 0x2134));
        self.usb("1-6.1.1", (0x28de, 0x2000), "LHR-00000001", "Lighthouse FPGA RX");
        self.usb("1-6.1.2", (0x0bb4, 0x2c87), "", "HTC Vive");
        self.usb("1-6.1.5", (0x0bb4, 0x2c87), "B00000001", "HTC Vive");
        self.usb("1-6.1.6", (0x28de, 0x2101), "A00000001", "Watchman Dongle");
        self.usb("1-6.1.7", (0x28de, 0x2101), "C00000001", "Watchman Dongle");
        self.usb("1-6.2", (0x0bb4, 0x0306), "D00000001", "BCM2045A0");
        self.input("1-6.1.5", 0, (0x0bb4, 0x2c87));
        self.input("1-6.1.1", 0, (0x28de, 0x2000))
    }
}

impl Drop for FakeSys {
    fn drop(&mut self) {
        // Only links and small files of the test. What is left over in the
        // folder for temporary files harms nobody.
        let _ = fs::remove_dir_all(&self.folder);
    }
}
