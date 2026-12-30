//! The band's status cluster feed — volume, network, battery — read straight from the
//! system. Windows 11 does not expose these as tray icons (Explorer draws them itself),
//! so the band owns them: volume comes from `IAudioEndpointVolume` on the default render
//! endpoint, connectivity from `InternetGetConnectedState`, battery from
//! `GetSystemPowerStatus` (absent on most desktops — the caller hides the slot then).
//!
//! The volume path is raw vtable work in `shell_launcher`'s exact idiom: the interfaces
//! are documented but the `windows` crate bindings are not carried here, and every method
//! index is load-bearing — do not reorder. Calls must run on a COM-initialized thread.

#![allow(non_snake_case)]

use core::ffi::c_void;

// MMDeviceEnumerator — the audio endpoint enumerator class (MMDevAPI.dll, in-process).
const CLSID_MMDEVICE_ENUMERATOR: windows_core::GUID =
    windows_core::GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMMDEVICE_ENUMERATOR: windows_core::GUID =
    windows_core::GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_IAUDIO_ENDPOINT_VOLUME: windows_core::GUID =
    windows_core::GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);

const CLSCTX_ALL: u32 = 0x17;
const E_RENDER: u32 = 0;
const E_CONSOLE: u32 = 0;

type VtableEntry = usize;

/// Reads method `idx` of the object's vtable.
///
/// SAFETY: the object must be a live COM object with at least `idx + 1` vtable entries.
unsafe fn vmethod(obj: *mut c_void, idx: usize) -> VtableEntry {
    unsafe {
        let vtable = *(obj as *const *const VtableEntry);
        *vtable.add(idx)
    }
}

type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
type FnGetDefaultEndpoint =
    unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32;
type FnActivate = unsafe extern "system" fn(
    *mut c_void,
    *const windows_core::GUID,
    u32,
    *const c_void,
    *mut *mut c_void,
) -> i32;
type FnGetScalar = unsafe extern "system" fn(*mut c_void, *mut f32) -> i32;
type FnGetMute = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;

/// SAFETY: `obj` must be a live COM object or null.
unsafe fn release(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    unsafe {
        let f: FnRelease = core::mem::transmute(vmethod(obj, 2));
        f(obj);
    }
}

/// Master volume of the default render endpoint: (level 0..=100, muted). `None` when no
/// audio endpoint exists or any step refuses — the caller drops the volume slot then.
pub fn master_volume() -> Option<(u8, bool)> {
    windows_core::link!("ole32.dll" "system" fn CoCreateInstance(rclsid: *const windows_core::GUID, punkouter: *mut c_void, clsctx: u32, riid: *const windows_core::GUID, ppv: *mut *mut c_void) -> i32);
    // SAFETY: plain COM on an initialized thread; every object is released exactly once.
    unsafe {
        let mut enumerator: *mut c_void = core::ptr::null_mut();
        if CoCreateInstance(
            &CLSID_MMDEVICE_ENUMERATOR,
            core::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMMDEVICE_ENUMERATOR,
            &mut enumerator,
        ) < 0
            || enumerator.is_null()
        {
            return None;
        }
        let get_default: FnGetDefaultEndpoint = core::mem::transmute(vmethod(enumerator, 4));
        let mut device: *mut c_void = core::ptr::null_mut();
        let hr = get_default(enumerator, E_RENDER, E_CONSOLE, &mut device);
        release(enumerator);
        if hr < 0 || device.is_null() {
            return None;
        }
        let activate: FnActivate = core::mem::transmute(vmethod(device, 3));
        let mut volume: *mut c_void = core::ptr::null_mut();
        let hr = activate(
            device,
            &IID_IAUDIO_ENDPOINT_VOLUME,
            CLSCTX_ALL,
            core::ptr::null(),
            &mut volume,
        );
        release(device);
        if hr < 0 || volume.is_null() {
            return None;
        }
        let mut scalar = 0f32;
        let mut muted = 0i32;
        let get_scalar: FnGetScalar = core::mem::transmute(vmethod(volume, 9));
        let get_mute: FnGetMute = core::mem::transmute(vmethod(volume, 15));
        let hr1 = get_scalar(volume, &mut scalar);
        let hr2 = get_mute(volume, &mut muted);
        release(volume);
        if hr1 < 0 || hr2 < 0 {
            return None;
        }
        Some((
            ((scalar * 100.0).round() as i32).clamp(0, 100) as u8,
            muted != 0,
        ))
    }
}

/// Whether the machine reports an active internet path — the legacy wininet probe; good
/// enough for a glyph state, never a connectivity proof (captive portals slip past it).
pub fn network_connected() -> bool {
    windows_core::link!("wininet.dll" "system" fn InternetGetConnectedState(flags: *mut u32, reserved: u32) -> windows_core::BOOL);
    // SAFETY: plain FFI; the flags word is written on return.
    unsafe {
        let mut flags = 0u32;
        InternetGetConnectedState(&mut flags, 0).as_bool()
    }
}

#[repr(C)]
#[derive(Default)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

/// Battery charge 0..=100 when a system battery exists — `None` on battery-less desktops,
/// which is exactly when the band must not show the slot at all.
pub fn battery_percent() -> Option<u8> {
    windows_core::link!("kernel32.dll" "system" fn GetSystemPowerStatus(out: *mut SystemPowerStatus) -> windows_core::BOOL);
    const BATTERY_FLAG_NO_BATTERY: u8 = 128;
    const BATTERY_FLAG_UNKNOWN: u8 = 255;
    // SAFETY: plain FFI into a sized struct.
    unsafe {
        let mut st = SystemPowerStatus::default();
        if !GetSystemPowerStatus(&mut st).as_bool() {
            return None;
        }
        if st.battery_flag & BATTERY_FLAG_NO_BATTERY != 0 || st.battery_flag == BATTERY_FLAG_UNKNOWN
        {
            return None;
        }
        if st.battery_life_percent > 100 {
            return None;
        }
        Some(st.battery_life_percent)
    }
}

/// Opens the matching `ms-settings:` page for a cluster element — the documented jump
/// when the quick-settings flyout itself has no injection-free trigger.
pub fn open_settings_page(page: &str) -> Result<(), crate::shell_launcher::LauncherError> {
    crate::shell_launcher::open_protocol_uri(&format!("ms-settings:{page}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_shape_is_sane() {
        // Whatever the machine: the call never panics and never invents a charge.
        if let Some(p) = battery_percent() {
            assert!(p <= 100);
        }
    }

    #[test]
    fn volume_shape_is_sane() {
        if let Some((level, _)) = master_volume() {
            assert!(level <= 100);
        }
    }
}
