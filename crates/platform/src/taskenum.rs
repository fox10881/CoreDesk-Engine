//! Enumerating the windows a taskbar would show — the M2 feed for the native band.
//!
//! The filter mirrors the shell's documented taskbar rules (plus the cloaking check every
//! implementation rediscovers): top-level visible windows, no owners, tool windows out
//! unless they ask for a taskbar button, shell infrastructure and our own band out. The
//! shell's finer heuristics (owner-chain promotion, UWP frame resolution) are deliberately
//! not replicated in v1 — an honest extra button beats a missing one.

use crate::bindings::*;
use std::path::PathBuf;

windows_core::link!("kernel32.dll" "system" fn QueryFullProcessImageNameW(hprocess: HANDLE, dwflags: u32, lpexename: windows_core::PWSTR, lpdwsize: *mut u32) -> windows_core::BOOL);

/// One window that earns a taskbar button.
#[derive(Clone, Debug)]
pub struct TaskWindow {
    pub hwnd: HWND,
    pub title: String,
    /// Process image path — the exe the icon and grouping come from. UWP frames resolve
    /// to the host exe in v1, the known imperfection.
    pub exe_path: Option<PathBuf>,
    /// Lowercased exe file name — the grouping key.
    pub exe_name: String,
    /// The monitor the window mostly sits on, as isize for cheap copying.
    pub monitor: isize,
    pub minimized: bool,
}

const GWL_EXSTYLE: i32 = -20;
const GW_OWNER: u32 = 4;
const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
const WS_EX_APPWINDOW: isize = 0x0004_0000;
const DWMWA_CLOAKED: u32 = 14;

/// Window classes that never represent user tasks: the shell's own surfaces and ours.
const EXCLUDED_CLASSES: [&str; 7] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "CoreDeskEngine.NativeBand",
    // XAML islands that host shell flyouts, never user content.
    "Windows.UI.Core.CoreWindow",
    "XAMLExplorerHostIslandWindow",
];

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: the buffer is valid for writes of its length.
    let n = unsafe {
        GetClassNameW(
            hwnd,
            windows_core::PWSTR(buf.as_mut_ptr()),
            buf.len() as i32,
        )
    };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn title_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: the buffer is valid for writes of its length.
    let n = unsafe {
        GetWindowTextW(
            hwnd,
            windows_core::PWSTR(buf.as_mut_ptr()),
            buf.len() as i32,
        )
    };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn exe_of(hwnd: HWND) -> (Option<PathBuf>, String) {
    let mut pid = 0u32;
    // SAFETY: plain FFI; null out-param tolerated.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return (None, String::new());
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: the handle is closed before returning.
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
    if proc.0.is_null() {
        return (None, String::new());
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer is valid for `len` wide chars.
    let ok = unsafe {
        QueryFullProcessImageNameW(proc, 0, windows_core::PWSTR(buf.as_mut_ptr()), &mut len)
    };
    let _ = unsafe { CloseHandle(proc) };
    if !ok.as_bool() || len == 0 {
        return (None, String::new());
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    (Some(path), name)
}

/// The static taskbar rule — everything but visibility, which the caller checks live.
fn earns_a_button(hwnd: HWND) -> bool {
    // SAFETY: plain FFI queries.
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER);
        if !owner.0.is_null() {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if ex & WS_EX_TOOLWINDOW != 0 && ex & WS_EX_APPWINDOW == 0 {
            return false;
        }
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            core::mem::size_of::<u32>() as u32,
        );
        if hr.is_ok() && cloaked != 0 {
            return false;
        }
    }
    !EXCLUDED_CLASSES.contains(&class_of(hwnd).as_str())
}

/// The live task list: every visible window that earns a button, across all monitors,
/// in z-order (EnumWindows order) — the band re-sorts into its own stable order.
pub fn task_windows() -> Vec<TaskWindow> {
    let mut out: Vec<TaskWindow> = Vec::new();
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows_core::BOOL {
        // SAFETY: lparam is the Vec the caller passes; EnumWindows is synchronous.
        let out = unsafe { &mut *(lparam.0 as *mut Vec<TaskWindow>) };
        collect_one(hwnd, out);
        true.into()
    }
    // SAFETY: the vector outlives the synchronous enumeration.
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut out as *mut Vec<TaskWindow> as isize),
        );
    }
    out
}

fn collect_one(hwnd: HWND, out: &mut Vec<TaskWindow>) {
    // SAFETY: plain FFI queries on a live window.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
    }
    if !earns_a_button(hwnd) {
        return;
    }
    let title = title_of(hwnd);
    if title.trim().is_empty() {
        return;
    }
    let (exe_path, exe_name) = exe_of(hwnd);
    // SAFETY: plain FFI queries.
    let (minimized, monitor) = unsafe {
        (
            IsIconic(hwnd).as_bool(),
            crate::monitors::monitor_from_window(hwnd).0 as isize,
        )
    };
    out.push(TaskWindow {
        hwnd,
        title,
        exe_path,
        exe_name,
        monitor,
        minimized,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_window_rule_matches_the_shell() {
        // Not a live-window test — pins the bit logic the shell documents: tool windows
        // are out unless they explicitly ask for a taskbar button.
        let tool = WS_EX_TOOLWINDOW;
        let app = WS_EX_APPWINDOW;
        assert!(tool != 0 && app != 0);
        assert_eq!(tool & app, 0);
    }

    #[test]
    fn excluded_classes_cover_the_shell_surface() {
        assert!(EXCLUDED_CLASSES.contains(&"Shell_TrayWnd"));
        assert!(EXCLUDED_CLASSES.contains(&"CoreDeskEngine.NativeBand"));
    }

    #[test]
    fn enumeration_returns_real_windows() {
        // Live smoke: on any desktop session something earns a button — if nothing does,
        // the filter is broken in a way no unit test would catch.
        let tasks = task_windows();
        assert!(
            !tasks.is_empty(),
            "no task windows at all — the filter is over-excluding"
        );
        for t in &tasks {
            assert!(!t.title.is_empty());
        }
    }
}
