//! Against a BlueZ of the test on a bus of its own. It answers as the
//! documents of BlueZ say (`org.bluez.Adapter`, `.Device`,
//! `.GattCharacteristic`); a real one has never been asked.

use std::io::BufRead;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, MutexGuard};

use zbus::blocking::connection::Builder;

use super::*;
use crate::protocol;

const SETTINGS_OF_BUS: &str = r#"<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><policy context="default">
    <allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy></busconfig>"#;

const HCI: &str = "/org/bluez/hci0";
const STATION: &str = "/org/bluez/hci0/dev_AA_BB_CC_00_00_01";
const POWER: &str = "/org/bluez/hci0/dev_AA_BB_CC_00_00_01/service0020/char0021";
const ADDRESS: u64 = 0xaabb_cc00_0001;
const SHORT: Duration = Duration::from_millis(400);

/// What the made-up Bluetooth is like, and what was done to it.
#[derive(Default)]
struct World {
    objects: Objects,
    /// Turns up while somebody listens.
    in_reach: Vec<(String, HashMap<String, Properties>)>,
    done: Vec<String>,
    /// How many connections break off.
    refusals: usize,
    /// The base station connects, but never says what it has.
    silent: bool,
    /// What is read.
    value: Vec<u8>,
}

impl World {
    fn set(&mut self, path: &str, interface: &str, name: &str, value: Value<'_>) {
        let object = self.objects.entry(path.to_owned().try_into().unwrap()).or_default();
        object.entry(interface.into()).or_default().insert(name.into(), value.try_to_owned().unwrap());
    }
}

type Shared = Arc<Mutex<World>>;

struct Manager(Shared);
struct Adapter(Shared);
struct Device(Shared);
struct Characteristic(Shared);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    NotReady(String),
}

#[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Manager {
    fn get_managed_objects(&self) -> Objects {
        let copy = |it: &Properties| it.iter().map(|(name, value)| (name.clone(), value.try_clone().unwrap())).collect();
        let world = self.0.lock().unwrap();
        world.objects.iter().map(|(path, it)| (path.clone(), it.iter().map(|(name, it)| (name.clone(), copy(it))).collect())).collect()
    }
}

#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    fn set_discovery_filter(&self, filter: HashMap<String, OwnedValue>) {
        let transport = string(&filter, "Transport").unwrap_or_default().to_owned();
        self.0.lock().unwrap().done.push(format!("filter {transport}"));
    }

    fn start_discovery(&self) -> Result<(), Refusal> {
        let mut world = self.0.lock().unwrap();
        world.done.push("listen".into());
        if !flag(&world.objects[&OwnedObjectPath::try_from(HCI).unwrap()][ADAPTER], "Powered") {
            return Err(Refusal::NotReady("Resource Not Ready".into()));
        }
        for (path, it) in std::mem::take(&mut world.in_reach) {
            world.objects.insert(path.try_into().unwrap(), it);
        }
        Ok(())
    }

    fn stop_discovery(&self) {
        self.0.lock().unwrap().done.push("stop listening".into());
    }
}

#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    fn connect(&self) -> Result<(), Refusal> {
        let mut world = self.0.lock().unwrap();
        world.done.push("connect".into());
        if world.refusals > 0 {
            world.refusals -= 1;
            return Err(Refusal::Failed("le-connection-abort-by-local".into()));
        }
        let silent = world.silent;
        world.set(STATION, DEVICE, "Connected", true.into());
        world.set(STATION, DEVICE, "ServicesResolved", (!silent).into());
        if silent {
            // And it hangs up.
            world.set(STATION, DEVICE, "Connected", false.into());
        }
        Ok(())
    }

    fn disconnect(&self) {
        self.0.lock().unwrap().done.push("disconnect".into());
    }
}

#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl Characteristic {
    fn read_value(&self, _options: HashMap<String, OwnedValue>) -> Vec<u8> {
        let mut world = self.0.lock().unwrap();
        world.done.push("read".into());
        world.value.clone()
    }

    fn write_value(&self, value: Vec<u8>, options: HashMap<String, OwnedValue>) -> Result<(), Refusal> {
        let kind = string(&options, "type").unwrap_or("nothing").to_owned();
        self.0.lock().unwrap().done.push(format!("{kind} {value:02x?}"));
        if value == [0xad] {
            return Err(Refusal::Failed("Write not permitted".into()));
        }
        Ok(())
    }
}

/// A bus with a BlueZ on it.
struct Pc {
    daemon: Child,
    world: Shared,
    bluez: Bluez,
    _service: Connection,
}

impl Drop for Pc {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

impl Pc {
    /// `None` where there is no bus to be had.
    fn new(test: &str) -> Option<Pc> {
        Self::with_name(test, BLUEZ)
    }

    fn with_name(test: &str, name: &str) -> Option<Pc> {
        let settings = std::env::temp_dir().join(format!("openvrx-base-stations-{test}-{}.conf", std::process::id()));
        std::fs::write(&settings, SETTINGS_OF_BUS).unwrap();
        let mut command = Command::new("dbus-daemon");
        command.arg("--config-file").arg(&settings).args(["--nofork", "--print-address"]).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut daemon = command.spawn().inspect_err(|e| eprintln!("skipped: no dbus-daemon here: {e}")).ok()?;
        let mut address = String::new();
        std::io::BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        std::fs::remove_file(&settings).unwrap();

        let world = Shared::default();
        let builder = Builder::address(address.trim()).unwrap().name(name).unwrap();
        let builder = builder.serve_at("/", Manager(world.clone())).unwrap().serve_at(HCI, Adapter(world.clone())).unwrap();
        let builder = builder.serve_at(STATION, Device(world.clone())).unwrap().serve_at(POWER, Characteristic(world.clone())).unwrap();
        let service = builder.build().unwrap();
        world.lock().unwrap().set(HCI, ADAPTER, "Powered", true.into());
        let bus = Builder::address(address.trim()).unwrap().build().unwrap();
        Some(Pc { daemon, world, bluez: Bluez { bus }, _service: service })
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Put a base station 2.0 in reach. BlueZ knows it already, or only finds
    /// it by listening.
    fn station(&self, known: bool, flags: &[&str]) {
        let mut world = self.world();
        world.set(STATION, DEVICE, "Name", "LHB-00000001".into());
        world.set(STATION, DEVICE, "Address", "AA:BB:CC:00:00:01".into());
        world.set(STATION, DEVICE, "RSSI", (-60i16).into());
        world.set(POWER, CHARACTERISTIC, "UUID", uuid(protocol::V2_MODE).into());
        world.set(POWER, CHARACTERISTIC, "Flags", flags.to_vec().into());
        if !known {
            world.in_reach = [STATION, POWER].map(|path| (path.to_owned(), world.objects.remove(&OwnedObjectPath::try_from(path).unwrap()).unwrap())).into();
        }
    }

    fn done(&self) -> Vec<String> {
        std::mem::take(&mut self.world().done)
    }
}

#[test]
fn addresses_and_numbers_are_written_as_bluez_does() {
    assert_eq!(address("AA:BB:CC:00:00:01"), Some(ADDRESS));
    for odd in ["", "AA:BB:CC:00:00", "AA:BB:CC:00:00:01:02", "AABB:CC:00:00:01:", "GG:BB:CC:00:00:01"] {
        assert_eq!(address(odd), None, "{odd}");
    }
    assert_eq!(uuid(0x0000_1525_1212_efde_1523_785f_eabc_d124), "00001525-1212-efde-1523-785feabcd124");
}

#[test]
fn whatever_keeps_bluetooth_from_working_is_told() {
    let Some(pc) = Pc::new("problems") else { return };
    assert_eq!(pc.bluez.adapter().as_deref(), Ok(HCI));
    pc.world().set(HCI, ADAPTER, "Roles", vec!["peripheral"].into());
    assert!(pc.bluez.adapter().unwrap_err().contains("no Bluetooth LE"));
    pc.world().set(HCI, ADAPTER, "Roles", vec!["central", "peripheral"].into());
    pc.world().set(HCI, ADAPTER, "Powered", false.into());
    assert_eq!(pc.bluez.adapter().unwrap_err(), "Bluetooth is turned off");
    assert_eq!(pc.bluez.scan(SHORT, &|_| false).unwrap_err(), "Bluetooth is turned off");
    // Another adapter that is on does as well.
    pc.world().set("/org/bluez/hci1", ADAPTER, "Powered", true.into());
    assert_eq!(pc.bluez.adapter().as_deref(), Ok("/org/bluez/hci1"));
    pc.world().objects.clear();
    assert_eq!(pc.bluez.adapter().unwrap_err(), "this PC has no Bluetooth");
}

#[test]
fn a_pc_without_bluez_says_so() {
    let Some(pc) = Pc::with_name("without", "org.example.other") else { return };
    assert!(pc.bluez.adapter().unwrap_err().contains("BlueZ"));
}

#[test]
fn only_base_stations_that_are_heard_now_count() {
    let Some(pc) = Pc::new("scan") else { return };
    pc.station(false, &[]);
    for (number, name, heard) in [(2, "LHB-00000002", false), (3, "Headphones", true), (4, "HTC BS 000004", true)] {
        let path = format!("{HCI}/dev_AA_BB_CC_00_00_0{number}");
        let mut world = pc.world();
        world.set(&path, DEVICE, "Name", name.into());
        world.set(&path, DEVICE, "Address", format!("AA:BB:CC:00:00:0{number}").into());
        if heard {
            world.set(&path, DEVICE, "RSSI", (-70i16).into());
        }
    }
    let mut heard = pc.bluez.scan(SHORT, &|_| false).unwrap();
    heard.sort_by_key(|h| h.address);
    let names: Vec<(&str, u64)> = heard.iter().map(|h| (h.name.as_str(), h.address)).collect();
    assert_eq!(names, [("LHB-00000001", ADDRESS), ("HTC BS 000004", ADDRESS + 3)]);
    assert_eq!(pc.done(), ["filter le", "listen", "stop listening"]);

    let started = Instant::now();
    pc.bluez.scan(Duration::from_secs(60), &|heard| heard.len() == 2).unwrap();
    assert!(started.elapsed() < Duration::from_secs(30), "it ends as soon as that's enough");
}

#[test]
fn a_command_is_written_and_the_base_station_let_go() {
    let Some(pc) = Pc::new("write") else { return };
    pc.station(true, &["read", "write", "write-without-response"]);
    pc.bluez.write(ADDRESS, protocol::V2_MODE, &[vec![1], vec![2, 3]], SHORT).unwrap();
    assert_eq!(pc.done(), ["connect", "command [01]", "command [02, 03]", "disconnect"]);
    pc.world().set(STATION, DEVICE, "Connected", false.into());
    pc.world().set(POWER, CHARACTERISTIC, "Flags", vec!["write"].into());
    let error = pc.bluez.write(ADDRESS, protocol::V2_MODE, &[vec![0xad]], SHORT).unwrap_err();
    assert!(error.contains("Write not permitted"), "{error}");
    assert_eq!(pc.done(), ["connect", "request [ad]", "disconnect"], "let go after an error too");
}

#[test]
fn a_base_station_that_bluez_has_forgotten_is_listened_for() {
    let Some(pc) = Pc::new("forgotten") else { return };
    pc.station(false, &["read"]);
    pc.world().value = vec![7];
    pc.world().refusals = 1;
    assert_eq!(pc.bluez.read(ADDRESS, protocol::V2_MODE, SHORT).unwrap(), [7]);
    assert_eq!(pc.done(), ["filter le", "listen", "stop listening", "connect", "connect", "read", "disconnect"]);
    assert!(pc.bluez.read(ADDRESS + 1, protocol::V2_MODE, SHORT).unwrap_err().contains("isn't heard"));
}

#[test]
fn a_connection_of_somebody_else_stays() {
    let Some(pc) = Pc::new("shared") else { return };
    pc.station(true, &["read"]);
    pc.world().set(STATION, DEVICE, "Connected", true.into());
    pc.world().set(STATION, DEVICE, "ServicesResolved", true.into());
    pc.bluez.read(ADDRESS, protocol::V2_MODE, SHORT).unwrap();
    assert_eq!(pc.done(), ["read"]);
}

#[test]
fn what_goes_wrong_with_a_base_station_is_told() {
    let Some(pc) = Pc::new("wrong") else { return };
    pc.station(true, &["read"]);
    let error = pc.bluez.read(ADDRESS, protocol::V2_IDENTIFY, SHORT).unwrap_err();
    assert!(error.contains("older firmware"), "{error}");
    pc.world().set(STATION, DEVICE, "Connected", false.into());
    pc.world().refusals = 5;
    let error = pc.bluez.read(ADDRESS, protocol::V2_MODE, SHORT).unwrap_err();
    assert!(error.contains("le-connection-abort-by-local"), "{error}");
    pc.world().refusals = 0;
    pc.world().silent = true;
    let error = pc.bluez.read(ADDRESS, protocol::V2_MODE, SHORT).unwrap_err();
    assert!(error.contains("doesn't answer"), "{error}");
}
