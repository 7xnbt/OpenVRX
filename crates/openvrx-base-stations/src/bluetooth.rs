//! The PC's Bluetooth: finding base stations by what they advertise, and
//! writing to them and reading from them.  Base stations need no pairing.
//!
//! Every call blocks; callers run them on threads of their own and give up
//! waiting when it takes too long.

use std::time::Duration;

/// A base station heard advertising.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// The name it advertises (`LHB-C0FFEE01`, `HTC BS 5678`).
    pub name: String,
    /// Its Bluetooth address.
    pub address: u64,
}

#[cfg(windows)]
pub use self::windows_ble::{problem, read, scan, write};

/// What the user is told where base stations can't be reached.
#[cfg(not(windows))]
const NOT_HERE: &str = if cfg!(target_os = "macos") {
    "OpenVRX can't turn base stations on and off on macOS"
} else {
    "OpenVRX can't turn base stations on and off on Linux yet"
};

#[cfg(not(windows))]
/// Why base stations can't be reached, if they can't.
pub fn problem() -> Option<String> {
    Some(NOT_HERE.into())
}

#[cfg(not(windows))]
/// Listen for base stations.
pub fn scan(_: Duration, _: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
    Err(NOT_HERE.into())
}

#[cfg(not(windows))]
/// Write to a base station.
pub fn write(_: u64, _: u128, _: &[Vec<u8>]) -> Result<(), String> {
    Err(NOT_HERE.into())
}

#[cfg(not(windows))]
/// Read from a base station.
pub fn read(_: u64, _: u128) -> Result<Vec<u8>, String> {
    Err(if cfg!(target_os = "macos") { "OpenVRX can't reach base stations on macOS" } else { "OpenVRX can't reach base stations on Linux yet" }.into())
}

#[cfg(windows)]
mod windows_ble {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use windows::core::GUID;
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementWatcherStatus,
        BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristic, GattCharacteristicProperties, GattCommunicationStatus, GattWriteOption,
    };
    use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothCacheMode, BluetoothLEDevice};
    use windows::Devices::Radios::RadioState;
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::Streams::{DataReader, DataWriter};

    use super::Heard;
    use crate::protocol::Model;

    /// Why base stations can't be reached: no Bluetooth, none for Bluetooth
    /// LE, or it is turned off.  `None` when they can.
    pub fn problem() -> Option<String> {
        let adapter = match BluetoothAdapter::GetDefaultAsync().and_then(|op| op.get()) {
            Ok(adapter) => adapter,
            Err(_) => return Some("this PC has no Bluetooth".into()),
        };
        if !adapter.IsLowEnergySupported().unwrap_or(false) {
            return Some("this PC's Bluetooth can't talk to base stations (no Bluetooth LE)".into());
        }
        match adapter.GetRadioAsync().and_then(|op| op.get()).and_then(|radio| radio.State()) {
            Ok(RadioState::On) => None,
            Ok(_) => Some("Bluetooth is turned off in Windows".into()),
            // Some adapters don't say; try anyway.
            Err(_) => None,
        }
    }

    /// Listen for base stations for at most `longest`, or until `enough`
    /// says that all that were looked for have been heard.
    pub fn scan(longest: Duration, enough: &dyn Fn(&[Heard]) -> bool) -> Result<Vec<Heard>, String> {
        let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|e| format!("Bluetooth can't listen: {e}"))?;
        watcher.SetScanningMode(BluetoothLEScanningMode::Active).map_err(|e| format!("Bluetooth can't listen: {e}"))?;
        let heard: Arc<Mutex<Vec<Heard>>> = Arc::default();
        let into = Arc::clone(&heard);
        let handler = TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(
            move |_, args| {
                let Some(args) = args.as_ref() else { return Ok(()) };
                let name = args.Advertisement()?.LocalName()?.to_string_lossy();
                if Model::from_name(&name).is_none() {
                    return Ok(());
                }
                let address = args.BluetoothAddress()?;
                let mut heard = into.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if !heard.iter().any(|h| h.address == address) {
                    heard.push(Heard { name, address });
                }
                Ok(())
            },
        );
        let token = watcher.Received(&handler).map_err(|e| format!("Bluetooth can't listen: {e}"))?;
        watcher.Start().map_err(|e| format!("Bluetooth can't listen: {e}"))?;
        let started = Instant::now();
        let mut failed = None;
        while started.elapsed() < longest {
            std::thread::sleep(Duration::from_millis(100));
            if matches!(watcher.Status(), Ok(BluetoothLEAdvertisementWatcherStatus::Aborted)) {
                failed = Some("Bluetooth stopped listening (is it turned off?)".to_owned());
                break;
            }
            let heard = heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if enough(&heard) {
                break;
            }
        }
        let _ = watcher.Stop();
        let _ = watcher.RemoveReceived(token);
        let heard = heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        match failed {
            Some(error) if heard.is_empty() => Err(error),
            _ => Ok(heard),
        }
    }

    /// Connect to the base station at `address` and write `frames` to its
    /// `characteristic`, one after the other.
    pub fn write(address: u64, characteristic: u128, frames: &[Vec<u8>]) -> Result<(), String> {
        with_characteristic(address, characteristic, |characteristic| write_frames(characteristic, frames))
    }

    /// Connect to the base station at `address` and read its
    /// `characteristic`.
    pub fn read(address: u64, characteristic: u128) -> Result<Vec<u8>, String> {
        with_characteristic(address, characteristic, |characteristic| {
            let result = characteristic
                .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                .and_then(|op| op.get())
                .map_err(|e| format!("it can't be read: {e}"))?;
            let status = result.Status().map_err(|e| e.to_string())?;
            if status != GattCommunicationStatus::Success {
                return Err(format!("it can't be read ({status:?})"));
            }
            let buffer = result.Value().map_err(|e| e.to_string())?;
            let length = buffer.Length().map_err(|e| e.to_string())? as usize;
            let reader = DataReader::FromBuffer(&buffer).map_err(|e| e.to_string())?;
            let mut bytes = vec![0; length];
            reader.ReadBytes(&mut bytes).map_err(|e| e.to_string())?;
            Ok(bytes)
        })
    }

    /// Connect, find the characteristic, use it, and let go.
    fn with_characteristic<T>(
        address: u64,
        characteristic: u128,
        work: impl FnOnce(&GattCharacteristic) -> Result<T, String>,
    ) -> Result<T, String> {
        let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
            .and_then(|op| op.get())
            .map_err(|e| format!("it can't be reached: {e}"))?;
        let done = find_and_use(&device, GUID::from_u128(characteristic), work);
        // Let go at once, or Windows keeps the connection open.
        let _ = device.Close();
        done
    }

    fn find_and_use<T>(
        device: &BluetoothLEDevice,
        uuid: GUID,
        work: impl FnOnce(&GattCharacteristic) -> Result<T, String>,
    ) -> Result<T, String> {
        let services = device
            .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
            .and_then(|op| op.get())
            .map_err(|e| format!("it doesn't answer: {e}"))?;
        if services.Status().map_err(|e| e.to_string())? != GattCommunicationStatus::Success {
            return Err("it doesn't answer (out of reach, or busy with another program)".into());
        }
        let services = services.Services().map_err(|e| e.to_string())?;
        let mut found = None;
        for service in &services {
            if found.is_none() {
                let result = service.GetCharacteristicsForUuidAsync(uuid).and_then(|op| op.get());
                if let Ok(result) = result {
                    if result.Status().ok() == Some(GattCommunicationStatus::Success) {
                        found = result.Characteristics().ok().and_then(|list| list.GetAt(0).ok());
                    }
                }
            }
        }
        let outcome = match found.as_ref() {
            Some(characteristic) => work(characteristic),
            None => Err("it doesn't have what is needed for that (older firmware?)".into()),
        };
        for service in &services {
            let _ = service.Close();
        }
        outcome
    }

    fn write_frames(characteristic: &GattCharacteristic, frames: &[Vec<u8>]) -> Result<(), String> {
        let properties = characteristic.CharacteristicProperties().map_err(|e| e.to_string())?;
        let option = if (properties & GattCharacteristicProperties::WriteWithoutResponse) == GattCharacteristicProperties::WriteWithoutResponse {
            GattWriteOption::WriteWithoutResponse
        } else {
            GattWriteOption::WriteWithResponse
        };
        for frame in frames {
            let writer = DataWriter::new().map_err(|e| e.to_string())?;
            writer.WriteBytes(frame).map_err(|e| e.to_string())?;
            let buffer = writer.DetachBuffer().map_err(|e| e.to_string())?;
            let status = characteristic
                .WriteValueWithOptionAsync(&buffer, option)
                .and_then(|op| op.get())
                .map_err(|e| format!("the command didn't go through: {e}"))?;
            if status != GattCommunicationStatus::Success {
                return Err(format!("the command didn't go through ({status:?})"));
            }
            // Base stations 1.0 miss a second frame that comes at once.
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(())
    }
}

/// How long to listen when nothing is known: base stations advertise a few
/// times a second, even asleep.
pub const LISTEN: Duration = Duration::from_secs(6);
