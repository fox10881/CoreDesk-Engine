//! Independent read-only notification center and calendar.
use crate::feed::Data;
use coredesk_render::{Clip, ColorF, DrawingSession, Rect, RoundedRect, TextAlignment, TextFormat};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_core::Result;

#[derive(Default)]
pub struct Center {
    offset: i32,
    collapsed: bool,
    first: usize,
    duration: Option<u32>,
    week: i32,
}

fn month(year: i32, number: i32, offset: i32) -> (i32, i32, i32, i32) {
    let m = number - 1 + offset;
    let year = year + m.div_euclid(12);
    let number = m.rem_euclid(12) + 1;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match number {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    // Gregorian weekday of the first day, Sunday = 0.
    let y = year - i32::from(number < 3);
    let weekday = (y + y / 4 - y / 100
        + y / 400
        + [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][number as usize - 1]
        + 1)
        % 7;
    (year, number, days, weekday)
}

impl Center {
    fn calendar_top(&self, h: f32) -> f32 {
        h - if self.collapsed || h < 550. {
            52.
        } else {
            378.
        }
    }
    fn capacity(&self, h: f32) -> usize {
        (((self.calendar_top(h) - 62.) / 84.) as usize).max(1)
    }
    pub fn scroll(&mut self, back: bool, h: f32, count: usize) {
        let max = count.saturating_sub(self.capacity(h));
        self.first = if back {
            self.first.saturating_sub(1)
        } else {
            (self.first + 1).min(max)
        };
    }
    pub fn wheel(&mut self, back: bool, h: f32, y: f32, count: usize) {
        if y >= self.calendar_top(h) + 49. && y < self.calendar_top(h) + 317. {
            self.week = (self.week + if back { -1 } else { 1 }).clamp(-520, 520);
        } else {
            self.scroll(back, h, count)
        }
    }
    pub fn click(&mut self, x: f32, y: f32, w: f32, h: f32, count: usize) {
        let top = self.calendar_top(h);
        if y < top {
            if y < 52. && x > w - 130. && x < w - 56. {
                self.scroll(x < w - 94., h, count)
            }
        } else if y < top + 50. {
            if x < w - 52. {
                self.offset = 0;
                self.week = 0;
            } else if h >= 550. {
                self.collapsed = !self.collapsed;
            }
        } else if !self.collapsed && h >= 550. {
            if (top + 60. ..top + 100.).contains(&y) && x > w - 91. {
                self.offset = (self.offset + if x < w - 51. { -1 } else { 1 }).clamp(-1200, 1200);
                self.week = 0;
            } else if (top + 323. ..top + 371.).contains(&y) {
                let n = self.duration.unwrap_or(30);
                if (18. ..51.).contains(&x) {
                    self.duration = Some(n.saturating_sub(5).max(5));
                } else if (123. ..155.).contains(&x) {
                    self.duration = Some((n + 5).min(240));
                } else if x > w - 95. {
                    let _ = coredesk_platform::status::open_settings_page("quietmomentshome");
                }
            }
        }
        self.first = self.first.min(count.saturating_sub(self.capacity(h)));
    }

    pub fn paint(
        &self,
        s: &DrawingSession<'_>,
        clip: &Clip<'_>,
        w: f32,
        h: f32,
        data: &Data,
        glass: ColorF,
        panel_radius: f32,
        card_radius: f32,
    ) -> Result<()> {
        let top = self.calendar_top(h);
        let rect = Rect::from_xywh;
        let ink = s.create_solid_brush(ColorF::new(0.96, 0.95, 0.92, 1.))?;
        let dim = s.create_solid_brush(ColorF::new(0.91, 0.91, 0.93, 0.86))?;
        let sheet = s.create_solid_brush(glass)?;
        let tile = s.create_solid_brush(ColorF::new(0.09, 0.097, 0.113, 0.55))?;
        let system = windows::UI::ViewManagement::UISettings::new()
            .and_then(|ui| ui.GetColorValue(windows::UI::ViewManagement::UIColorType::Accent))
            .ok();
        let blue = system
            .map(|c| {
                ColorF::new(
                    c.R as f32 / 255.,
                    c.G as f32 / 255.,
                    c.B as f32 / 255.,
                    0.90,
                )
            })
            .unwrap_or(ColorF::new(0.04, 0.43, 0.76, 0.94));
        let accent = s.create_solid_brush(blue)?;
        let chip = s.create_solid_brush(ColorF::new(0.22, 0.22, 0.23, 0.85))?;
        let title = TextFormat::new("Segoe UI Semibold", 14.)?;
        let normal = TextFormat::new("Segoe UI", 14.)?;
        let small = TextFormat::new("Segoe UI", 11.)?;
        let body = TextFormat::new("Segoe UI", 12.)?;
        let day = TextFormat::new("Segoe UI", 14.)?.with_alignment(TextAlignment::Center);
        let centered = TextFormat::new("Segoe UI", 12.)?.with_alignment(TextAlignment::Center);
        for bounds in [
            rect(1., 1., w - 2., top - 8.),
            rect(1., top, w - 2., h - top - 1.),
        ] {
            let box_ = RoundedRect::uniform(bounds, panel_radius);
            s.fill_rounded_rect(&box_, &sheet);
            crate::outline(s, bounds, panel_radius)?;
        }
        let items = data.as_deref().unwrap_or_default();
        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(6., 7., w - 12., 47.), card_radius),
            &tile,
        );
        let glyph = TextFormat::new("Segoe Fluent Icons", 12.)?
            .with_alignment(TextAlignment::Center)
            .with_paragraph_alignment(coredesk_render::ParagraphAlignment::Center);
        let button = |x: f32, y: f32, width: f32, text: &str| -> Result<()> {
            let r = rect(x, y, width, 24.);
            s.fill_rounded_rect(&RoundedRect::uniform(r, 6.), &chip);
            crate::outline(s, r, 6.)?;
            s.draw_text(text, &glyph, &r, &ink);
            Ok(())
        };
        s.draw_text(
            "Notifications",
            &normal,
            &rect(22., 21., w - 125., 24.),
            &ink,
        );
        button(w - 46., 19., 24., "\u{E7ED}")?;
        let cap = self.capacity(h);
        let first = self.first.min(items.len().saturating_sub(cap));
        if items.len() > cap {
            s.draw_text("⌃", &title, &rect(w - 118., 19., 26., 24.), &ink);
            s.draw_text("⌄", &title, &rect(w - 83., 14., 26., 24.), &ink);
        }
        if items.is_empty() {
            let y = (top + 58.) / 2.;
            s.draw_text(
                data.as_ref()
                    .err()
                    .copied()
                    .unwrap_or("No new notifications"),
                &centered,
                &rect(12., y - 9., w - 24., 38.),
                &ink,
            );
        }
        for (i, item) in items.iter().skip(first).take(cap).enumerate() {
            let y = 59. + 84. * i as f32;
            let bounds = rect(8., y, w - 16., (top - 14. - y).min(82.));
            s.fill_rounded_rect(&RoundedRect::uniform(bounds, card_radius), &tile);
            clip.scoped(&bounds, || {
                let source = rect(21., y + 8., w - 112., 16.);
                clip.scoped(&source, || {
                    s.draw_text(&item.source, &small, &source, &dim);
                    Ok(())
                })?;
                let age = elapsed(item.created);
                s.draw_text(&age, &small, &rect(w - 88., y + 8., 70., 16.), &dim);
                let headline = rect(21., y + 26., w - 42., 20.);
                clip.scoped(&headline, || {
                    s.draw_text(&item.title, &title, &headline, &ink);
                    Ok(())
                })?;
                let detail_top = y + 44.;
                let detail_h = (bounds.bottom - detail_top - 2.).max(0.);
                let detail = crate::ellipsize(&item.detail, &body, w - 42., detail_h);
                s.draw_text(
                    &detail,
                    &body,
                    &rect(21., detail_top, w - 42., detail_h),
                    &dim,
                );
                Ok(())
            })?;
        }
        // SAFETY: the generated binding returns the local time by value.
        let now = unsafe { GetLocalTime() };
        let months = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let weekdays = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        let date = format!(
            "{}, {} {}",
            weekdays[now.wDayOfWeek as usize],
            months[now.wMonth as usize - 1],
            now.wDay
        );
        s.draw_text(&date, &normal, &rect(22., top + 16., w - 76., 24.), &ink);
        if h < 550. {
            return Ok(());
        }
        button(
            w - 40.,
            top + 13.,
            24.,
            if self.collapsed {
                "\u{E70E}"
            } else {
                "\u{E70D}"
            },
        )?;
        if self.collapsed {
            return Ok(());
        }
        for (y, height) in [(49., 268.), (323., 48.)] {
            s.fill_rounded_rect(
                &RoundedRect::uniform(rect(6., top + y, w - 12., height), card_radius),
                &tile,
            );
        }
        let year = i32::from(now.wYear);
        let month_num = i32::from(now.wMonth);
        let first = if self.offset == 0 {
            i32::from(now.wDay) - i32::from(now.wDayOfWeek)
        } else {
            {
                let (_, _, days, _) = month(year, month_num, self.offset);
                let anchor = i32::from(now.wDay).min(days);
                anchor - (month(year, month_num, self.offset).3 + anchor - 1) % 7
            }
        };
        let dates: Vec<_> = (0..28)
            .map(|i| resolve_day(year, month_num, self.offset, first + self.week * 7 + i))
            .collect();
        let (yr, m, _) = dates[14];
        s.draw_text(
            &format!("{} {yr}", months[m as usize - 1]),
            &title,
            &rect(23., top + 70., w - 120., 24.),
            &ink,
        );
        for (x, mark) in [(w - 71., "▲"), (w - 31., "▼")] {
            s.draw_text(mark, &centered, &rect(x - 12., top + 70., 24., 22.), &dim);
        }
        s.fill_rounded_rect(
            &RoundedRect::uniform(rect(11., top + 105., w - 22., 34.), 4.),
            &accent,
        );
        let pitch = (w - 22.) / 7.;
        for (i, name) in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"]
            .iter()
            .enumerate()
        {
            s.draw_text(
                name,
                &centered,
                &rect(11. + pitch * i as f32, top + 113., pitch, 22.),
                &ink,
            );
        }
        let black = s.create_solid_brush(ColorF::new(0., 0., 0., 1.))?;
        let faded = s.create_solid_brush(ColorF::new(0.94, 0.94, 0.94, 0.47))?;
        for (i, &(y, n, d)) in dates.iter().enumerate() {
            let x = 11. + pitch * (i % 7) as f32;
            let row = top + 146. + 42. * (i / 7) as f32;
            let r = rect(x + 3.5, row, pitch - 7., 37.);
            let today = (y, n, d) == (year, month_num, i32::from(now.wDay));
            s.fill_rounded_rect(
                &RoundedRect::uniform(r, 4.),
                if today { &accent } else { &tile },
            );
            crate::outline(s, r, 4.)?;
            s.draw_text(
                &d.to_string(),
                &day,
                &rect(x, row + 9., pitch, 22.),
                if today {
                    &black
                } else if n == m {
                    &ink
                } else {
                    &faded
                },
            );
        }
        button(22., top + 335., 24., "\u{E738}")?;
        button(127., top + 335., 24., "\u{E710}")?;
        s.draw_text(
            &format!("{} mins", self.duration.unwrap_or(30)),
            &day,
            &rect(46., top + 338., 81., 22.),
            &ink,
        );
        button(w - 94., top + 335., 72., "")?;
        s.draw_text("Focus  ›", &day, &rect(w - 94., top + 338., 72., 22.), &ink);
        Ok(())
    }
}

fn resolve_day(year: i32, m: i32, mut offset: i32, mut d: i32) -> (i32, i32, i32) {
    loop {
        let (yr, n, len, _) = month(year, m, offset);
        if d < 1 {
            offset -= 1;
            d += month(year, m, offset).2
        } else if d > len {
            d -= len;
            offset += 1
        } else {
            return (yr, n, d);
        }
    }
}

fn elapsed(ticks: i64) -> String {
    if ticks <= 0 {
        return String::new();
    }
    let unix = ticks / 10_000_000 - 11_644_473_600;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let minutes = (now - unix).max(0) / 60;
    match minutes {
        0 => "Now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

#[test]
fn calendar_handles_leap_years_and_navigation() {
    assert_eq!(month(2024, 3, -1), (2024, 2, 29, 4));
    assert_eq!(month(2100, 2, 0).2, 28);
    assert_eq!(month(2026, 12, 1), (2027, 1, 31, 5));
}

#[test]
fn collapse_frees_space_and_keeps_scroll_in_bounds() {
    let mut center = Center::default();
    assert_eq!(center.capacity(616.), 2);
    center.scroll(false, 616., 3);
    assert_eq!(center.first, 1);
    center.click(308., 260., 336., 616., 3);
    assert_eq!(center.capacity(616.), 5);
    assert_eq!(center.first, 0);
}

#[test]
fn reference_weeks_cross_new_year() {
    assert_eq!(resolve_day(2026, 12, 0, 20 + 14), (2027, 1, 3));
    assert_eq!(resolve_day(2026, 12, 0, 20 + 27), (2027, 1, 16));
    assert_eq!(resolve_day(2024, 3, 0, 0), (2024, 2, 29));
}
