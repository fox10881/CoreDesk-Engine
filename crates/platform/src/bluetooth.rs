//! Bluetooth: radio state and switching, paired-device enumeration, batteries.
//!
//! Everything here is documented WinRT (`Windows.Devices.*`) — the knowledge of
//! WHICH selectors, property keys and queries produce useful answers is the
//! reverse-engineering part, documented in `docs/SHELL2_COMPLETE_MAP.md` §6.2.
//!
//! Threading discipline: every function blocks on WinRT completion (`join`),
//! typically a few hundred milliseconds for enumeration. Never call these from
//! the UI thread — the controls panel consumes them through a worker snapshot.
//! COM must be initialized on the calling thread (MTA); the probe and the
//! worker both do so themselves.

use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::core::{GUID, HSTRING, IInspectable, Interface, RuntimeType, h};

/// What a device is, inferred from the numbers it introduces itself with.
/// The class-of-device bit layout is the Bluetooth SIG's public specification;
/// the LE appearance values are the GAP specification's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    #[default]
    Other,
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    Gamepad,
    Phone,
}

/// One pairing as Windows lists it. The same physical device commonly appears
/// twice — once per transport — sharing a container id when Windows knows it.
#[derive(Clone, Debug, Default)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    pub low_energy: bool,
    /// `System.Devices.Aep.ContainerId` — one number for everything that
    /// belongs to the same physical device; 0 when Windows does not know.
    pub container: u128,
    pub kind: DeviceKind,
}

/// A battery percentage as Windows itself read it off the device — nothing is
/// ever asked of the device directly.
#[derive(Clone, Debug, Default)]
pub struct Battery {
    pub name: String,
    pub container: u128,
    pub percent: u8,
}

/// Class-of-device major/minor and LE appearance to a kind. Facts:
/// major 2 is phone, 4 is audio/video (minors 5/7/8/10 render sound rather
/// than capture it — speakers in practice), 5 is peripheral with the upper
/// minor bits saying keyboard (0x10) or mouse (0x20) and the low nibble
/// 1|2 a gamepad. LE appearance ranges are the GAP assigned numbers.
pub fn kind_of(class: Option<(u16, u16)>, appearance: Option<u16>) -> DeviceKind {
    if let Some((major, minor)) = class {
        match (major, minor) {
            (2, _) => return DeviceKind::Phone,
            (4, 5 | 7 | 8 | 10) => return DeviceKind::Speaker,
            (4, _) => return DeviceKind::Headphones,
            (5, m) if m & 0x10 != 0 => return DeviceKind::Keyboard,
            (5, m) if m & 0x20 != 0 => return DeviceKind::Mouse,
            (5, m) if matches!(m & 0xF, 1 | 2) => return DeviceKind::Gamepad,
            _ => {}
        }
    }
    match appearance.unwrap_or(0) {
        0x40..=0x7F => DeviceKind::Phone,
        0x3C1 => DeviceKind::Keyboard,
        0x3C2 => DeviceKind::Mouse,
        0x3C3 | 0x3C4 => DeviceKind::Gamepad,
        0x840..=0x87F => DeviceKind::Speaker,
        0x940..=0x97F => DeviceKind::Headphones,
        _ => DeviceKind::Other,
    }
}

/// Whether the machine has a bluetooth radio at all, and if so whether it is
/// on. `None` means no radio — the honest answer the tile uses to hide itself
/// rather than show a dead switch.
pub fn radio_on() -> Option<bool> {
    let all = Radio::GetRadiosAsync().ok()?.join().ok()?;
    all.into_iter()
        .find(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth))
        .map(|r| r.State().is_ok_and(|s| s == RadioState::On))
}

/// Switches the bluetooth radio. `false` when there is no radio, access is
/// denied, or the driver refuses — the caller degrades to the settings page.
pub fn set_radio(on: bool) -> bool {
    let _ = Radio::RequestAccessAsync().and_then(|a| a.join());
    let Ok(all) = Radio::GetRadiosAsync().and_then(|a| a.join()) else {
        return false;
    };
    let target = if on { RadioState::On } else { RadioState::Off };
    let mut any = false;
    for radio in all
        .into_iter()
        .filter(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth))
    {
        if radio.SetStateAsync(target).and_then(|a| a.join()).is_ok() {
            any = true;
        }
    }
    any
}

/// Reads one typed property out of a device-information property map.
fn property<T: RuntimeType + 'static>(
    map: &windows_collections::IMapView<HSTRING, IInspectable>,
    key: &HSTRING,
) -> Option<T> {
    map.Lookup(key)
        .ok()?
        .cast::<windows::Foundation::IReference<T>>()
        .ok()?
        .Value()
        .ok()
}

fn keys(all: &[&HSTRING]) -> windows_collections::IIterable<HSTRING> {
    all.iter().map(|k| (*k).clone()).collect::<Vec<_>>().into()
}

/// Every pairing Windows knows, both transports, unmerged — merging pairs of
/// entries into physical devices is presentation logic and lives with it.
pub fn paired() -> Vec<Device> {
    const CONNECTED: &HSTRING = h!("System.Devices.Aep.IsConnected");
    const CONTAINER: &HSTRING = h!("System.Devices.Aep.ContainerId");
    const CLASS_MAJOR: &HSTRING = h!("System.Devices.Aep.Bluetooth.Cod.Major");
    const CLASS_MINOR: &HSTRING = h!("System.Devices.Aep.Bluetooth.Cod.Minor");
    const APPEARANCE: &HSTRING = h!("System.Devices.Aep.Bluetooth.Le.Appearance");
    let mut out = Vec::new();
    for (low_energy, selector) in [
        (
            false,
            BluetoothDevice::GetDeviceSelectorFromPairingState(true),
        ),
        (
            true,
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
        ),
    ] {
        let Ok(selector) = selector else { continue };
        let list = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(
            &selector,
            &keys(&[CONNECTED, CONTAINER, CLASS_MAJOR, CLASS_MINOR, APPEARANCE]),
        )
        .and_then(|a| a.join());
        let Ok(list) = list else { continue };
        for info in list {
            let Ok(props) = info.Properties() else {
                continue;
            };
            let class =
                property::<u16>(&props, CLASS_MAJOR).zip(property::<u16>(&props, CLASS_MINOR));
            let Ok(name) = info.Name() else { continue };
            out.push(Device {
                name: name.to_string_lossy(),
                connected: property(&props, CONNECTED).unwrap_or(false),
                low_energy,
                container: property::<GUID>(&props, CONTAINER).map_or(0, |g| g.to_u128()),
                kind: kind_of(class, property(&props, APPEARANCE)),
            });
        }
    }
    out
}

/// Batteries Windows has read off devices whose instance id begins with BTH —
/// the battery-percent property key `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`
/// is a fact of the driver surface, as is the container id used for matching.
pub fn batteries() -> Vec<Battery> {
    const LEVEL: &HSTRING = h!("{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2");
    const CONTAINER: &HSTRING = h!("System.Devices.ContainerId");
    let list = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        h!("System.Devices.DeviceInstanceId:~<\"BTH\""),
        &keys(&[LEVEL, CONTAINER]),
        DeviceInformationKind::Device,
    )
    .and_then(|a| a.join());
    let Ok(list) = list else { return vec![] };
    let mut out = Vec::new();
    for info in list {
        let Ok(props) = info.Properties() else {
            continue;
        };
        let Some(percent) = property::<u8>(&props, LEVEL) else {
            continue;
        };
        let Ok(name) = info.Name() else { continue };
        out.push(Battery {
            name: name.to_string_lossy(),
            container: property::<GUID>(&props, CONTAINER).map_or(0, |g| g.to_u128()),
            percent,
        });
    }
    out
}

/// Every radio kind the machine carries — WiFi, bluetooth, mobile broadband —
/// with its on/off state. Airplane mode has no system switch of its own: it
/// IS the aggregate of these, which is why the tile reads and writes them
/// rather than any single flag.
pub fn radios() -> Vec<(RadioKind, bool)> {
    let Ok(all) = Radio::GetRadiosAsync().and_then(|a| a.join()) else {
        return vec![];
    };
    all.into_iter()
        .filter_map(|r| {
            let kind = r.Kind().ok()?;
            let on = r.State().is_ok_and(|s| s == RadioState::On);
            Some((kind, on))
        })
        .collect()
}

/// Whether every radio is off — the airplane-mode question, answered honestly:
/// `None` when the machine carries no radios at all (the tile hides then).
pub fn airplane_on() -> Option<bool> {
    let all = radios();
    if all.is_empty() {
        return None;
    }
    Some(all.iter().all(|(_, on)| !on))
}

/// Switches every radio — what the airplane tile means. `false` when access
/// is denied or not a single radio accepted; partial success is reported as
/// success because the radios that refused are the driver's honest answer.
pub fn set_airplane(on: bool) -> bool {
    let _ = Radio::RequestAccessAsync().and_then(|a| a.join());
    let Ok(all) = Radio::GetRadiosAsync().and_then(|a| a.join()) else {
        return false;
    };
    let target = if on { RadioState::On } else { RadioState::Off };
    let mut any = false;
    for radio in all {
        if radio.SetStateAsync(target).and_then(|a| a.join()).is_ok() {
            any = true;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_numbers_identify_devices() {
        assert_eq!(kind_of(Some((2, 0)), None), DeviceKind::Phone);
        assert_eq!(kind_of(Some((4, 5)), None), DeviceKind::Speaker);
        assert_eq!(kind_of(Some((4, 1)), None), DeviceKind::Headphones);
        assert_eq!(kind_of(Some((5, 0x10)), None), DeviceKind::Keyboard);
        assert_eq!(kind_of(Some((5, 0x20)), None), DeviceKind::Mouse);
        // Both bits set — keyboard wins, matching how the spec reads.
        assert_eq!(kind_of(Some((5, 0x30)), None), DeviceKind::Keyboard);
        assert_eq!(kind_of(Some((5, 2)), None), DeviceKind::Gamepad);
        assert_eq!(kind_of(Some((0, 0)), None), DeviceKind::Other);
    }

    #[test]
    fn appearance_is_the_low_energy_fallback() {
        assert_eq!(kind_of(None, Some(0x3C1)), DeviceKind::Keyboard);
        assert_eq!(kind_of(None, Some(0x3C2)), DeviceKind::Mouse);
        assert_eq!(kind_of(None, Some(0x3C3)), DeviceKind::Gamepad);
        assert_eq!(kind_of(None, Some(0x941)), DeviceKind::Headphones);
        assert_eq!(kind_of(None, Some(0x850)), DeviceKind::Speaker);
        assert_eq!(kind_of(None, Some(0x41)), DeviceKind::Phone);
        assert_eq!(kind_of(None, None), DeviceKind::Other);
    }
}
