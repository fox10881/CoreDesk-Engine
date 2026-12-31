//! The native Wi-Fi layer (`wlanapi.dll`) — the documented, capability-free path
//! behind the quick-settings networks flyout: scan, list, connect, disconnect.
//! No package identity or `wiFiControl` capability is required for any of it;
//! profile writes stay per-user so nothing here needs elevation
//! (docs/SHELL_FUNCTION_MAP.md §5.1).

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::GUID;

/// One visible network, distilled to what the flyout rows render and act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ssid: String,
    /// 0–100 link quality percent.
    pub signal: u32,
    pub secured: bool,
    /// The currently connected network — the row carries the checkmark and
    /// offers Disconnect instead of Connect.
    pub connected: bool,
    /// Windows considers joining possible right now.
    pub connectable: bool,
    /// The profile name when the machine already knows this network — its
    /// presence is what makes a click-connect possible without a password.
    pub profile: Option<String>,
}

/// One wireless interface (almost always exactly one on consumer machines).
#[derive(Clone, Debug)]
pub struct Interface {
    pub guid: GUID,
    pub description: String,
}

fn wide_text(field: &[u16]) -> String {
    let end = field.iter().position(|c| *c == 0).unwrap_or(field.len());
    String::from_utf16_lossy(&field[..end])
}

/// An open wlanapi session. Closes on drop.
pub struct Wlan {
    handle: HANDLE,
}

impl Wlan {
    /// Opens a v2 client handle — the version every supported Windows exposes.
    pub fn open() -> Option<Self> {
        let mut negotiated = 0u32;
        let mut handle = HANDLE::default();
        // SAFETY: plain FFI; out-params are valid for writes.
        let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut handle) };
        (rc == 0 && !handle.is_invalid()).then_some(Self { handle })
    }

    /// The machine's wireless interfaces — empty when the radio is gone or
    /// the service is stopped (the flyout renders its empty state then).
    pub fn interfaces(&self) -> Vec<Interface> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: `list` receives an wlanapi-owned buffer freed below.
        let rc = unsafe { WlanEnumInterfaces(self.handle, None, &mut list) };
        if rc != 0 || list.is_null() {
            return Vec::new();
        }
        // SAFETY: the list is valid for `dwNumberOfItems` entries laid out
        // contiguously after the two counters.
        let out = unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let base = (*list).InterfaceInfo.as_ptr();
            (0..count)
                .map(|i| {
                    let info = &*base.add(i);
                    Interface {
                        guid: info.InterfaceGuid,
                        description: wide_text(&info.strInterfaceDescription),
                    }
                })
                .collect()
        };
        // SAFETY: the buffer came from wlanapi.
        unsafe { WlanFreeMemory(list as _) };
        out
    }

    /// Asks the driver for a fresh scan — asynchronous; results surface in
    /// the next `networks` read within a second or two.
    pub fn scan(&self, interface: &GUID) -> bool {
        // SAFETY: plain FFI; null ssid/ie scan everything.
        unsafe { WlanScan(self.handle, interface, None, None, None) == 0 }
    }

    /// The profile names the machine knows on this interface — a network
    /// matching one of them connects without asking for a password.
    pub fn profiles(&self, interface: &GUID) -> Vec<String> {
        let mut list: *mut WLAN_PROFILE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: `list` receives an wlanapi-owned buffer freed below.
        let rc = unsafe { WlanGetProfileList(self.handle, interface, None, &mut list) };
        if rc != 0 || list.is_null() {
            return Vec::new();
        }
        // SAFETY: as in `interfaces` — contiguous entries after the counters.
        let out = unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let base = (*list).ProfileInfo.as_ptr();
            (0..count)
                .map(|i| wide_text(&(*base.add(i)).strProfileName))
                .collect()
        };
        // SAFETY: the buffer came from wlanapi.
        unsafe { WlanFreeMemory(list as _) };
        out
    }

    /// The driver's last scan results, strongest first, one row per SSID.
    pub fn networks(&self, interface: &GUID) -> Vec<Network> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: `list` receives an wlanapi-owned buffer freed below.
        let rc = unsafe { WlanGetAvailableNetworkList(self.handle, interface, 0, None, &mut list) };
        if rc != 0 || list.is_null() {
            return Vec::new();
        }
        let profiles = self.profiles(interface);
        // SAFETY: as in `interfaces` — contiguous entries after the counters.
        let mut out: Vec<Network> = unsafe {
            let count = (*list).dwNumberOfItems as usize;
            let base = (*list).Network.as_ptr();
            (0..count)
                .filter_map(|i| {
                    let n = &*base.add(i);
                    let len = n.dot11Ssid.uSSIDLength.min(32) as usize;
                    if len == 0 {
                        return None; // hidden networks carry no ssid in this list
                    }
                    let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len]).into_owned();
                    let profile = {
                        let pname = wide_text(&n.strProfileName);
                        if !pname.is_empty() {
                            Some(pname)
                        } else {
                            profiles.iter().find(|p| p.as_str() == ssid).cloned()
                        }
                    };
                    Some(Network {
                        ssid,
                        signal: n.wlanSignalQuality.min(100),
                        secured: n.bSecurityEnabled.as_bool(),
                        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                        connectable: n.bNetworkConnectable.as_bool(),
                        profile,
                    })
                })
                .collect()
        };
        // SAFETY: the buffer came from wlanapi.
        unsafe { WlanFreeMemory(list as _) };
        // One row per ssid: the same network can repeat across phy types —
        // keep the strongest occurrence; the connected one always wins.
        out.sort_by_key(|n| std::cmp::Reverse(n.signal));
        out.dedup_by(|a, b| {
            if a.ssid == b.ssid {
                b.connected |= a.connected;
                true
            } else {
                false
            }
        });
        out
    }

    /// Joins a network by its saved profile name — asynchronous; the scan
    /// list's `connected` flag is how the flyout learns it landed.
    pub fn connect(&self, interface: &GUID, profile: &str) -> bool {
        let wide: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: windows::core::PCWSTR(wide.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        // SAFETY: `wide` outlives the call; the params struct is fully initialized.
        unsafe { WlanConnect(self.handle, interface, &params, None) == 0 }
    }

    /// Drops the current association on the interface.
    pub fn disconnect(&self, interface: &GUID) -> bool {
        // SAFETY: plain FFI.
        unsafe { WlanDisconnect(self.handle, interface, None) == 0 }
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by us and not yet closed.
        unsafe {
            let _ = WlanCloseHandle(self.handle, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SSIDs are byte strings, not necessarily UTF-8 — the lossy decode must
    /// never panic on arbitrary driver output.
    #[test]
    fn ssid_decoding_tolerates_non_utf8() {
        let raw = [0x66u8, 0x6F, 0x6F, 0xFF, 0xFE];
        let s = String::from_utf8_lossy(&raw).into_owned();
        assert!(s.starts_with("foo"));
    }

    /// Live smoke: on a machine with wireless hardware the session opens and
    /// enumerates; everywhere else both degrade to empty, never panic.
    #[test]
    fn open_and_enumerate_degrade_gracefully() {
        if let Some(wlan) = Wlan::open() {
            let interfaces = wlan.interfaces();
            for iface in &interfaces {
                let _ = wlan.scan(&iface.guid);
                let _ = wlan.networks(&iface.guid);
                let _ = wlan.profiles(&iface.guid);
            }
        }
    }
}
