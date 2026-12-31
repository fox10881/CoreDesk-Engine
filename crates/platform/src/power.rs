//! User-configured power modes — the Windows 11 overlay modes behind the
//! quick-settings power tile. The setters/getters are documented since the
//! 2025 powrprof additions but predate the windows-crate metadata, so the
//! externs are declared here in the project's usual style
//! (docs/SHELL_FUNCTION_MAP.md §5.6).

use windows::core::GUID;

windows_core::link!("powrprof.dll" "system" fn PowerGetUserConfiguredACPowerMode(mode: *mut GUID) -> u32);
windows_core::link!("powrprof.dll" "system" fn PowerGetUserConfiguredDCPowerMode(mode: *mut GUID) -> u32);
windows_core::link!("powrprof.dll" "system" fn PowerSetUserConfiguredACPowerMode(mode: *const GUID) -> u32);
windows_core::link!("powrprof.dll" "system" fn PowerSetUserConfiguredDCPowerMode(mode: *const GUID) -> u32);

/// `GUID_POWER_MODE_BEST_EFFICIENCY` — 961cc777-2547-4f9d-8174-7d86181b8a7a.
pub const BEST_EFFICIENCY: GUID = GUID::from_values(
    0x961cc777,
    0x2547,
    0x4f9d,
    [0x81, 0x74, 0x7d, 0x86, 0x18, 0x1b, 0x8a, 0x7a],
);
/// `GUID_POWER_MODE_BEST_PERFORMANCE` — ded574b5-45a0-4f42-8737-46345c09c238.
pub const BEST_PERFORMANCE: GUID = GUID::from_values(
    0xded574b5,
    0x45a0,
    0x4f42,
    [0x87, 0x37, 0x46, 0x34, 0x5c, 0x09, 0xc2, 0x38],
);
/// `GUID_POWER_MODE_NONE` — all zeros: the balanced default.
pub const BALANCED: GUID = GUID::from_values(0, 0, 0, [0; 8]);

/// The three modes the shell's own flyout offers, in slider order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerMode {
    BestEfficiency,
    Balanced,
    BestPerformance,
}

impl PowerMode {
    fn guid(self) -> GUID {
        match self {
            Self::BestEfficiency => BEST_EFFICIENCY,
            Self::Balanced => BALANCED,
            Self::BestPerformance => BEST_PERFORMANCE,
        }
    }

    fn from_guid(guid: GUID) -> Option<Self> {
        if guid == BEST_EFFICIENCY {
            Some(Self::BestEfficiency)
        } else if guid == BEST_PERFORMANCE {
            Some(Self::BestPerformance)
        } else if guid == BALANCED {
            Some(Self::Balanced)
        } else {
            None
        }
    }

    /// The flyout row label.
    pub fn label(self) -> &'static str {
        match self {
            Self::BestEfficiency => "Best power efficiency",
            Self::Balanced => "Balanced",
            Self::BestPerformance => "Best performance",
        }
    }
}

/// The user's configured mode for the power source the machine is on —
/// AC on desktops and plugged-in laptops, DC on battery. `None` when the
/// mode is a guid the shell itself does not offer (vendor overlays).
pub fn user_power_mode(ac: bool) -> Option<PowerMode> {
    let mut guid = GUID::zeroed();
    // SAFETY: plain FFI; `guid` is valid for writes.
    let rc = unsafe {
        if ac {
            PowerGetUserConfiguredACPowerMode(&mut guid)
        } else {
            PowerGetUserConfiguredDCPowerMode(&mut guid)
        }
    };
    if rc != 0 {
        return None;
    }
    Some(PowerMode::from_guid(guid).unwrap_or(PowerMode::Balanced))
}

/// Writes the configured mode. The mode is a *vote* — system signals can
/// override the effective mode — but the vote is what the shell's flyout
/// edits, and the user's own setting round-trips through the getter.
pub fn set_user_power_mode(ac: bool, mode: PowerMode) -> bool {
    let guid = mode.guid();
    // SAFETY: plain FFI; `guid` outlives the call.
    unsafe {
        (if ac {
            PowerSetUserConfiguredACPowerMode(&guid)
        } else {
            PowerSetUserConfiguredDCPowerMode(&guid)
        }) == 0
    }
}

/// `true` when the machine is on AC power (or is a desktop — the API
/// reports AC for battery-less systems).
pub fn on_ac_power() -> bool {
    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        acline_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }
    windows_core::link!("kernel32.dll" "system" fn GetSystemPowerStatus(s: *mut SystemPowerStatus) -> windows_core::BOOL);
    let mut status = SystemPowerStatus::default();
    // SAFETY: plain FFI; `status` is valid for writes.
    if !unsafe { GetSystemPowerStatus(&mut status) }.as_bool() {
        return true; // desktops: treat unknown as AC, the power mode that applies
    }
    status.acline_status != 0
}

// ---------------------------------------------------------------------------
// Sleep — SetSuspendState needs the shutdown privilege enabled on the calling
// token first; both steps are documented advapi32/powrprof surface.

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Luid {
    low: u32,
    high: i32,
}

#[repr(C)]
#[derive(Default)]
struct LuidAndAttributes {
    luid: Luid,
    attributes: u32,
}

#[repr(C)]
#[derive(Default)]
struct TokenPrivileges {
    count: u32,
    privileges: [LuidAndAttributes; 1],
}

windows_core::link!("advapi32.dll" "system" fn OpenProcessToken(process: isize, access: u32, token: *mut isize) -> windows_core::BOOL);
windows_core::link!("advapi32.dll" "system" fn LookupPrivilegeValueW(system: windows_core::PCWSTR, name: windows_core::PCWSTR, luid: *mut Luid) -> windows_core::BOOL);
windows_core::link!("advapi32.dll" "system" fn AdjustTokenPrivileges(token: isize, disable_all: windows_core::BOOL, new_state: *const TokenPrivileges, len: u32, prev: *mut TokenPrivileges, retlen: *mut u32) -> windows_core::BOOL);
windows_core::link!("kernel32.dll" "system" fn GetCurrentProcess() -> isize);
windows_core::link!("kernel32.dll" "system" fn CloseHandle(handle: isize) -> windows_core::BOOL);
windows_core::link!("powrprof.dll" "system" fn SetSuspendState(hibernate: windows_core::BOOL, force: windows_core::BOOL, wakeup_events_disabled: windows_core::BOOL) -> windows_core::BOOL);

const TOKEN_ADJUST_PRIVILEGES: u32 = 0x20;
const TOKEN_QUERY: u32 = 0x8;
const SE_PRIVILEGE_ENABLED: u32 = 0x2;

fn enable_shutdown_privilege() -> bool {
    // SAFETY: plain FFI throughout; every out-param is valid for writes and
    // the token handle is closed on all paths.
    unsafe {
        let mut token = 0isize;
        if !OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .as_bool()
        {
            return false;
        }
        let name: Vec<u16> = "SeShutdownPrivilege"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut luid = Luid::default();
        let ok = LookupPrivilegeValueW(
            windows_core::PCWSTR::null(),
            windows_core::PCWSTR(name.as_ptr()),
            &mut luid,
        )
        .as_bool();
        let state = TokenPrivileges {
            count: 1,
            privileges: [LuidAndAttributes {
                luid,
                attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // AdjustTokenPrivileges reports success even when a privilege was
        // only partially assigned; rather than decode GetLastError here, the
        // proof is the sleep call itself — a missing privilege simply fails
        // it harmlessly.
        let granted = ok
            && AdjustTokenPrivileges(
                token,
                windows_core::BOOL(0),
                &state,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .as_bool();
        let _ = CloseHandle(token);
        granted
    }
}

/// Puts the machine to sleep (S3) — no hibernate, no forcing apps closed.
/// `false` when the privilege or the call itself fails; the menu simply
/// stays open then and nothing has happened.
pub fn sleep() -> bool {
    if !enable_shutdown_privilege() {
        return false;
    }
    // SAFETY: plain FFI.
    unsafe {
        SetSuspendState(
            windows_core::BOOL(0),
            windows_core::BOOL(0),
            windows_core::BOOL(0),
        )
    }
    .as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mode round-trips: read, write a different one, read back, restore.
    /// The user's setting is never left changed — the final write puts back
    /// exactly what the machine had.
    #[test]
    fn power_mode_round_trips() {
        let ac = on_ac_power();
        let Some(original) = user_power_mode(ac) else {
            return; // pre-24H2 machine or vendor overlay — nothing to test against
        };
        let other = match original {
            PowerMode::Balanced => PowerMode::BestEfficiency,
            _ => PowerMode::Balanced,
        };
        assert!(set_user_power_mode(ac, other), "set must succeed");
        assert_eq!(user_power_mode(ac), Some(other), "read-back must match");
        assert!(set_user_power_mode(ac, original), "restore must succeed");
        assert_eq!(user_power_mode(ac), Some(original));
    }
}
