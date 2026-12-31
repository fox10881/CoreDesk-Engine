//! Preview-only system controls. Reading the panel never writes to an endpoint.
use coredesk_platform::{HWND, msg, status, window};
use coredesk_render::{ColorF, DrawingSession, Rect, RoundedRect, TextFormat};
use windows::Win32::{
    Media::Audio::{
        Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
    },
    System::Com::{CLSCTX_ALL, CoCreateInstance},
};

pub enum Response {
    Close,
    Paint,
    Ignore,
}

#[derive(PartialEq)]
struct Snapshot {
    audio: Option<(u8, bool)>,
    network: bool,
    network_label: String,
}

impl Snapshot {
    fn read() -> Self {
        Self {
            audio: status::master_volume(),
            network: status::network_connected(),
            network_label:
                windows::Networking::Connectivity::NetworkInformation::GetInternetConnectionProfile(
                )
                .and_then(|p| p.WlanConnectionProfileDetails())
                .and_then(|d| d.GetConnectedSsid())
                .map(|s| s.to_string())
                .unwrap_or_default(),
        }
    }
}

pub struct Controls {
    state: Snapshot,
    dragging: bool,
    failed: bool,
}

fn level_at(x: f32, w: f32) -> u8 {
    (((x - 57.) / (w - 135.).max(1.)).clamp(0., 1.) * 100.).round() as u8
}

fn update_audio(level: Option<u8>) -> windows::core::Result<()> {
    // SAFETY: the preview thread initializes OLE. Resolve the current device for each
    // explicit action so a disconnected endpoint isn't retained across a refresh.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let volume: IAudioEndpointVolume = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)?;
        if let Some(level) = level {
            volume.SetMasterVolumeLevelScalar(level.min(100) as f32 / 100., std::ptr::null())
        } else {
            volume.SetMute(!volume.GetMute()?.as_bool(), std::ptr::null())
        }
    }
}

impl Controls {
    pub fn new() -> Self {
        Self {
            state: Snapshot::read(),
            dragging: false,
            failed: false,
        }
    }
    pub fn refresh(&mut self) -> bool {
        let state = Snapshot::read();
        if state == self.state {
            return false;
        }
        self.state = state;
        true
    }
    fn change(&mut self, level: Option<u8>) -> Response {
        if self.state.audio.is_none() || (level.is_some() && self.state.audio.map(|a| a.0) == level)
        {
            return Response::Ignore;
        }
        self.failed = update_audio(level).is_err();
        self.state.audio = status::master_volume();
        Response::Paint
    }
    pub fn handle(
        &mut self,
        hwnd: HWND,
        m: u32,
        wp: usize,
        lp: isize,
        scale: f32,
        w: f32,
    ) -> Option<Response> {
        let (x, y) = (
            msg::lo_i16(lp) as f32 / scale,
            msg::hi_i16(lp) as f32 / scale,
        );
        let inside = (51.0..w - 72.).contains(&x);
        Some(match m {
            msg::WM_KEYDOWN if matches!(wp, 37..=40) => {
                let level = self.state.audio?.0;
                self.change(Some(if wp == 37 || wp == 40 {
                    level.saturating_sub(2)
                } else {
                    (level + 2).min(100)
                }))
            }
            msg::WM_KEYDOWN if wp == 32 && lp & (1 << 30) == 0 => self.change(None),
            msg::WM_LBUTTONDOWN
                if inside && (240.0..268.).contains(&y) && self.state.audio.is_some() =>
            {
                window::set_capture(hwnd);
                self.dragging = true;
                self.change(Some(level_at(x, w)))
            }
            msg::WM_CAPTURECHANGED => {
                self.dragging = false;
                Response::Ignore
            }
            msg::WM_MOUSEMOVE if self.dragging && window::get_capture() == hwnd => {
                self.change(Some(level_at(x, w)))
            }
            msg::WM_LBUTTONUP if self.dragging => {
                self.dragging = false;
                if window::get_capture() == hwnd {
                    window::release_capture();
                }
                self.change(Some(level_at(x, w)))
            }

            msg::WM_LBUTTONUP if x < 50. && (234. ..274.).contains(&y) => self.change(None),
            msg::WM_LBUTTONUP => {
                let page = if let Some(i) = (0..6).find(|i| {
                    let r = tile(*i);
                    x >= r.left && x < r.right && y >= r.top && y < r.bottom + 27.
                }) {
                    [
                        "network-wifi",
                        "network-airplanemode",
                        "easeofaccess",
                        "powersleep",
                        "easeofaccess-closedcaptioning",
                        "nightlight",
                    ][i]
                } else if x >= w - 56. && (234. ..274.).contains(&y) {
                    "sound"
                } else if x >= w - 48. && (296. ..332.).contains(&y) {
                    ""
                } else {
                    return Some(Response::Ignore);
                };
                let _ = status::open_settings_page(page);
                Response::Close
            }
            _ => return None,
        })
    }
    pub fn paint(
        &self,
        s: &DrawingSession<'_>,
        w: f32,
        h: f32,
        radius: f32,
    ) -> windows_core::Result<()> {
        use coredesk_render::{ParagraphAlignment, TextAlignment};
        let format = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Center)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let icon = format("Segoe Fluent Icons", 16.)?;
        let label = format("Segoe UI", 12.)?;
        let ink = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.92, 1.))?;
        let black = s.create_solid_brush(ColorF::new(0., 0., 0., 1.))?;
        let dark = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let red = s.create_solid_brush(ColorF::new(0.757, 0.153, 0.176, 0.98))?;
        let line = s.create_solid_brush(ColorF::new(1., 1., 1., 0.1))?;
        let rect = Rect::from_xywh;
        crate::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 13.)?;
        let button = |r: Rect, g: &str, on: bool| -> windows_core::Result<()> {
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, radius),
                if on { &red } else { &dark },
            );
            crate::outline(s, r, radius)?;
            s.draw_text(g, &icon, &r, if on { &black } else { &ink });
            Ok(())
        };
        let ssid = &self.state.network_label;
        let wifi = if ssid.is_empty() {
            if self.state.network {
                "Network"
            } else {
                "Wi-Fi"
            }
        } else {
            ssid
        };
        for (i, (glyph, name)) in [
            ("\u{E701}", wifi),
            ("\u{E709}", "Airplane mode"),
            ("\u{E776}", "Accessibility"),
            ("\u{E83F}", "Power"),
            ("\u{E7F0}", "Live captions"),
            ("\u{E706}", "Night light"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = tile(i);
            if i == 0 {
                button(rect(r.left, r.top, 48., 48.), glyph, !ssid.is_empty())?;
                button(
                    rect(r.left + 52., r.top, 48., 48.),
                    "\u{E76C}",
                    !ssid.is_empty(),
                )?;
            } else {
                if i == 2 || i == 3 {
                    button(r, "", false)?;
                    s.draw_text(glyph, &icon, &rect(r.left + 23., r.top, 28., 48.), &ink);
                    s.draw_text("›", &label, &rect(r.left + 53., r.top, 14., 48.), &ink);
                } else {
                    button(r, glyph, false)?;
                }
            }
            let name = if name.chars().count() > 15 {
                format!("{}…", name.chars().take(13).collect::<String>())
            } else {
                name.to_string()
            };
            s.draw_text(
                &name,
                &label,
                &rect(r.left - 5., r.bottom + 6., 106., 22.),
                &ink,
            );
        }
        s.fill_rect(&rect(0., 213.5, w, 1.), &line);
        let (level, muted) = self.state.audio.unwrap_or((0, true));
        s.draw_text(
            if muted { "\u{E74F}" } else { "\u{E767}" },
            &icon,
            &rect(13., 234., 40., 40.),
            &ink,
        );
        let length = w - 135.;
        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(57., 249., length, 10.), 3.),
            &dark,
        );
        if level > 0 {
            s.fill_rounded_rect(
                &RoundedRect::uniform(rect(57., 249., length * level as f32 / 100., 10.), 3.),
                &red,
            );
        }
        button(rect(w - 56., 234., 40., 40.), "\u{E9E9}", false)?;
        button(rect(w - 48., 296., 36., 36.), "\u{E713}", false)?;
        if self.failed || self.state.audio.is_none() {
            s.draw_text(
                "Audio unavailable",
                &label,
                &rect(10., 296., 180., 30.),
                &ink,
            );
        }
        Ok(())
    }
}

fn tile(i: usize) -> Rect {
    Rect::from_xywh(
        24. + 108. * (i % 3) as f32,
        25. + 96. * (i / 3) as f32,
        96.,
        48.,
    )
}

#[test]
fn reference_slider_and_grid() {
    assert_eq!(level_at(57., 360.), 0);
    assert_eq!(level_at(169.5, 360.), 50);
    assert_eq!(level_at(282., 360.), 100);
    assert_eq!(tile(5).right, 336.);
    assert_eq!(tile(5).bottom, 169.);
}
