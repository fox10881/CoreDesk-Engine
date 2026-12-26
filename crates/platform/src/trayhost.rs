//! The tray MITM host — a window of class `Shell_TrayWnd` that sits first in z-order so
//! `Shell_NotifyIcon` senders reach us, forwards every message to Explorer's real tray
//! untouched, and mirrors the icon set for the band. Architecture follows rustyfiles'
//! trayhost (MIT, github.com/gelenmedya/rustyfiles) — this is the lean v1: capture,
//! forward, mirror, click. Overflow ordering, adoption heuristics and the appbar service
//! are documented gaps, not accidents.
//!
//! Safety model: everything runs on the creating thread; the window procedure reaches the
//! model through `GWLP_USERDATA`. Forwarding never trusts a parse — the raw bytes go to
//! Explorer whatever the parser says, and the model updates only from successful parses.

use crate::bindings::*;
use crate::tray_wire::forward::{decide, Action, PickPolicy, SelfIdentity, WindowInfo};
use crate::tray_wire::notify::{nif, Nim};
use crate::tray_wire::{parse_copydata, sign_extend_handle, TrayRequest};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const WM_COPYDATA: u32 = 0x004A;
const WM_DESTROY_MSG: u32 = 0x0002;
const SMTO_ABORTIFHUNG: u32 = 0x0002;
/// shell32's own wait for the taskbar — a shorter one fails calls that would
/// have succeeded while Explorer still processes the message (double-add).
const FORWARD_TIMEOUT_MS: u32 = 4000;
const GWLP_USERDATA: i32 = -21;

windows_core::link!("user32.dll" "system" fn SendNotifyMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> windows_core::BOOL);
windows_core::link!("user32.dll" "system" fn AllowSetForegroundWindow(pid: u32) -> windows_core::BOOL);
windows_core::link!("kernel32.dll" "system" fn QueryFullProcessImageNameW(hprocess: HANDLE, dwflags: u32, lpexename: windows_core::PWSTR, lpdwsize: *mut u32) -> windows_core::BOOL);

/// Stable identity of one tray icon: the GUID when the sender uses one,
/// else the owning window + id pair.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrayKey {
    Guid([u8; 16]),
    HwndId(u32, u32),
}

/// One mirrored tray icon as the band renders it.
#[derive(Clone, Debug)]
pub struct TrayIcon {
    pub key: TrayKey,
    /// The wire handle widened — owned by the sender's process; the renderer
    /// copies pixels eagerly because the owner can destroy it at any time.
    pub hicon: isize,
    pub tip: String,
    pub callback_message: u32,
    pub version: crate::tray_wire::IconVersion,
    /// Whether `NIM_SETVERSION` ever arrived for this icon — the wire default
    /// means "never told", which packs clicks DIFFERENTLY from a real version 0
    /// (rustyfiles issue 22: a bare v0 click is dead to v3/v4 programs).
    pub version_known: bool,
    pub hidden: bool,
    pub owner_hwnd: u32,
    pub uid: u32,
}

#[derive(Default)]
struct Model {
    icons: HashMap<TrayKey, TrayIcon>,
    /// Insertion order for a stable strip — z-order churn must never reorder it.
    order: Vec<TrayKey>,
}

impl Model {
    fn apply(&mut self, req: &crate::tray_wire::notify::NotifyIconRequest) {
        let d = &req.data;
        let key = if d.guid.0.iter().any(|b| *b != 0) && (d.flags & nif::GUID != 0) {
            TrayKey::Guid(d.guid.0)
        } else {
            TrayKey::HwndId(d.hwnd, d.uid)
        };
        match req.message {
            Nim::Add => {
                let icon = TrayIcon {
                    key: key.clone(),
                    hicon: sign_extend_handle(d.icon),
                    tip: d.tip.clone(),
                    callback_message: d.callback_message,
                    version: crate::tray_wire::IconVersion::default(),
                    version_known: false,
                    hidden: d.state & 1 != 0,
                    owner_hwnd: d.hwnd,
                    uid: d.uid,
                };
                if !self.order.contains(&key) {
                    self.order.push(key.clone());
                }
                self.icons.insert(key, icon);
            }
            Nim::Modify => {
                if let Some(icon) = self.icons.get_mut(&key) {
                    if d.flags & nif::ICON != 0 {
                        icon.hicon = sign_extend_handle(d.icon);
                    }
                    if d.flags & nif::TIP != 0 {
                        icon.tip = d.tip.clone();
                    }
                    if d.flags & nif::MESSAGE != 0 {
                        icon.callback_message = d.callback_message;
                    }
                    if d.flags & nif::STATE != 0 {
                        icon.hidden = d.state & d.state_mask & 1 != 0;
                    }
                }
                // Modify-of-unknown is NOT adopted as add in v1 — rustyfiles'
                // adoption heuristic is a documented gap, not an oversight.
            }
            Nim::Delete => {
                self.icons.remove(&key);
                self.order.retain(|k| *k != key);
            }
            Nim::SetVersion => {
                if let Some(icon) = self.icons.get_mut(&key) {
                    icon.version_known = true;
                    icon.version = match d.timeout_or_version {
                        3 => crate::tray_wire::IconVersion::V3,
                        4 => crate::tray_wire::IconVersion::V4,
                        _ => crate::tray_wire::IconVersion::default(),
                    };
                }
            }
            Nim::SetFocus => {}
        }
    }

    fn snapshot(&self) -> Vec<TrayIcon> {
        self.order
            .iter()
            .filter_map(|k| self.icons.get(k))
            .cloned()
            .collect()
    }
}

struct Inner {
    model: Model,
    /// Explorer's real tray — re-resolved when a forward fails (Explorer restart).
    real_tray: Option<HWND>,
    taskbar_created: u32,
}

/// The host handle the app holds — lives on the band's thread.
pub struct TrayHost {
    hwnd: HWND,
    inner: Rc<RefCell<Inner>>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn exe_name_of(pid: u32) -> Option<String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: the handle is closed before returning.
    let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
    if proc.0.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer valid for len wide chars.
    let ok = unsafe { QueryFullProcessImageNameW(proc, 0, windows_core::PWSTR(buf.as_mut_ptr()), &mut len) };
    let _ = unsafe { CloseHandle(proc) };
    if !ok.as_bool() || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some(path.rsplit('\\').next().unwrap_or(&path).to_lowercase())
}

/// Enumerate top-level `Shell_TrayWnd` windows in z-order into the forwarding
/// crate's shape — the pick logic is the ported, tested one.
fn tray_candidates() -> Vec<WindowInfo> {
    let mut out = Vec::new();
    let class = wide("Shell_TrayWnd");
    let mut after: Option<HWND> = None;
    for _ in 0..64 {
        // SAFETY: plain FFI enumeration.
        let h = unsafe {
            FindWindowExW(
                None,
                after,
                windows_core::PCWSTR(class.as_ptr()),
                windows_core::PCWSTR::null(),
            )
        };
        if h.0.is_null() {
            break;
        }
        after = Some(h);
        let mut pid = 0u32;
        // SAFETY: plain FFI query.
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        out.push(WindowInfo {
            hwnd: h.0 as isize,
            class: "Shell_TrayWnd".to_string(),
            pid,
            exe: exe_name_of(pid),
        });
    }
    out
}

impl Drop for TrayHost {
    /// The host window dies with the band: no zombie MITM intercepting icons
    /// for a tray that no longer displays them.
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: null first — WM_DESTROY fires synchronously inside the
            // destroy call, and no message may touch the freeing model after.
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl TrayHost {
    /// Creates the host window and announces `TaskbarCreated` so well-behaved
    /// apps re-add their icons to us. Must run on the thread that pumps the
    /// band's messages — the window lives and dies with the band.
    pub fn create() -> Option<Rc<TrayHost>> {
        let class = wide("Shell_TrayWnd");
        // SAFETY: plain FFI; module handle of our own exe.
        let hinst = unsafe { GetModuleHandleW(windows_core::PCWSTR::null()) };
        let mut wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(host_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE(hinst.0),
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: windows_core::PCWSTR::null(),
            lpszClassName: windows_core::PCWSTR(class.as_ptr()),
            hIconSm: HICON::default(),
        };
        // SAFETY: registration is idempotent for us — ERROR_CLASS_ALREADY_EXISTS
        // (a second band lifetime) is fine, the class shape never changes.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom.0 == 0 {
            tracing::warn!(error = ?std::io::Error::last_os_error(), "trayhost: class registration failed");
        }
        wc.lpszClassName = windows_core::PCWSTR::null();

        const WS_POPUP: u32 = 0x8000_0000;
        const WS_EX_TOPMOST: u32 = 0x8;
        const WS_EX_TOOLWINDOW: u32 = 0x80;
        const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
        const WS_EX_LAYERED: u32 = 0x0008_0000;
        const WS_EX_TRANSPARENT: u32 = 0x20;
        // SAFETY: plain FFI creation; no create-param is passed — the model
        // wiring happens after, through SetWindowLongPtrW.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                windows_core::PCWSTR(class.as_ptr()),
                windows_core::PCWSTR(class.as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(HINSTANCE(hinst.0)),
                None,
            )
        };
        if hwnd.0.is_null() {
            tracing::warn!(error = ?std::io::Error::last_os_error(), "trayhost: host window creation failed");
            return None;
        }
        // Zero alpha: present in z-order — so `FindWindow` hits us before
        // Explorer's tray — while never painting a pixel. The probe-validated
        // shape on this machine (tray-probe.log: "OURS-WINNING").
        const LWA_ALPHA: u32 = 0x2;
        // SAFETY: plain FFI on our own window.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        }

        // SAFETY: plain FFI registration query.
        let taskbar_created = unsafe { RegisterWindowMessageW(wid_ptr("TaskbarCreated")) };
        let host = Rc::new(TrayHost {
            hwnd,
            inner: Rc::new(RefCell::new(Inner {
                model: Model::default(),
                real_tray: None,
                taskbar_created,
            })),
        });
        // The wndproc reaches the model through userdata — a NON-OWNING pointer:
        // the app's Rc is the only owner, `Drop` destroys the window before the
        // memory can free, and WM_DESTROY nulls the slot against any external
        // destruction order. An owning clone here would keep the count above
        // zero forever and leak every band lifetime (the self-reference trap).
        // SAFETY: the pointed-to allocation is stable for the Rc's life.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&host) as isize);
        }
        tracing::info!(hwnd = hwnd.0 as isize, "trayhost: host window up");
        host.resolve_real_tray();
        host.announce();
        Some(host)
    }

    fn resolve_real_tray(&self) {
        let candidates = tray_candidates();
        let me = SelfIdentity {
            hwnd: self.hwnd.0 as isize,
            pid: std::process::id(),
            exe: "coredesk.exe".to_string(),
        };
        if let Action::Forward { target: real } = decide(&candidates, &me, PickPolicy::default()) {
            self.inner.borrow_mut().real_tray = Some(HWND(real as *mut core::ffi::c_void));
            tracing::info!(real = real, "trayhost: forwarding to explorer's tray");
        } else {
            tracing::warn!("trayhost: no explorer tray found — senders get refused");
        }
    }

    /// `TaskbarCreated` to every top-level window — the standard replacement-shell
    /// announcement; apps that listen re-add their icons to the z-first tray (us).
    fn announce(&self) {
        let msg = self.inner.borrow().taskbar_created;
        if msg == 0 {
            return;
        }
        // SAFETY: plain FFI broadcast; no pointers cross.
        unsafe {
            let _ = SendNotifyMessageW(HWND(-1isize as *mut core::ffi::c_void), msg, 0, 0);
        }
        tracing::info!("trayhost: TaskbarCreated broadcast sent");
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn snapshot(&self) -> Vec<TrayIcon> {
        self.inner.borrow().model.snapshot()
    }

    /// Delivers a host event (left/right click…) to the icon's owner: the full
    /// callback sequence for its wire version, in order, posted to the
    /// registered callback message. Version-unknown icons get the hybrid
    /// packing — v0 button messages plus the one v4 trigger — the rustyfiles
    /// answer to "right click does nothing" (their issue 22).
    pub fn deliver(icon: &TrayIcon, ev: crate::tray_wire::click::HostEvent, anchor: crate::tray_wire::Point) {
        use crate::tray_wire::click::{callbacks, callbacks_unknown, grants_foreground, ClickOptions, IconRef};
        if icon.callback_message == 0 {
            return;
        }
        let reference = IconRef {
            uid: icon.uid,
            version: icon.version,
        };
        let opts = ClickOptions::default();
        let queue = if icon.version_known {
            callbacks(reference, ev, anchor, opts)
        } else {
            callbacks_unknown(icon.uid, ev, anchor, opts)
        };
        if queue.is_empty() {
            return;
        }
        let hwnd = HWND(sign_extend_handle(icon.owner_hwnd) as *mut core::ffi::c_void);
        // SAFETY: plain FFI posts; values are the wire packing, no pointers.
        unsafe {
            if grants_foreground(ev) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 {
                    // The foreground courtesy the SDK documents: tray owners may
                    // need to pop a window in answer — allow them first.
                    let _ = AllowSetForegroundWindow(pid);
                }
            }
            for cb in queue {
                let _ = PostMessageW(Some(hwnd), icon.callback_message, WPARAM(cb.wparam), LPARAM(cb.lparam));
            }
        }
    }
}

fn wid_ptr(s: &str) -> windows_core::PCWSTR {
    // The registration/copydata call sites are synchronous — a thread-local
    // scratch buffer keeps the wide string alive for exactly the call.
    thread_local! {
        static SCRATCH: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    }
    SCRATCH.with(|cell| {
        let mut b = cell.borrow_mut();
        b.clear();
        b.extend(s.encode_utf16().chain(std::iter::once(0)));
        windows_core::PCWSTR(b.as_ptr())
    })
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA {
        return LRESULT(handle_copydata(hwnd, wparam, lparam) as isize);
    }
    if msg == WM_DESTROY_MSG {
        // Null the non-owning userdata pointer — after destruction it dangles.
        // SAFETY: plain FFI on the dying window.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    }
    // SAFETY: default processing for everything else.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn handle_copydata(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> usize {
    #[repr(C)]
    struct CopyData {
        dw_data: usize,
        cb_data: u32,
        lp_data: *const u8,
    }
    // SAFETY: the copydata marshaling guarantees the struct and payload live
    // for the duration of this synchronous in-thread call.
    let cds = unsafe { &*(lparam.0 as *const CopyData) };
    if !cds.lp_data.is_null() && cds.cb_data > 0 {
        let bytes = unsafe { core::slice::from_raw_parts(cds.lp_data, cds.cb_data as usize) };
        // Parse to update the mirror — never to decide delivery: whatever the
        // parser says, the raw bytes still go to Explorer.
        if let Ok(TrayRequest::Icon(req)) = parse_copydata(cds.dw_data, bytes) {
            with_host(hwnd, |host| {
                host.inner.borrow_mut().model.apply(&req);
                tracing::info!(
                    message = req.message.name(),
                    uid = req.data.uid,
                    tip = %req.data.tip,
                    icons = host.inner.borrow().model.order.len(),
                    "trayhost: model applied"
                );
            });
        } else {
            tracing::info!(dw_data = cds.dw_data, cb_data = cds.cb_data, "trayhost: unparsed copydata");
        }
    }
    forward_raw(hwnd, wparam, lparam)
}

fn forward_raw(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> usize {
    let real = with_host(hwnd, |host| host.inner.borrow().real_tray).flatten();
    let Some(real) = real else {
        return 0;
    };
    let mut result: usize = 0;
    // SAFETY: forwarding the marshaled copydata verbatim — the timeout keeps a
    // hung Explorer from hanging every tray sender in the system.
    let sent = unsafe {
        SendMessageTimeoutW(
            real,
            WM_COPYDATA,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            FORWARD_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    if sent.0 == 0 {
        // Explorer may have restarted — re-resolve once, and treat this
        // delivery as failed rather than silently dropping it.
        tracing::info!("trayhost: forward failed — re-resolving explorer's tray");
        with_host(hwnd, |host| host.resolve_real_tray());
        return 0;
    }
    tracing::info!(result, "trayhost: forwarded to explorer");
    result
}

fn with_host<R>(hwnd: HWND, f: impl FnOnce(&TrayHost) -> R) -> Option<R> {
    // SAFETY: userdata holds the Rc pointer for the window's lifetime.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if ptr == 0 {
        return None;
    }
    let host = unsafe { &*(ptr as *const TrayHost) };
    Some(f(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_add_modify_delete_cycle() {
        use crate::tray_wire::notify::{DataTier, Nim, NotifyIconData, NotifyIconRequest};
        let mut m = Model::default();
        let data = |uid: u32, tip: &str| NotifyIconData {
            cb_size: 0,
            hwnd: 0x1000,
            uid,
            flags: nif::ICON | nif::TIP | nif::MESSAGE,
            callback_message: 0x8000,
            icon: 0x42,
            tip: tip.to_string(),
            state: 0,
            state_mask: 0,
            info: String::new(),
            timeout_or_version: 0,
            info_title: String::new(),
            info_flags: 0,
            guid: crate::tray_wire::WireGuid::default(),
            balloon_icon: 0,
            tier: DataTier::Full,
        };
        let req = |message: Nim, uid: u32, tip: &str| NotifyIconRequest {
            message,
            data: data(uid, tip),
            trailing_len: 0,
            trailing_word: None,
        };
        m.apply(&req(Nim::Add, 7, "one"));
        m.apply(&req(Nim::Add, 8, "two"));
        assert_eq!(m.snapshot().len(), 2);
        assert_eq!(m.snapshot()[0].tip, "one");
        // insertion order is stable regardless of z-order churn
        m.apply(&req(Nim::Modify, 7, "one-renamed"));
        let snap = m.snapshot();
        assert_eq!(snap[0].tip, "one-renamed");
        assert_eq!(snap[1].tip, "two");
        m.apply(&req(Nim::Delete, 7, ""));
        let snap = m.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].tip, "two");
    }

    #[test]
    fn guid_keyed_when_flagged() {
        use crate::tray_wire::notify::{DataTier, Nim, NotifyIconData, NotifyIconRequest};
        let mut m = Model::default();
        let mut guid = crate::tray_wire::WireGuid::default();
        guid.0[0] = 1;
        m.apply(&NotifyIconRequest {
            message: Nim::Add,
            data: NotifyIconData {
                cb_size: 0,
                hwnd: 0x1000,
                uid: 1,
                flags: nif::GUID | nif::ICON,
                callback_message: 0,
                icon: 0x42,
                tip: String::new(),
                state: 0,
                state_mask: 0,
                info: String::new(),
                timeout_or_version: 0,
                info_title: String::new(),
                info_flags: 0,
                guid,
                balloon_icon: 0,
                tier: DataTier::Full,
            },
            trailing_len: 0,
            trailing_word: None,
        });
        assert!(matches!(m.snapshot()[0].key, TrayKey::Guid(_)));
    }
}
