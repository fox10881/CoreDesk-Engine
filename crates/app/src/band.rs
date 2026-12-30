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
use std::path::PathBuf;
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

use crate::commands::{Command, CommandQueue};

pub const BAND_CLASS: &str = "CoreDeskEngine.NativeBand";

const TIMER_TICK: usize = 1;
const TIMER_TRACK: usize = 2;
const TICK_MS: u32 = 1_000;
const TRACK_MS: u32 = 500;

const VK_LWIN: u8 = 0x5B;
const VK_N: u8 = 0x4E;

/// Fallback strip height in DIPs when the hidden taskbar's rect cannot be
/// read (Explorer mid-restart) — the stock Windows 11 taskbar height.
const FALLBACK_HEIGHT_DIP: f32 = 48.0;
/// Clock strip width in DIPs — room for "11:59 PM" over a short date.
const CLOCK_WIDTH_DIP: f32 = 78.0;
/// Padding between the clock text and the screen edge.
const CLOCK_MARGIN_DIP: f32 = 10.0;
/// A task button's width in DIPs — room for the icon and a readable title
/// fragment; the strip clips what does not fit rather than shrinking buttons
/// into noise (overflow UX is M4 work).
const TASK_BTN_WIDTH_DIP: f32 = 170.0;
/// Gap between task buttons in DIPs.
const TASK_BTN_GAP_DIP: f32 = 4.0;
/// Task icon edge in DIPs.
const TASK_ICON_DIP: f32 = 22.0;
/// Tray icon edge in DIPs.
const TRAY_ICON_DIP: f32 = 18.0;
/// Gap between tray icons in DIPs.
const TRAY_GAP_DIP: f32 = 6.0;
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
    /// A tray icon — indexes `Core::tray_icons`.
    Tray(usize),
    /// A system-status glyph — volume/network/battery.
    Status(StatusKind),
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
    config_dir: PathBuf,
    queue: CommandQueue,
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

    pub fn new(class: WindowClass, stack: Rc<RenderStack>, queue: CommandQueue) -> Self {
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
                occluded: false,
                hidden: None,
                config_dir: PathBuf::new(),
                queue,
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
            })),
        }
    }

    pub fn is_open(&self) -> bool {
        self.core.borrow().window.is_some()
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
    ) -> Result<()> {
        self.close();
        {
            let mut c = self.core.borrow_mut();
            c.config_dir = config_dir;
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

        let Some(rect) = band_rect(self.core.borrow().dpi) else {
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
                        c.tick();
                        Some(0)
                    }
                    msg::WM_LBUTTONDOWN => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let region = c.region_at(x, y);
                        c.pressed = region;
                        c.tick();
                        Some(0)
                    }
                    msg::WM_RBUTTONDOWN => Some(0),
                    msg::WM_LBUTTONUP => {
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let hit = c.region_at(x, y);
                        let was = c.pressed.take();
                        c.tick();
                        if was.is_some() && was == hit {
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
                            drop(c);
                            if let Some(icon) = tray {
                                deliver_tray(&icon, false);
                            } else {
                                activate(hit, hwnd, task);
                            }
                        }
                        Some(0)
                    }
                    msg::WM_RBUTTONUP => {
                        // Right click: tray menus only in v1 — task-button jump
                        // lists are M4 (they speak ITaskbarList, not this path).
                        let (x, y) = (msg::lo_i16(lparam) as f32, msg::hi_i16(lparam) as f32);
                        let hit = c.region_at(x, y);
                        let tray = match hit {
                            Some(Region::Tray(i)) => c.tray_icons.get(i).cloned(),
                            _ => None,
                        };
                        drop(c);
                        if let Some(icon) = tray {
                            deliver_tray(&icon, true);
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
                        Some(0)
                    }
                    msg::WM_ERASEBKGND => Some(1),
                    msg::WM_DESTROY => {
                        c.window = None;
                        c.queue.push(Command::WindowGone(hwnd));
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
        coredesk_platform::dwm::sync_app_glass(hwnd, "acrylic", None);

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
        // The band is up and covering the strip — now the real taskbar's
        // pixels go. A hide failure is not cosmetic (two bars at once), so
        // the band closes back down and the error propagates.
        let dir = self.core.borrow().config_dir.clone();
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
        c.tray_host = None;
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
    let px = (28.0 * scale).ceil() as u32;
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

/// Opens the native flyout for a band region. Both entries go around the
/// input system entirely — Start through the immersive-shell launcher
/// service, the clock through the notification center's own protocol —
/// because injected keystrokes are filtered on hardened machines and after
/// shell restarts (the 2026-12-26 blackout probe: every injection path
/// dead, custom hotkeys fine, shell chords dead). Keystroke synthesis
/// survives only as a last-resort fallback that fails silently and
/// harmlessly.
fn activate(region: Option<Region>, hwnd: HWND, task: Option<(HWND, bool, String)>) {
    if let (Some(Region::Task(_)), Some((tw, minimized, title))) = (region, task) {
        focus_task(tw, minimized, &title);
        return;
    }
    match region {
        Some(Region::Start) => {
            let hmon = monitors::monitor_from_window(hwnd).0 as isize;
            match coredesk_platform::shell_launcher::toggle_start(hmon) {
                Ok(coredesk_platform::shell_launcher::StartToggle::Opened) => {
                    tracing::info!("band: start clicked — start opened via immersive launcher")
                }
                Ok(coredesk_platform::shell_launcher::StartToggle::Dismissed) => {
                    tracing::info!("band: start clicked — start dismissed via immersive launcher")
                }
                Err(e) => {
                    tracing::warn!(error = %e, "band: immersive launcher failed — falling back to LWin injection");
                    window::key_tap(VK_LWIN, &[]);
                }
            }
        }
        Some(Region::Clock) => {
            match coredesk_platform::shell_launcher::toggle_notification_center() {
                Ok(()) => tracing::info!(
                    "band: clock clicked — notification center toggled via ms-actioncenter"
                ),
                Err(e) => {
                    tracing::warn!(error = %e, "band: ms-actioncenter failed — falling back to Win+N injection");
                    window::key_tap(VK_N, &[VK_LWIN]);
                }
            }
        }
        Some(Region::Status(kind)) => {
            // Win+A is an injected chord — dead on hardened input pipelines.
            // The documented jump is the element's settings page (design §3.6).
            let page = match kind {
                StatusKind::Volume => "sound",
                StatusKind::Network => "network",
                StatusKind::Battery => "batterysaver",
            };
            match coredesk_platform::status::open_settings_page(page) {
                Ok(()) => {
                    tracing::info!(page, "band: status cluster clicked — settings page opened")
                }
                Err(e) => tracing::warn!(error = %e, page, "band: status settings page failed"),
            }
        }
        _ => {}
    }
}

impl Core {
    fn scale(&self) -> f32 {
        self.dpi.max(96) as f32 / 96.0
    }

    /// Layout in DIPs: start button width, clock strip width.
    fn layout(&self) -> (f32, f32) {
        (self.style.start_width, CLOCK_WIDTH_DIP)
    }

    /// The x a task button starts at, in DIPs.
    fn task_x(&self, idx: usize) -> f32 {
        let (start_w, _) = self.layout();
        start_w + TASK_BTN_GAP_DIP + idx as f32 * (TASK_BTN_WIDTH_DIP + TASK_BTN_GAP_DIP)
    }

    /// One source of truth for the right strip's geometry in DIPs: tray slots
    /// as (tray_icons index, x), cluster slots as (kind, x), and the clock's
    /// width. Paint and hit-testing both read it — a mismatch is a click that
    /// lands on the wrong icon.
    fn right_layout(&self, width_dip: f32) -> (Vec<(usize, f32)>, Vec<(StatusKind, f32)>, f32) {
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
        (tray, cluster, clock_w)
    }

    /// Which region a client-space point (physical px, scaled to DIPs here)
    /// falls into.
    fn region_at(&self, x_px: f32, _y_px: f32) -> Option<Region> {
        let scale = self.scale();
        let (start_w, clock_w) = self.layout();
        let x = x_px / scale;
        let width_dip = self
            .panel
            .as_ref()
            .map(|p| p.size_px().0 as f32 / scale)
            .unwrap_or(0.0);
        // Tasks first — their strip sits beside start, so an overlapping x is
        // theirs before it can be the bare bar's.
        if x > start_w && x < width_dip - clock_w {
            for i in 0..self.tasks.len() {
                let bx = self.task_x(i);
                if x >= bx && x <= bx + TASK_BTN_WIDTH_DIP {
                    return Some(Region::Task(i));
                }
            }
            // Tray icons then the status cluster — hidden icons wait for the
            // overflow panel (M4).
            let (tray, cluster, _) = self.right_layout(width_dip);
            for (idx, bx) in tray {
                if x >= bx - 2.0 && x <= bx + TRAY_ICON_DIP + 2.0 {
                    return Some(Region::Tray(idx));
                }
            }
            for (kind, bx) in cluster {
                if x >= bx - 2.0 && x <= bx + STATUS_ICON_DIP + 2.0 {
                    return Some(Region::Status(kind));
                }
            }
        }
        if x <= start_w {
            Some(Region::Start)
        } else if x >= width_dip - clock_w {
            Some(Region::Clock)
        } else {
            Some(Region::Bar)
        }
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        let region = self.region_at(x, y).filter(|r| *r != Region::Bar);
        if region != self.hover {
            self.hover = region;
            self.tick();
        }
        if let Some(w) = self.window.as_ref() {
            window::track_mouse_leave(w.hwnd());
        }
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
        let img = self.start_img.clone();
        let mut bmp_slot = self.start_bmp.take();
        let tasks = self.tasks.clone();
        let icons = self.icons.clone();
        let mut icon_bmps = core::mem::take(&mut self.icon_bmps);
        let foreground = self.foreground;
        let tray = self.tray_icons.clone();
        let tray_pix = self.tray_pix.clone();
        let mut tray_bmps = core::mem::take(&mut self.tray_bmps);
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
        let (tray_slots, cluster_slots, _) = self.right_layout(width_dip);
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
        let ok = panel.draw(dpi, |s, w, h| {
            s.clear(ColorF::new(0.0, 0.0, 0.0, 0.0));
            paint_bar(s, w, h, &style);
            // Start button: hover/press overlay, then the themed image or the
            // fallback logo, centred in its box.
            let (start_w, clock_w) = (style.start_width, CLOCK_WIDTH_DIP);
            paint_button_chrome(
                s,
                0.0,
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
                    bmp_slot = s.create_bitmap(&img.bgra, img.width, img.height).ok();
                }
                if let Some(bmp) = bmp_slot.as_ref() {
                    let box_dp = 24.0f32;
                    let ar = img.width as f32 / img.height.max(1) as f32;
                    let (iw, ih) = if ar >= 1.0 {
                        (box_dp, box_dp / ar)
                    } else {
                        (box_dp * ar, box_dp)
                    };
                    let x = (start_w - iw) / 2.0;
                    let y = (h - ih) / 2.0;
                    s.draw_bitmap(bmp, &Rect::from_xywh(x, y, iw, ih), 1.0);
                }
            } else {
                paint_fallback_logo(s, start_w, h, &style);
            }
            // Task buttons: chrome, active underline, icon, truncated title.
            for (i, t) in tasks.iter().enumerate() {
                let bx = style.start_width
                    + TASK_BTN_GAP_DIP
                    + i as f32 * (TASK_BTN_WIDTH_DIP + TASK_BTN_GAP_DIP);
                if bx + TASK_BTN_WIDTH_DIP > w - clock_w {
                    break;
                }
                paint_button_chrome(
                    s,
                    bx,
                    0.0,
                    TASK_BTN_WIDTH_DIP,
                    h,
                    &style,
                    hover,
                    pressed,
                    Region::Task(i),
                );
                let active = t.hwnd == foreground && !t.minimized;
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
                            &Rect::from_xywh(
                                bx + (TASK_BTN_WIDTH_DIP - aw) / 2.0,
                                h - 3.0,
                                aw,
                                2.0,
                            ),
                            &ab,
                        );
                    }
                }
                if let Some(Some(icon)) = icons.get(&t.exe_name) {
                    if !icon_bmps.contains_key(&t.exe_name) {
                        if let Ok(bmp) = s.create_bitmap(&icon.bgra, icon.width, icon.height) {
                            icon_bmps.insert(t.exe_name.clone(), bmp);
                        }
                    }
                    if let Some(bmp) = icon_bmps.get(&t.exe_name) {
                        let box_dp = TASK_ICON_DIP;
                        let ar = icon.width as f32 / icon.height.max(1) as f32;
                        let (iw, ih) = if ar >= 1.0 {
                            (box_dp, box_dp / ar)
                        } else {
                            (box_dp * ar, box_dp)
                        };
                        let ix = bx + 8.0;
                        let iy = (h - ih) / 2.0;
                        let alpha = if t.minimized { 0.55 } else { 1.0 };
                        s.draw_bitmap(bmp, &Rect::from_xywh(ix, iy, iw, ih), alpha);
                    }
                }
                if let Some(fmt) = title_fmt.as_ref() {
                    let tx = bx + 8.0 + TASK_ICON_DIP + 6.0;
                    // Vertically centred single line — the layout box hugs the text height.
                    let tl = TextLayout::new(&t.title, fmt, TASK_BTN_WIDTH_DIP, h)
                        .map(|l| l.metrics().height)
                        .unwrap_or(14.0);
                    let ty = ((h - tl) / 2.0).max(0.0);
                    let tr = Rect::new(tx, ty, bx + TASK_BTN_WIDTH_DIP - 6.0, ty + tl);
                    let alpha = if t.minimized { 0.55 } else { 1.0 };
                    let ink = if style.ink_light {
                        ColorF::new(0.96, 0.97, 0.98, alpha)
                    } else {
                        ColorF::new(0.08, 0.09, 0.11, alpha)
                    };
                    if let Ok(tb) = s.create_solid_brush(ink) {
                        s.draw_text(&t.title, fmt, &tr, &tb);
                    }
                }
            }
            // Tray icons then the status cluster — geometry precomputed by
            // right_layout, the exact source the hit-test reads.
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
        self.start_bmp = bmp_slot;
        self.icon_bmps = icon_bmps;
        self.tray_bmps = tray_bmps;
        match ok {
            Ok(true) => {}
            Ok(false) => {
                if !self.device_lost {
                    self.device_lost = true;
                    self.queue.push(Command::DeviceLost);
                }
            }
            Err(e) => tracing::warn!(error = %e, "band: draw failed"),
        }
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
        for t in self.tasks.clone().iter() {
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
        for icon in self.tray_icons.clone().iter() {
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
        if let Some(h) = self.hidden.as_mut() {
            h.keeper_tick();
        }
        self.refresh_tasks();
        self.refresh_tray();
        self.refresh_status();
        let Some(hwnd) = self.window.as_ref().map(|w| w.hwnd()) else {
            return;
        };
        let Some(rect) = band_rect(self.dpi) else {
            self.set_occluded(true);
            return;
        };
        let bar = RECT {
            left: rect.0,
            top: rect.1,
            right: rect.0 + rect.2,
            bottom: rect.1 + rect.3,
        };
        if taskbar_area::covered(bar, hwnd) {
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
        let Some(rect) = band_rect(self.dpi) else {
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
    start_w: f32,
    h: f32,
    style: &BandStyle,
) {
    let size = 18.0f32;
    let gap = 2.0f32;
    let cell = (size - gap) / 2.0;
    let x0 = (start_w - size) / 2.0;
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
