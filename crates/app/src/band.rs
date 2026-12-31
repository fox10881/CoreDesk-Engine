//! The native band: CoreDesk's own taskbar surface, drawn from scratch while
//! Explorer's real taskbar stays hidden-but-alive underneath (design:
//! `docs/NATIVE_TASKBAR.md`, milestone M1). Architecture is the taskbar
//! widget's, grown to a full-width strip: one `WS_POPUP | WS_EX_NOACTIVATE`
//! window composited through a [`Panel`], parked over the strip the hidden
//! taskbar still reserves in the work area.
//!
//! M1 scope — the structural bar:
//! - bar material, edge hairline, start button (themed image or fallback
//!   logo) and a clock, all distilled from the active taskbar style by
//!   [`coredesk_core::band_style`];
//! - clicks drive the *native* flyouts, which keep their own injected
//!   styling untouched: start toggles with a lone `LWin` injection, the
//!   clock opens the notification center (`Win+N`);
//! - a fullscreen window covering the strip hides the band (same rule the
//!   resource widget applies — a game must never see it).
//!
//! What M1 deliberately lacks: task buttons (M2), tray icons (M3), jump
//! lists (M4). The empty center/right areas are honest blank bar.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use coredesk_core::band_style::{BandStyle, Material};
use coredesk_platform::window::{
    self, ClassOptions, MessageHandler, Window, WindowBuilder, WindowClass, style,
};
use coredesk_platform::{HWND, RECT, desktop, monitors, msg, taskbar_area};
use coredesk_render::{
    Bitmap, ColorF, FontWeight, Panel, ParagraphAlignment, Rect, RenderStack, RoundedRect,
    TextAlignment, TextFormat, TextLayout, Vector2,
};
use windows_composition::{ContainerVisual, DesktopWindowTarget};
use windows_core::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewPanel {
    Start,
    Notifications,
    Controls,
}

pub trait BandEvents {
    fn window_gone(&self, hwnd: HWND);
    fn device_lost(&self);
    fn preview_panel(&self, _bar: HWND, _panel: PreviewPanel) {}
}

pub const BAND_CLASS: &str = "CoreDeskEngine.NativeBand";

const TIMER_TICK: usize = 1;
const TIMER_TRACK: usize = 2;
const TIMER_PEEK: usize = 3;
/// Hover dwell before the live preview opens — the shell's own ballpark.
const PEEK_DELAY_MS: u32 = 450;
const PEEK_WIDTH_DIP: f32 = 280.0;
const PEEK_MAX_HEIGHT_DIP: f32 = 200.0;
/// Dark frame COLORREF (0x00BBGGRR) behind the thumbnail's 2 px inset.
const PEEK_FRAME_COLOR: u32 = 0x00202020;
/// Custom band messages posted by the peek window's own minimal handler.
const WM_PEEK_CLICK: u32 = 32768 + 42; // WM_APP + 42
const WM_PEEK_LEAVE: u32 = 32768 + 43; // WM_APP + 43
const TICK_MS: u32 = 1_000;
const TRACK_MS: u32 = 500;

/// Fallback strip height in DIPs when the hidden taskbar's rect cannot be
/// read (Explorer mid-restart) — the stock Windows 11 taskbar height.
const FALLBACK_HEIGHT_DIP: f32 = 48.0;
/// Clock strip width in DIPs — room for "11:59 PM" over a short date.
const CLOCK_WIDTH_DIP: f32 = 78.0;
/// Padding between the clock text and the screen edge.
const CLOCK_MARGIN_DIP: f32 = 10.0;
/// Gap between task buttons in DIPs.
const TASK_BTN_GAP_DIP: f32 = 4.0;
/// Task icon edge in DIPs.
const TASK_ICON_DIP: f32 = 22.0;
/// Tray icon edge in DIPs.
const TRAY_ICON_DIP: f32 = 18.0;
/// Gap between tray icons in DIPs.
const TRAY_GAP_DIP: f32 = 6.0;
/// Overflow chevron width in DIPs — the strip-left doorway to hidden icons.
const OVERFLOW_CHEVRON_DIP: f32 = 18.0;
/// Breathing room between the tray strip and the clock.
const TRAY_CLOCK_PAD_DIP: f32 = 8.0;
/// A status-cluster glyph's edge in DIPs.
const STATUS_ICON_DIP: f32 = 18.0;
/// Gap between status glyphs in DIPs — tighter than tray icons; they read as one unit.
const STATUS_GAP_DIP: f32 = 3.0;
/// Gap between the tray strip and the status cluster in DIPs.
const TRAY_CLUSTER_PAD_DIP: f32 = 8.0;
/// Status poll cadence — volume/mute must feel live, but each poll is a COM roundtrip.
const STATUS_POLL_MS: u128 = 2_000;

/// What a click/hover hit: the band's interactive regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    Start,
    Clock,
    Bar,
    /// A task button — the payload indexes `Core::tasks` at hit time.
    Task(usize),
    Pin(usize),
    NextPage(usize, usize),
    /// A tray icon — indexes `Core::tray_icons`.
    Tray(usize),
    /// A system-status glyph — volume/network/battery.
    Status(StatusKind),
    /// The tray-overflow chevron — hidden icons' only doorway.
    Overflow,
}

/// The system indicators Win11 never exposes as tray icons — the band owns them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusKind {
    Network,
    Volume,
    Battery,
}

/// The newest status poll — refreshed on the track timer, throttled inside.
struct StatusState {
    /// Master volume percent + mute of the default render endpoint.
    volume: Option<(u8, bool)>,
    network: bool,
    /// Charge percent — `None` on battery-less desktops (the slot hides then).
    battery: Option<u8>,
    polled_at: std::time::Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonId {
    Pin(usize),
    Window(HWND),
}

fn move_button(order: &mut Vec<ButtonId>, from: ButtonId, to: ButtonId) {
    if let (Some(a), Some(b)) = (
        order.iter().position(|id| *id == from),
        order.iter().position(|id| *id == to),
    ) {
        let item = order.remove(a);
        order.insert(b, item);
    }
}

#[test]
fn drag_moves_without_swapping_neighbors_or_resurrecting_closed_buttons() {
    use ButtonId::Pin;
    let mut order = vec![Pin(0), Pin(1), Pin(2)];
    move_button(&mut order, Pin(0), Pin(2));
    move_button(&mut order, Pin(8), Pin(0));
    assert_eq!(order, [Pin(1), Pin(2), Pin(0)]);
}

/// Jump-menu command ids — small and private to the band's right-click path.
const JL_OPEN: usize = 1;
const JL_PIN: usize = 2;
const JL_UNPIN: usize = 3;
const JL_RESTORE: usize = 10;
const JL_MINIMIZE: usize = 11;
const JL_MAXIMIZE: usize = 12;
const JL_CLOSE: usize = 13;
/// Win+X menu ids start here — clear of every jump-list command above, with
/// the flat item index encoded after the base.
const WINX_BASE: usize = 100;
/// Tray-overflow menu ids — the flat hidden-icon index follows the base.
const OV_BASE: usize = 500;

/// `WM_SYSCOMMAND` verbs the menu forwards to the task window (winuser.h).
const SC_RESTORE_CMD: usize = 0xF120;
const SC_MINIMIZE_CMD: usize = 0xF020;
const SC_MAXIMIZE_CMD: usize = 0xF030;
const SC_CLOSE_CMD: usize = 0xF060;
const WM_SYSCOMMAND_MSG: u32 = 0x0112;

/// Drops the cached pin-store fingerprint through the band's shared core, so the
/// next track tick rebuilds pins immediately instead of within the poll window.
fn core_force_pin_rescan(core: &Rc<RefCell<Core>>) {
    core.borrow_mut().pins_sig = None;
}

/// Deletes the pin-store `.lnk` whose shortcut target is `exe` — unpinning a
/// running app without knowing which link file claims it.
fn unpin_matching(exe: &Path) {
    let exe = exe.to_string_lossy();
    for link in taskbar_pin_links() {
        let matches = coredesk_platform::shell::shortcut_target(&link)
            .is_some_and(|target| target.eq_ignore_ascii_case(&exe));
        if matches {
            let _ = std::fs::remove_file(&link);
        }
    }
}

struct Pin {
    link: PathBuf,
    target: Option<String>,
    key: String,
}

/// `%APPDATA%\\Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar` —
/// Explorer's own pin store. The band shows what the user already pinned from day one,
/// alphabetically by link name: the taskbar's visual order lives in an undocumented
/// registry blob, so the band's own drag-reorder is the ordering of record.
fn taskbar_pins_dir() -> Option<PathBuf> {
    coredesk_platform::shell::roaming_appdata().map(|roaming| {
        roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar")
    })
}

/// FNV-1a over the sorted (name, length, mtime) of every `.lnk` in the store — cheap
/// enough for the track timer, exact enough that a pin/unpin/rename always rebuilds.
fn pins_signature(dir: &Path) -> u64 {
    let mut entries: Vec<(String, u64, u128)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            let (len, mtime) = entry
                .metadata()
                .ok()
                .and_then(|m| {
                    let modified = m.modified().ok()?;
                    let nanos = modified
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()?
                        .as_nanos();
                    Some((m.len(), nanos))
                })
                .unwrap_or((0, 0));
            entries.push((entry.file_name().to_string_lossy().into_owned(), len, mtime));
        }
    }
    entries.sort();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for (name, len, mtime) in entries {
        for byte in name
            .as_bytes()
            .iter()
            .copied()
            .chain(len.to_le_bytes())
            .chain(mtime.to_le_bytes())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// The sorted `.lnk` set currently in the pin store.
fn taskbar_pin_links() -> Vec<PathBuf> {
    let mut links: Vec<PathBuf> = taskbar_pins_dir()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
                .collect()
        })
        .unwrap_or_default();
    links.sort();
    links
}

/// The live hover preview: one small topmost window DWM composites the
/// hovered task's content into. The window is reused across targets — only
/// the thumbnail registration (per source window) is rebuilt. `shared_target`
/// lets the window's own minimal handler know which task it currently shows
/// without borrowing the band's core.
struct Peek {
    window: std::rc::Rc<window::Window>,
    thumb: Option<coredesk_platform::dwm::LiveThumbnail>,
    target: Option<HWND>,
}

struct Core {
    window: Option<Window>,
    _target: Option<DesktopWindowTarget>,
    root: Option<ContainerVisual>,
    panel: Option<Panel>,
    style: BandStyle,
    /// Decoded start-button image (premultiplied BGRA), scaled for the strip.
    start_img: Option<coredesk_render::Image>,
    /// Uploaded bitmap of `start_img` — invalidated on device loss.
    start_bmp: Option<Bitmap>,
    /// Cached clock formats (rebuilt on DPI change).
    fmt: Option<(TextFormat, TextFormat)>,
    /// Where the decoded start image came from — re-decoded on DPI change.
    start_path: Option<PathBuf>,
    hover: Option<Region>,
    pressed: Option<Region>,
    occluded: bool,
    /// The guarded hide session over Explorer's real taskbars — owned here so
    /// the strip's own 500 ms track timer is the keeper: a respawned
    /// Explorer's fresh taskbar is re-hidden within half a second wherever
    /// it appears. Restored when the window closes.
    hidden: Option<coredesk_platform::taskbar_hide::HiddenTaskbars>,
    preview: bool,
    pins: Vec<Pin>,
    /// Fingerprint of the pin store's `.lnk` set at the last scan (`None`:
    /// never scanned — the first track tick always scans). Pins rebuild only
    /// when the set on disk actually changes.
    pins_sig: Option<u64>,
    /// Track-tick counter throttling the pin-store re-scan.
    pin_scan: u32,
    /// The product's config directory in production — the pin-order file's
    /// home. `None` in preview, where nothing persists.
    config_dir: Option<PathBuf>,
    task_page: usize,
    button_order: Vec<ButtonId>,
    preview_regions: Vec<RECT>,
    guard: Option<String>,
    events: Box<dyn BandEvents>,
    dpi: u32,
    device_lost: bool,
    /// The live task list feeding the middle strip — refreshed on the 500 ms
    /// track timer, in the stable order the band first saw each window.
    tasks: Vec<coredesk_platform::taskenum::TaskWindow>,
    /// Decoded icons by exe key — extracted once per app, forever cached.
    icons: std::collections::HashMap<String, Option<coredesk_render::Image>>,
    /// Uploaded per-app bitmaps — invalidated with the device.
    icon_bmps: std::collections::HashMap<String, Bitmap>,
    /// The window holding the foreground — the active button's highlight.
    foreground: HWND,
    /// The tray MITM host — created with the window, destroyed with it.
    tray_host: Option<std::rc::Rc<coredesk_platform::trayhost::TrayHost>>,
    /// The mirrored tray icons, newest snapshot.
    tray_icons: Vec<coredesk_platform::trayhost::TrayIcon>,
    /// Decoded tray pixels by icon key — re-decoded when the handle changes.
    tray_pix: std::collections::HashMap<
        coredesk_platform::trayhost::TrayKey,
        (isize, Option<coredesk_render::Image>),
    >,
    /// Uploaded tray bitmaps — invalidated with the device.
    tray_bmps: std::collections::HashMap<coredesk_platform::trayhost::TrayKey, Bitmap>,
    /// The status cluster's newest poll.
    status: Option<StatusState>,
    /// The live hover-preview window state — built lazily on first dwell.
    peek: Option<Peek>,
    /// The window-class registration the peek window is created from — kept
    /// alive beside it.
    peek_class: Option<WindowClass>,
    /// When the current hover region was entered — the dwell clock.
    hover_since: Option<(Region, std::time::Instant)>,
}

/// The app-facing handle — `Rc` state lives on the window's thread.
pub struct BandHost {
    class: WindowClass,
    stack: Rc<RenderStack>,
    core: Rc<RefCell<Core>>,
}

impl BandHost {
    pub fn register_class() -> Result<WindowClass> {
        WindowClass::register(BAND_CLASS, ClassOptions::default())
    }

    pub fn new(
        class: WindowClass,
        stack: Rc<RenderStack>,
        events: impl BandEvents + 'static,
    ) -> Self {
        Self {
            class,
            stack,
            core: Rc::new(RefCell::new(Core {
                window: None,
                _target: None,
                root: None,
                panel: None,
                style: BandStyle::default(),
                start_img: None,
                start_bmp: None,
                fmt: None,
                start_path: None,
                hover: None,
                pressed: None,
                // Born hidden and *treated as* hidden: `set_occluded` only acts on
                // transitions, so a `false` here would never show the strip — the
                // first track tick's `set_occluded(false)` is the show.
                occluded: true,
                hidden: None,
                preview: false,
                pins: Vec::new(),
                pins_sig: None,
                pin_scan: 0,
                config_dir: None,
                task_page: 0,
                button_order: Vec::new(),
                preview_regions: Vec::new(),
                guard: None,
                events: Box::new(events),
                dpi: 96,
                device_lost: false,
                tasks: Vec::new(),
                icons: std::collections::HashMap::new(),
                icon_bmps: std::collections::HashMap::new(),
                foreground: HWND::default(),
                tray_host: None,
                tray_icons: Vec::new(),
                tray_pix: std::collections::HashMap::new(),
                tray_bmps: std::collections::HashMap::new(),
                status: None,
                peek: None,
                peek_class: None,
                hover_since: None,
            })),
        }
    }

    pub fn is_open(&self) -> bool {
        let c = self.core.borrow();
        c.window.is_some() && (c.preview || c.guard.is_some())
    }

    /// Opens the band over the strip the hidden taskbar reserves, then hides
    /// the real taskbar through the guarded layer. `image_path` is the style's
    /// start-button PNG resolved to disk; decode failures degrade to the
    /// fallback logo, never block the bar. The caller must arm the crash
    /// watchdog *before* calling — a hidden taskbar without a guardian is the
    /// one ordering the design forbids (docs/NATIVE_TASKBAR.md §3.1).
    pub fn open(
        &self,
        style: BandStyle,
        image_path: Option<PathBuf>,
        config_dir: PathBuf,
        ready: String,
    ) -> Result<()> {
        self.open_surface(style, image_path, Some((config_dir, ready)))
    }

    /// Standalone preview never takes ownership of Explorer's strip or icons.
    #[allow(dead_code)]
    pub fn preview(
        &self,
        style: BandStyle,
        image: Option<PathBuf>,
        links: Vec<PathBuf>,
    ) -> Result<()> {
        self.open_surface(style, image, None)?;
        let mut c = self.core.borrow_mut();
        for link in links {
            let pin = c.pin_from_link(link);
            c.pins.push(pin);
        }
        c.refresh_tasks();
        c.refresh_status();
        c.tick();
        Ok(())
    }

    fn open_surface(
        &self,
        style: BandStyle,
        image_path: Option<PathBuf>,
        config_dir: Option<(PathBuf, String)>,
    ) -> Result<()> {
        self.close();
        {
            let mut c = self.core.borrow_mut();
            c.preview = config_dir.is_none();
            c.config_dir = config_dir.as_ref().map(|(dir, _)| dir.clone());
            c.style = style;
            c.start_path = image_path;
            c.start_img = c
                .start_path
                .as_ref()
                .and_then(|p| decode_start_image(p, c.dpi));
            c.start_bmp = None;
            c.fmt = None;
            c.hover = None;
            c.pressed = None;
            c.occluded = false;
        }

        let Some(rect) = self.core.borrow().surface_rect() else {
            tracing::warn!("band: no taskbar strip found — not spawned");
            return Ok(());
        };

        let core = self.core.clone();
        let handler: MessageHandler = Box::new(
            move |hwnd: HWND, message: u32, wparam: usize, lparam: isize| -> Option<isize> {
                // Hit-testing never waits on the engine borrow.
                if message == msg::WM_NCHITTEST {
                    return Some(msg::HTCLIENT);
                }
                let mut c = match core.try_borrow_mut() {
                    Ok(c) => c,
                    Err(_) => return None,
                };
                match message {
                    msg::WM_TIMER => {
                        match wparam {
                            TIMER_TICK => c.tick(),
                            TIMER_TRACK => c.track(),
                            TIMER_PEEK => {
                                if let Some(w) = c.window.as_ref() {
                                    w.kill_timer(TIMER_PEEK);
                                }
                                c.update_peek();
                            }
                            _ => {}
                        }
                        Some(0)
                    }
                    msg::WM_MOUSEMOVE => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        c.mouse_move(x, y);
                        Some(0)
                    }
                    msg::WM_MOUSELEAVE => {
                        c.hover = None;
                        c.hover_since = None;
                        if let Some(w) = c.window.as_ref() {
                            w.kill_timer(TIMER_PEEK);
                        }
                        c.update_peek();
                        c.tick();
                        Some(0)
                    }
                    msg::WM_LBUTTONDOWN => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let region = c.region_at(x, y);
                        if matches!(region, Some(Region::Pin(_) | Region::Task(_))) {
                            window::set_capture(hwnd);
                        }
                        c.pressed = region;
                        c.tick();
                        Some(0)
                    }
                    msg::WM_CAPTURECHANGED => {
                        c.pressed = None;
                        c.tick();
                        Some(0)
                    }
                    m if m == WM_PEEK_CLICK => {
                        let target = c.peek.as_ref().and_then(|p| p.target);
                        let task = target.and_then(|t| {
                            c.tasks
                                .iter()
                                .find(|tw| tw.hwnd == t)
                                .map(|tw| (tw.hwnd, tw.minimized, tw.title.clone()))
                        });
                        c.hide_peek_window();
                        drop(c);
                        if let Some((tw, minimized, title)) = task {
                            focus_task(tw, minimized, &title);
                        }
                        Some(0)
                    }
                    m if m == WM_PEEK_LEAVE => {
                        c.update_peek();
                        Some(0)
                    }
                    msg::WM_RBUTTONDOWN => Some(0),
                    msg::WM_MBUTTONUP => {
                        // The shell's middle-click contract: a new instance of
                        // the app — the pin's link when the button is merged
                        // (it carries the user's own arguments), the running
                        // executable otherwise.
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let hit = c.region_at(x, y);
                        let launch: Option<PathBuf> = match hit {
                            Some(Region::Pin(i)) => c.pins.get(i).map(|p| p.link.clone()),
                            Some(Region::Task(i)) => c.tasks.get(i).and_then(|t| {
                                let merged = t.exe_path.as_ref().and_then(|exe| {
                                    let exe = exe.to_string_lossy();
                                    c.pins.iter().find_map(|p| {
                                        p.target.as_ref().and_then(|target| {
                                            target
                                                .eq_ignore_ascii_case(&exe)
                                                .then(|| p.link.clone())
                                        })
                                    })
                                });
                                merged.or_else(|| t.exe_path.clone())
                            }),
                            _ => None,
                        };
                        drop(c);
                        if let Some(path) = launch {
                            let _ = coredesk_platform::shell::shell_execute(&path, None, None);
                        }
                        Some(0)
                    }
                    msg::WM_LBUTTONUP => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let hit = c.region_at(x, y);
                        let was = c.pressed.take();
                        if c.preview && window::get_capture() == hwnd {
                            window::release_capture();
                            let height = c.panel.as_ref().map_or(0, |p| p.size_px().1);
                            if y < 0.0 || y >= height as f32 {
                                c.tick();
                                return Some(0);
                            }
                            if was != hit {
                                let entries = c.button_entries();
                                let id = |region| {
                                    entries
                                        .iter()
                                        .find(|(_, r)| Some(*r) == region)
                                        .map(|(id, _)| *id)
                                };
                                if let (Some(from), Some(to)) = (id(was), id(hit)) {
                                    c.button_order = entries.iter().map(|(id, _)| *id).collect();
                                    move_button(&mut c.button_order, from, to);
                                    c.persist_pin_order();
                                }
                            }
                        }
                        c.tick();
                        if was.is_some() && was == hit {
                            if let Some(panel) = match hit {
                                Some(Region::Start) => Some(PreviewPanel::Start),
                                Some(Region::Clock) => Some(PreviewPanel::Notifications),
                                Some(Region::Status(_)) => Some(PreviewPanel::Controls),
                                _ => None,
                            } {
                                c.events.preview_panel(hwnd, panel);
                                return Some(0);
                            }
                            if let Some(Region::NextPage(page, pages)) = hit {
                                c.task_page = (page + 1) % pages;
                                c.tick();
                                return Some(0);
                            }
                            if hit == Some(Region::Overflow) {
                                // Hidden tray icons, the honest baseline: a
                                // menu of their tooltips, a click delivers a
                                // left-click — the common need — and a grid
                                // flyout can replace this once verified live.
                                let hidden: Vec<coredesk_platform::trayhost::TrayIcon> =
                                    c.tray_icons.iter().filter(|t| t.hidden).cloned().collect();
                                drop(c);
                                if !hidden.is_empty() {
                                    let rows: Vec<(usize, String)> = hidden
                                        .iter()
                                        .enumerate()
                                        .map(|(i, t)| {
                                            let label = if t.tip.trim().is_empty() {
                                                format!("Tray icon {}", i + 1)
                                            } else {
                                                t.tip.clone()
                                            };
                                            (OV_BASE + i + 1, label)
                                        })
                                        .collect();
                                    let cur = window::cursor_pos();
                                    let pick = window::track_popup_menu(hwnd, cur.x, cur.y, &rows);
                                    if pick > OV_BASE
                                        && let Some(icon) = hidden.get(pick - OV_BASE - 1)
                                    {
                                        deliver_tray(icon, false);
                                    }
                                }
                                return Some(0);
                            }
                            if let Some(Region::Pin(i)) = hit {
                                let path = c.pins.get(i).map(|p| p.link.clone());
                                drop(c);
                                if let Some(path) = path {
                                    let _ =
                                        coredesk_platform::shell::shell_execute(&path, None, None);
                                }
                                return Some(0);
                            }
                            let task = match hit {
                                Some(Region::Task(i)) => c
                                    .tasks
                                    .get(i)
                                    .map(|t| (t.hwnd, t.minimized, t.title.clone())),
                                _ => None,
                            };
                            let tray = match hit {
                                Some(Region::Tray(i)) => c.tray_icons.get(i).cloned(),
                                _ => None,
                            };
                            let minimize = task.as_ref().is_some_and(|(w, minimized, _)| {
                                !minimized && *w == window::foreground()
                            });
                            drop(c);
                            if minimize && let Some((w, _, _)) = task.as_ref() {
                                window::minimize(*w);
                            } else if let Some(icon) = tray {
                                deliver_tray(&icon, false);
                            } else {
                                activate(hit, hwnd, task);
                            }
                        }
                        Some(0)
                    }
                    msg::WM_RBUTTONUP | msg::WM_CLOSE if c.preview => {
                        window::post_quit(0);
                        Some(0)
                    }
                    msg::WM_RBUTTONUP => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let hit = c.region_at(x, y);
                        // Everything the menu needs, gathered before the borrow
                        // drops: the menu itself is a blocking modal call.
                        enum Jump {
                            Tray(coredesk_platform::trayhost::TrayIcon),
                            Task {
                                hwnd: HWND,
                                minimized: bool,
                                maximized: bool,
                                pinned: bool,
                                exe: Option<PathBuf>,
                            },
                            Pin {
                                link: PathBuf,
                            },
                            Start,
                            Nothing,
                        }
                        let jump = match hit {
                            Some(Region::Tray(i)) => match c.tray_icons.get(i).cloned() {
                                Some(icon) => Jump::Tray(icon),
                                None => Jump::Nothing,
                            },
                            Some(Region::Task(i)) => match c.tasks.get(i) {
                                Some(t) => {
                                    let pinned = t.exe_path.as_ref().is_some_and(|exe| {
                                        let exe = exe.to_string_lossy();
                                        c.pins.iter().any(|p| {
                                            p.target.as_ref().is_some_and(|target| {
                                                target.eq_ignore_ascii_case(&exe)
                                            })
                                        })
                                    });
                                    Jump::Task {
                                        hwnd: t.hwnd,
                                        minimized: t.minimized,
                                        maximized: coredesk_platform::window::is_maximized(t.hwnd),
                                        pinned,
                                        exe: t.exe_path.clone(),
                                    }
                                }
                                None => Jump::Nothing,
                            },
                            Some(Region::Pin(i)) => match c.pins.get(i) {
                                Some(p) => Jump::Pin {
                                    link: p.link.clone(),
                                },
                                None => Jump::Nothing,
                            },
                            Some(Region::Start) => Jump::Start,
                            _ => Jump::Nothing,
                        };
                        drop(c);
                        match jump {
                            Jump::Tray(icon) => deliver_tray(&icon, true),
                            Jump::Pin { link } => {
                                let cur = window::cursor_pos();
                                let rows = [
                                    (JL_OPEN, "Open".to_string()),
                                    (usize::MAX, String::new()),
                                    (JL_UNPIN, "Unpin from taskbar".to_string()),
                                ];
                                match window::track_popup_menu(hwnd, cur.x, cur.y, &rows) {
                                    JL_OPEN => {
                                        let _ = coredesk_platform::shell::shell_execute(
                                            &link, None, None,
                                        );
                                    }
                                    JL_UNPIN => {
                                        let _ = std::fs::remove_file(&link);
                                        core_force_pin_rescan(&core);
                                    }
                                    _ => {}
                                }
                            }
                            Jump::Task {
                                hwnd: task,
                                minimized,
                                maximized,
                                pinned,
                                exe,
                            } => {
                                let cur = window::cursor_pos();
                                let mut rows: Vec<(usize, String)> = Vec::new();
                                if minimized {
                                    rows.push((JL_RESTORE, "Restore".to_string()));
                                } else {
                                    rows.push((JL_MINIMIZE, "Minimize".to_string()));
                                }
                                if !maximized && !minimized {
                                    rows.push((JL_MAXIMIZE, "Maximize".to_string()));
                                }
                                if pinned {
                                    rows.push((JL_UNPIN, "Unpin from taskbar".to_string()));
                                } else if exe.is_some() {
                                    rows.push((JL_PIN, "Pin to taskbar".to_string()));
                                }
                                rows.push((usize::MAX, String::new()));
                                rows.push((JL_CLOSE, "Close window".to_string()));
                                match window::track_popup_menu(hwnd, cur.x, cur.y, &rows) {
                                    JL_RESTORE => window::post_message(
                                        task,
                                        WM_SYSCOMMAND_MSG,
                                        SC_RESTORE_CMD,
                                        0,
                                    ),
                                    JL_MINIMIZE => window::post_message(
                                        task,
                                        WM_SYSCOMMAND_MSG,
                                        SC_MINIMIZE_CMD,
                                        0,
                                    ),
                                    JL_MAXIMIZE => window::post_message(
                                        task,
                                        WM_SYSCOMMAND_MSG,
                                        SC_MAXIMIZE_CMD,
                                        0,
                                    ),
                                    JL_CLOSE => window::post_message(
                                        task,
                                        WM_SYSCOMMAND_MSG,
                                        SC_CLOSE_CMD,
                                        0,
                                    ),
                                    JL_PIN => {
                                        if let (Some(dir), Some(exe)) =
                                            (taskbar_pins_dir(), exe.as_ref())
                                        {
                                            let name = exe
                                                .file_stem()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_else(|| "app".to_string());
                                            let _ = coredesk_platform::shell::write_pin_link(
                                                &dir.join(format!("{name}.lnk")),
                                                exe,
                                            );
                                            core_force_pin_rescan(&core);
                                        }
                                    }
                                    JL_UNPIN => {
                                        if let Some(exe) = exe.as_ref() {
                                            unpin_matching(exe);
                                            core_force_pin_rescan(&core);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Jump::Start => {
                                // Win+X: the power-user menu is a folder
                                // convention, so enumerate the user's own
                                // groups — customizations carry over free.
                                let groups = coredesk_platform::shell::winx_groups();
                                let mut targets: Vec<PathBuf> = Vec::new();
                                let mut rows: Vec<(usize, String)> = Vec::new();
                                for items in groups {
                                    if items.is_empty() {
                                        continue;
                                    }
                                    if !rows.is_empty() {
                                        rows.push((usize::MAX, String::new()));
                                    }
                                    for item in items {
                                        targets.push(item.link);
                                        // Menu ids are 1-based indexes into
                                        // `targets`, offset past the jump-list
                                        // command range.
                                        rows.push((WINX_BASE + targets.len(), item.label));
                                    }
                                }
                                if !rows.is_empty() {
                                    let cur = window::cursor_pos();
                                    let pick = window::track_popup_menu(hwnd, cur.x, cur.y, &rows);
                                    if pick >= WINX_BASE {
                                        let idx = pick - WINX_BASE - 1;
                                        if let Some(link) = targets.get(idx) {
                                            let _ = coredesk_platform::shell::shell_execute(
                                                link, None, None,
                                            );
                                        }
                                    }
                                }
                            }
                            Jump::Nothing => {}
                        }
                        Some(0)
                    }
                    msg::WM_DPICHANGED => {
                        c.dpi = window::dpi_of(hwnd);
                        c.fmt = None;
                        c.start_img = c
                            .start_path
                            .as_ref()
                            .and_then(|p| decode_start_image(p, c.dpi));
                        c.start_bmp = None;
                        // SAFETY: lParam is the suggested rect.
                        let r = unsafe { *(lparam as *const RECT) };
                        let _ = window::set_window_bounds(
                            hwnd,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                        );
                        if c.preview {
                            c.preview_regions.clear();
                            c.icons.retain(|key, _| key.starts_with("pin:"));
                            c.icon_bmps.clear();
                            c.reposition();
                            c.tick();
                        }
                        Some(0)
                    }
                    msg::WM_ERASEBKGND => Some(1),
                    msg::WM_DESTROY => {
                        c.window = None;
                        c.events.window_gone(hwnd);
                        Some(0)
                    }
                    _ => None,
                }
            },
        );

        let window = WindowBuilder::new(&self.class)
            .title("CoreDesk Engine Native Band")
            .style(style::POPUP | style::CLIPCHILDREN)
            .ex_style(style::EX_NOACTIVATE | style::EX_TOOLWINDOW | style::EX_NOREDIRECTIONBITMAP)
            .bounds(rect.0, rect.1, rect.2, rect.3)
            .create(handler)?;
        let hwnd = window.hwnd();
        let _ = coredesk_platform::dwm::set_transitions_disabled(hwnd, true);
        let _ = coredesk_platform::dwm::set_excluded_from_peek(hwnd, true);
        // The material's blur: the DWM accent policy samples what is behind
        // the strip (wallpaper, since the real bar is hidden) and blurs it
        // under our alpha-blended surface — the tint itself is painted by
        // the panel, so the accent runs tintless. If the policy is a no-op
        // on some build the fill alone still reads as dark glass.
        if config_dir.is_some() {
            coredesk_platform::dwm::sync_app_glass(hwnd, "acrylic", None);
        }

        // Composition tree: target → container → Panel sprite (the effects
        // overlay's exact shape — alpha comes from the visual).
        let target = self.stack.create_target(hwnd)?;
        let root = self.stack.compositor.create_container_visual();
        let panel = Panel::new(&self.stack)?;
        root.children().insert_at_top(&panel.visual);
        target.set_root(&root);

        {
            let mut c = self.core.borrow_mut();
            c.dpi = window::dpi_of(hwnd);
            // The pre-window decode ran at the default 96 — redo it at the
            // strip's real scale so the glyph is crisp on high-DPI bars.
            c.start_img = c
                .start_path
                .as_ref()
                .and_then(|p| decode_start_image(p, c.dpi));
            c._target = Some(target);
            c.root = Some(root);
            c.panel = Some(panel);
            c.window = Some(window);
        }
        if let Some(p) = self.core.borrow_mut().panel.as_mut() {
            let _ = p.resize(rect.2, rect.3);
        }
        let c = self.core.borrow_mut();
        let w = c.window.as_ref().unwrap();
        w.show_no_activate();
        let _ = desktop::set_topmost(hwnd, true);
        w.set_timer(TIMER_TICK, TICK_MS);
        w.set_timer(TIMER_TRACK, TRACK_MS);
        drop(c);
        self.core.borrow_mut().tick();
        let Some((dir, ready)) = config_dir else {
            return Ok(());
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while !window::SingleInstance::ready_signal(&ready) {
            if std::time::Instant::now() >= deadline {
                self.close();
                return Err(windows_core::Error::new(
                    windows_core::HRESULT(0x800705B4u32 as i32),
                    "watchdog did not confirm readiness",
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // The tray MITM host rides the band's lifetime — same thread, same
        // pump. Created before the hide so apps answering its TaskbarCreated
        // broadcast already find us first in the z-order; a creation failure
        // degrades to an empty tray strip, never a dead band.
        {
            let mut c = self.core.borrow_mut();
            if c.tray_host.is_none() {
                c.tray_host = coredesk_platform::trayhost::TrayHost::create();
                if c.tray_host.is_none() {
                    tracing::warn!("band: tray MITM host unavailable — tray strip stays empty");
                }
            }
        }
        // Creating the tray can pump messages. Recheck immediately before hiding.
        if !window::SingleInstance::ready_signal(&ready) {
            self.close();
            return Err(windows_core::Error::new(
                windows_core::HRESULT(0x80004005u32 as i32),
                "watchdog exited before hide",
            ));
        }
        self.core.borrow_mut().guard = Some(ready);
        // The band is up and covering the strip — now the real taskbar's
        // pixels go. A hide failure is not cosmetic (two bars at once), so
        // the band closes back down and the error propagates.
        match coredesk_platform::taskbar_hide::HiddenTaskbars::hide(
            &dir,
            coredesk_platform::process::current_pid(),
        ) {
            Ok(session) => {
                self.core.borrow_mut().hidden = Some(session);
            }
            Err(e) => {
                tracing::error!(error = %e, "band: taskbar hide failed — closing the band");
                self.close();
                return Err(windows_core::Error::new(
                    windows_core::HRESULT(0x8000_4005u32 as i32),
                    "taskbar hide failed",
                ));
            }
        }
        tracing::info!(?rect, "band: native taskbar surface opened");
        Ok(())
    }

    /// Re-themes the live band (settings apply / theme swap) without a respawn.
    pub fn apply(&self, style: BandStyle, image_path: Option<PathBuf>) {
        let mut c = self.core.borrow_mut();
        c.style = style;
        c.start_path = image_path;
        c.start_img = c
            .start_path
            .as_ref()
            .and_then(|p| decode_start_image(p, c.dpi));
        c.start_bmp = None;
        c.fmt = None;
        c.reposition();
        c.tick();
    }

    /// The panel's GPU surface died with the render stack — rebuild it on the
    /// fresh device (same recovery path as the widget).
    pub fn recreate_surfaces(&self) {
        let mut c = self.core.borrow_mut();
        if let Some(p) = c.panel.as_mut()
            && p.recreate(&self.stack).is_ok()
        {
            c.start_bmp = None;
            c.icon_bmps.clear();
            c.tray_bmps.clear();
            c.device_lost = false;
            c.tick();
        }
    }

    /// Destroys the strip — releases every GPU resource.
    pub fn close(&self) {
        let mut c = self.core.borrow_mut();
        if let Some(w) = c.window.as_ref() {
            w.kill_timer(TIMER_TICK);
            w.kill_timer(TIMER_TRACK);
        }
        if let Some(root) = c.root.take()
            && let Some(p) = c.panel.take()
        {
            root.children().remove(&p.visual);
        }
        c.start_bmp = None;
        c._target = None;
        c.occluded = false;
        // The tray host dies with the band — dropping the last Rc destroys
        // its window, which un-wins the FindWindow race for Explorer again.
        c.pins.clear();
        c.task_page = 0;
        c.button_order.clear();
        c.preview_regions.clear();
        c.guard = None;
        c.tray_host = None;
        c.icon_bmps.clear();
        c.tray_icons.clear();
        c.tray_pix.clear();
        c.tray_bmps.clear();
        c.window = None; // drops last → DestroyWindow after detach
        if let Some(h) = c.hidden.take() {
            h.restore();
        }
    }
}

/// The strip rect: where the hidden taskbar sits — full width of its monitor,
/// its own height. Falls back to the primary monitor's bottom edge with the
/// stock height while Explorer is mid-restart.
fn band_rect(dpi: u32) -> Option<(i32, i32, i32, i32)> {
    if let Some(bar) = taskbar_area::primary_rect() {
        // A vertical taskbar is out of scope for the v1 band — the hide
        // layer never hid one either (it targets the same class).
        if bar.bottom - bar.top > bar.right - bar.left {
            return None;
        }
        return Some((
            bar.left,
            bar.top,
            bar.right - bar.left,
            bar.bottom - bar.top,
        ));
    }
    let mons = monitors::enumerate();
    let primary = mons.iter().find(|m| m.primary).or(mons.first())?;
    let scale = dpi.max(96) as f32 / 96.0;
    let h = (FALLBACK_HEIGHT_DIP * scale).round() as i32;
    Some((
        primary.bounds.left,
        primary.bounds.bottom - h,
        primary.bounds.right - primary.bounds.left,
        h,
    ))
}

/// Decodes the themed start image scaled to the button's pixel box.
fn decode_start_image(path: &std::path::Path, dpi: u32) -> Option<coredesk_render::Image> {
    let scale = dpi.max(96) as f32 / 96.0;
    let px = (44.0 * scale).ceil() as u32;
    match coredesk_platform::wallpaper::decode_scaled(path, px, px) {
        Ok(d) => Some(coredesk_render::Image {
            width: d.width,
            height: d.height,
            bgra: d.bgra,
        }),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "band: start image decode failed");
            None
        }
    }
}

/// Delivers a tray click: the cursor position is the anchor (Explorer's own
/// rule — menus pop where the pointer is), the version-aware packing is the
/// ported wire logic.
fn deliver_tray(icon: &coredesk_platform::trayhost::TrayIcon, right: bool) {
    use coredesk_platform::tray_wire::Point;
    use coredesk_platform::tray_wire::click::HostEvent;
    let cur = window::cursor_pos();
    let pt = Point { x: cur.x, y: cur.y };
    let ev = if right {
        HostEvent::RightClick
    } else {
        HostEvent::LeftClick
    };
    coredesk_platform::trayhost::TrayHost::deliver(icon, ev, pt);
    tracing::info!(tip = %icon.tip, right, "band: tray click delivered");
}

/// The taskbar click contract: a minimized window restores into the
/// foreground, the foreground window minimizes, anything else just comes
/// forward. `claim_foreground` does the input-dance the foreground lock
/// needs — the click itself is the real user input that permits it.
fn focus_task(hwnd: HWND, minimized: bool, title: &str) {
    let fg = window::foreground();
    if fg == hwnd && !minimized {
        window::minimize(hwnd);
        tracing::info!(title, "band: foreground task minimized");
        return;
    }
    // The alt-tab engine is primary: it sidesteps the foreground lockout no
    // matter what shell surface happens to be foreground (the 2026-12-26
    // probe: Search/Start hold it constantly and every injection-flavoured
    // dance fails against them).
    let switched = window::switch_to(hwnd);
    let claimed = switched || window::claim_foreground(hwnd);
    tracing::info!(title, switched, claimed, "band: task focus requested");
}

/// Focuses the task a band click resolved to. The shell flyouts that used
/// to hang off Start/clock/status regions are replaced by our own panels —
/// the band dispatches `preview_panel` for them before ever reaching here.
fn activate(region: Option<Region>, hwnd: HWND, task: Option<(HWND, bool, String)>) {
    let _ = hwnd;
    if let (Some(Region::Task(_)), Some((tw, minimized, title))) = (region, task) {
        focus_task(tw, minimized, &title);
    }
}

// Reserve the last slot for cycling only if the strip actually overflows.
fn task_page(mut entries: Vec<Region>, capacity: usize, requested: usize) -> Vec<Region> {
    if entries.len() <= capacity || capacity < 2 {
        entries.truncate(capacity);
        return entries;
    }
    let per_page = capacity - 1;
    let pages = entries.len().div_ceil(per_page);
    let page = requested.min(pages - 1);
    let mut slice: Vec<_> = entries
        .into_iter()
        .skip(page * per_page)
        .take(per_page)
        .collect();
    slice.push(Region::NextPage(page, pages));
    slice
}

#[test]
fn overflow_preserves_every_window_and_clamps_after_close() {
    let tasks: Vec<_> = (0..9).map(Region::Task).collect();
    let all: Vec<_> = (0..3)
        .flat_map(|p| task_page(tasks.clone(), 4, p))
        .filter(|r| matches!(r, Region::Task(_)))
        .collect();
    assert_eq!(all, tasks);
    assert_eq!(
        task_page(tasks.clone(), 4, 10).last(),
        Some(&Region::NextPage(2, 3))
    );
    assert_eq!(task_page(tasks.clone(), 9, 2), tasks);
    assert!(task_page(tasks, 0, 0).is_empty());
}

impl Core {
    fn surface_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if !self.preview {
            return band_rect(self.dpi);
        }
        let monitor = monitors::enumerate().into_iter().find(|m| m.primary)?;
        let work = monitor.work_area;
        let gap = (8.0 * monitor.scale()).round() as i32;
        let height = (FALLBACK_HEIGHT_DIP * monitor.scale()).round() as i32;
        let width = work.right - work.left - 2 * gap;
        let top = work.bottom - gap - height;
        (width > 0 && top >= work.top).then_some((work.left + gap, top, width, height))
    }

    fn scale(&self) -> f32 {
        self.dpi.max(96) as f32 / 96.0
    }

    /// One source of truth for the right strip's geometry in DIPs: tray slots
    /// as (tray_icons index, x), cluster slots as (kind, x), and the task area’s
    /// right edge. Paint and hit-testing both read it — a mismatch is a click that
    /// lands on the wrong icon.
    fn right_layout(
        &self,
        width_dip: f32,
    ) -> (Vec<(usize, f32)>, Vec<(StatusKind, f32)>, f32, Option<f32>) {
        let clock_w = CLOCK_WIDTH_DIP;
        let mut kinds = vec![StatusKind::Network];
        if self.status.as_ref().is_some_and(|s| s.volume.is_some()) {
            kinds.push(StatusKind::Volume);
        }
        if self.status.as_ref().is_some_and(|s| s.battery.is_some()) {
            kinds.push(StatusKind::Battery);
        }
        let cluster_w = kinds.len() as f32 * (STATUS_ICON_DIP + STATUS_GAP_DIP);
        let cluster_x0 = width_dip - clock_w - TRAY_CLOCK_PAD_DIP - cluster_w;
        let cluster: Vec<(StatusKind, f32)> = kinds
            .iter()
            .enumerate()
            .map(|(i, k)| {
                (
                    *k,
                    cluster_x0 + i as f32 * (STATUS_ICON_DIP + STATUS_GAP_DIP),
                )
            })
            .collect();
        let tray_right = cluster_x0 - TRAY_CLUSTER_PAD_DIP;
        let visible: Vec<usize> = self
            .tray_icons
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.hidden)
            .map(|(i, _)| i)
            .collect();
        let strip = visible.len() as f32 * (TRAY_ICON_DIP + TRAY_GAP_DIP);
        let tray: Vec<(usize, f32)> = visible
            .iter()
            .enumerate()
            .map(|(slot, idx)| {
                (
                    *idx,
                    tray_right - strip + slot as f32 * (TRAY_ICON_DIP + TRAY_GAP_DIP),
                )
            })
            .collect();
        // Hidden icons get a chevron at the strip's left edge — their only
        // doorway — and the task buttons must end before it, not before the
        // strip. The chevron borrows its width from the task area, never
        // from the icons: the visible strip keeps its exact positions.
        let hidden_any = self.tray_icons.iter().any(|t| t.hidden);
        let chevron = hidden_any.then_some(tray_right - strip - OVERFLOW_CHEVRON_DIP);
        let task_end = chevron.unwrap_or(tray_right - strip);
        (tray, cluster, task_end, chevron)
    }

    fn button_entries(&self) -> Vec<(ButtonId, Region)> {
        let mut entries = Vec::new();
        for (i, pin) in self.pins.iter().enumerate() {
            let running = pin.target.as_ref().and_then(|target| {
                self.tasks.iter().position(|task| {
                    task.exe_path
                        .as_ref()
                        .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(target))
                })
            });
            let region = match running {
                Some(n) if !entries.iter().any(|(_, r)| *r == Region::Task(n)) => Region::Task(n),
                _ => Region::Pin(i),
            };
            entries.push((ButtonId::Pin(i), region));
        }
        for i in 0..self.tasks.len() {
            if !entries.iter().any(|(_, r)| *r == Region::Task(i)) {
                entries.push((ButtonId::Window(self.tasks[i].hwnd), Region::Task(i)));
            }
        }
        if !self.button_order.is_empty() {
            entries.sort_by_key(|(id, _)| {
                self.button_order
                    .iter()
                    .position(|k| k == id)
                    .unwrap_or(usize::MAX)
            });
        }
        entries
    }

    // Keep launchers and running windows in one shared paint/input layout —
    // one pipeline for preview and production alike: pinned launchers merge
    // with their running windows into single buttons, centered like the
    // shell's own strip, paging when the strip overflows.
    fn buttons(&self, width: f32, end: f32) -> (f32, f32, Vec<(Region, f32)>) {
        let start = self.style.start_width;
        let entries = self.button_entries().into_iter().map(|(_, r)| r).collect();
        let step = 46.0;
        let capacity = ((end - start).max(0.0) / step) as usize;
        let entries = task_page(entries, capacity, self.task_page);
        let total = start + entries.len() as f32 * step;
        let left = ((width - total) / 2.0).min(end - total).max(0.0);
        let slots = entries
            .into_iter()
            .enumerate()
            .map(|(i, r)| (r, left + start + TASK_BTN_GAP_DIP + i as f32 * step))
            .collect();
        (left, step - TASK_BTN_GAP_DIP, slots)
    }

    /// Which region a client-space point (physical px, scaled to DIPs here)
    /// falls into.
    fn region_at(&self, x_px: f32, _y_px: f32) -> Option<Region> {
        let scale = self.scale();
        let (start_w, clock_w) = (self.style.start_width, CLOCK_WIDTH_DIP);
        let x = x_px / scale;
        let width_dip = self
            .panel
            .as_ref()
            .map(|p| p.size_px().0 as f32 / scale)
            .unwrap_or(0.0);
        if x < width_dip - clock_w {
            let (tray, cluster, task_end, chevron) = self.right_layout(width_dip);
            let (left, button_w, buttons) = self.buttons(width_dip, task_end);
            if (left..left + start_w).contains(&x) {
                return Some(Region::Start);
            }
            if let Some(cx) = chevron
                && (cx..cx + OVERFLOW_CHEVRON_DIP).contains(&x)
            {
                return Some(Region::Overflow);
            }
            for (region, bx) in buttons {
                if (bx..bx + button_w).contains(&x) {
                    return Some(region);
                }
            }
            for (idx, bx) in tray {
                if x >= bx - 2.0 && x <= bx + TRAY_ICON_DIP + 2.0 {
                    return Some(Region::Tray(idx));
                }
            }
            for (kind, bx) in cluster {
                let left = bx - STATUS_GAP_DIP / 2.0;
                if (left..left + STATUS_ICON_DIP + STATUS_GAP_DIP).contains(&x) {
                    return Some(Region::Status(kind));
                }
            }
        }
        if x >= width_dip - clock_w {
            Some(Region::Clock)
        } else {
            Some(Region::Bar)
        }
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        let region = self.region_at(x, y).filter(|r| *r != Region::Bar);
        if region != self.hover {
            self.hover = region;
            self.hover_since = region.map(|r| (r, std::time::Instant::now()));
            if let Some(w) = self.window.as_ref() {
                match region {
                    // One-shot re-arms itself: `set_timer` with the same id
                    // replaces the previous expiry.
                    Some(Region::Task(_)) => w.set_timer(TIMER_PEEK, PEEK_DELAY_MS),
                    _ => w.kill_timer(TIMER_PEEK),
                }
            }
            self.update_peek();
            self.tick();
        }
        if let Some(w) = self.window.as_ref() {
            window::track_mouse_leave(w.hwnd());
        }
    }

    /// The button-strip geometry of a region in *screen* pixels: horizontal
    /// center plus the band's own top edge — everything the preview's
    /// placement needs. Shares the paint path's exact layout math.
    fn button_screen_anchor(&self, region: Region) -> Option<(i32, i32)> {
        let panel = self.panel.as_ref()?;
        let w = self.window.as_ref()?;
        let scale = self.scale();
        let width_dip = panel.size_px().0 as f32 / scale;
        let (_, _, task_end, _) = self.right_layout(width_dip);
        let (_, button_w, buttons) = self.buttons(width_dip, task_end);
        let bx = buttons.iter().find(|(r, _)| *r == region)?.1;
        let band = window::window_rect(w.hwnd());
        let center = band.left + ((bx + button_w / 2.0) * scale) as i32;
        Some((center, band.top))
    }

    /// The dwell/retarget/hide brain of the live preview. Called on hover
    /// changes, on the one-shot timer, and as a backstop from `track`.
    fn update_peek(&mut self) {
        if self.preview {
            return;
        }
        // What the hover wants shown, if anything: a task button dwelled on
        // (or any task button while the preview is already open — the shell's
        // instant retarget when sliding across the strip).
        let task = match self.hover {
            Some(Region::Task(i)) if self.pressed.is_none() => {
                let open = self.peek.as_ref().is_some_and(|p| p.target.is_some());
                let dwelled = self.hover_since.is_some_and(|(r, since)| {
                    r == Region::Task(i)
                        && since.elapsed() >= std::time::Duration::from_millis(PEEK_DELAY_MS as u64)
                });
                if open || dwelled {
                    self.tasks.get(i).map(|t| (i, t.hwnd))
                } else {
                    None
                }
            }
            _ => None,
        };
        match task {
            Some((i, target)) => {
                let changed = self.peek.as_ref().and_then(|p| p.target) != Some(target);
                if changed {
                    self.hide_peek_window();
                    self.show_peek(Region::Task(i), target);
                }
            }
            None => {
                // Leaving the band upward lands the cursor on the preview
                // itself — that is not a dismissal. Anything else is.
                if self.cursor_in_peek() {
                    return;
                }
                self.hide_peek_window();
            }
        }
    }

    /// `true` while the cursor sits inside the preview window's screen rect.
    fn cursor_in_peek(&self) -> bool {
        let Some(peek) = self.peek.as_ref() else {
            return false;
        };
        if peek.target.is_none() {
            return false;
        }
        let pt = window::cursor_pos();
        let r = window::window_rect(peek.window.hwnd());
        pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
    }

    /// Hides the preview surface and drops the thumbnail registration. The
    /// window itself is kept for reuse — churn-free re-targeting.
    fn hide_peek_window(&mut self) {
        if let Some(peek) = self.peek.as_mut() {
            peek.thumb = None;
            peek.target = None;
            peek.window.hide();
        }
    }

    /// Opens the preview over the button for `target`: registers the live
    /// thumbnail, sizes by the source's aspect, positions centered above the
    /// button clamped to the monitor, shows without stealing activation.
    fn show_peek(&mut self, region: Region, target: HWND) {
        let Some((center_x, band_top)) = self.button_screen_anchor(region) else {
            return;
        };
        if self.peek.is_none() {
            self.peek = self.create_peek_window();
        }
        let scale = self.scale();
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        let hwnd = peek.window.hwnd();
        let Some(thumb) = coredesk_platform::dwm::LiveThumbnail::register(hwnd, target) else {
            return;
        };
        let width = (PEEK_WIDTH_DIP * scale).round().max(120.0) as i32;
        let max_h = (PEEK_MAX_HEIGHT_DIP * scale).round() as i32;
        let height = match thumb.source_size() {
            Some((sw, sh)) => ((width as i64 * sh as i64 / sw as i64) as i32).clamp(48, max_h),
            None => max_h * 3 / 4,
        };
        // 2 px dark frame around the content — reads as a border, costs no paint.
        let (win_w, win_h) = (width + 4, height + 4);
        let mon = coredesk_platform::monitors::monitor_from_point(center_x, band_top - 8);
        let (mut x, mut lo, mut hi) = (center_x - win_w / 2, i32::MIN / 2, i32::MAX / 2);
        if let Some(info) = coredesk_platform::monitors::query(mon) {
            lo = info.bounds.left + 4;
            hi = info.bounds.right - 4;
        }
        x = x.clamp(lo, hi - win_w);
        let y = band_top - win_h - 8;
        let _ = peek.window.set_bounds(x, y, win_w, win_h);
        thumb.show_in(RECT {
            left: 2,
            top: 2,
            right: win_w - 2,
            bottom: win_h - 2,
        });
        peek.thumb = Some(thumb);
        peek.target = Some(target);
        peek.window.show_no_activate();
    }

    /// Builds the preview surface once: a tiny topmost popup with the dark
    /// class-brush frame, no taskbar presence (tool window), no activation.
    /// Its handler is deliberately minimal — clicks and mouse-leaves are
    /// forwarded to the band as custom messages so all state lives in Core.
    fn create_peek_window(&mut self) -> Option<Peek> {
        let band_hwnd = self.window.as_ref()?.hwnd();
        if self.peek_class.is_none() {
            self.peek_class = WindowClass::register(
                "CoreDeskEngine.TaskPeek",
                ClassOptions {
                    background: Some(PEEK_FRAME_COLOR),
                    ..ClassOptions::default()
                },
            )
            .ok();
        }
        let class = self.peek_class.as_ref()?;
        let handler: window::MessageHandler = Box::new(
            move |hwnd: HWND, message: u32, _wparam: usize, _lparam: isize| -> Option<isize> {
                match message {
                    coredesk_platform::msg::WM_LBUTTONUP => {
                        window::post_message(band_hwnd, WM_PEEK_CLICK, 0, 0);
                        Some(0)
                    }
                    coredesk_platform::msg::WM_MOUSEMOVE => {
                        window::track_mouse_leave(hwnd);
                        None
                    }
                    coredesk_platform::msg::WM_MOUSELEAVE => {
                        window::post_message(band_hwnd, WM_PEEK_LEAVE, 0, 0);
                        Some(0)
                    }
                    _ => None,
                }
            },
        );
        let win = WindowBuilder::new(class)
            .title("CoreDesk Task Peek")
            .style(style::POPUP)
            .ex_style(style::EX_NOACTIVATE | style::EX_TOOLWINDOW | style::EX_TOPMOST)
            .bounds(0, 0, 10, 10)
            .create(handler)
            .ok()?;
        let _ = coredesk_platform::dwm::set_excluded_from_peek(win.hwnd(), true);
        Some(Peek {
            window: std::rc::Rc::new(win),
            thumb: None,
            target: None,
        })
    }

    /// Cached (time, date) formats.
    fn formats(&mut self) -> (TextFormat, TextFormat) {
        if self.fmt.is_none() {
            let time = TextFormat::with_weight("Segoe UI Variable Text", 12.0, FontWeight(600))
                .or_else(|_| TextFormat::new("Segoe UI", 12.0))
                .unwrap()
                .with_alignment(TextAlignment::Trailing);
            let date = TextFormat::new("Segoe UI Variable Text", 11.0)
                .or_else(|_| TextFormat::new("Segoe UI", 11.0))
                .unwrap()
                .with_alignment(TextAlignment::Trailing);
            self.fmt = Some((time, date));
        }
        self.fmt.clone().unwrap()
    }

    /// 1 Hz: repaint the strip — material, hairline, start button, clock.
    fn tick(&mut self) {
        if self.occluded {
            return;
        }
        let (tfmt, dfmt) = self.formats();
        let style = self.style.clone();
        let hover = self.hover;
        let pressed = self.pressed;
        let dpi = self.dpi;
        // The start bitmap must upload inside the draw (it needs the session);
        // the decoded pixels ride the closure, the cache slot lives in self.
        let preview = self.preview;
        let img = &self.start_img;
        let tasks = &self.tasks;
        let icons = &self.icons;
        let foreground = self.foreground;
        let tray = &self.tray_icons;
        let tray_pix = &self.tray_pix;
        let title_fmt = TextFormat::new("Segoe UI Variable Text", 12.0)
            .or_else(|_| TextFormat::new("Segoe UI", 12.0))
            .ok();
        let glyph_fmt = TextFormat::new("Segoe MDL2 Assets", 13.0).ok().map(|f| {
            f.with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(ParagraphAlignment::Center)
        });
        // Right-strip geometry — the SAME source the hit-test reads.
        let width_dip = self
            .panel
            .as_ref()
            .map(|p| p.size_px().0 as f32 / self.scale())
            .unwrap_or(0.0);
        let (tray_slots, cluster_slots, task_end, chevron_x) = self.right_layout(width_dip);
        let (left, button_w, buttons) = self.buttons(width_dip, task_end);
        let pins = &self.pins;
        let (net_on, muted, _batt) = match self.status.as_ref() {
            Some(s) => (
                s.network,
                s.volume.map(|(_, m)| m).unwrap_or(false),
                s.battery,
            ),
            None => (true, false, None),
        };
        let Some(panel) = self.panel.as_ref() else {
            return;
        };
        // Transparent space above the real taskbar belongs to the window below.
        // Derive the input islands from the same slots used for drawing.
        if preview && let Some(window) = &self.window {
            let scale = self.scale();
            let (width, height) = panel.size_px();
            let last = buttons
                .last()
                .map_or(left + style.start_width, |(_, x)| x + button_w);
            let regions = vec![
                RECT {
                    left: (left * scale).floor() as i32,
                    top: 0,
                    right: (last * scale).ceil() as i32,
                    bottom: height,
                },
                RECT {
                    left: (task_end * scale).floor() as i32,
                    top: 0,
                    right: width,
                    bottom: height,
                },
            ];
            if self.preview_regions != regions && window::set_hit_regions(window.hwnd(), &regions) {
                self.preview_regions = regions;
            }
        }
        let bmp_slot = &mut self.start_bmp;
        let icon_bmps = &mut self.icon_bmps;
        let tray_bmps = &mut self.tray_bmps;
        let ok = panel.draw(dpi, |s, w, h| {
            s.clear(ColorF::new(0.0, 0.0, 0.0, 0.0));
            // PBZ leaves the strip clear. Only the interactive islands have a tint.
            if !preview {
                paint_bar(s, w, h, &style);
            }
            // Start button: hover/press overlay, then the themed image or the
            // fallback logo, centred in its box.
            let (start_w, clock_w) = (style.start_width, CLOCK_WIDTH_DIP);
            paint_button_chrome(
                s,
                left,
                0.0,
                start_w,
                h,
                &style,
                hover,
                pressed,
                Region::Start,
            );
            if let Some(img) = img.as_ref().filter(|i| !i.bgra.is_empty()) {
                if bmp_slot.is_none() {
                    *bmp_slot = s.create_bitmap(&img.bgra, img.width, img.height).ok();
                }
                if let Some(bmp) = bmp_slot.as_ref() {
                    let box_dp = if preview {
                        (h - 4.0).min(start_w - 4.0)
                    } else {
                        24.0
                    };
                    let ar = img.width as f32 / img.height.max(1) as f32;
                    let (iw, ih) = if ar >= 1.0 {
                        (box_dp, box_dp / ar)
                    } else {
                        (box_dp * ar, box_dp)
                    };
                    let x = left + (start_w - iw) / 2.0;
                    let y = (h - ih) / 2.0;
                    s.draw_bitmap(bmp, &Rect::from_xywh(x, y, iw, ih), 1.0);
                }
            } else {
                paint_fallback_logo(s, left, start_w, h, &style);
            }
            // Task buttons: chrome, active underline, icon, truncated title.
            for (region, bx) in buttons {
                let (key, task) = match region {
                    Region::Task(i) => (&tasks[i].exe_name, Some(&tasks[i])),
                    Region::Pin(i) => (&pins[i].key, None),
                    Region::NextPage(page, pages) => {
                        paint_button_chrome(s, bx, 0., button_w, h, &style, hover, pressed, region);
                        let ac = style.accent;
                        if let Ok(brush) = s.create_solid_brush(ColorF::new(
                            ac[0] as f32 / 255.,
                            ac[1] as f32 / 255.,
                            ac[2] as f32 / 255.,
                            0.86,
                        )) {
                            s.fill_rounded_rect(
                                &RoundedRect::uniform(
                                    Rect::from_xywh(bx + 1., 6., button_w - 2., h - 12.),
                                    style.radius,
                                ),
                                &brush,
                            );
                        }
                        if let (Some(fmt), Ok(ink)) = (
                            &title_fmt,
                            s.create_solid_brush(ColorF::new(1., 1., 1., 1.)),
                        ) {
                            s.draw_text(
                                &format!("{}/{} ›", page + 1, pages),
                                fmt,
                                &Rect::from_xywh(bx + 5., h / 2. - 8., button_w - 5., 20.),
                                &ink,
                            );
                        }
                        continue;
                    }
                    _ => continue,
                };
                let active = task.is_some_and(|t| t.hwnd == foreground && !t.minimized);
                {
                    let [r, g, b] = if active { style.active } else { style.overlay };
                    if let Ok(fill) = s.create_solid_brush(ColorF::new(
                        r as f32 / 255.0,
                        g as f32 / 255.0,
                        b as f32 / 255.0,
                        if active { 0.72 } else { 0.16 },
                    )) {
                        let rect = Rect::from_xywh(bx + 2.0, 2.0, button_w - 4.0, h - 4.0);
                        s.fill_rounded_rect(&RoundedRect::uniform(rect, style.radius), &fill);
                    }
                }
                paint_button_chrome(s, bx, 0.0, button_w, h, &style, hover, pressed, region);
                if active {
                    let aw = 24.0f32;
                    let ac = style.accent;
                    if let Ok(ab) = s.create_solid_brush(ColorF::new(
                        ac[0] as f32 / 255.0,
                        ac[1] as f32 / 255.0,
                        ac[2] as f32 / 255.0,
                        1.0,
                    )) {
                        s.fill_rect(
                            &Rect::from_xywh(bx + (button_w - aw) / 2.0, h - 3.0, aw, 2.0),
                            &ab,
                        );
                    }
                }
                if let Some(Some(icon)) = icons.get(key) {
                    if !icon_bmps.contains_key(key) {
                        if let Ok(bmp) = s.create_bitmap(&icon.bgra, icon.width, icon.height) {
                            icon_bmps.insert(key.clone(), bmp);
                        }
                    }
                    if let Some(bmp) = icon_bmps.get(key) {
                        let box_dp = TASK_ICON_DIP;
                        let ar = icon.width as f32 / icon.height.max(1) as f32;
                        let (iw, ih) = if ar >= 1.0 {
                            (box_dp, box_dp / ar)
                        } else {
                            (box_dp * ar, box_dp)
                        };
                        let ix = bx + (button_w - iw) / 2.0;
                        let iy = (h - ih) / 2.0;
                        let alpha = if task.is_some_and(|t| t.minimized) {
                            0.55
                        } else {
                            1.0
                        };
                        s.draw_bitmap(bmp, &Rect::from_xywh(ix, iy, iw, ih), alpha);
                    }
                }
            }
            // The overflow chevron first — hidden icons' doorway — then the
            // tray icons and the status cluster; geometry is precomputed by
            // right_layout, the exact source the hit-test reads.
            if let Some(cx) = chevron_x
                && let Some(gfmt) = glyph_fmt.as_ref()
            {
                paint_button_chrome(
                    s,
                    cx,
                    0.0,
                    OVERFLOW_CHEVRON_DIP,
                    h,
                    &style,
                    hover,
                    pressed,
                    Region::Overflow,
                );
                let ink = if style.ink_light {
                    ColorF::new(0.96, 0.97, 0.98, 1.0)
                } else {
                    ColorF::new(0.08, 0.09, 0.11, 1.0)
                };
                if let Ok(ink_brush) = s.create_solid_brush(ink) {
                    s.draw_text(
                        "\u{E70E}",
                        gfmt,
                        &Rect::from_xywh(cx, 0.0, OVERFLOW_CHEVRON_DIP, h),
                        &ink_brush,
                    );
                }
            }
            for (idx, bx) in tray_slots.iter() {
                let icon = &tray[*idx];
                paint_button_chrome(
                    s,
                    bx - 3.0,
                    0.0,
                    TRAY_ICON_DIP + 6.0,
                    h,
                    &style,
                    hover,
                    pressed,
                    Region::Tray(*idx),
                );
                if let Some((_, Some(img))) = tray_pix.get(&icon.key) {
                    if !tray_bmps.contains_key(&icon.key) {
                        if let Ok(bmp) = s.create_bitmap(&img.bgra, img.width, img.height) {
                            tray_bmps.insert(icon.key.clone(), bmp);
                        }
                    }
                    if let Some(bmp) = tray_bmps.get(&icon.key) {
                        let box_dp = TRAY_ICON_DIP;
                        let ar = img.width as f32 / img.height.max(1) as f32;
                        let (iw, ih) = if ar >= 1.0 {
                            (box_dp, box_dp / ar)
                        } else {
                            (box_dp * ar, box_dp)
                        };
                        let ix = bx + (TRAY_ICON_DIP - iw) / 2.0;
                        let iy = (h - ih) / 2.0;
                        s.draw_bitmap(bmp, &Rect::from_xywh(ix, iy, iw, ih), 1.0);
                    }
                }
            }
            // Status cluster glyphs — dimmed when the thing they report is off.
            if let Some(gfmt) = glyph_fmt.as_ref() {
                for (kind, bx) in cluster_slots.iter() {
                    paint_button_chrome(
                        s,
                        bx - 2.0,
                        0.0,
                        STATUS_ICON_DIP + 4.0,
                        h,
                        &style,
                        hover,
                        pressed,
                        Region::Status(*kind),
                    );
                    let (glyph, dim) = match kind {
                        StatusKind::Network => ("\u{E701}", !net_on),
                        StatusKind::Volume => ("\u{E767}", muted),
                        StatusKind::Battery => ("\u{E83F}", false),
                    };
                    let alpha = if dim { 0.45 } else { 1.0 };
                    let ink = if style.ink_light {
                        ColorF::new(0.96, 0.97, 0.98, alpha)
                    } else {
                        ColorF::new(0.08, 0.09, 0.11, alpha)
                    };
                    if let Ok(gb) = s.create_solid_brush(ink) {
                        let tr = Rect::new(*bx, 0.0, bx + STATUS_ICON_DIP, h);
                        s.draw_text(glyph, gfmt, &tr, &gb);
                    }
                }
            }
            // Clock: two right-aligned lines inside the clock strip.
            paint_button_chrome(
                s,
                w - clock_w,
                0.0,
                clock_w,
                h,
                &style,
                hover,
                pressed,
                Region::Clock,
            );
            paint_clock(s, w, h, clock_w, &style, &tfmt, &dfmt);
            Ok(())
        });
        match ok {
            Ok(true) => {}
            Ok(false) => {
                if !self.device_lost {
                    self.device_lost = true;
                    self.events.device_lost();
                }
            }
            Err(e) => tracing::warn!(error = %e, "band: draw failed"),
        }
    }

    /// The pin sequence the user dragged into place, as the store's file
    /// names — indices would not survive a rebuild, names do. Windows in the
    /// order are transient and simply drop out.
    fn persist_pin_order(&self) {
        let Some(dir) = self.config_dir.as_ref() else {
            return;
        };
        let names: Vec<String> = self
            .button_order
            .iter()
            .filter_map(|id| match id {
                ButtonId::Pin(i) => self.pins.get(*i),
                _ => None,
            })
            .filter_map(|pin| {
                pin.link
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .collect();
        let Ok(json) = serde_json::to_string(&names) else {
            return;
        };
        let _ = std::fs::write(dir.join("taskband-pin-order.json"), json);
    }

    /// The saved drag order, oldest first — file names that no longer exist
    /// are harmless: ordering looks up each live link's position only.
    fn saved_pin_order(&self) -> Vec<String> {
        let Some(dir) = self.config_dir.as_ref() else {
            return Vec::new();
        };
        std::fs::read_to_string(dir.join("taskband-pin-order.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// One pin-store entry as a band pin: shortcut target (for merging with a
    /// running task) plus a decoded icon cached under the pin's key — decode
    /// failures keep the pin, falling back to the placeholder paint.
    fn pin_from_link(&mut self, link: PathBuf) -> Pin {
        let key = format!("pin:{}", link.display());
        if !self.icons.contains_key(&key) {
            let size = (TASK_ICON_DIP * self.scale()).round().max(16.0) as u32;
            let decoded = coredesk_platform::shell::shell_image(&link, size, true)
                .ok()
                .map(|img| coredesk_render::Image {
                    width: img.width,
                    height: img.height,
                    bgra: img.bgra,
                });
            self.icons.insert(key.clone(), decoded);
        }
        let target = coredesk_platform::shell::shortcut_target(&link);
        Pin { link, target, key }
    }

    /// The production pins' feed: re-scan the store every fourth track tick
    /// (two seconds — pin changes are rare and user-paced), rebuild only when
    /// the fingerprint moved. Preview pins are the caller's fixed input and
    /// never re-scanned.
    fn refresh_pins(&mut self) {
        if self.preview {
            return;
        }
        self.pin_scan = self.pin_scan.wrapping_add(1);
        if self.pins_sig.is_some() && !self.pin_scan.is_multiple_of(4) {
            return;
        }
        let Some(dir) = taskbar_pins_dir() else {
            return;
        };
        let sig = pins_signature(&dir);
        if self.pins_sig == Some(sig) {
            return;
        }
        self.pins_sig = Some(sig);
        let mut links = taskbar_pin_links();
        let saved = self.saved_pin_order();
        if !saved.is_empty() {
            links.sort_by_key(|link| {
                let name = link.file_name().map(|n| n.to_string_lossy().into_owned());
                name.and_then(|n| saved.iter().position(|s| *s == n))
                    .unwrap_or(usize::MAX)
            });
        }
        let pins: Vec<Pin> = links
            .into_iter()
            .map(|link| self.pin_from_link(link))
            .collect();
        self.pins = pins;
        // Pin indices shifted: the runtime drag order no longer addresses the
        // right slots — the rebuilt sequence already IS the persisted order.
        self.button_order.clear();
    }

    /// The middle strip's feed: re-enumerate, keep the order stable (a task
    /// never jumps because z-order shifted), drop dead windows, append new
    /// ones, and note what holds the foreground for the active highlight.
    /// Icons decode lazily — one WIC extraction per exe, cached forever.
    fn refresh_tasks(&mut self) {
        let live = coredesk_platform::taskenum::task_windows();
        self.foreground = window::foreground();
        let mut ordered: Vec<coredesk_platform::taskenum::TaskWindow> =
            Vec::with_capacity(live.len());
        for old in self.tasks.iter() {
            if let Some(new) = live.iter().find(|t| t.hwnd == old.hwnd) {
                ordered.push(new.clone());
            }
        }
        for new in live.iter() {
            if !ordered.iter().any(|t| t.hwnd == new.hwnd) {
                ordered.push(new.clone());
            }
        }
        if ordered.len() != self.tasks.len()
            || ordered
                .iter()
                .zip(self.tasks.iter())
                .any(|(a, b)| a.hwnd != b.hwnd || a.title != b.title || a.minimized != b.minimized)
        {
            self.tasks = ordered;
        }
        for t in self.tasks.iter() {
            let key = t.exe_name.clone();
            if key.is_empty() || self.icons.contains_key(&key) {
                continue;
            }
            let size = (TASK_ICON_DIP * self.scale()).round().max(16.0) as u32;
            let decoded = t.exe_path.as_ref().and_then(|path| {
                coredesk_platform::shell::shell_image(path, size, true)
                    .ok()
                    .map(|img| coredesk_render::Image {
                        width: img.width,
                        height: img.height,
                        bgra: img.bgra,
                    })
            });
            self.icons.insert(key, decoded);
        }
    }

    /// The tray strip's feed: snapshot the mirrored icons, decode any new or
    /// changed handles eagerly (the owner can destroy its HICON at any time —
    /// a decoded copy never dies with the owner).
    fn refresh_tray(&mut self) {
        let Some(host) = self.tray_host.as_ref() else {
            return;
        };
        let snap = host.snapshot();
        if snap.len() != self.tray_icons.len()
            || snap
                .iter()
                .zip(self.tray_icons.iter())
                .any(|(a, b)| a.key != b.key || a.hicon != b.hicon || a.hidden != b.hidden)
        {
            tracing::info!(
                count = snap.len(),
                tips = ?snap.iter().map(|i| i.tip.as_str()).collect::<Vec<_>>(),
                hidden = ?snap.iter().map(|i| i.hidden).collect::<Vec<_>>(),
                hicons = ?snap.iter().map(|i| i.hicon).collect::<Vec<_>>(),
                "band: tray snapshot changed"
            );
            self.tray_icons = snap;
        }
        for icon in self.tray_icons.iter() {
            let stale = match self.tray_pix.get(&icon.key) {
                Some((h, _)) => *h != icon.hicon,
                None => true,
            };
            if !stale {
                continue;
            }
            let decoded = coredesk_platform::trayicon_pixels::decode_hicon(icon.hicon).map(|px| {
                coredesk_render::Image {
                    width: px.width,
                    height: px.height,
                    bgra: px.bgra,
                }
            });
            if decoded.is_none() {
                tracing::warn!(tip = %icon.tip, hicon = icon.hicon, "band: tray icon decode failed");
            } else {
                tracing::info!(tip = %icon.tip, hicon = icon.hicon, "band: tray icon decoded");
            }
            self.tray_bmps.remove(&icon.key);
            self.tray_pix
                .insert(icon.key.clone(), (icon.hicon, decoded));
        }
        // drop decodes of icons that left
        let live: std::collections::HashSet<_> =
            self.tray_icons.iter().map(|i| i.key.clone()).collect();
        self.tray_pix.retain(|k, _| live.contains(k));
        self.tray_bmps.retain(|k, _| live.contains(k));
    }

    /// The status cluster's feed — throttled: a poll is a COM roundtrip, and
    /// a muted cable plugged in two seconds late is invisible to no one.
    fn refresh_status(&mut self) {
        if self
            .status
            .as_ref()
            .is_some_and(|s| s.polled_at.elapsed().as_millis() < STATUS_POLL_MS)
        {
            return;
        }
        self.status = Some(StatusState {
            volume: coredesk_platform::status::master_volume(),
            network: coredesk_platform::status::network_connected(),
            battery: coredesk_platform::status::battery_percent(),
            polled_at: std::time::Instant::now(),
        });
    }

    /// 500 ms: keep the strip glued to the taskbar's rect and hide it when a
    /// fullscreen window owns the screen. Also the hide keeper — a respawned
    /// Explorer's fresh taskbar is re-hidden here within half a second.
    fn track(&mut self) {
        if self
            .guard
            .as_deref()
            .is_some_and(|name| !window::SingleInstance::ready_signal(name))
        {
            self.guard = None;
            self.tray_host = None;
            if let Some(h) = self.hidden.take() {
                h.restore();
            }
            if let Some(w) = self.window.as_ref() {
                w.kill_timer(TIMER_TICK);
                w.kill_timer(TIMER_TRACK);
                w.hide();
            }
            tracing::error!("watchdog exited: restored Explorer taskbar");
            return;
        }
        if let Some(h) = self.hidden.as_mut() {
            h.keeper_tick();
        }
        // Never rebind a pressed slot to a different window during a drag.
        if matches!(self.pressed, Some(Region::Pin(_) | Region::Task(_)))
            && self
                .window
                .as_ref()
                .is_some_and(|w| window::get_capture() == w.hwnd())
        {
            return;
        }
        self.refresh_pins();
        self.refresh_tasks();
        self.refresh_tray();
        self.refresh_status();
        // A preview whose window closed underneath it is dead weight — and
        // the dwell timer is the backstop for any missed one-shot.
        if let Some(target) = self.peek.as_ref().and_then(|p| p.target) {
            if !self.tasks.iter().any(|t| t.hwnd == target) {
                self.hide_peek_window();
            }
        }
        self.update_peek();
        let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd()) else {
            return;
        };
        let Some(rect) = self.surface_rect() else {
            self.set_occluded(true);
            return;
        };
        let bar = RECT {
            left: rect.0,
            top: rect.1,
            right: rect.0 + rect.2,
            bottom: rect.1 + rect.3,
        };
        if !self.preview && taskbar_area::covered(bar, hwnd) {
            self.set_occluded(true);
            return;
        }
        self.set_occluded(false);
        let _ = desktop::set_topmost(hwnd, true);
        let cur = window::window_rect(hwnd);
        if cur.left != rect.0
            || cur.top != rect.1
            || cur.right - cur.left != rect.2
            || cur.bottom - cur.top != rect.3
        {
            let _ = window::set_window_bounds(hwnd, rect.0, rect.1, rect.2, rect.3);
            if let Some(p) = self.panel.as_mut() {
                let _ = p.resize(rect.2, rect.3);
            }
            self.tick();
        }
    }

    /// Hide/show the strip with the fullscreen rule — hidden costs nothing
    /// (the compositor never commits a hidden window's surface).
    fn set_occluded(&mut self, occluded: bool) {
        if self.occluded == occluded {
            return;
        }
        self.occluded = occluded;
        if occluded {
            self.hide_peek_window();
        }
        if let Some(w) = self.window.as_ref() {
            if occluded {
                w.hide();
            } else {
                w.show_no_activate();
                self.tick();
            }
        }
    }

    /// Snap back onto the strip (settings/theme apply paths).
    fn reposition(&mut self) {
        let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd()) else {
            return;
        };
        let Some(rect) = self.surface_rect() else {
            return;
        };
        let _ = window::set_window_bounds(hwnd, rect.0, rect.1, rect.2, rect.3);
        if let Some(p) = self.panel.as_mut() {
            let _ = p.resize(rect.2, rect.3);
        }
    }
}

/// The bar itself: material fill edge to edge, then the themed hairline
/// across the top. The acrylic/blur of the real material comes from the
/// window-level accent policy (applied by the caller); the fill painted here
/// is the tint the blur composes under.
fn paint_bar(s: &coredesk_render::DrawingSession<'_>, w: f32, h: f32, style: &BandStyle) {
    match &style.bar {
        Material::Acrylic { tint, opacity, .. } => {
            let a = opacity.clamp(0.0, 1.0);
            if let Ok(b) = s.create_solid_brush(ColorF::new(
                tint[0] as f32 / 255.0,
                tint[1] as f32 / 255.0,
                tint[2] as f32 / 255.0,
                a,
            )) {
                s.fill_rect(&Rect::from_xywh(0.0, 0.0, w, h), &b);
            }
        }
        Material::Solid([r, g, b, a]) => {
            if let Ok(brush) = s.create_solid_brush(ColorF::new(
                *r as f32 / 255.0,
                *g as f32 / 255.0,
                *b as f32 / 255.0,
                *a as f32 / 255.0,
            )) {
                s.fill_rect(&Rect::from_xywh(0.0, 0.0, w, h), &brush);
            }
        }
        Material::Gradient(stops) if !stops.is_empty() => {
            let gs: Vec<_> = stops
                .iter()
                .map(|(o, c)| {
                    coredesk_render::GradientStop::new(
                        *o,
                        ColorF::new(
                            c[0] as f32 / 255.0,
                            c[1] as f32 / 255.0,
                            c[2] as f32 / 255.0,
                            c[3] as f32 / 255.0,
                        ),
                    )
                })
                .collect();
            if let Ok(b) =
                s.create_linear_gradient(Vector2::new(0.0, 0.0), Vector2::new(0.0, h), &gs)
            {
                s.fill_rect(&Rect::from_xywh(0.0, 0.0, w, h), &b);
            }
        }
        _ => {}
    }
    // The themed hairline: the border brush's brightest stop rides the top
    // edge — what the XAML border reads as on a bottom-docked bar.
    if let Some(&(_, first)) = style.border.first() {
        if let Ok(b) = s.create_solid_brush(ColorF::new(
            first[0] as f32 / 255.0,
            first[1] as f32 / 255.0,
            first[2] as f32 / 255.0,
            first[3] as f32 / 255.0,
        )) {
            s.fill_rect(&Rect::from_xywh(0.0, 0.0, w, 1.0), &b);
        }
    }
}

/// Hover/press chrome for one button box: the overlay tint in the style's
/// corner radius, pressed stronger than hovered — the role conversion of
/// `Background@InactivePointerOver`/`Pressed`.
fn paint_button_chrome(
    s: &coredesk_render::DrawingSession<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    style: &BandStyle,
    hover: Option<Region>,
    pressed: Option<Region>,
    region: Region,
) {
    let strength = if pressed == Some(region) {
        0.85
    } else if hover == Some(region) {
        0.55
    } else {
        return;
    };
    let inset = 4.0f32;
    let rect = Rect::from_xywh(
        x + inset,
        y + inset,
        (w - inset * 2.0).max(1.0),
        (h - inset * 2.0).max(1.0),
    );
    if let Ok(b) = s.create_solid_brush(ColorF::new(
        style.overlay[0] as f32 / 255.0,
        style.overlay[1] as f32 / 255.0,
        style.overlay[2] as f32 / 255.0,
        strength * 0.5,
    )) {
        s.fill_rounded_rect(&RoundedRect::uniform(rect, style.radius), &b);
    }
}

/// The fallback start glyph: the four-pane logo in the style's accent, drawn
/// when the theme ships no image — simple geometry, scales cleanly.
fn paint_fallback_logo(
    s: &coredesk_render::DrawingSession<'_>,
    left: f32,
    start_w: f32,
    h: f32,
    style: &BandStyle,
) {
    let size = 18.0f32;
    let gap = 2.0f32;
    let cell = (size - gap) / 2.0;
    let x0 = left + (start_w - size) / 2.0;
    let y0 = (h - size) / 2.0;
    if let Ok(b) = s.create_solid_brush(ColorF::new(
        style.accent[0] as f32 / 255.0,
        style.accent[1] as f32 / 255.0,
        style.accent[2] as f32 / 255.0,
        0.95,
    )) {
        for (dx, dy) in [
            (0.0, 0.0),
            (cell + gap, 0.0),
            (0.0, cell + gap),
            (cell + gap, cell + gap),
        ] {
            s.fill_rect(&Rect::from_xywh(x0 + dx, y0 + dy, cell, cell), &b);
        }
    }
}

/// Two right-aligned lines: time over date, in the ink the bar's darkness
/// calls for.
fn paint_clock(
    s: &coredesk_render::DrawingSession<'_>,
    w: f32,
    h: f32,
    clock_w: f32,
    style: &BandStyle,
    tfmt: &TextFormat,
    dfmt: &TextFormat,
) {
    let (time, date) = coredesk_platform::locale::short_time_and_date();
    let ink = if style.ink_light {
        ColorF::new(0.96, 0.97, 0.98, 1.0)
    } else {
        ColorF::new(0.08, 0.09, 0.11, 1.0)
    };
    let Ok(brush) = s.create_solid_brush(ink) else {
        return;
    };
    let right = w - CLOCK_MARGIN_DIP;
    let left = w - clock_w;
    // Two stacked lines vertically centred as a block.
    let time_h = TextLayout::new(&time, tfmt, clock_w, h)
        .map(|l| l.metrics().height)
        .unwrap_or(14.0);
    let date_h = TextLayout::new(&date, dfmt, clock_w, h)
        .map(|l| l.metrics().height)
        .unwrap_or(13.0);
    let block = time_h + date_h + 1.0;
    let mut y = ((h - block) / 2.0).max(0.0);
    s.draw_text(&time, tfmt, &Rect::new(left, y, right, y + time_h), &brush);
    y += time_h + 1.0;
    s.draw_text(&date, dfmt, &Rect::new(left, y, right, y + date_h), &brush);
}
