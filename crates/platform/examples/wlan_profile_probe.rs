//! Validates profile_xml against Windows' own schema checker: a dummy
//! profile for a nonexistent network is written and immediately deleted.
//! WlanSetProfile only accepts schema-valid XML, so a zero return proves
//! the format end-to-end without ever joining anything.

use coredesk_platform::wlan::{self, Wlan};
use windows::Win32::NetworkManagement::WiFi::*;

fn main() {
    let Some(w) = Wlan::open() else {
        println!("no wlan session");
        return;
    };
    let Some(iface) = w.interfaces().into_iter().next() else {
        println!("no wireless interface");
        return;
    };
    let ssid = "coredesk-xml-probe-zz";
    let cases = [
        (
            "wpa2",
            DOT11_AUTH_ALGO_RSNA_PSK,
            DOT11_CIPHER_ALGO_CCMP,
            "probe-password-1",
        ),
        (
            "wpa3",
            DOT11_AUTH_ALGO_WPA3_SAE,
            DOT11_CIPHER_ALGO_CCMP,
            "probe-password-1",
        ),
        (
            "open",
            DOT11_AUTH_ALGO_80211_OPEN,
            DOT11_CIPHER_ALGO_NONE,
            "",
        ),
    ];
    for (name, auth, cipher, password) in cases {
        let Some(xml) = wlan::profile_xml(ssid, password, auth, cipher) else {
            println!("{name}: builder refused (unexpected)");
            continue;
        };
        let accepted = w.save_profile(&iface.guid, &xml);
        println!(
            "{name}: windows schema {}",
            if accepted { "ACCEPTED" } else { "REJECTED" }
        );
        if accepted {
            let gone = w.forget(&iface.guid, ssid);
            println!(
                "{name}: cleanup {}",
                if gone {
                    "ok"
                } else {
                    "FAILED - manual removal needed"
                }
            );
        }
    }
}
