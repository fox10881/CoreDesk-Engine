//! Audio output devices: enumeration, the current default, and switching it.
//!
//! Enumeration is the documented WASAPI surface. Switching the default is the
//! part Microsoft never documented: `IPolicyConfig::SetDefaultEndpoint` is the
//! COM call the sound settings page itself makes — an undocumented interface,
//! but one that has been binary-stable since Windows Vista and is how every
//! audio-switching tool on the platform works. That fact is recorded honestly
//! here rather than pretended away; the degradation when the call fails is the
//! settings page, same as every other tile.
//!
//! COM must be initialized on the calling thread. Everything here stays inside
//! the `windows` 0.62 generation — mixing the standalone newer core crate into
//! COM interop produces type mismatches, not compatibility.

use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HRESULT, PCWSTR};

/// One active render endpoint as Windows lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The endpoint id string — the stable handle `set_default` consumes.
    pub id: String,
    pub name: String,
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM creation.
    unsafe { windows::Win32::System::Com::CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Copies a COM-allocated wide string out and frees it by the book.
fn take_wide(p: windows::core::PWSTR) -> String {
    // SAFETY: the pointer is a valid null-terminated wide string returned by
    // the endpoint API, freed exactly once after copying.
    unsafe {
        if p.is_null() {
            return String::new();
        }
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

/// Reads the string out of a property-store variant, then clears it. Device
/// friendly names are always LPWSTR variants.
fn variant_string(mut v: PROPVARIANT) -> String {
    // SAFETY: the variant is valid; the union arm matches the string type,
    // and the value is cleared exactly once after copying.
    unsafe {
        // Union access: PROPVARIANT -> inner struct -> value union -> string.
        // ManuallyDrop derefs transparently, so the field chain just reads.
        let p = v.Anonymous.Anonymous.Anonymous.pwszVal;
        let s = if p.is_null() {
            String::new()
        } else {
            p.to_string().unwrap_or_default()
        };
        let _ = PropVariantClear(&mut v);
        s
    }
}

/// Every active output device, in the order Windows enumerates them.
pub fn outputs() -> Vec<Output> {
    let Ok(e) = enumerator() else { return vec![] };
    // SAFETY: the enumerator outlives the collection walk; property stores
    // are opened read-only and dropped in scope.
    unsafe {
        let Ok(collection) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return vec![];
        };
        let mut out = vec![];
        for i in 0..collection.GetCount().unwrap_or(0) {
            let Ok(device) = collection.Item(i) else {
                continue;
            };
            let Ok(id) = device.GetId().map(take_wide) else {
                continue;
            };
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| {
                    store.GetValue(&DEVPKEY_Device_FriendlyName as *const _ as *const _)
                })
                .map(variant_string)
                .unwrap_or_default();
            out.push(Output { id, name });
        }
        out
    }
}

/// The endpoint id of the current default output, or `None` when there is
/// none (no device, driver trouble).
pub fn default_output() -> Option<String> {
    // SAFETY: plain COM; the id string is copied before being freed.
    unsafe {
        enumerator()
            .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole))
            .and_then(|d| d.GetId())
            .map(take_wide)
            .ok()
    }
}

// IPolicyConfig: undocumented, binary-stable since Vista — the call the sound
// settings page itself makes. Undocumented COM is spoken here in raw FFI, the
// honest dialect: no crate-generation interface machinery, just the vtable
// layout as reverse engineering recorded it. The ten methods preceding
// SetDefaultEndpoint are padding: positions matter, shapes do not, because
// nothing calls them. Release sits at its IUnknown position to balance the
// creation.
type Method = unsafe extern "system" fn() -> HRESULT;

#[repr(C)]
struct PolicyVtbl {
    query_interface: Method,
    add_ref: Method,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    pad: [Method; 10],
    set_default_endpoint: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT,
}

/// CLSID/IPolicyConfig IID — both stable since Vista.
const POLICY_CONFIG_CLSID: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const POLICY_CONFIG_IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

// The declared name is the import name — ole32 exports `CoCreateInstance`.
windows::core::link!("ole32.dll" "system" fn CoCreateInstance(rclsid: *const GUID, punkouter: *mut core::ffi::c_void, dwclscontext: u32, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> HRESULT);

/// Makes an endpoint the default output for the console role (0) — what
/// picking a device in quick settings means. `false` when the system refuses;
/// the caller degrades to the settings page.
pub fn set_default(id: &str) -> bool {
    const CLSCTX_ALL_VALUE: u32 = 0x17; // INPROC_SERVER|INPROC_HANDLER|LOCAL_SERVER|REMOTE_SERVER
    // SAFETY: the object is created, used and released inside this scope; the
    // vtable layout matches the positions reverse engineering documented;
    // `wide` outlives the single call.
    unsafe {
        let mut obj: *mut core::ffi::c_void = core::ptr::null_mut();
        if CoCreateInstance(
            &POLICY_CONFIG_CLSID,
            core::ptr::null_mut(),
            CLSCTX_ALL_VALUE,
            &POLICY_CONFIG_IID,
            &mut obj,
        )
        .is_err()
            || obj.is_null()
        {
            return false;
        }
        let vtable = *(obj as *const *const PolicyVtbl);
        let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
        let hr = ((*vtable).set_default_endpoint)(obj, PCWSTR(wide.as_ptr()), 0);
        ((*vtable).release)(obj);
        hr.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enumeration must never panic, with or without audio hardware — and on
    /// a machine with sound at least one device answers with a nonempty id.
    /// COM is initialized for real here: without it the test would pass
    /// vacuously on empty answers and prove nothing.
    #[test]
    fn enumeration_degrades_gracefully() {
        let _mta = crate::com::MtaGuard::init().expect("test threads can init mta");
        let all = outputs();
        for d in &all {
            assert!(
                !d.id.is_empty(),
                "an enumerated device always carries its id"
            );
            assert!(
                !d.name.is_empty(),
                "active devices on Windows always carry a name"
            );
        }
        if !all.is_empty() {
            let default = default_output().expect("devices exist so a default exists");
            assert!(
                all.iter().any(|d| d.id == default),
                "the default must be one of the enumerated devices"
            );
        }
    }
}
