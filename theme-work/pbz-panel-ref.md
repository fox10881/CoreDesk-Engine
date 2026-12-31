# Phantom Blade Zero · Windows 11 panel reference

These are design targets for the standalone preview. The installed OS reported build 26300.10251 during inspection. The local SDK is 10.0.26100.0. The SDK templates describe controls, not the complete shell flyouts. The reference images are the user's **styled** shell, not stock templates.

## Evidence and units

- Local SDK file at %ProgramFiles(x86)%/Windows Kits/10/DesignTime/CommonConfiguration/Neutral/UAP/10.0.26100.0/Generic/generic.xaml. Slider template at 12598, HorizontalTrackRect and HorizontalDecreaseRect at 12780–12785. CalendarView template at 16213, header and navigation at 16546–16563, MonthView and WeekDayNames at 16583–16591, MonthViewScrollViewer and MonthViewPanel at 16636–16637.
- [CalendarView week count](https://learn.microsoft.com/en-us/windows/windows-app-sdk/api/winrt/microsoft.ui.xaml.controls.calendarview.numberofweeksinview) defaults to six. A screenshot showing four rows is a viewport, not proof the view is always four weeks.
- [Shell styling guide](https://github.com/ramensoftware/windows-11-notification-center-styling-guide) identifies shell targets. The local styles/Notification Center style/Phantom Blade Zero.json supplies overrides. Treat generic defaults as fallbacks.
- Measurements below are estimates in logical DIPs. At 288 DPI subtract the crop-local panel origin in physical pixels and divide by three. Allow about one DIP for rounding. Rectangles are x, y, width, height. Do not hardcode desktop coordinates, SSID, month, language or system accent.

## Notifications and calendar · image 1

Origin (70,45) px. Stack 336 × 616. Upper sheet 232 high, gap 6, calendar sheet 378 high. Banner (6,7,324,47), title x22 centered at y31, do-not-disturb (290,19,24,24). Empty text centered (168,148), no extra illustration. Preserve the translucent upper sheet separately from the frosted calendar.

Calendar coordinates restart at (0,238) within the stack.

| Element | Target |
|---|---|
| Today | x22, center y26, weekday and full date, independent of displayed month |
| Collapse | 296,13,24,24 |
| Month card | 6,49,324,268 |
| Month and navigation | x23 center y80, arrows centered x265 and x305 |
| Weekday strip | 11,105,314,34, system accent, radius 4 |
| Day cells | origin 14,146, size about 38 × 37, pitch 45 × 42 |
| Focus footer | 6,323,324,48 |
| Duration controls | x22 and x127, y335, 24 square |
| Focus action | 242,335,72,24 |

The visible range crosses the month boundary. Include dimmed adjoining dates and preserve the current-day highlight across navigation. The sample shows Dec 20 through Jan 16. Use a continuous week viewport. Keep focus session and do-not-disturb actions distinct from closing the panel.

## Quick settings · image 2

Origin (102,66) px. Sheet 360 × 339. Tile origins x24,132,240 and y25,121. Each is 96 × 48 with label below. The network control uses two 48-wide buttons separated by 4. Its name must come from the connection. The remaining visible tiles are airplane mode, accessibility, power, live captions and night light.

| Element | Target |
|---|---|
| Divider | y214 |
| Speaker | center 33,254 |
| Volume | x57–282, center y254, height 10, radius 3, no visible thumb |
| Audio outputs | 304,234,40,40 |
| Settings | 312,296,36,36 |

Use the same rectangles for rendering and hit tests. Slider percent is 100 times clamp((x − 57) / 225, 0, 1) at reference width. Check endpoints and midpoint at each DPI.

## Materials and verification

Theme radii are 13 for panels, 10 for cards, 6 for chips and 4 for dates. Border thickness is 0.3,1,0.3,1 with a vertical #66C1272D to #33505055 gradient. Tiles use #0A0C10 at 55% opacity. Active controls use #C1272D at 90%. No background photos, including search.

Compare the same state at the same scale. Verify shell control bounds with [Inspect](https://learn.microsoft.com/en-us/windows/win32/winauto/inspect-objects) when visible. The SDK includes bin/10.0.26100.0/x64/inspect.exe. UI Automation only exposes accessible elements. Use screenshots for paint-only borders and effects. Avoid collecting notification text. Verify panel bounds, child rectangles, text baselines and button hit areas independently. A passing unit test does not verify a visual match.
