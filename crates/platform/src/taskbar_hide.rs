//! Guarded hiding of Explorer's taskbar windows — the safety layer of the native band
//! (design: `docs/NATIVE_TASKBAR.md` §3.1, mechanism validated against rustyfiles'
//! `docs/design/taskbar-hide.md` and the live probe of 2026-12-26).
//!
//! The invariants, in order:
//!
//! 1. **Record before hide** — [`HideState`] is written atomically to `shell-state.json`
//!    *before* the first window is hidden. A crash after that point never strands the user:
//!    the watchdog restores from the file, and the next app start adopts it
//!    ([`adopt_orphans`]).
//! 2. **Async positioning only** — hide/show go through `SWP_ASYNCWINDOWPOS`: a synchronous
//!    cross-process `SetWindowPos` waits on Explorer's thread, which may be hung exactly when
//!    a restore is needed. "Sent" is not "done"; callers confirm with [`is_visible`] polling.
//! 3. **Never touch a foreign window** — a restore re-validates class, owner pid, owner
//!    process *start time* (pid-reuse defense) and that the owner is `explorer.exe` of the
//!    Windows folder right before the call ([`safe_to_show`]).
//! 4. **Fail toward visible** — a corrupt or partial state file means *show everything that
//!    looks like an Explorer taskbar*, never leave it hidden.

use crate::bindings;
use crate::wide::to_wide;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows_core::PCWSTR;

/// Name of the state file inside the config directory. The watchdog finds it as a sibling of
/// the desktop-icons marker it already receives.
pub const STATE_FILE: &str = "shell-state.json";
/// State format version. A file with a higher version is never touched (a newer build owns it).
pub const STATE_VERSION: u32 = 1;

const SWP_HIDE_FLAGS: u32 = (bindings::SWP_HIDEWINDOW
    | bindings::SWP_ASYNCWINDOWPOS
    | bindings::SWP_NOACTIVATE
    | bindings::SWP_NOMOVE
    | bindings::SWP_NOSIZE
    | bindings::SWP_NOZORDER) as u32;
const SWP_SHOW_FLAGS: u32 = (bindings::SWP_SHOWWINDOW
    | bindings::SWP_ASYNCWINDOWPOS
    | bindings::SWP_NOACTIVATE
    | bindings::SWP_NOMOVE
    | bindings::SWP_NOSIZE
    | bindings::SWP_NOZORDER) as u32;

/// One hidden taskbar window, as recorded before hiding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HideRecord {
    /// Window handle at hide time (as integer; validity is re-proven before every use).
    pub hwnd: usize,
    /// Window class at hide time (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`).
    pub class: String,
    /// Owner process id at hide time.
    pub pid: u32,
    /// Owner process creation time (FILETIME) at hide time; 0 when unreadable. The pair
    /// (pid, created) defends against pid reuse: a recycled pid never validates.
    pub pid_created: u64,
}

/// The state file: what is hidden, who hid it, and whether a restore is still owed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HideState {
    pub version: u32,
    /// The hiding process (coredesk.exe) pid and creation time — orphan detection: a state
    /// whose host is provably dead owes a restore no matter how it came to be.
    pub host_pid: u32,
    pub host_pid_created: u64,
    pub pending_restore: bool,
    pub windows: Vec<HideRecord>,
}

/// Live facts about one window, gathered at decision time. Pure input to [`safe_to_show`]
/// so the rule is testable without a real taskbar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowFacts {
    /// The window no longer exists at all.
    pub gone: bool,
    pub class: String,
    pub owner_pid: u32,
    /// Creation time of the process that owns the window *now*; 0 when unreadable.
    pub owner_created: u64,
    /// The owning process's image is `<Windows>\explorer.exe`.
    pub is_windows_explorer: bool,
    pub visible: bool,
}

/// The foreign-window rule: a recorded window may be shown only when every fact still
/// matches its record and the owner is the real Windows Explorer. Anything less is a window
/// we never touch — showing a window some other program happened to inherit (handle reuse is
/// not a thing for top-level windows, but pid reuse is) would be a shell-level bug.
pub fn safe_to_show(rec: &HideRecord, facts: &WindowFacts) -> bool {
    !facts.gone
        && facts.class == rec.class
        && facts.owner_pid == rec.pid
        && rec.pid_created != 0
        && facts.owner_created == rec.pid_created
        && facts.is_windows_explorer
}

/// Whether the host process recorded in the state file is provably dead. `None` means we
/// cannot tell (the process cannot be opened) — treated as dead only when the pid is gone
/// entirely, which is what the inability to open a process of our own session user means in
/// practice. The creation-time comparison is the reuse defense — and the exit-code probe is
/// the zombie defense: a freshly-killed process object lingers for as long as anyone (the
/// killer's shell, WMI, the watchdog's own spawn bookkeeping) holds a handle on it, opening
/// fine with a matching creation time, so creation-time alone cannot tell dead from alive.
pub fn host_is_dead(state: &HideState) -> bool {
    match process_creation_time(state.host_pid) {
        Some(created) if created == state.host_pid_created => !process_still_active(state.host_pid),
        Some(_) => true, // pid recycled since the hide — the original host is gone
        None => true,
    }
}

/// Whether the process is still running (`GetExitCodeProcess` reports STILL_ACTIVE). The
/// exit code of a terminated process is its real one even while the object lingers as a
/// zombie, which is exactly what a creation-time probe cannot see. `None`/failure answers
/// conservatively — treated as active by the caller's match arm only when unreachable;
/// here false means "not provably alive".
fn process_still_active(pid: u32) -> bool {
    windows_core::link!("kernel32.dll" "system" fn GetExitCodeProcess(process: bindings::HANDLE, code: *mut u32) -> windows_core::BOOL);
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain FFI calls; the opened handle is closed before returning.
    unsafe {
        let process = bindings::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if process.0.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(process, &mut code);
        let _ = bindings::CloseHandle(process);
        ok.as_bool() && code == STILL_ACTIVE
    }
}

// ---------------------------------------------------------------- state file

pub fn state_path(config_dir: &Path) -> PathBuf {
    config_dir.join(STATE_FILE)
}

/// Reads the state file. A missing file is `None`; a corrupt or future-version file is
/// `Some(Err)`-like — returned as `Err` so callers fail toward visible (sweep) rather than
/// assume there is nothing to restore.
pub fn read_state(config_dir: &Path) -> Result<Option<HideState>, String> {
    let path = state_path(config_dir);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let state: HideState =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if state.version > STATE_VERSION {
        return Err(format!(
            "{}: version {} is newer than this build's {}",
            path.display(),
            state.version,
            STATE_VERSION
        ));
    }
    Ok(Some(state))
}

/// Atomically writes the state file (tmp + rename), creating the directory when needed.
pub fn write_state(config_dir: &Path, state: &HideState) -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let tmp = config_dir.join("shell-state.json.tmp");
    let bytes = serde_json::to_vec_pretty(state).expect("HideState is serializable");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, state_path(config_dir))?;
    Ok(())
}

pub fn clear_state(config_dir: &Path) {
    let _ = std::fs::remove_file(state_path(config_dir));
}

// ---------------------------------------------------------------- Win32 facts

/// Creation time (FILETIME) of a process, `None` when it cannot be opened (dead or foreign).
pub fn process_creation_time(pid: u32) -> Option<u64> {
    windows_core::link!("kernel32.dll" "system" fn GetProcessTimes(process: bindings::HANDLE, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> windows_core::BOOL);
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: plain FFI calls; the opened handle is closed before returning.
    unsafe {
        let process = bindings::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if process.0.is_null() {
            return None;
        }
        let (mut created, mut unused) = (0u64, 0u64);
        let ok = GetProcessTimes(process, &mut created, &mut unused, &mut unused, &mut unused);
        let _ = bindings::CloseHandle(process);
        ok.as_bool().then_some(created)
    }
}

/// The full image path of a process, lowercased; `None` when it cannot be read.
fn process_image_path(pid: u32) -> Option<String> {
    windows_core::link!("kernel32.dll" "system" fn QueryFullProcessImageNameW(process: bindings::HANDLE, flags: u32, name: windows_core::PWSTR, size: *mut u32) -> windows_core::BOOL);
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: plain FFI calls; the opened handle is closed before returning; the buffer is
    // NUL-terminated by the API on success within `size`.
    unsafe {
        let process = bindings::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if process.0.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            0,
            windows_core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = bindings::CloseHandle(process);
        if !ok.as_bool() {
            return None;
        }
        Some(crate::wide::from_wide(&buf[..size as usize]).to_lowercase())
    }
}

/// Whether process `pid` is `<Windows folder>\explorer.exe` — the only process whose
/// taskbar windows we ever hide or show.
pub fn is_windows_explorer(pid: u32) -> bool {
    let Some(image) = process_image_path(pid) else {
        return false;
    };
    let windir = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("windir"))
        .unwrap_or_else(|_| r"C:\Windows".into())
        .to_lowercase();
    image == format!("{}\\explorer.exe", windir.trim_end_matches('\\'))
}

fn window_class(hwnd: bindings::HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: buffer outlives the call; the API writes at most `len` chars.
    let n = unsafe {
        bindings::GetClassNameW(
            hwnd,
            windows_core::PWSTR(buf.as_mut_ptr()),
            buf.len() as i32,
        )
    };
    if n <= 0 {
        return String::new();
    }
    crate::wide::from_wide(&buf[..n as usize])
}

fn owner_pid(hwnd: bindings::HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: plain FFI call.
    unsafe {
        bindings::GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// Gathers the live facts of one window. `gone` when the handle is dead.
pub fn gather_facts(hwnd: usize) -> WindowFacts {
    let hwnd = bindings::HWND(hwnd as _);
    // SAFETY: plain FFI calls on a window handle.
    unsafe {
        if !bindings::IsWindow(Some(hwnd)).as_bool() {
            return WindowFacts {
                gone: true,
                ..Default::default()
            };
        }
        let pid = owner_pid(hwnd);
        WindowFacts {
            gone: false,
            class: window_class(hwnd),
            owner_pid: pid,
            owner_created: process_creation_time(pid).unwrap_or(0),
            is_windows_explorer: is_windows_explorer(pid),
            visible: bindings::IsWindowVisible(hwnd).as_bool(),
        }
    }
}

/// Sends the async hide/show positioning command. Returns what the API returned — "asked",
/// never "done"; confirm with [`gather_facts`]/`visible` polling.
fn set_visible(hwnd: usize, visible: bool) -> bool {
    let flags = if visible {
        SWP_SHOW_FLAGS
    } else {
        SWP_HIDE_FLAGS
    };
    // SAFETY: plain FFI call; the async variant never waits on the foreign thread.
    unsafe { bindings::SetWindowPos(bindings::HWND(hwnd as _), None, 0, 0, 0, 0, flags).as_bool() }
}

/// All current `Shell_TrayWnd` / `Shell_SecondaryTrayWnd` top-level windows, in enumeration
/// order, with the facts the hide decision needs.
pub fn collect_taskbars() -> Vec<(usize, WindowFacts)> {
    let mut out = Vec::new();
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let wide = to_wide(class);
        // SAFETY: plain FFI calls; iteration restarts from the top for each class.
        unsafe {
            let mut hwnd =
                bindings::FindWindowExW(None, None, PCWSTR(wide.as_ptr()), PCWSTR::null());
            while !hwnd.0.is_null() {
                let facts = gather_facts(hwnd.0 as usize);
                out.push((hwnd.0 as usize, facts));
                hwnd = bindings::FindWindowExW(
                    None,
                    Some(hwnd),
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                );
            }
        }
    }
    out
}

// ---------------------------------------------------------------- orchestration

/// Builds the hide state for the current taskbars of Windows Explorer. Taskbars owned by a
/// non-Explorer process (a rustyfiles MITM host has the same class name!) are never recorded
/// or hidden — hiding another shell tool's window is exactly the conflict the rules forbid.
pub fn plan_hide(host_pid: u32) -> (HideState, Vec<(usize, WindowFacts)>) {
    let mut windows = Vec::new();
    let mut skipped = Vec::new();
    for (hwnd, facts) in collect_taskbars() {
        // v1: the band replaces the primary bottom bar only — a secondary
        // monitor's taskbar stays visible and stock rather than disappearing
        // with nothing in its place (docs/NATIVE_TASKBAR.md: vertical and
        // multi-monitor layouts are explicitly out of the first scope).
        if facts.class == "Shell_SecondaryTrayWnd" {
            skipped.push((hwnd, facts));
            continue;
        }
        if facts.is_windows_explorer && facts.visible {
            windows.push(HideRecord {
                hwnd,
                class: facts.class.clone(),
                pid: facts.owner_pid,
                pid_created: facts.owner_created,
            });
        } else {
            skipped.push((hwnd, facts));
        }
    }
    let state = HideState {
        version: STATE_VERSION,
        host_pid,
        host_pid_created: process_creation_time(host_pid).unwrap_or(0),
        pending_restore: true,
        windows,
    };
    (state, skipped)
}

/// The hiding session. Drop without [`restore`](Self::restore) leaves the state file in
/// place — the watchdog's or the next start's cue that a restore is owed.
pub struct HiddenTaskbars {
    config_dir: PathBuf,
    records: Vec<HideRecord>,
}

impl HiddenTaskbars {
    /// Records then hides every visible Windows-Explorer taskbar window. Nothing is hidden
    /// when the state file cannot be written first — the one ordering failure that could
    /// strand the user.
    pub fn hide(config_dir: &Path, host_pid: u32) -> Result<Self, String> {
        let (state, skipped) = plan_hide(host_pid);
        if state.windows.is_empty() {
            return Err("no visible Explorer taskbar found".into());
        }
        for (hwnd, facts) in &skipped {
            tracing::warn!(
                hwnd, class = %facts.class, owner = facts.owner_pid,
                "taskbar-like window not owned by Windows Explorer — left alone"
            );
        }
        write_state(config_dir, &state).map_err(|e| format!("state file: {e}"))?;
        for rec in &state.windows {
            set_visible(rec.hwnd, false);
        }
        tracing::info!(
            count = state.windows.len(),
            "Explorer taskbar(s) hidden (native band)"
        );
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            records: state.windows,
        })
    }

    /// Re-hides any recorded window that reappeared, and hides the taskbars of a restarted
    /// Explorer (detected by a pid/creation-time mismatch against the records). Called from
    /// the app's periodic tick — cheap: one enumeration when nothing changed.
    pub fn keeper_tick(&mut self) {
        let mut dirty = false;
        // Recorded windows that came back (Explorer re-shows on some shell events).
        for rec in &self.records {
            let facts = gather_facts(rec.hwnd);
            if safe_to_show(rec, &facts) && facts.visible {
                set_visible(rec.hwnd, false);
            }
        }
        // A restarted Explorer: old handles are dead, new taskbar windows exist. Forget the
        // old records (never re-show them — reuse-protected) and hide the new ones.
        let current = collect_taskbars();
        let recorded: Vec<usize> = self.records.iter().map(|r| r.hwnd).collect();
        let newcomers: Vec<HideRecord> = current
            .iter()
            .filter(|(hwnd, facts)| {
                facts.is_windows_explorer && facts.visible && !recorded.contains(hwnd)
            })
            .map(|(hwnd, facts)| HideRecord {
                hwnd: *hwnd,
                class: facts.class.clone(),
                pid: facts.owner_pid,
                pid_created: facts.owner_created,
            })
            .collect();
        if !newcomers.is_empty() {
            for rec in &newcomers {
                set_visible(rec.hwnd, false);
            }
            self.records.retain(|r| !gather_facts(r.hwnd).gone);
            self.records.extend(newcomers);
            dirty = true;
        }
        if dirty {
            let state = HideState {
                version: STATE_VERSION,
                host_pid: crate::process::current_pid(),
                host_pid_created: process_creation_time(crate::process::current_pid()).unwrap_or(0),
                pending_restore: true,
                windows: self.records.clone(),
            };
            let _ = write_state(&self.config_dir, &state);
        }
    }

    /// Restores every recorded window that still validates, then clears the state file.
    /// Unconfirmed and foreign windows are reported in the log, never forced.
    pub fn restore(self) -> usize {
        let restored = restore_records(&self.records);
        clear_state(&self.config_dir);
        restored
    }

    /// The windows this session hid.
    pub fn records(&self) -> &[HideRecord] {
        &self.records
    }
}

/// Shows every recorded window that still passes [`safe_to_show`]. Returns how many were
/// asked to reappear. Shared by the app's own restore and the watchdog's crash path.
pub fn restore_records(records: &[HideRecord]) -> usize {
    let mut restored = 0;
    for rec in records {
        let facts = gather_facts(rec.hwnd);
        if safe_to_show(rec, &facts) && !facts.visible {
            if set_visible(rec.hwnd, true) {
                restored += 1;
            }
        } else if facts.gone {
            tracing::info!(
                hwnd = rec.hwnd,
                "hidden taskbar window is gone (Explorer restarted) — nothing to restore"
            );
        } else if !safe_to_show(rec, &facts) {
            tracing::warn!(
                hwnd = rec.hwnd, class = %facts.class, owner = facts.owner_pid,
                "recorded window no longer validates — NOT touched"
            );
        }
    }
    restored
}

/// The sweep: show every visible-in-record OR currently hidden window of a Windows Explorer
/// taskbar class, validation still applied. Used when the state file is corrupt — fail
/// toward visible.
pub fn sweep_restore() -> usize {
    let mut restored = 0;
    for (hwnd, facts) in collect_taskbars() {
        if facts.is_windows_explorer && !facts.visible {
            let rec = HideRecord {
                hwnd,
                class: facts.class.clone(),
                pid: facts.owner_pid,
                pid_created: facts.owner_created,
            };
            if safe_to_show(&rec, &facts) && set_visible(hwnd, true) {
                restored += 1;
            }
        }
    }
    if restored > 0 {
        tracing::warn!(restored, "sweep-restored hidden Explorer taskbar(s)");
    }
    restored
}

/// Startup adoption: a state file whose host is dead means the previous run died mid-hide.
/// Restore from the record (or sweep when the file is unreadable) and clear it. A live host
/// owns the file — leave everything alone.
pub fn adopt_orphans(config_dir: &Path) {
    match read_state(config_dir) {
        Ok(None) => {}
        Ok(Some(state)) if !state.pending_restore => clear_state(config_dir),
        Ok(Some(state)) => {
            if host_is_dead(&state) {
                tracing::warn!(
                    host_pid = state.host_pid,
                    windows = state.windows.len(),
                    "adopting a hidden-taskbar record of a dead host — restoring"
                );
                restore_records(&state.windows);
                clear_state(config_dir);
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "taskbar-hide state unreadable — sweeping toward visible");
            sweep_restore();
            clear_state(config_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> HideRecord {
        HideRecord {
            hwnd: 1234,
            class: "Shell_TrayWnd".into(),
            pid: 100,
            pid_created: 555,
        }
    }

    fn facts() -> WindowFacts {
        WindowFacts {
            gone: false,
            class: "Shell_TrayWnd".into(),
            owner_pid: 100,
            owner_created: 555,
            is_windows_explorer: true,
            visible: false,
        }
    }

    #[test]
    fn a_matching_record_validates() {
        assert!(safe_to_show(&rec(), &facts()));
    }

    #[test]
    fn a_gone_window_is_never_shown() {
        let f = WindowFacts {
            gone: true,
            ..facts()
        };
        assert!(!safe_to_show(&rec(), &f));
    }

    #[test]
    fn a_recycled_pid_never_validates() {
        // Same pid, different creation time: the pid was reused by another Explorer instance.
        let f = WindowFacts {
            owner_created: 556,
            ..facts()
        };
        assert!(!safe_to_show(&rec(), &f));
    }

    #[test]
    fn a_record_without_creation_time_never_validates() {
        let mut r = rec();
        r.pid_created = 0;
        assert!(!safe_to_show(&r, &facts()));
    }

    #[test]
    fn a_non_explorer_owner_is_never_shown() {
        // The MITM tray host uses the same class name — hiding rules must not confuse it.
        let f = WindowFacts {
            is_windows_explorer: false,
            ..facts()
        };
        assert!(!safe_to_show(&rec(), &f));
    }

    #[test]
    fn a_different_class_is_never_shown() {
        let f = WindowFacts {
            class: "Shell_SecondaryTrayWnd".into(),
            ..facts()
        };
        assert!(!safe_to_show(&rec(), &f));
    }

    #[test]
    fn state_round_trips_through_json() {
        let state = HideState {
            version: STATE_VERSION,
            host_pid: 42,
            host_pid_created: 777,
            pending_restore: true,
            windows: vec![rec()],
        };
        let bytes = serde_json::to_vec(&state).unwrap();
        let back: HideState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(state, back);
    }

    #[test]
    fn state_file_write_read_clear() {
        let dir = std::env::temp_dir().join(format!("coredesk-tbhide-test-{}", std::process::id()));
        let state = HideState {
            version: STATE_VERSION,
            host_pid: 42,
            host_pid_created: 777,
            pending_restore: true,
            windows: vec![rec()],
        };
        write_state(&dir, &state).unwrap();
        let read = read_state(&dir).unwrap().unwrap();
        assert_eq!(read, state);
        clear_state(&dir);
        assert!(matches!(read_state(&dir), Ok(None)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_future_version_is_an_error_not_silence() {
        let dir = std::env::temp_dir().join(format!("coredesk-tbhide-ver-{}", std::process::id()));
        let mut state = HideState {
            version: STATE_VERSION,
            host_pid: 42,
            host_pid_created: 777,
            pending_restore: true,
            windows: vec![],
        };
        write_state(&dir, &state).unwrap();
        state.version = STATE_VERSION + 1;
        // Write the future version manually.
        std::fs::write(state_path(&dir), serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(read_state(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn live_state(pid: u32) -> Option<HideState> {
        Some(HideState {
            version: STATE_VERSION,
            host_pid: pid,
            host_pid_created: process_creation_time(pid)?,
            pending_restore: true,
            windows: vec![],
        })
    }

    #[test]
    fn the_current_process_is_not_dead() {
        let state = live_state(std::process::id()).expect("own process opens");
        assert!(!host_is_dead(&state));
    }

    #[test]
    fn a_never_existing_pid_is_dead() {
        // 0xFFFFFF00 is outside the pid space Windows assigns — nothing ever lives there.
        let state = HideState {
            version: STATE_VERSION,
            host_pid: 0xFFFFFF00,
            host_pid_created: 1,
            pending_restore: true,
            windows: vec![],
        };
        assert!(host_is_dead(&state));
    }

    #[test]
    fn a_killed_child_is_dead_even_while_its_object_lingers() {
        // The zombie regression: a killed process keeps its creation time and stays openable
        // for as long as a handle is held (here: the parent owns the Child handle the whole
        // time) — creation time alone must never mean "alive".
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "ping", "-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let pid = child.id();
        let Some(state) = live_state(pid) else {
            let _ = child.kill();
            let _ = child.wait();
            return; // cannot read the child at all — the test proves nothing on this box
        };
        assert!(!host_is_dead(&state), "the live child must read as alive");
        child.kill().expect("kill ping");
        let _ = child.wait();
        assert!(
            host_is_dead(&state),
            "the killed child is dead even though the object lingers"
        );
    }
}
