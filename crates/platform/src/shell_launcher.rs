//! Opening Windows' own Start (and, later, its other flyouts) **without input injection**.
//!
//! The band cannot lean on synthetic keystrokes: shell chords ignore injected input on a
//! growing number of machines (hardening, restarted shells, macro filters — rustyfiles hits
//! the same wall, their issue #3641), while this COM path never touches the input system at
//! all. It is the same mechanism ExplorerPatcher ships in production: the undocumented
//! `IImmersiveLauncher10RS` service living inside the immersive shell — `IsVisible`,
//! `ConnectToMonitor`, `ShowStartView` and `Dismiss` are the whole surface the band needs.
//!
//! Everything here is raw vtable work because the interfaces are undocumented: the layouts
//! mirror ExplorerPatcher's `StartMenu.h` exactly, and every method index is load-bearing —
//! do not reorder. Calls must run on a COM-initialized thread (the app's UI thread holds the
//! `OleGuard`); the immersive shell is a local server, so a call can block a few ms.

#![allow(non_snake_case)]

use core::ffi::c_void;

// CLSID_ImmersiveShell — the immersive shell's well-known class.
const CLSID_IMMERSIVE_SHELL: windows_core::GUID =
    windows_core::GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
// IID_IServiceProvider — the factory interface we create it with.
const IID_ISERVICE_PROVIDER: windows_core::GUID =
    windows_core::GUID::from_u128(0x6d5140c1_7436_11ce_8034_00aa006009fa);
// SID_ImmersiveLauncher / IID_IImmersiveLauncher10RS — service id and interface id.
const SID_IMMERSIVE_LAUNCHER: windows_core::GUID =
    windows_core::GUID::from_u128(0x6f86e01c_c649_4d61_be23_f1322ddeca9d);
const IID_IMMERSIVE_LAUNCHER_10RS: windows_core::GUID =
    windows_core::GUID::from_u128(0xd8d60399_a0f1_f987_5551_321fd1b49864);
// SID/IID of the monitor service — ShowStartView targets a monitor through it.
const SID_IMMERSIVE_MONITOR_SERVICE: windows_core::GUID =
    windows_core::GUID::from_u128(0x47094e3a_0cf2_430f_806f_cf9e4f0f12dd);
const IID_IMMERSIVE_MONITOR_SERVICE: windows_core::GUID =
    windows_core::GUID::from_u128(0x4d4c1e64_e410_4faa_bafa_59ca069bfec2);

const CLSCTX_LOCAL_SERVER: u32 = 0x4;

/// What a toggle did, for logging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartToggle {
    Opened,
    Dismissed,
}

/// A failure with the HRESULT of the step that broke, for the log line.
#[derive(Clone, Copy, Debug)]
pub struct LauncherError {
    pub step: &'static str,
    pub hr: i32,
}

impl core::fmt::Display for LauncherError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} failed: hr={:#010x}", self.step, self.hr)
    }
}

type VtableEntry = usize;

/// Reads method `idx` of the object's vtable. The object is a pointer to a pointer to the
/// vtable — the standard COM layout on every Windows build.
///
/// SAFETY: the object must be a live COM object with at least `idx + 1` vtable entries.
unsafe fn vmethod(obj: *mut c_void, idx: usize) -> VtableEntry {
    unsafe {
        let vtable = *(obj as *const *const VtableEntry);
        *vtable.add(idx)
    }
}

type FnQueryService = unsafe extern "system" fn(
    *mut c_void,
    *const windows_core::GUID,
    *const windows_core::GUID,
    *mut *mut c_void,
) -> i32;
type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
type FnShowStartView = unsafe extern "system" fn(*mut c_void, i32, i32) -> i32;
type FnDismiss = unsafe extern "system" fn(*mut c_void) -> i32;
type FnIsVisible = unsafe extern "system" fn(*mut c_void, *mut i32) -> i32;
type FnConnectToMonitor = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
type FnGetFromHandle = unsafe extern "system" fn(*mut c_void, isize, *mut *mut c_void) -> i32;

/// Releases a COM object through vtable slot 2; null-safe.
///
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

struct Launcher {
    shell: *mut c_void,
    launcher: *mut c_void,
}

impl Drop for Launcher {
    fn drop(&mut self) {
        // SAFETY: both are live COM objects acquired in `acquire` (or null).
        unsafe {
            release(self.launcher);
            release(self.shell);
        }
    }
}

/// Creates the immersive shell object and queries its launcher service.
fn acquire() -> Result<Launcher, LauncherError> {
    windows_core::link!("ole32.dll" "system" fn CoCreateInstance(rclsid: *const windows_core::GUID, punkouter: *mut c_void, clsctx: u32, riid: *const windows_core::GUID, ppv: *mut *mut c_void) -> i32);
    // SAFETY: plain COM use on a COM-initialized thread; every object is released exactly
    // once (the Launcher drop, or the error paths below).
    unsafe {
        let mut shell: *mut c_void = core::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_IMMERSIVE_SHELL,
            core::ptr::null_mut(),
            CLSCTX_LOCAL_SERVER,
            &IID_ISERVICE_PROVIDER,
            &mut shell,
        );
        if hr < 0 || shell.is_null() {
            return Err(LauncherError {
                step: "CoCreateInstance(ImmersiveShell)",
                hr,
            });
        }
        let query: FnQueryService = core::mem::transmute(vmethod(shell, 3));
        let mut launcher: *mut c_void = core::ptr::null_mut();
        let hr = query(
            shell,
            &SID_IMMERSIVE_LAUNCHER,
            &IID_IMMERSIVE_LAUNCHER_10RS,
            &mut launcher,
        );
        if hr < 0 || launcher.is_null() {
            release(shell);
            return Err(LauncherError {
                step: "QueryService(ImmersiveLauncher)",
                hr,
            });
        }
        Ok(Launcher { shell, launcher })
    }
}

impl Launcher {
    /// vtable slot 7 — whether the Start view is up right now.
    fn is_visible(&self) -> Result<bool, LauncherError> {
        // SAFETY: the launcher is a live object; the out-param is written on success.
        unsafe {
            let f: FnIsVisible = core::mem::transmute(vmethod(self.launcher, 7));
            let mut visible = 0i32;
            let hr = f(self.launcher, &mut visible);
            if hr < 0 {
                return Err(LauncherError {
                    step: "IsVisible",
                    hr,
                });
            }
            Ok(visible != 0)
        }
    }

    /// vtable slots 10 then 3 — attach the launcher to the monitor and open Start on it.
    /// `monitor_obj` is the monitor service object (null tolerated: the shell picks one).
    fn show(&self, monitor_obj: *mut c_void) -> Result<(), LauncherError> {
        // SAFETY: the launcher (and the monitor object when given) are live COM objects.
        unsafe {
            if !monitor_obj.is_null() {
                let connect: FnConnectToMonitor = core::mem::transmute(vmethod(self.launcher, 10));
                let hr = connect(self.launcher, monitor_obj);
                if hr < 0 {
                    return Err(LauncherError {
                        step: "ConnectToMonitor",
                        hr,
                    });
                }
            }
            let show: FnShowStartView = core::mem::transmute(vmethod(self.launcher, 3));
            // Method 11 is what ExplorerPatcher passes on Windows 10/11 — "show on the
            // connected monitor"; the flags word stays zero on every observed caller.
            let hr = show(self.launcher, 11, 0);
            if hr < 0 {
                return Err(LauncherError {
                    step: "ShowStartView",
                    hr,
                });
            }
            Ok(())
        }
    }

    /// vtable slot 4 — close the Start view.
    fn dismiss(&self) -> Result<(), LauncherError> {
        // SAFETY: the launcher is a live object.
        unsafe {
            let f: FnDismiss = core::mem::transmute(vmethod(self.launcher, 4));
            let hr = f(self.launcher);
            if hr < 0 {
                return Err(LauncherError {
                    step: "Dismiss",
                    hr,
                });
            }
            Ok(())
        }
    }
}

/// The monitor object for the display the taskbar strip sits on, so Start anchors there.
/// `hmonitor` is a Win32 HMONITOR as isize; the monitor service's vtable slot 6 is
/// `GetFromHandle`. Errors degrade to null — Start then opens wherever the shell defaults,
/// which still beats not opening.
fn monitor_object(shell: *mut c_void, hmonitor: isize) -> *mut c_void {
    // SAFETY: the shell object is live; failures hand back null and the caller degrades.
    unsafe {
        let query: FnQueryService = core::mem::transmute(vmethod(shell, 3));
        let mut monsvc: *mut c_void = core::ptr::null_mut();
        if query(
            shell,
            &SID_IMMERSIVE_MONITOR_SERVICE,
            &IID_IMMERSIVE_MONITOR_SERVICE,
            &mut monsvc,
        ) < 0
            || monsvc.is_null()
        {
            return core::ptr::null_mut();
        }
        let get: FnGetFromHandle = core::mem::transmute(vmethod(monsvc, 6));
        let mut monitor: *mut c_void = core::ptr::null_mut();
        let hr = get(monsvc, hmonitor, &mut monitor);
        release(monsvc);
        if hr < 0 {
            return core::ptr::null_mut();
        }
        monitor
    }
}

/// Toggles Windows' own Start on the monitor behind `hmonitor` (an HMONITOR as isize, or 0
/// for the shell's choice). Never touches the input system: this is a direct request to the
/// immersive shell, immune to the injected-input filtering that kills keystroke synthesis.
pub fn toggle_start(hmonitor: isize) -> Result<StartToggle, LauncherError> {
    let launcher = acquire()?;
    if launcher.is_visible()? {
        launcher.dismiss()?;
        return Ok(StartToggle::Dismissed);
    }
    let monitor = if hmonitor == 0 {
        core::ptr::null_mut()
    } else {
        monitor_object(launcher.shell, hmonitor)
    };
    let out = launcher.show(monitor);
    if !monitor.is_null() {
        // SAFETY: monitor is a live object acquired above.
        unsafe { release(monitor) };
    }
    out?;
    Ok(StartToggle::Opened)
}

/// Whether Start is currently up — the band dims its button highlight when it closes.
pub fn start_visible() -> bool {
    acquire().and_then(|l| l.is_visible()).unwrap_or(false)
}

/// Toggles the notification center through its registered protocol — `ms-actioncenter:`
/// opens it when closed and closes it when open (probed live on build 26200: a second
/// invocation while open dismissed the panel). A URI activation is shell-internal — like
/// the launcher service it never enters the input pipeline, so no filter can eat it.
pub fn toggle_notification_center() -> Result<(), LauncherError> {
    open_protocol("ms-actioncenter:")
}

/// Opens any registered protocol URI (`ms-settings:…`, `ms-actioncenter:`) through the
/// shell — the injection-free jump for the status cluster's settings pages.
pub fn open_protocol_uri(uri: &str) -> Result<(), LauncherError> {
    open_protocol(uri)
}

/// `ShellExecuteExW` on a registered protocol URI. Plain mask — no IDLIST invocation, no
/// async games: protocol activation is a shell-internal handoff.
fn open_protocol(uri: &str) -> Result<(), LauncherError> {
    use crate::bindings::{SHELLEXECUTEINFOW, ShellExecuteExW};
    let wide: Vec<u16> = uri.encode_utf16().chain(core::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: core::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpFile: windows_core::PCWSTR(wide.as_ptr()),
        nShow: 1, // SW_SHOWNORMAL — ignored for protocol activation, but never leave zeroed junk
        ..Default::default()
    };
    // SAFETY: `wide` outlives the call; the struct is fully initialized for the fields used.
    match unsafe { ShellExecuteExW(&mut info) }.0 {
        0 => Err(LauncherError {
            step: "ShellExecuteExW(protocol)",
            // ShellExecuteExW reports the real cause through GetLastError-in-hInstError;
            // surface the legacy error field instead of a bare zero.
            hr: info.hInstApp.0 as isize as i32,
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_match_the_documented_layouts() {
        // The strings are the public record (ExplorerPatcher StartMenu.h); a typo here is a
        // silent runtime failure, so pin them.
        assert_eq!(
            format!("{:?}", CLSID_IMMERSIVE_SHELL).to_uppercase(),
            format!(
                "{:?}",
                windows_core::GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239)
            )
            .to_uppercase()
        );
        assert_ne!(SID_IMMERSIVE_LAUNCHER, IID_IMMERSIVE_LAUNCHER_10RS);
    }
}
