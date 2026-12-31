use super::{controls::Controls, feed, style_path, theme_json};
use crate::band::PreviewPanel;
use coredesk_core::{band_style, styles_fs};
use coredesk_platform::{
    HWND, desktop, dwm, monitors, msg, shell,
    window::{self, Window, WindowBuilder, WindowClass, style},
};
use coredesk_render::{
    Bitmap, ColorF, Panel, Rect, RenderStack, RoundedRect, TextAlignment, TextFormat,
};
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};
use windows_core::Result;

/// The three actions the start-menu power flyout offers.
#[derive(Clone, Copy, PartialEq)]
pub enum PowerAction {
    Sleep,
    Shutdown,
    Restart,
}

impl PowerAction {
    fn glyph(self) -> &'static str {
        match self {
            Self::Sleep => "\u{E708}",
            Self::Shutdown => "\u{E7E8}",
            Self::Restart => "\u{E777}",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Sleep => "Sleep",
            Self::Shutdown => "Shut down",
            Self::Restart => "Restart",
        }
    }
    /// Executes the action immediately — the confirm step in the menu is the
    /// safety, so no `/t` grace period rides along.
    fn run(self) {
        match self {
            Self::Sleep => {
                let _ = coredesk_platform::power::sleep();
            }
            Self::Shutdown | Self::Restart => {
                let mut command = std::process::Command::new("shutdown.exe");
                command.args([if self == Self::Restart { "/r" } else { "/s" }, "/t", "0"]);
                let _ = command.spawn();
            }
        }
    }
}

fn power_actions() -> [PowerAction; 3] {
    [
        PowerAction::Sleep,
        PowerAction::Shutdown,
        PowerAction::Restart,
    ]
}

/// The power flyout's frame: right edge aligned under the power button,
/// bottom edge just above the panel's account strip.
fn power_menu_rect(w: f32, h: f32) -> Rect {
    let width = 210.;
    let height = 3. * 38. + 12.;
    Rect::from_xywh(w - 46. - width, h - 76. - height - 6., width, height)
}

fn power_row_rect(menu: Rect, i: usize) -> Rect {
    Rect::from_xywh(
        menu.left + 6.,
        menu.top + 6. + 38. * i as f32,
        menu.right - menu.left - 12.,
        38.,
    )
}

pub struct Popup {
    pub kind: PreviewPanel,
    pub window: Rc<Window>,
    _target: windows_composition::DesktopWindowTarget,
}

struct View {
    controls: Option<Controls>,
    closed: bool,
    panel: Panel,
    dpi: u32,
    feed: Option<feed::Feed>,
    rows: feed::Data,
    glass: ColorF,
    center: Option<super::center::Center>,
    panel_radius: f32,
    icons: HashMap<PathBuf, Option<Bitmap>>,
    loader: Option<feed::Icons>,
    hwnd: HWND,
    query: String,
    pinned_only: bool,
    power_menu: bool,
    power_confirm: Option<PowerAction>,
    search_focused: bool,
    pins: Rc<RefCell<Vec<PathBuf>>>,
    pins_dir: Option<PathBuf>,
    page: usize,
    hover: Option<usize>,
    cursor: Option<usize>,
    visible: Vec<(usize, Rect)>,
    width: f32,
    height: f32,
    radius: f32,
}

// Adapted from rustyfiles rf-win/src/dock/startpage.rs (MIT, third_party/rustyfiles/LICENSE).
fn page_range(page: usize, per_page: usize, total: usize) -> std::ops::Range<usize> {
    let from = page.min(total.div_ceil(per_page).saturating_sub(1)) * per_page;
    from..(from + per_page).min(total)
}

// Keep the user's scale while there is room. Reflow the grid before
// reducing the drawing DPI. Input and rendering share this exact value.
fn fit_panel(
    kind: PreviewPanel,
    monitor_dpi: u32,
    width: i32,
    height: i32,
) -> Option<(u32, i32, i32)> {
    let (target_w, target_h, min_h) = match kind {
        PreviewPanel::Start => (470, 740, 402),
        PreviewPanel::Controls => (360, 339, 339),
        PreviewPanel::Notifications => (336, 616, 300),
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    let dpi = monitor_dpi
        .min((width as u32) * 96 / target_w)
        .min((height as u32) * 96 / min_h);
    if dpi == 0 {
        return None;
    }
    let px = |dip: u32| (dip * dpi).div_ceil(96) as i32;
    Some((dpi, px(target_w), height.min(px(target_h))))
}

#[test]
fn panels_fit_work_areas_at_fractional_and_high_scaling() {
    for (width, height) in [
        (800, 600),
        (1280, 720),
        (1920, 1080),
        (1080, 1920),
        (2560, 1440),
        (3840, 2160),
        (5120, 1440),
    ] {
        for dpi in [96, 120, 144, 168, 192, 216, 240, 288, 336, 384] {
            let available = height - 128 * dpi as i32 / 96;
            for kind in [
                PreviewPanel::Start,
                PreviewPanel::Controls,
                PreviewPanel::Notifications,
            ] {
                let (scale, w, h) = fit_panel(kind, dpi, width, available).unwrap();
                assert!(scale <= dpi && w <= width && h <= available);
                if kind == PreviewPanel::Controls {
                    assert!(h * 96 >= 339 * scale as i32)
                }
            }
        }
    }
    assert_eq!(
        fit_panel(PreviewPanel::Start, 288, 3792, 1848),
        Some((288, 1410, 1848))
    );
}

impl Popup {
    pub fn open(
        class: &WindowClass,
        stack: &RenderStack,
        bar: HWND,
        kind: PreviewPanel,
        pins: Rc<RefCell<Vec<PathBuf>>>,
        style: &str,
        pins_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let start = kind == PreviewPanel::Start;
        let controls = kind == PreviewPanel::Controls;
        let monitor_dpi = window::dpi_of(bar);
        let rect = window::window_rect(bar);
        let top =
            monitors::query(monitors::monitor_from_window(bar)).map_or(0, |m| m.work_area.top);
        let gap = (8. * monitor_dpi as f32 / 96.).round() as i32;
        let (dpi, w, h) = fit_panel(
            kind,
            monitor_dpi,
            rect.right - rect.left,
            rect.top - top - 2 * gap,
        )
        .ok_or_else(|| {
            windows_core::Error::new(
                windows_core::HRESULT(0x80004005u32 as i32),
                "Insufficient work area",
            )
        })?;
        let scale = dpi as f32 / 96.;
        let x = if start {
            rect.left + (rect.right - rect.left - w) / 2
        } else {
            rect.right - w
        };
        let path = style_path(
            if start {
                styles_fs::START_MENU_DIR
            } else {
                styles_fs::NOTIFICATION_CENTER_DIR
            },
            style,
        );
        let json = theme_json(&path);
        let constants = band_style::constant_map(
            &json["styleConstants"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>(),
        );
        let radius = constants
            .get(if start {
                "ElementCornerRadius"
            } else {
                "CardRadius"
            })
            .and_then(|s| s.parse().ok())
            .unwrap_or(10.);
        // Legacy user catalogs may still carry image brushes. Only use tint
        // values, never resolve a window background to a file.
        let tint = match band_style::resolve_material("Background", &constants) {
            band_style::Material::Acrylic { tint, .. } => tint,
            _ => [10, 12, 16],
        };
        let glass = ColorF::new(
            tint[0] as f32 / 255.,
            tint[1] as f32 / 255.,
            tint[2] as f32 / 255.,
            if start {
                0.46
            } else if controls {
                0.32
            } else {
                0.16
            },
        );
        let mut panel = Panel::new(stack)?;
        panel.resize(w, h)?;
        let view = Rc::new(RefCell::new(View {
            panel,
            dpi,
            feed: (!controls).then(|| feed::watch(start)),
            closed: false,
            controls: controls.then(Controls::new),
            rows: Err("Loading…"),
            glass,
            center: (kind == PreviewPanel::Notifications).then(super::center::Center::default),
            panel_radius: constants
                .get("PanelRadius")
                .and_then(|r| r.parse().ok())
                .unwrap_or(13.),
            icons: HashMap::new(),
            loader: start.then(|| feed::Icons::new((32 * dpi / 96).max(32))),
            hwnd: HWND::default(),
            query: String::new(),
            pinned_only: false,
            power_menu: false,
            power_confirm: None,
            search_focused: false,
            pins,
            pins_dir,
            page: 0,
            hover: None,
            cursor: None,
            visible: vec![],
            width: w as f32 / scale,
            height: h as f32 / scale,
            radius,
        }));
        let weak = Rc::new(std::cell::OnceCell::<std::rc::Weak<Window>>::new());
        let link = weak.clone();
        let state = view.clone();
        let window = Rc::new(
            WindowBuilder::new(class)
                .title(if start {
                    "CoreDesk Start"
                } else if controls {
                    "CoreDesk Controls"
                } else {
                    "CoreDesk Notifications"
                })
                .ex_style(style::EX_TOOLWINDOW | style::EX_NOREDIRECTIONBITMAP)
                .bounds(x, rect.top - gap - h, w, h)
                .create(Box::new(move |_, m, wp, lp| {
                    let window = link.get()?.upgrade()?;
                    let mut v = state.try_borrow_mut().ok()?;
                    if v.closed {
                        return None;
                    }
                    let mut launch = None;
                    let mut close = false;
                    match m {
                        msg::WM_CLOSE | msg::WM_DISPLAYCHANGE | msg::WM_DPICHANGED => close = true,
                        msg::WM_ACTIVATE if wp & 0xffff == 0 => close = true,
                        msg::WM_TIMER if wp == 2 => {
                            let batch = v.loader.as_mut()?.receive();
                            if !v.loader.as_ref()?.busy() {
                                window.kill_timer(2)
                            }
                            if batch.is_empty() {
                                return Some(0);
                            }
                            let _ = v.paint_batch(batch);
                            return Some(0);
                        }
                        msg::WM_TIMER if controls => {
                            if !v.controls.as_mut()?.refresh() {
                                return Some(0);
                            }
                        }
                        msg::WM_TIMER => {
                            match v.feed.as_ref()?.data.try_recv() {
                                Ok(rows) if rows != v.rows => v.rows = rows,
                                _ => return Some(0),
                            }
                            if start {
                                window.kill_timer(1)
                            }
                        }
                        msg::WM_CHAR if start && v.search_focused => {
                            match char::from_u32(wp as u32)? {
                                '\u{8}' => {
                                    v.query.pop();
                                }
                                c if !c.is_control() && v.query.len() < 100 => v.query.push(c),
                                _ => return Some(0),
                            }
                            v.cursor = None;
                            v.page = 0;
                            v.hover = None;
                        }
                        msg::WM_KEYDOWN if wp == 27 => {
                            if start && v.power_confirm.is_some() {
                                v.power_confirm = None;
                                close = false;
                            } else if start && v.power_menu {
                                v.power_menu = false;
                                close = false;
                            } else if v.query.is_empty() && v.pinned_only {
                                v.switch_tab();
                            } else if v.query.is_empty() {
                                close = true
                            } else {
                                v.cursor = None;
                                v.query.clear();
                                v.page = 0;
                                v.hover = None
                            }
                        }
                        msg::WM_KEYDOWN if start && wp == 9 => v.switch_tab(),
                        msg::WM_KEYDOWN if start && (37..=40).contains(&wp) => {
                            v.move_cursor(wp);
                        }
                        msg::WM_KEYDOWN if wp == 13 && start => {
                            let slot = v.cursor.unwrap_or(0);
                            launch = v.visible.get(slot).and_then(|(i, _)| v.path(*i));
                            close = launch.is_some();
                        }
                        msg::WM_LBUTTONDOWN if start => {
                            let (x, y) = (
                                msg::lo_i16(lp) as f32 / scale,
                                msg::hi_i16(lp) as f32 / scale,
                            );
                            v.search_focused = (v.width / 2. - 175. ..v.width / 2. + 175.)
                                .contains(&x)
                                && (26. ..76.).contains(&y);
                            if v.search_focused {
                                window::claim_foreground(window.hwnd());
                                window::set_focus(window.hwnd());
                            }
                            return Some(0);
                        }
                        _ if controls => {
                            let width = v.width;
                            let result = v.controls.as_mut()?.handle(
                                window.hwnd(),
                                m,
                                wp,
                                lp,
                                scale,
                                width,
                            )?;
                            match result {
                                super::controls::Response::Close => close = true,
                                super::controls::Response::Ignore => return Some(0),
                                super::controls::Response::Paint => {}
                            }
                        }
                        _ if kind == PreviewPanel::Notifications => {
                            let (w, h) = (v.width, v.height);
                            let count = v.rows.as_ref().map_or(0, Vec::len);
                            let center = v.center.as_mut()?;
                            match m {
                                msg::WM_MOUSEWHEEL => center.wheel(
                                    msg::hi_i16(wp as isize) > 0,
                                    h,
                                    msg::hi_i16(lp) as f32 / scale
                                        - window.window_rect().top as f32 / scale,
                                    count,
                                ),
                                msg::WM_KEYDOWN if matches!(wp, 33 | 34 | 38 | 40) => {
                                    center.scroll(wp == 33 || wp == 38, h, count)
                                }
                                msg::WM_LBUTTONUP => {
                                    let x = msg::lo_i16(lp) as f32 / scale;
                                    let y = msg::hi_i16(lp) as f32 / scale;
                                    if x > w - 48. && (16. ..46.).contains(&y) {
                                        let _ = coredesk_platform::status::open_settings_page(
                                            "notifications",
                                        );
                                        close = true
                                    } else {
                                        center.click(x, y, w, h, count);
                                    }
                                }
                                _ => return None,
                            }
                        }
                        msg::WM_MOUSEWHEEL | msg::WM_KEYDOWN => {
                            let back = if m == msg::WM_MOUSEWHEEL {
                                msg::hi_i16(wp as isize) > 0
                            } else {
                                match wp {
                                    33 => true,
                                    34 => false,
                                    _ => return None,
                                }
                            };
                            v.turn(back)
                        }
                        msg::WM_MOUSEMOVE | msg::WM_LBUTTONUP | msg::WM_RBUTTONUP => {
                            let (x, y) = (
                                msg::lo_i16(lp) as f32 / scale,
                                msg::hi_i16(lp) as f32 / scale,
                            );
                            let hit = v
                                .visible
                                .iter()
                                .find(|(_, r)| {
                                    x >= r.left && x < r.right && y >= r.top && y < r.bottom
                                })
                                .map(|(i, _)| *i);
                            if m == msg::WM_RBUTTONUP {
                                if let Some(path) = hit.and_then(|i| v.path(i)) {
                                    let mut pins = v.pins.borrow_mut();
                                    if let Some(pos) = pins.iter().position(|p| *p == path) {
                                        pins.remove(pos);
                                    } else {
                                        pins.push(path)
                                    }
                                    if let Some(dir) = v.pins_dir.as_ref() {
                                        super::save_start_pins(dir, &pins);
                                    }
                                    drop(pins);
                                    v.cursor = None;
                                    v.hover = None;
                                }
                            } else if m == msg::WM_MOUSEMOVE {
                                if v.hover == hit {
                                    return Some(0);
                                }
                                v.cursor = None;
                                v.hover = hit;
                            } else if v.power_menu && {
                                let menu = power_menu_rect(v.width, v.height);
                                x >= menu.left && x < menu.right && y >= menu.top && y < menu.bottom
                            } {
                                let menu = power_menu_rect(v.width, v.height);
                                let hit_row = (0..3).find(|i| {
                                    let r = power_row_rect(menu, *i);
                                    x >= r.left && x < r.right && y >= r.top && y < r.bottom
                                });
                                // A click inside the frame but between rows is
                                // swallowed rather than falling through to a
                                // launcher hit-test.
                                if let Some(i) = hit_row {
                                    let action = power_actions()[i];
                                    // Sleep fires on one tap like the shell's own
                                    // menu — waking is one key away. The destructive
                                    // two arm first: never on a single click.
                                    let instant = action == PowerAction::Sleep;
                                    if instant || v.power_confirm == Some(action) {
                                        v.power_menu = false;
                                        v.power_confirm = None;
                                        action.run();
                                        close = true;
                                    } else {
                                        v.power_confirm = Some(action);
                                    }
                                }
                            } else if x > v.width - 50. && y < 60. {
                                close = true
                            } else if (91. ..125.).contains(&y)
                                && (v.width / 2. + 68. ..v.width / 2. + 180.).contains(&x)
                            {
                                v.switch_tab()
                            } else if (v.height - 115. ..v.height - 76.).contains(&y) {
                                let back = x < v.width / 2.;
                                v.turn(back)
                            } else if (v.height - 68. ..v.height - 20.).contains(&y) {
                                if (46. ..251.).contains(&x) {
                                    let _ = coredesk_platform::shell_launcher::open_protocol_uri(
                                        "ms-settings:yourinfo",
                                    );
                                    close = true;
                                } else if (v.width - 142. ..v.width - 100.).contains(&x) {
                                    let _ = coredesk_platform::shell_launcher::open_protocol_uri(
                                        "ms-settings:",
                                    );
                                    close = true;
                                } else {
                                    v.power_menu = !v.power_menu;
                                }
                            } else if let Some(i) = hit {
                                launch = v.path(i);
                                close = launch.is_some()
                            }
                        }
                        _ => return None,
                    }
                    if close {
                        v.closed = true;
                        if window::get_capture() == window.hwnd() {
                            window::release_capture();
                        }
                        v.loader = None;
                        v.feed = None;
                        v.rows = Ok(vec![]);
                        v.visible.clear();
                        v.query.clear();
                        let _ = v.panel.draw(v.dpi, |s, _, _| {
                            s.clear(ColorF::new(0., 0., 0., 0.));
                            Ok(())
                        });
                        drop(v);
                        window.kill_timer(1);
                        window.kill_timer(2);
                        window.hide();
                        if let Some(path) = launch {
                            let _ = shell::shell_execute(&path, None, None);
                        }
                    } else {
                        let _ = v.paint();
                    }
                    Some(0)
                }))?,
        );
        let _ = weak.set(Rc::downgrade(&window));
        let hwnd = window.hwnd();
        // A lightly tinted live blur keeps underlying text out of calendar cells.
        dwm::sync_app_glass(hwnd, "acrylic", Some(0x56262a33));
        view.borrow_mut().hwnd = hwnd;
        let target = stack.create_target(hwnd)?;
        let root = stack.compositor.create_container_visual();
        root.children().insert_at_top(&view.borrow().panel.visual);
        target.set_root(&root);
        let _ = dwm::set_corner_preference(hwnd, dwm::CornerPreference::Round);
        view.borrow_mut().paint()?;
        window.set_timer(
            1,
            if start {
                100
            } else if controls {
                1000
            } else {
                250
            },
        );
        window.show_no_activate();
        let _ = desktop::set_topmost(hwnd, true);
        window::claim_foreground(hwnd);
        window::set_focus(hwnd);
        Ok(Self {
            kind,
            window,
            _target: target,
        })
    }
}

impl View {
    fn path(&self, i: usize) -> Option<PathBuf> {
        self.rows.as_ref().ok()?.get(i)?.path.clone()
    }
    fn switch_tab(&mut self) {
        self.pinned_only = !self.pinned_only;
        self.query.clear();
        self.cursor = None;
        self.hover = None;
        self.page = 0;
    }
    fn indices(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let pins = self.pins.borrow();
        self.rows
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                if query.is_empty() {
                    !self.pinned_only || item.path.as_ref().is_some_and(|p| pins.contains(p))
                } else {
                    item.title.to_lowercase().contains(&query)
                }
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn grid(&self) -> (usize, f32, f32) {
        let rows = (((self.height - 260.) / 82.) as usize).clamp(1, 4);
        let top = 144. + (self.height - 260. - rows as f32 * 82.).max(0.) / 2.;
        (rows * 5, top, 82.)
    }
    fn move_cursor(&mut self, key: usize) {
        if self.visible.is_empty() {
            return;
        }
        let step = match key {
            37 => -1,
            38 => -5,
            39 => 1,
            _ => 5,
        };
        let capacity = self.grid().0;
        let current = self.page * capacity + self.cursor.unwrap_or(0);
        let next = if self.cursor.is_none() {
            current
        } else {
            current.saturating_add_signed(step)
        };
        let count = self.indices().len();
        let next = next.min(count.saturating_sub(1));
        self.page = next / capacity;
        self.cursor = Some(next % capacity);
        self.hover = None;
    }
    fn turn(&mut self, back: bool) {
        self.cursor = None;
        self.page = if back {
            self.page.saturating_sub(1)
        } else {
            self.page + 1
        };
        self.hover = None;
    }
    fn paint(&mut self) -> Result<()> {
        self.paint_batch(Vec::new())
    }

    fn paint_batch(&mut self, batch: Vec<(PathBuf, Option<shell::ShellImage>)>) -> Result<()> {
        if let Some(center) = &self.center {
            self.panel.draw_ex(self.dpi, |s, clip, w, h| {
                s.clear(ColorF::new(0., 0., 0., 0.));
                center.paint(
                    s,
                    clip,
                    w,
                    h,
                    &self.rows,
                    self.glass,
                    self.panel_radius,
                    self.radius,
                )
            })?;
            return Ok(());
        }
        let items = self.rows.as_deref().unwrap_or_default();
        let query = self.query.to_lowercase();
        let indices = self.indices();
        let (per_page, top, row) = self.grid();
        let cols = 5;
        let pages = indices.len().div_ceil(per_page).max(1);
        self.page = self.page.min(pages - 1);
        self.visible.clear();
        let cell = 66.;
        for (slot, &i) in indices[page_range(self.page, per_page, indices.len())]
            .iter()
            .enumerate()
        {
            self.visible.push((
                i,
                Rect::from_xywh(
                    (self.width - 330.) / 2. + 2. + (slot % cols) as f32 * cell,
                    top + (slot / cols) as f32 * row,
                    cell - 4.,
                    row - 5.,
                ),
            ));
        }
        let title = TextFormat::new("Segoe UI Semibold", 19.)?;
        let normal = TextFormat::new("Segoe UI", 13.)?;
        let label = TextFormat::new("Segoe UI", 10.)?.with_alignment(TextAlignment::Center);
        if let Some(loader) = &mut self.loader {
            let was_busy = loader.busy();
            for (i, _) in &self.visible {
                if let Some(path) = &items[*i].path
                    && !self.icons.contains_key(path)
                    && !batch.iter().any(|(p, _)| p == path)
                {
                    loader.request(path);
                }
            }
            if !was_busy && loader.busy() {
                window::set_timer(self.hwnd, 2, 40);
            }
        }
        self.panel.draw_ex(self.dpi, |s, clip, w, h| {
            for (path, image) in batch {
                let bmp =
                    image.and_then(|img| s.create_bitmap(&img.bgra, img.width, img.height).ok());
                self.icons.insert(path, bmp);
            }
            s.clear(ColorF::new(0., 0., 0., 0.));
            let sheet = s.create_solid_brush(self.glass)?;
            s.fill_rect(&Rect::from_xywh(0., 0., w, h), &sheet);
            if let Some(controls) = &self.controls {
                return controls.paint(s, w, h, self.radius);
            }
            let ink = s.create_solid_brush(ColorF::new(0.96, 0.95, 0.92, 1.))?;
            let tint = s.create_solid_brush(ColorF::new(0.04, 0.05, 0.065, 0.40))?;
            let accent = s.create_solid_brush(crate::accent::system_accent_alpha(0.86))?;
            let rect = Rect::from_xywh;
            let mid = w / 2.;
            let glass_box = |r: Rect, radius: f32| -> Result<()> {
                s.fill_rounded_rect(&RoundedRect::uniform(r, radius), &tint);
                super::outline(s, r, radius)
            };
            super::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 35.)?;
            let icon = TextFormat::new("Segoe Fluent Icons", 16.)?
                .with_alignment(TextAlignment::Center)
                .with_paragraph_alignment(coredesk_render::ParagraphAlignment::Center);
            glass_box(rect(mid - 175., 26., 350., 50.), 25.)?;
            s.draw_text("\u{E721}", &icon, &rect(mid - 167., 26., 40., 50.), &ink);
            let r = rect(mid - 120., 41., 270., 22.);
            clip.scoped(&r, || {
                s.draw_text(
                    if query.is_empty() {
                        "Search the Phantom"
                    } else {
                        &self.query
                    },
                    &normal,
                    &r,
                    &ink,
                );
                Ok(())
            })?;
            s.draw_text("×", &title, &rect(w - 34., 22., 28., 32.), &ink);
            let heading = if !query.is_empty() {
                "Search results"
            } else if self.pinned_only {
                "Pinned"
            } else {
                "All apps"
            };
            s.draw_text(heading, &normal, &rect(mid - 164., 99., 205., 24.), &ink);
            glass_box(rect(mid + 68., 91., 110., 32.), self.radius)?;
            s.draw_text(
                if self.pinned_only {
                    "All apps  ›"
                } else {
                    "Pinned  ›"
                },
                &normal,
                &rect(mid + 89., 98., 86., 24.),
                &ink,
            );
            glass_box(
                rect(
                    mid - 180.,
                    top - 12.,
                    360.,
                    (per_page / 5) as f32 * row + 22.,
                ),
                self.radius,
            )?;
            let pins = self.pins.borrow();
            if indices.is_empty() {
                let empty = if self.pinned_only && query.is_empty() {
                    "Right-click an app in All apps to pin it here."
                } else {
                    "No matching shortcuts"
                };
                s.draw_text(
                    self.rows.as_ref().err().copied().unwrap_or(empty),
                    &normal,
                    &Rect::from_xywh(mid - 150., top + 24., 300., 60.),
                    &ink,
                );
            }
            for (slot, (i, r)) in self.visible.iter().enumerate() {
                let item = &items[*i];
                let fill = if self.hover == Some(*i) || self.cursor == Some(slot) {
                    &accent
                } else {
                    &tint
                };
                if self.hover == Some(*i) || self.cursor == Some(slot) {
                    s.fill_rounded_rect(&RoundedRect::uniform(*r, self.radius), fill);
                }
                if item.path.as_ref().is_some_and(|p| pins.contains(p)) {
                    s.fill_rounded_rect(
                        &RoundedRect::uniform(rect(r.right - 9., r.top + 4., 5., 5.), 2.5),
                        &accent,
                    );
                }
                clip.scoped(r, || {
                    if let Some(path) = &item.path {
                        if let Some(Some(b)) = self.icons.get(path) {
                            s.draw_bitmap(
                                b,
                                &Rect::from_xywh(
                                    (r.left + r.right) / 2. - 16.,
                                    r.top + 7.,
                                    32.,
                                    32.,
                                ),
                                1.,
                            );
                        } else {
                            s.draw_text(
                                "\u{E71D}",
                                &icon,
                                &rect(r.left, r.top + 7., r.right - r.left, 32.),
                                &ink,
                            );
                        }
                        let mut caption = item.title.clone();
                        while caption.len() > 3
                            && coredesk_render::TextLayout::new(
                                &caption,
                                &label,
                                r.right - r.left - 6.,
                                1000.,
                            )
                            .is_ok_and(|l| l.metrics().height > 32.)
                        {
                            if caption.ends_with('…') {
                                caption.pop();
                            }
                            caption.pop();
                            caption.push('…');
                        }
                        s.draw_text(
                            &caption,
                            &label,
                            &Rect::new(r.left + 3., r.top + 44., r.right - 3., r.bottom),
                            &ink,
                        );
                    }
                    Ok(())
                })?;
            }
            let counter = TextFormat::new("Segoe UI", 12.)?.with_alignment(TextAlignment::Center);
            s.draw_text(
                &format!("‹        {} / {}        ›", self.page + 1, pages),
                &counter,
                &rect(mid - 85., h - 104., 170., 22.),
                &ink,
            );
            glass_box(rect(46., h - 66., 205., 42.), self.radius)?;
            s.draw_text("\u{E77B}", &icon, &rect(49., h - 66., 42., 42.), &ink);
            let name = std::env::var("USERNAME").unwrap_or_else(|_| "Account".into());
            let account = rect(95., h - 54., 148., 21.);
            clip.scoped(&account, || {
                s.draw_text(&name, &normal, &account, &ink);
                Ok(())
            })?;
            for (x, g, radius) in [
                (w - 142., "\u{E713}", self.radius),
                (w - 88., "\u{E7E8}", 21.),
            ] {
                let area = rect(x, h - 66., 42., 42.);
                glass_box(area, radius)?;
                s.draw_text(g, &icon, &area, &ink);
            }
            if self.power_menu {
                let menu = power_menu_rect(w, h);
                let g = self.glass;
                let base = s.create_solid_brush(ColorF::new(g.r, g.g, g.b, 0.97))?;
                s.fill_rounded_rect(&RoundedRect::uniform(menu, self.radius), &base);
                s.fill_rounded_rect(&RoundedRect::uniform(menu, self.radius), &tint);
                super::outline(s, menu, self.radius)?;
                let left = TextFormat::new("Segoe UI", 12.)?.with_alignment(TextAlignment::Leading);
                for (i, action) in power_actions().into_iter().enumerate() {
                    let row = power_row_rect(menu, i);
                    let armed = self.power_confirm == Some(action);
                    if armed {
                        let hl = s.create_solid_brush(ColorF::new(1., 1., 1., 0.12))?;
                        s.fill_rounded_rect(&RoundedRect::uniform(row, 8.), &hl);
                    }
                    s.draw_text(
                        action.glyph(),
                        &icon,
                        &rect(row.left + 2., row.top, 36., row.bottom - row.top),
                        &ink,
                    );
                    let label = if armed {
                        format!("{}?", action.label())
                    } else {
                        action.label().to_string()
                    };
                    s.draw_text(
                        &label,
                        &left,
                        &rect(
                            row.left + 40.,
                            row.top,
                            row.right - row.left - 44.,
                            row.bottom - row.top,
                        ),
                        &ink,
                    );
                }
            }
            Ok(())
        })?;
        Ok(())
    }
}

#[test]
fn pages_recover_after_notifications_disappear() {
    assert_eq!(page_range(4, 5, 6), 5..6);
    assert_eq!(page_range(1, 5, 0), 0..0);
    assert_eq!(page_range(0, 5, 5), 0..5);
}
