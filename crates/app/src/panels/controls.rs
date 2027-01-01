//! Preview-only system controls. Reading the panel never writes to an endpoint.
use coredesk_platform::{HWND, audio_out, msg, power, status, window, wlan};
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

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Main,
    WiFi,
    Power,
    Audio,
}

pub struct Controls {
    state: Snapshot,
    dragging: bool,
    failed: bool,
    page: Page,
    wlan: Option<wlan::Wlan>,
    iface: Option<windows::core::GUID>,
    networks: Vec<wlan::Network>,
    /// 1 Hz ticks since the last scan request — the driver is re-poked
    /// every few seconds while the networks page is open.
    scan_tick: u32,
    /// The ssid a connect was requested for, with the moment of the
    /// request — painted as "Connecting…" until the scan list's connected
    /// flag confirms it, abandoned after fifteen seconds.
    connecting: Option<(String, std::time::Instant)>,
    /// The configured power mode for the source the machine is on.
    power_mode: Option<power::PowerMode>,
    /// AC/DC at panel-open time — the mode written back uses the same source.
    power_ac: bool,
    /// Night light state as last read — `None` when the record is missing
    /// or in a shape the platform refuses to touch.
    night_light: Option<bool>,
    /// Output devices as last enumerated — refreshed while the audio page
    /// is open, so a headset plugged in mid-session appears on its own.
    outputs: Vec<audio_out::Output>,
    /// The machine's current default endpoint id — painted, never assumed.
    default_out: Option<String>,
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
        let wlan = wlan::Wlan::open();
        let iface = wlan
            .as_ref()
            .and_then(|w| w.interfaces().into_iter().next())
            .map(|i| i.guid);
        Self {
            state: Snapshot::read(),
            dragging: false,
            failed: false,
            page: Page::Main,
            wlan,
            iface,
            networks: Vec::new(),
            scan_tick: 0,
            connecting: None,
            power_mode: None,
            power_ac: power::on_ac_power(),
            night_light: coredesk_platform::nightlight::is_on(),
            outputs: audio_out::outputs(),
            default_out: audio_out::default_output(),
        }
    }
    pub fn refresh(&mut self) -> bool {
        let state = Snapshot::read();
        let mut dirty = state != self.state;
        self.state = state;
        // Cheap registry read, and the record is the only place the truth
        // lives — the tile must follow a switch made in Windows settings too.
        let night = coredesk_platform::nightlight::is_on();
        if night != self.night_light {
            self.night_light = night;
            dirty = true;
        }
        if self.page == Page::WiFi {
            dirty |= self.refresh_networks();
        }
        if self.page == Page::Audio {
            dirty |= self.refresh_outputs();
        }
        dirty
    }

    /// Re-enumerates output devices and the machine's default — cheap
    /// enough at the panel's 1 Hz tick while the page is open, and the
    /// only honest answer when hardware comes and goes.
    fn refresh_outputs(&mut self) -> bool {
        let outs = audio_out::outputs();
        let default = audio_out::default_output();
        if outs == self.outputs && default == self.default_out {
            return false;
        }
        self.outputs = outs;
        self.default_out = default;
        true
    }

    /// Reads the driver's newest scan results; every sixth tick also asks
    /// for a fresh scan. Returns whether anything visible changed.
    fn refresh_networks(&mut self) -> bool {
        let (Some(wlan), Some(iface)) = (self.wlan.as_ref(), self.iface.as_ref()) else {
            return false;
        };
        self.scan_tick += 1;
        if self.scan_tick % 6 == 1 {
            wlan.scan(iface);
        }
        let mut nets = wlan.networks(iface);
        nets.truncate(6);
        // A pending connect resolves when the scan list reports it joined,
        // or is abandoned after fifteen unanswered seconds.
        if let Some((pending, since)) = self.connecting.as_ref() {
            let landed = nets.iter().any(|n| n.ssid == *pending && n.connected);
            if landed || since.elapsed().as_secs() > 15 {
                self.connecting = None;
            }
        }
        if nets == self.networks {
            return false;
        }
        self.networks = nets;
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
        // Sub-pages only consume button-up; every other message must fall
        // through to DefWindowProc, or WM_NCHITTEST is answered 0 and real
        // mouse input dies before it ever becomes a click (found live: the
        // panel froze for physical clicks while posted messages worked).
        if self.page == Page::WiFi {
            if m != msg::WM_LBUTTONUP {
                return None;
            }
            return Some(self.handle_wifi(hwnd, m, wp, x, y));
        }
        if self.page == Page::Power {
            if m != msg::WM_LBUTTONUP {
                return None;
            }
            return Some(self.handle_power(m, x, y));
        }
        if self.page == Page::Audio {
            if m != msg::WM_LBUTTONUP {
                return None;
            }
            return Some(self.handle_audio(x, y));
        }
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
                // The chevron beside the volume slider opens our own output
                // picker — the settings jump below stays as the degradation
                // when there is no audio hardware to pick between.
                if x >= w - 56. && (234. ..274.).contains(&y) && self.state.audio.is_some() {
                    self.refresh_outputs();
                    self.page = Page::Audio;
                    return Some(Response::Paint);
                }
                if let Some(i) = (0..6).find(|i| {
                    let r = tile(*i);
                    x >= r.left && x < r.right && y >= r.top && y < r.bottom + 27.
                }) {
                    if i == 0 {
                        // The benchmark tile opens our own networks page — scan
                        // data is freshest when the page opens.
                        self.page = Page::WiFi;
                        self.scan_tick = 0;
                        if let (Some(wlan), Some(iface)) = (self.wlan.as_ref(), self.iface.as_ref())
                        {
                            wlan.scan(iface);
                        }
                        self.refresh_networks();
                        return Some(Response::Paint);
                    }
                    if i == 3 {
                        self.power_mode = power::user_power_mode(self.power_ac);
                        self.power_ac = power::on_ac_power();
                        self.page = Page::Power;
                        return Some(Response::Paint);
                    }
                    if i == 5 {
                        // Night light toggles right here — the settings page
                        // remains the fallback when the record is missing or
                        // in a shape the platform refuses to write.
                        let want = !self.night_light.unwrap_or(false);
                        if coredesk_platform::nightlight::set(want) {
                            self.night_light = Some(want);
                            return Some(Response::Paint);
                        }
                    }
                }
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
    /// Row geometry of the power page — same rhythm as the networks rows.
    fn power_row(i: usize) -> Rect {
        Rect::from_xywh(12., 56. + 44. * i as f32, 336., 40.)
    }

    /// Input on the power page: back chevron returns, a row votes its mode.
    fn handle_power(&mut self, m: u32, x: f32, y: f32) -> Response {
        if m != msg::WM_LBUTTONUP {
            return Response::Ignore;
        }
        if x < 52. && y < 52. {
            self.page = Page::Main;
            return Response::Paint;
        }
        let modes = [
            power::PowerMode::BestEfficiency,
            power::PowerMode::Balanced,
            power::PowerMode::BestPerformance,
        ];
        let row = (0..3).find(|i| {
            let r = Self::power_row(*i);
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        });
        let Some(i) = row else {
            return Response::Ignore;
        };
        // The vote writes through the documented setter; the painted state
        // follows what the machine reports, not what was clicked.
        power::set_user_power_mode(self.power_ac, modes[i]);
        self.power_mode = power::user_power_mode(self.power_ac);
        Response::Paint
    }

    /// Row geometry of the networks page — one source for paint and input.
    fn wifi_row(i: usize) -> Rect {
        Rect::from_xywh(12., 56. + 44. * i as f32, 336., 40.)
    }

    /// Input on the networks page: back-arrow returns, a row joins or drops
    /// its network, everything else is noise.
    fn handle_wifi(&mut self, hwnd: HWND, m: u32, wp: usize, x: f32, y: f32) -> Response {
        let _ = (hwnd, wp);
        // No Escape handling here: the popup's own arm closes the whole
        // flyout first — the exact fidelity of the real quick settings.
        if m != msg::WM_LBUTTONUP {
            return Response::Ignore;
        }
        // Back chevron — top-left.
        if x < 52. && y < 52. {
            self.page = Page::Main;
            return Response::Paint;
        }
        let row = (0..self.networks.len().min(6)).find(|i| {
            let r = Self::wifi_row(*i);
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        });
        let Some(i) = row else {
            return Response::Ignore;
        };
        let Some(n) = self.networks.get(i).cloned() else {
            return Response::Ignore;
        };
        let (Some(wlan), Some(iface)) = (self.wlan.as_ref(), self.iface.as_ref()) else {
            return Response::Ignore;
        };
        if n.connected {
            wlan.disconnect(iface);
        } else if let Some(profile) = n.profile.as_ref() {
            if wlan.connect(iface, profile) {
                self.connecting = Some((n.ssid.clone(), std::time::Instant::now()));
            }
        } else {
            // No saved profile — the password flow lives in Windows settings
            // for now; jumping straight to it is the honest fallback.
            let _ = status::open_settings_page("network-wifi");
            return Response::Close;
        }
        Response::Paint
    }

    /// Row geometry of the audio page — same rhythm as the networks rows.
    fn audio_row(i: usize) -> Rect {
        Rect::from_xywh(12., 56. + 44. * i as f32, 336., 40.)
    }

    /// Input on the audio page: back chevron returns, a row makes its
    /// device the machine's default. The painted state follows what the
    /// machine reports afterwards, not what was clicked.
    fn handle_audio(&mut self, x: f32, y: f32) -> Response {
        if x < 52. && y < 52. {
            self.page = Page::Main;
            return Response::Paint;
        }
        let row = (0..self.outputs.len().min(6)).find(|i| {
            let r = Self::audio_row(*i);
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        });
        let Some(i) = row else {
            return Response::Ignore;
        };
        let Some(device) = self.outputs.get(i) else {
            return Response::Ignore;
        };
        if audio_out::set_default(&device.id) {
            self.default_out = audio_out::default_output();
        }
        Response::Paint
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
        if self.page == Page::WiFi {
            return self.paint_wifi(s, w, h, radius);
        }
        if self.page == Page::Power {
            return self.paint_power(s, w, h, radius);
        }
        if self.page == Page::Audio {
            return self.paint_audio(s, w, h, radius);
        }
        let ink = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.92, 1.))?;
        let black = s.create_solid_brush(ColorF::new(0., 0., 0., 1.))?;
        let dark = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let red = s.create_solid_brush(crate::accent::system_accent_alpha(0.98))?;
        let line = s.create_solid_brush(ColorF::new(1., 1., 1., 0.1))?;
        let rect = Rect::from_xywh;
        super::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 13.)?;
        let button = |r: Rect, g: &str, on: bool| -> windows_core::Result<()> {
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, radius),
                if on { &red } else { &dark },
            );
            super::outline(s, r, radius)?;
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
                    button(r, glyph, i == 5 && self.night_light == Some(true))?;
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

impl Controls {
    /// The power page: the three overlay modes the shell's own battery
    /// flyout offers, the machine's vote checkmarked.
    fn paint_power(
        &self,
        s: &DrawingSession<'_>,
        w: f32,
        h: f32,
        radius: f32,
    ) -> windows_core::Result<()> {
        use coredesk_render::{ParagraphAlignment, TextAlignment};
        let centered = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Center)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let left = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Leading)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let icon = centered("Segoe Fluent Icons", 16.)?;
        let title = left("Segoe UI", 14.)?;
        let label = left("Segoe UI", 13.)?;
        let detail = left("Segoe UI", 11.)?;
        let ink = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.92, 1.))?;
        let dim = s.create_solid_brush(ColorF::new(0.72, 0.72, 0.74, 1.))?;
        let row_fill = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let live = s.create_solid_brush(crate::accent::system_accent_alpha(0.98))?;
        let line = s.create_solid_brush(ColorF::new(1., 1., 1., 0.1))?;
        let rect = Rect::from_xywh;
        super::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 13.)?;

        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(10., 10., 36., 36.), radius),
            &row_fill,
        );
        s.draw_text("\u{E72B}", &icon, &rect(10., 10., 36., 36.), &ink);
        s.draw_text("Power mode", &title, &rect(54., 10., 200., 36.), &ink);
        s.fill_rect(&rect(0., 52.5, w, 1.), &line);

        let modes = [
            power::PowerMode::BestEfficiency,
            power::PowerMode::Balanced,
            power::PowerMode::BestPerformance,
        ];
        let glyphs = ["\u{E9F5}", "\u{E83F}", "\u{E945}"];
        let details = [
            "Longer battery life, reduced performance",
            "Balance of performance and energy use",
            "Most performance, higher energy use",
        ];
        for (i, mode) in modes.iter().enumerate() {
            let r = Self::power_row(i);
            let active = self.power_mode == Some(*mode);
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, 8.),
                if active { &live } else { &row_fill },
            );
            s.draw_text(glyphs[i], &icon, &rect(r.left + 4., r.top, 36., 40.), &ink);
            s.draw_text(
                mode.label(),
                &label,
                &rect(r.left + 44., r.top, 220., 20.),
                &ink,
            );
            s.draw_text(
                details[i],
                &detail,
                &rect(r.left + 44., r.top + 19., 250., 19.),
                &dim,
            );
            if active {
                s.draw_text(
                    "\u{E73E}",
                    &icon,
                    &rect(r.right - 36., r.top, 32., 40.),
                    &ink,
                );
            }
        }
        let source = if self.power_ac {
            "Applies while plugged in"
        } else {
            "Applies on battery"
        };
        s.draw_text(source, &detail, &rect(12., h - 32., w - 24., 22.), &dim);
        Ok(())
    }

    /// The networks page: header with a back chevron, then up to six rows —
    /// signal glyph, ssid, state line — over the panel's own glass.
    fn paint_wifi(
        &self,
        s: &DrawingSession<'_>,
        w: f32,
        h: f32,
        radius: f32,
    ) -> windows_core::Result<()> {
        use coredesk_render::{ParagraphAlignment, TextAlignment};
        let centered = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Center)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let left = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Leading)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let icon = centered("Segoe Fluent Icons", 16.)?;
        let title = left("Segoe UI", 14.)?;
        let ssid_fmt = left("Segoe UI", 13.)?;
        let detail = left("Segoe UI", 11.)?;
        let ink = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.92, 1.))?;
        let dim = s.create_solid_brush(ColorF::new(0.72, 0.72, 0.74, 1.))?;
        let row_fill = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let live = s.create_solid_brush(crate::accent::system_accent_alpha(0.98))?;
        let line = s.create_solid_brush(ColorF::new(1., 1., 1., 0.1))?;
        let rect = Rect::from_xywh;
        super::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 13.)?;

        // Header: ‹ back chevron + title.
        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(10., 10., 36., 36.), radius),
            &row_fill,
        );
        s.draw_text("\u{E72B}", &icon, &rect(10., 10., 36., 36.), &ink);
        s.draw_text("Wi-Fi", &title, &rect(54., 10., 200., 36.), &ink);
        s.fill_rect(&rect(0., 52.5, w, 1.), &line);

        if self.networks.is_empty() {
            let empty = centered("Segoe UI", 12.)?;
            let msg = if self.iface.is_none() {
                "No wireless adapter"
            } else {
                "Scanning…"
            };
            s.draw_text(msg, &empty, &rect(0., 140., w, 40.), &dim);
            return Ok(());
        }

        for (i, n) in self.networks.iter().take(6).enumerate() {
            let r = Self::wifi_row(i);
            let connected = n.connected;
            let joining = self
                .connecting
                .as_ref()
                .is_some_and(|(ssid, _)| ssid == &n.ssid);
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, 8.),
                if connected { &live } else { &row_fill },
            );
            // Signal glyph — the fan arcs scale with quality: full fan at
            // 67+, mid at 34+, the lone dot below.
            let glyph = if n.signal >= 34 {
                "\u{E701}"
            } else {
                "\u{E872}"
            };
            s.draw_text(glyph, &icon, &rect(r.left + 4., r.top, 36., 40.), &ink);
            let name = if n.ssid.chars().count() > 24 {
                format!("{}\u{2026}", n.ssid.chars().take(22).collect::<String>())
            } else {
                n.ssid.clone()
            };
            s.draw_text(
                &name,
                &ssid_fmt,
                &rect(r.left + 44., r.top, 200., 20.),
                &ink,
            );
            let state = if connected {
                "Connected".to_string()
            } else if joining {
                "Connecting\u{2026}".to_string()
            } else if n.secured {
                format!("Secured \u{00B7} {}%", n.signal)
            } else {
                format!("Open \u{00B7} {}%", n.signal)
            };
            s.draw_text(
                &state,
                &detail,
                &rect(r.left + 44., r.top + 19., 200., 19.),
                &dim,
            );
            // Trailing affordances: lock for secured, check for the live one,
            // chevron when joining is possible without a password.
            if connected {
                s.draw_text(
                    "\u{E73E}",
                    &icon,
                    &rect(r.right - 36., r.top, 32., 40.),
                    &ink,
                );
            } else if n.secured {
                s.draw_text(
                    "\u{E72E}",
                    &icon,
                    &rect(r.right - 36., r.top, 32., 40.),
                    &dim,
                );
            }
        }
        Ok(())
    }

    /// The audio output page: header with a back chevron, then the machine's
    /// render endpoints — the live one accent-filled and checkmarked, a row
    /// click away from becoming it.
    fn paint_audio(
        &self,
        s: &DrawingSession<'_>,
        w: f32,
        h: f32,
        radius: f32,
    ) -> windows_core::Result<()> {
        use coredesk_render::{ParagraphAlignment, TextAlignment};
        let centered = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Center)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let left = |font: &str, size| {
            TextFormat::new(font, size).map(|f| {
                f.with_alignment(TextAlignment::Leading)
                    .with_paragraph_alignment(ParagraphAlignment::Center)
            })
        };
        let icon = centered("Segoe Fluent Icons", 16.)?;
        let title = left("Segoe UI", 14.)?;
        let name_fmt = left("Segoe UI", 13.)?;
        let ink = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.92, 1.))?;
        let dim = s.create_solid_brush(ColorF::new(0.72, 0.72, 0.74, 1.))?;
        let row_fill = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let live = s.create_solid_brush(crate::accent::system_accent_alpha(0.98))?;
        let line = s.create_solid_brush(ColorF::new(1., 1., 1., 0.1))?;
        let rect = Rect::from_xywh;
        super::outline(s, rect(0.5, 0.5, w - 1., h - 1.), 13.)?;

        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(10., 10., 36., 36.), radius),
            &row_fill,
        );
        s.draw_text("\u{E72B}", &icon, &rect(10., 10., 36., 36.), &ink);
        s.draw_text("Audio output", &title, &rect(54., 10., 200., 36.), &ink);
        s.fill_rect(&rect(0., 52.5, w, 1.), &line);

        if self.outputs.is_empty() {
            let empty = centered("Segoe UI", 12.)?;
            s.draw_text("No output devices", &empty, &rect(0., 140., w, 40.), &dim);
            return Ok(());
        }

        for (i, d) in self.outputs.iter().take(6).enumerate() {
            let r = Self::audio_row(i);
            let active = self.default_out.as_ref() == Some(&d.id);
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, 8.),
                if active { &live } else { &row_fill },
            );
            s.draw_text("\u{E767}", &icon, &rect(r.left + 4., r.top, 36., 40.), &ink);
            let name = if d.name.chars().count() > 30 {
                format!("{}\u{2026}", d.name.chars().take(28).collect::<String>())
            } else {
                d.name.clone()
            };
            s.draw_text(
                &name,
                &name_fmt,
                &rect(r.left + 44., r.top, 250., 40.),
                &ink,
            );
            if active {
                s.draw_text(
                    "\u{E73E}",
                    &icon,
                    &rect(r.right - 36., r.top, 32., 40.),
                    &ink,
                );
            }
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
