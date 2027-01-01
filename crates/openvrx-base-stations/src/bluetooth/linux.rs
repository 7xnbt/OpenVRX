//! Bluetooth on Linux: BlueZ, the system's Bluetooth service, over D-Bus.
//!
//! BlueZ has an object for the PC's Bluetooth (an adapter) and one for every
//! device it has heard or is paired with. It forgets a device that isn't
//! paired soon after the last time it was heard, so writing to a base station
//! can begin with listening for it.
//!
//! No rights are needed beyond those of the user who sits at the PC.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::{Heard, LISTEN};
use crate::protocol::Model;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const CHARACTERISTIC: &str = "org.bluez.GattCharacteristic1";

/// How often BlueZ is asked for news.
const ROUND: Duration = Duration::from_millis(100);
/// How long a base station that is connected may take to say what it has.
const SERVICES: Duration = Duration::from_secs(10);
/// How often a connection is tried. The first one often breaks off.
const TRIES: usize = 2;

type Properties = HashMap<String, OwnedValue>;
/// BlueZ's objects by their paths: what each is, and its properties.
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

/// Why base stations can't be reached: no Bluetooth, or it is turned off.
/// `None` when they can.
pub fn problem() -> Option<String> {
    bus().and_then(|bus| Bluez { bus }.adapter()).err()
}

/// Listen for base stations for at most `longest`, or until `enough` says
/// that all that were looked for have been heard.
pub fn scan(longest: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
    Bluez { bus: bus()? }.scan(longest, enough)
}

/// Connect to the base station at `address` and write `frames` to its
/// `characteristic`, one after the other.
pub fn write(address: u64, characteristic: u128, frames: &[Vec<u8>]) -> Result<(), String> {
    Bluez { bus: bus()? }.write(address, characteristic, frames, LISTEN)
}

/// Connect to the base station at `address` and read its `characteristic`.
pub fn read(address: u64, characteristic: u128) -> Result<Vec<u8>, String> {
    Bluez { bus: bus()? }.read(address, characteristic, LISTEN)
}

/// The connection to the system's bus, which is kept: the settings ask often
/// whether there is Bluetooth.
fn bus() -> Result<Connection, String> {
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    let mut kept = BUS.lock().unwrap_or_else(PoisonError::into_inner);
    let works = |bus: &Connection| bus.call_method(Some("org.freedesktop.DBus"), "/", Some("org.freedesktop.DBus"), "GetId", &()).is_ok();
    if let Some(bus) = kept.as_ref().filter(|bus| works(bus)) {
        return Ok(bus.clone());
    }
    let bus = Connection::system().map_err(|e| format!("the system's message bus (D-Bus), which leads to Bluetooth, can't be reached: {e}"))?;
    Ok(kept.insert(bus).clone())
}

struct Bluez {
    bus: Connection,
}

/// Why a call to BlueZ didn't work.
fn told(error: &zbus::Error) -> String {
    let zbus::Error::MethodError(name, text, _) = error else { return error.to_string() };
    match (name.as_str(), text) {
        ("org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner" | "org.freedesktop.systemd1.NoSuchUnit", _) => {
            "Linux's Bluetooth service (BlueZ, bluetoothd) isn't running or isn't installed".into()
        }
        ("org.freedesktop.DBus.Error.AccessDenied", _) => "this user may not use Bluetooth".into(),
        (_, Some(text)) if !text.is_empty() => text.clone(),
        (name, _) => name.to_owned(),
    }
}

fn is(error: &zbus::Error, wanted: &str) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..) if name.as_str() == wanted)
}

fn flag(properties: &Properties, name: &str) -> bool {
    matches!(properties.get(name).map(|value| &**value), Some(Value::Bool(true)))
}

fn string<'a>(properties: &'a Properties, name: &str) -> Option<&'a str> {
    match &**properties.get(name)? {
        Value::Str(text) => Some(text.as_str()),
        _ => None,
    }
}

/// Whether a list of words has this one in it. `None` without the list.
fn lists(properties: &Properties, name: &str, word: &str) -> Option<bool> {
    let Value::Array(words) = &**properties.get(name)? else { return None };
    Some(words.iter().any(|item| matches!(item, Value::Str(text) if text.as_str() == word)))
}

/// `AA:BB:CC:DD:EE:FF` as a number.
fn address(text: &str) -> Option<u64> {
    let bytes: Vec<&str> = text.split(':').collect();
    let all_there = bytes.len() == 6 && bytes.iter().all(|byte| byte.len() == 2);
    all_there.then(|| u64::from_str_radix(&bytes.concat(), 16).ok()).flatten()
}

/// How BlueZ writes the number of a characteristic.
fn uuid(number: u128) -> String {
    let digits = format!("{number:032x}");
    [&digits[..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..]].join("-")
}

/// Ends the listening however the search for base stations ends.
struct Listening<'a> {
    bluez: &'a Bluez,
    adapter: &'a str,
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.bluez.call(self.adapter, ADAPTER, "StopDiscovery", &()) {
            // It ends by itself when Bluetooth is turned off.
            tracing::debug!(error = told(&error), "Bluetooth can't be told to stop listening");
        }
    }
}

/// Lets go of a base station that was connected here.
struct Connected<'a> {
    bluez: &'a Bluez,
    device: &'a str,
}

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.bluez.call(self.device, DEVICE, "Disconnect", &()) {
            tracing::debug!(error = told(&error), "a base station can't be let go");
        }
    }
}

impl Bluez {
    fn call<B>(&self, path: &str, interface: &str, method: &str, body: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.bus.call_method(Some(BLUEZ), path, Some(interface), method, body)
    }

    fn objects(&self) -> Result<Objects, String> {
        let answer = self.call("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &());
        answer.and_then(|answer| answer.body().deserialize()).map_err(|e| told(&e))
    }

    /// The path of the PC's Bluetooth, the one that is turned on if there are
    /// several.
    fn adapter(&self) -> Result<String, String> {
        let objects = self.objects()?;
        let mut adapters: Vec<(&str, &Properties)> = objects.iter().filter_map(|(path, it)| Some((path.as_str(), it.get(ADAPTER)?))).collect();
        adapters.sort_by_key(|(path, _)| *path);
        if adapters.is_empty() {
            return Err("this PC has no Bluetooth".into());
        }
        // Older versions of BlueZ don't say what an adapter can do.
        adapters.retain(|(_, properties)| lists(properties, "Roles", "central") != Some(false));
        if adapters.is_empty() {
            return Err("this PC's Bluetooth can't talk to base stations (no Bluetooth LE)".into());
        }
        let on = adapters.iter().find(|(_, properties)| flag(properties, "Powered"));
        on.map(|(path, _)| (*path).to_owned()).ok_or_else(|| "Bluetooth is turned off".into())
    }

    fn listen<'a>(&'a self, adapter: &'a str) -> Result<Listening<'a>, String> {
        let failed = |e: zbus::Error| format!("Bluetooth can't listen: {}", told(&e));
        // Only this program's listening is narrowed down by this.
        let filter = HashMap::from([("Transport", Value::from("le"))]);
        self.call(adapter, ADAPTER, "SetDiscoveryFilter", &(filter,)).map_err(failed)?;
        match self.call(adapter, ADAPTER, "StartDiscovery", &()) {
            // Another thread of OpenVRX listens already.
            Err(error) if is(&error, "org.bluez.Error.InProgress") => {}
            other => drop(other.map_err(failed)?),
        }
        Ok(Listening { bluez: self, adapter })
    }

    fn scan(&self, longest: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
        let adapter = self.adapter()?;
        let _listening = self.listen(&adapter)?;
        let started = Instant::now();
        let mut heard: Vec<Heard> = Vec::new();
        while started.elapsed() < longest {
            std::thread::sleep(ROUND);
            let objects = match self.objects() {
                Ok(objects) => objects,
                Err(error) if heard.is_empty() => return Err(format!("Bluetooth stopped listening: {error}")),
                Err(_) => break,
            };
            let is_on = objects.iter().any(|(path, it)| path.as_str() == adapter && it.get(ADAPTER).is_some_and(|it| flag(it, "Powered")));
            if !is_on {
                if heard.is_empty() {
                    return Err("Bluetooth stopped listening (is it turned off?)".into());
                }
                break;
            }
            for device in objects.values().filter_map(|it| it.get(DEVICE)) {
                // Devices that were heard long ago are listed too, but without the
                // strength of their signal.
                let is_here = device.contains_key("RSSI") && string(device, "Adapter").is_none_or(|own| own == adapter);
                let name = string(device, "Name").filter(|name| Model::from_name(name).is_some());
                let (Some(name), Some(address)) = (name, string(device, "Address").and_then(address)) else { continue };
                if is_here && !heard.iter().any(|h| h.address == address) {
                    heard.push(Heard { name: name.to_owned(), address });
                }
            }
            if enough(&heard) {
                break;
            }
        }
        Ok(heard)
    }

    /// The path of the base station with this address, if BlueZ has heard it.
    fn known(&self, adapter: &str, wanted: u64) -> Result<Option<String>, String> {
        let inside = format!("{adapter}/");
        let objects = self.objects()?;
        let is_it = |it: &HashMap<String, Properties>| it.get(DEVICE).and_then(|device| address(string(device, "Address")?)) == Some(wanted);
        Ok(objects.iter().find(|(path, it)| path.as_str().starts_with(&inside) && is_it(it)).map(|(path, _)| path.as_str().to_owned()))
    }

    /// Like [`Self::known`], after listening for it if need be.
    fn find(&self, wanted: u64, listen: Duration) -> Result<String, String> {
        let adapter = self.adapter()?;
        if let Some(path) = self.known(&adapter, wanted)? {
            return Ok(path);
        }
        let _listening = self.listen(&adapter)?;
        let started = Instant::now();
        while started.elapsed() < listen {
            std::thread::sleep(ROUND);
            if let Some(path) = self.known(&adapter, wanted)? {
                return Ok(path);
            }
        }
        Err("it can't be reached: it isn't heard over Bluetooth".into())
    }

    fn device(&self, path: &str) -> Result<Properties, String> {
        let mut objects = self.objects()?;
        let device = objects.iter_mut().find(|(other, _)| other.as_str() == path).and_then(|(_, it)| it.remove(DEVICE));
        device.ok_or_else(|| "it can't be reached any more".into())
    }

    /// Connect, find the characteristic, use it, and let go. `work` gets its
    /// path and its properties.
    fn with_characteristic<T>(
        &self,
        wanted: u64,
        characteristic: u128,
        listen: Duration,
        work: impl FnOnce(&str, &Properties) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = self.find(wanted, listen)?;
        // Somebody else's connection is used and left alone.
        let own = !flag(&self.device(&path)?, "Connected");
        let _connected = own.then(|| self.connect(&path)).transpose()?;

        let started = Instant::now();
        loop {
            let device = self.device(&path)?;
            if flag(&device, "ServicesResolved") {
                break;
            }
            if started.elapsed() > SERVICES || !flag(&device, "Connected") {
                return Err("it doesn't answer (out of reach, or busy with another program)".into());
            }
            std::thread::sleep(ROUND);
        }

        let (inside, uuid) = (format!("{path}/"), uuid(characteristic));
        let objects = self.objects()?;
        let mut all = objects.iter().filter_map(|(path, it)| Some((path.as_str(), it.get(CHARACTERISTIC)?)));
        let found = all.find(|(path, it)| path.starts_with(&inside) && string(it, "UUID").is_some_and(|own| own.eq_ignore_ascii_case(&uuid)));
        let (path, properties) = found.ok_or("it doesn't have what is needed for that (older firmware?)")?;
        work(path, properties)
    }

    fn connect<'a>(&'a self, device: &'a str) -> Result<Connected<'a>, String> {
        let mut last = String::new();
        for attempt in 1..=TRIES {
            match self.call(device, DEVICE, "Connect", &()) {
                Ok(_) => return Ok(Connected { bluez: self, device }),
                Err(error) if is(&error, "org.bluez.Error.AlreadyConnected") => return Ok(Connected { bluez: self, device }),
                Err(error) => last = told(&error),
            }
            tracing::debug!(error = last, attempt, "a base station can't be connected");
        }
        Err(format!("it can't be reached: {last}"))
    }

    fn write(&self, address: u64, characteristic: u128, frames: &[Vec<u8>], listen: Duration) -> Result<(), String> {
        self.with_characteristic(address, characteristic, listen, |path, properties| {
            let kind = if lists(properties, "Flags", "write-without-response") == Some(true) { "command" } else { "request" };
            for frame in frames {
                let options = HashMap::from([("type", Value::from(kind))]);
                let done = self.call(path, CHARACTERISTIC, "WriteValue", &(frame, options));
                done.map_err(|e| format!("the command didn't go through: {}", told(&e)))?;
                // Base stations 1.0 miss a second frame that comes at once.
                std::thread::sleep(Duration::from_millis(150));
            }
            Ok(())
        })
    }

    fn read(&self, address: u64, characteristic: u128, listen: Duration) -> Result<Vec<u8>, String> {
        self.with_characteristic(address, characteristic, listen, |path, _| {
            let options: HashMap<&str, Value<'_>> = HashMap::new();
            let answer = self.call(path, CHARACTERISTIC, "ReadValue", &(options,));
            answer.and_then(|answer| answer.body().deserialize()).map_err(|e| format!("it can't be read: {}", told(&e)))
        })
    }
}

#[cfg(test)]
mod tests;
