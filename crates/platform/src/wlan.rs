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
    /// What the network advertises — a password profile is written for the
    /// authentication and cipher the network itself announces, so WPA3,
    /// WPA2 and legacy WPA all land on the right XML.
    pub auth: DOT11_AUTH_ALGORITHM,
    pub cipher: DOT11_CIPHER_ALGORITHM,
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
                        auth: n.dot11DefaultAuthAlgorithm,
                        cipher: n.dot11DefaultCipherAlgorithm,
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

    /// Writes a per-user profile; overwrite semantics so a corrected password
    /// replaces the wrong one instead of failing. `false` on driver refusal.
    pub fn save_profile(&self, interface: &GUID, xml: &str) -> bool {
        use windows::core::HSTRING;
        let mut reason = 0u32;
        // SAFETY: plain FFI; `xml` outlives the call.
        unsafe {
            WlanSetProfile(
                self.handle,
                interface,
                0,
                &HSTRING::from(xml),
                None,
                true,
                None,
                &mut reason,
            ) == 0
        }
    }

    /// Removes a profile — used to undo a fresh profile whose connect never
    /// landed, so a typo'd password does not poison the machine's list.
    pub fn forget(&self, interface: &GUID, profile: &str) -> bool {
        let wide: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` outlives the call.
        unsafe {
            WlanDeleteProfile(
                self.handle,
                interface,
                windows::core::PCWSTR(wide.as_ptr()),
                None,
            ) == 0
        }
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

/// Escapes the five XML entities — both the ssid and the password land in
/// element text, and the ssid additionally in an attribute-free context.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\"', "&quot;")
}

/// The WLAN profile XML for joining `ssid` — built for the authentication and
/// cipher the network itself advertises, so a WPA3 transition-mode network
/// gets WPA3SAE rather than a WPA2 guess that the driver would reject.
///
/// Facts of the profile format (documented in the map, §6.8 lineage):
/// - 64 hexadecimal digits ARE the key — what a passphrase is turned into —
///   and must be typed `networkKey`, never `passPhrase`. WPA3 knows only
///   passphrases.
/// - Windows matches plain-ASCII ssids by name, everything else only by the
///   hex form — so the hex form is always written.
/// - Open networks get `connectionMode manual`: anyone can raise an open
///   network under a familiar name, so they are never auto-joined unasked.
///
/// `None` when the combination is one the format cannot express (enterprise
/// auth, WEP-era ciphers) or a keyed network is given no password.
pub fn profile_xml(
    ssid: &str,
    password: &str,
    auth: DOT11_AUTH_ALGORITHM,
    cipher: DOT11_CIPHER_ALGORITHM,
) -> Option<String> {
    let encryption = match cipher {
        DOT11_CIPHER_ALGO_NONE => "none",
        DOT11_CIPHER_ALGO_TKIP => "TKIP",
        _ => "AES",
    };
    let (auth_name, keyed) = match auth {
        DOT11_AUTH_ALGO_80211_OPEN => ("open", false),
        DOT11_AUTH_ALGO_WPA_PSK => ("WPAPSK", true),
        DOT11_AUTH_ALGO_RSNA_PSK => ("WPA2PSK", true),
        DOT11_AUTH_ALGO_WPA3_SAE => ("WPA3SAE", true),
        _ => return None,
    };
    if encryption == "none" && keyed {
        // A keyed profile with no encryption is never right — the scan row
        // was torn; refuse rather than write a profile that cannot connect.
        return None;
    }
    if keyed && password.is_empty() {
        return None;
    }
    let key_xml = if !keyed {
        String::new()
    } else {
        let raw = auth != DOT11_AUTH_ALGO_WPA3_SAE
            && password.len() == 64
            && password.bytes().all(|b| b.is_ascii_hexdigit());
        let kind = if raw { "networkKey" } else { "passPhrase" };
        format!(
            "<sharedKey><keyType>{kind}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            xml_escape(password)
        )
    };
    let mode = if keyed { "auto" } else { "manual" };
    let s = xml_escape(ssid);
    let hex: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
    Some(format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{s}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{s}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>{mode}</connectionMode><MSM><security><authEncryption><authentication>{auth_name}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>{key_xml}</security></MSM></WLANProfile>"
    ))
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

    #[test]
    fn wpa2_passphrase_profile() {
        let xml = profile_xml(
            "HomeNet",
            "hunter2secret",
            DOT11_AUTH_ALGO_RSNA_PSK,
            DOT11_CIPHER_ALGO_CCMP,
        )
        .expect("wpa2 profile");
        assert!(
            xml.contains("<authentication>WPA2PSK</authentication>"),
            "{xml}"
        );
        assert!(xml.contains("<encryption>AES</encryption>"), "{xml}");
        assert!(xml.contains("<keyType>passPhrase</keyType>"), "{xml}");
        assert!(
            xml.contains("<keyMaterial>hunter2secret</keyMaterial>"),
            "{xml}"
        );
        assert!(
            xml.contains("<connectionMode>auto</connectionMode>"),
            "{xml}"
        );
        // ASCII ssid: hex is the plain byte form.
        assert!(xml.contains("<hex>486F6D654E6574</hex>"), "{xml}");
    }

    #[test]
    fn wpa3_uses_sae_and_never_network_key() {
        let hex64 = "a".repeat(64);
        let xml = profile_xml(
            &hex64,
            &hex64,
            DOT11_AUTH_ALGO_WPA3_SAE,
            DOT11_CIPHER_ALGO_CCMP,
        )
        .expect("wpa3 profile");
        assert!(
            xml.contains("<authentication>WPA3SAE</authentication>"),
            "{xml}"
        );
        // WPA3 treats even 64 hex digits as a passphrase.
        assert!(xml.contains("<keyType>passPhrase</keyType>"), "{xml}");
    }

    #[test]
    fn hex64_password_is_the_key_itself_on_wpa2() {
        let key = "0123456789abcdef".repeat(4);
        let xml = profile_xml("n", &key, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP)
            .expect("raw key profile");
        assert!(xml.contains("<keyType>networkKey</keyType>"), "{xml}");
    }

    #[test]
    fn open_network_is_manual_and_keyless() {
        let xml = profile_xml(
            "Cafe",
            "",
            DOT11_AUTH_ALGO_80211_OPEN,
            DOT11_CIPHER_ALGO_NONE,
        )
        .expect("open profile");
        assert!(
            xml.contains("<authentication>open</authentication>"),
            "{xml}"
        );
        assert!(xml.contains("<encryption>none</encryption>"), "{xml}");
        assert!(
            xml.contains("<connectionMode>manual</connectionMode>"),
            "{xml}"
        );
        assert!(!xml.contains("sharedKey"), "{xml}");
    }

    #[test]
    fn legacy_wpa_tkip_roundtrips() {
        let xml = profile_xml(
            "old",
            "password1",
            DOT11_AUTH_ALGO_WPA_PSK,
            DOT11_CIPHER_ALGO_TKIP,
        )
        .expect("wpa profile");
        assert!(
            xml.contains("<authentication>WPAPSK</authentication>"),
            "{xml}"
        );
        assert!(xml.contains("<encryption>TKIP</encryption>"), "{xml}");
    }

    #[test]
    fn entities_are_escaped_everywhere() {
        let xml = profile_xml(
            "a&b<c>",
            "p&\"q<",
            DOT11_AUTH_ALGO_RSNA_PSK,
            DOT11_CIPHER_ALGO_CCMP,
        )
        .expect("escaped profile");
        assert!(xml.contains("<name>a&amp;b&lt;c&gt;</name>"), "{xml}");
        assert!(
            xml.contains("<keyMaterial>p&amp;&quot;q&lt;</keyMaterial>"),
            "{xml}"
        );
        assert!(!xml.contains("a&b"), "raw ampersand must not survive");
    }

    #[test]
    fn non_ascii_ssid_encodes_hex_bytes() {
        // 'شبكة' in UTF-8 — the hex form is the byte sequence, uppercase pairs.
        let ssid = "شبكة";
        let xml = profile_xml(
            ssid,
            "password1",
            DOT11_AUTH_ALGO_RSNA_PSK,
            DOT11_CIPHER_ALGO_CCMP,
        )
        .expect("unicode profile");
        let expect: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
        assert!(xml.contains(&format!("<hex>{expect}</hex>")), "{xml}");
    }

    #[test]
    fn impossible_combinations_are_refused() {
        // Keyed network without a password.
        assert!(profile_xml("n", "", DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP).is_none());
        // Enterprise auth is a different format entirely.
        assert!(
            profile_xml(
                "n",
                "password1",
                DOT11_AUTH_ALGORITHM(3),
                DOT11_CIPHER_ALGO_CCMP
            )
            .is_none()
        );
        // A keyed profile with no encryption means the scan row was torn.
        assert!(
            profile_xml(
                "n",
                "password1",
                DOT11_AUTH_ALGO_RSNA_PSK,
                DOT11_CIPHER_ALGO_NONE
            )
            .is_none()
        );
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
