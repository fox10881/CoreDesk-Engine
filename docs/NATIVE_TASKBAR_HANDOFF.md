# Native Taskbar — Handoff Document

> **للمستخدم (ملخص عربي):** هذا الملف هو وثيقة التسليم الكاملة لمشروع شريط المهام البديل.
> يشرح الرؤية، وما بُني وما تبقى، وكل الدروس المستفادة حتى لا يعيد النموذج القادم اكتشافها
> بالطريقة الصعبة. الشريط البديل حاليًا **مطفأ** (`nativeTaskbar=false`) وشريط ويندوز
> الحقيقي يعمل كما كان. لتشغيله مرة أخرى:
> `coredesk-cli settings set nativeTaskbar true` ثم إعادة تشغيل التطبيق.
> آخر تحقق حي: 2026-12-26 — الرسم يعمل، النقر يعمل، التبنّي يعمل، عنقود الحالة يعمل.

**For the model picking this up:** read this entire file before touching anything. It is
the difference between continuing forward in hours and rediscovering every landmine in
days. The design doc (`docs/NATIVE_TASKBAR.md`) describes the *plan*; this document
describes *reality as built and measured*.

---

---

## 0.5 — 2026-12-31 status update — READ THIS FIRST, it supersedes stale rows below

> **للمستخدم:** الشريط الآن يحمل هوية 2.0 مستقلة ("CoreDesk Shell"، نكهة `shell2`)،
> ومثبّتها الخاص يُبنى بـ `packaging/make-windows.ps1 -Flavor shell2`، وسلسلة CI
> تبني النكهتين. التحقق الحي الشامل جنبًا إلى جنب مع 1.x ما زال معلّقًا.

### Closed since 2026-12-26 — verified live unless noted

| Was open | Now |
|---|---|
| §4.1 status-glyph click bug | Resolved in practice — the status cluster now opens **our own** controls panel; verified live repeatedly (every WiFi/power verification flowed through it). The original miss was never root-caused because the click target itself was replaced. |
| §4.2.1 hidden-icons overflow | **Baseline shipped** (`05bab6e`+`0110d57`): a chevron at the strip's left edge appears whenever hidden icons exist; clicking opens a menu of their tooltips and the pick delivers a left-click. The grid flyout with right-click delivery remains the upgrade path — deliberately not built blind (needs live verification). |
| §4.3 jump lists | Done and verified live: right-click a task button — pin/unpin state read live, minimize/restore/close adaptive to window state, dark-theme-native menus. |
| §4.3 drag-reorder | Done for task buttons, with persisted order. |
| §4.3 hover thumbnails | Done and verified live: DWM live thumbnails, dwell-then-show, retarget while dwelling, hide on leave. **Process lesson**: those bindings were hand-written into the generated `bindings.rs`; today's regeneration wiped them. They now come from `tools/bindgen/platform.txt` — NEVER hand-edit generated bindings, the manifest is the only safe surface. Bonus truth: the metadata emits the struct `packed(1)` where the hand-written `repr(C)` only survived through a padding coincidence. |
| §4.5 quick-settings fallback | Landscape changed — the controls panel is **our own surface** now, not a fallback: WiFi networks page (real scan, signal-sorted, connect/disconnect plumbing probe-verified, live state reading verified), power-modes page (the documented 24H2 `Power*EffectiveOverlayMode` trio), volume slider with mute. Tiles without a backend still degrade to their ms-settings page — honest degradation, not a defect. |
| Start-menu power | Completed and verified live visually: vertical three-row menu (sleep/shutdown/restart) — sleep fires instantly (resumable), destructive actions confirm first. |
| Start pins | Persist across sessions. |
| Win+X | Done: the real `%LOCALAPPDATA%\Microsoft\Windows\WinX` groups enumerated, nested flat in group order, `(disabled)` entries skipped. |
| Middle-click | New instance per the shell contract: merged button → pin's link, else the running executable. |
| System accent | The panels and band accents now follow the real system accent (`DwmGetColorizationColor`-family reading in `app/accent.rs`) instead of PBZ's crimson — verified live: panel borders glow the user's blue. The crimson was a PBZ-identity leak; most themes map accent to `SystemAccentColor` anyway. |
| Occlusion root cause | **The intermittent invisible band is fixed** (`0846639`): the MITM window impersonating `Shell_TrayWnd` was captured by the band's own measurement, returning a zero rect and triggering permanent occlusion. Explorer-ownership proof now gates the measurement — same pattern the conceal layer already used. |

### Still open — honestly scoped

- **Bluetooth tile** — requires expanding the fixed-coordinate tile grid (third row collides with the audio-slider zone). Full layout redesign; not blind-safe. The WinRT path is confirmed available (`windows` 0.62 carries `Devices_Radios`/`Devices_Bluetooth`/`Devices_Enumeration`).
- **Night light / focus assist / airplane toggles** — no clean documented path (binary registry blobs / restricted surfaces); tiles degrade to settings pages.
- **Multi-monitor bands, auto-hide, badges/progress rings, flash dots** — untouched.
- **Tray icon persisted ordering, dead-owner sweeping** — untouched.
- **Live verification of the 2.0 product side-by-side with 1.x** — postponed at user request (they need the machine); all 2.0 work since has been gate-verified only.
- **Comprehensive live test deferred**: power-mode page, middle-click, overflow chevron, Win+X, persisted pins are gate-verified but NOT yet live-verified. The first live session must smoke-test them before building further.

### Operational lessons added today

- **Never hand-edit anything under `crates/*/src/*bindings*.rs`** — they are regenerated from `tools/bindgen/*.txt` by `cargo run -p tool_bindgen`; CI diffs them. Add the name to the manifest, regenerate, adapt consumers to the metadata-accurate signatures.
- **`Get-FileHash` is environment-poisoned on this machine** (`PSModulePath` hijacked by a foreign module shadowing the system one). The packaging script now computes SHA256 through raw .NET — immune to profile pollution.
- **Process cleanup order matters**: kill the app first, let the watchdog restore, never mass-kill both — the restore chain breaks and leaves the real taskbar hidden with no band.
- **Inno `-d` defines don't survive PowerShell 5.1 argument merging** — pass them in one argument array, not splatted loose strings.

---

## 1. Vision — what we are building and why

CoreDesk Engine v1.3.5 currently styles the Windows taskbar by injecting into Explorer's
XAML tree. That is fragile (breaks on Windows updates) and limited (we patch Microsoft's
layout instead of owning it). The native taskbar project replaces the stock taskbar with
**our own band**: a bottom strip we render pixel-by-pixel, themed by the active CoreDesk
theme, while Windows' own taskbar is hidden (never killed — hidden and guarded).

What the band must eventually provide: start button, task buttons with icons, tray icons
with full click behavior, system status cluster (volume/network/battery), clock, jump
lists, overflow panel, drag reordering, multi-monitor — all themed per-theme, all with
zero dependence on Explorer's internals.

Milestones (from `docs/NATIVE_TASKBAR.md` §5):

| Milestone | Scope | Status 2026-12-26 |
|---|---|---|
| M0 — probes | hide/restore + flyout validation | ✅ done, evidence in `.cache/tbprobe/` |
| M1 — skeleton band | guarded hide + watchdog + band renders material/start/clock + start/clock open Windows panels | ✅ done, validated live |
| M2 — task buttons | enumeration, icons, click-to-focus | ✅ done, validated live |
| M3 — tray MITM | forwarding host, strip, click engine, status cluster | ✅ done 2026-12-31 — overflow baseline shipped; ordering + dead-owner sweeping remain as polish |
| M4 — parity | jump lists, badges, progress, drag-reorder, multi-monitor, auto-hide | 🟡 ~60% — jump lists, drag-reorder, hover thumbnails, middle-click, Win+X done; multi-monitor, auto-hide, badges/progress, flash dots remain |
| M5 — theme GA | `NativeBandSpec` converter, PBZ first, per-theme settings UI | 🟡 shell2 flavor shipped with installer + CI chain; per-theme catalog conversion remains |

---

## 2. Architecture as built — file by file

Everything lives in `E:\Project\CoreDesk-Engine\CoreDesk-Engine`. Crate layout:
`crates/app` (the app + band), `crates/platform` (all Windows FFI), `crates/render`
(composition/D2D stack), `crates/watchdog` (crash guardian), `crates/cli` (coredesk-cli).

### 2.1 The band — `crates/app/src/band.rs` (~1300 lines)

The replacement strip itself. Key pieces:

- `BandHost::open(style, image_path, config_dir)` — creates the borderless topmost
  layered window covering the taskbar strip, sets up the composition panel, creates the
  tray MITM host, then hides Explorer's taskbar (in that order — a hide failure closes
  the band back down).
- `Core` — all mutable state behind `Rc<RefCell<>>` on the window thread.
- `Region` enum — hit-test identities: `Start`, `Clock`, `Bar`, `Task(usize)`,
  `Tray(usize)`, `Status(StatusKind)`.
- **`right_layout(width_dip)` — THE single geometry source for the right strip.** Both
  painting and hit-testing read it. If you ever compute tray/cluster positions anywhere
  else, clicks will silently land wrong. This invariant was established after a
  regression; do not break it.
- Message handlers: `WM_LBUTTONDOWN/UP`, `WM_RBUTTONUP`, `WM_MOUSEMOVE/LEAVE`,
  `WM_TIMER` (TICK 1Hz repaint, TRACK 500ms data refresh), `WM_DPICHANGED`.
- `activate()` — region click actions: start toggle, clock toggle, task focus,
  status settings pages. Tray clicks go through `deliver_tray()`.
- `refresh_tasks/refresh_tray/refresh_status` — data feeds on the track timer.
- `paint_button_chrome()` — **paints only on hover/press** (returns early otherwise).
  Do not mistake an invisible chrome for a missing element; at rest only content paints.

### 2.2 Guarded hide — `crates/platform/src/taskbar_hide.rs`

Hides Explorer's `Shell_TrayWnd` windows with a recorded-then-hidden invariant:
`shell-state.json` in the config dir is written atomically BEFORE the first hide, so a
crash never strands the user without a taskbar. Restores re-validate class, owner pid,
process creation time, and that the owner is `<Windows>\explorer.exe` before touching
any window. Windows NOT owned by Explorer (like our own MITM host — same class name!)
are never hidden — the check is `is_windows_explorer(pid)`. `keeper_tick()` re-hides a
respawned Explorer's fresh taskbar.

### 2.3 The watchdog — `crates/watchdog/src/main.rs`

Spawned detached by the app; watches the host pid; if the host dies with a pending
restore, restores the taskbar and clears the state. **Validated live: kill -9 of
coredesk.exe → real taskbar back in <1.5s.**

CRITICAL zombie lesson: a freshly-killed process object lingers (zombie) as long as any
handle to it is open — it opens fine with matching creation time. Creation-time checks
cannot tell it from alive. The fix: `GetExitCodeProcess` — a terminated process reports
its real exit code even while zombied (`process_still_active` in taskbar_hide.rs).
Regression test exists.

### 2.4 Shell launchers — `crates/platform/src/shell_launcher.rs`

**The injection-free way to open Windows' panels.** Raw vtable COM mirroring
ExplorerPatcher's `StartMenu.h`:

- `toggle_start(hmonitor)` — `IImmersiveLauncher10RS` (undocumented): `IsVisible` slot 7,
  `ShowStartView` slot 3 (args 11, 0), `Dismiss` slot 4, `ConnectToMonitor` slot 10,
  monitor service slot 6 `GetFromHandle`. Validated live: start opens correctly
  positioned, fully themed.
- `toggle_notification_center()` — `ShellExecuteExW` on the `ms-actioncenter:` protocol.
  Validated: opens when closed, closes when open (true toggle on build 26200/26300).
- `open_protocol_uri(uri)` — generic protocol open; used for `ms-settings:*` jumps.

### 2.5 Task enumeration — `crates/platform/src/taskenum.rs`

EnumWindows-based task list with shell-surface/tool-window filtering;
`QueryFullProcessImageNameW` for exe identity (linked via manual
`windows_core::link!` — pattern copied from file_explorer_styler.rs).

Focus path (`crates/platform/src/window.rs` public wrappers — the `bindings` module is
PRIVATE, never import it from the app crate):

- `window::switch_to(hwnd)` — SwitchToThisWindow-style activation. **This is what made
  click-to-focus work.** `SetForegroundWindow` fails when shell surfaces (Search,
  `Windows.UI.Core.CoreWindow`) hold the foreground; `AttachThreadInput` returns 0 on
  this machine; `mouse_event` permission tricks are dead. `switch_to` sidesteps the
  whole foreground lock. Keep it primary (`focus_task` in band.rs), `claim_foreground`
  as fallback.

### 2.6 The tray MITM — `crates/platform/src/trayhost.rs` + `crates/platform/src/tray_wire/`

The hardest piece, now working. Architecture (follows rustyfiles' trayhost, MIT):

- `TrayHost::create()` — registers class `Shell_TrayWnd` and creates a **zero-alpha
  layered topmost toolwindow**. Because it's first in z-order, `FindWindow("Shell_TrayWnd")`
  hits US before Explorer's tray — every `Shell_NotifyIcon` in the system arrives at our
  window as `WM_COPYDATA` (dwData=1, signature 0x34753423). Probe-validated on this
  machine (`.cache/tbprobe/out/tray-probe.log`: "MITM POSITION WORKS").
- `ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW)` — elevated senders pass
  the UIPI filter.
- Each copydata is **forwarded first** to Explorer's real tray via `SendMessageTimeoutW`
  (4000ms, SMTO_ABORTIFHUNG), then mirrored into our model with Explorer's verdict as an
  input. Never trust the parse for delivery — raw bytes always go through.
- `resolve_real_tray()` re-resolves when a forward fails (Explorer restart). Failure
  does NOT clear the stale target; the next copydata retries. During Explorer's restart
  window sends fail briefly — **transient and self-healing, not a bug** (the app itself
  restarts Explorer at cold boot for the styler — expect this burst every launch).
- The model (`Model::apply`): insertion-ordered mirror with the **adoption heuristic**
  ported from rustyfiles' `adopt.rs` — a NIM_MODIFY for an unknown icon is the add we
  missed IF: Explorer accepted it, it carries NIF_MESSAGE+callback and NIF_ICON+handle,
  the owner window is alive (`owner_window_alive`), and it does not ask to be hidden.
  `pending_versions` remembers NIM_SETVERSION for unknown icons so adopted icons get
  correct click packing (rustyfiles issue 22). Tests cover every gate.
- Click delivery: `TrayHost::deliver(icon, HostEvent, anchor)` — version-aware callback
  packing (`tray_wire::click::callbacks` / `callbacks_unknown` when version unknown),
  `AllowSetForegroundWindow` courtesy first, cursor position as anchor.
  **Validated live: left-click on Ghost Downloader opened its window; right-click
  popped its full context menu at the cursor.**
- Drop destroys the window — no zombie MITM. The userdata is a NON-OWNING pointer
  (an owning Rc there leaked every band lifetime — the self-reference trap).
- On band close, `TaskbarCreated` is broadcast so icons flow back to Explorer.

### 2.7 The wire parser — `crates/platform/src/tray_wire/` (9 files)

Ported verbatim from rustyfiles `crates/rf-win/src/tray_wire/` (MIT), tests adapted to
local SDK constants. **108 tests pass.** Key APIs:

- `parse_copydata(dw_data, bytes) -> Result<TrayRequest>`; `TrayRequest::Icon(req)`.
- `NotifyIconData` fields: hwnd/uid/flags/callback_message/icon/tip/guid/
  timeout_or_version/state/state_mask/tier.
- `nif` constants: MESSAGE/ICON/TIP/STATE/GUID.
- `IconVersion` V0/V3/V4; `click::callbacks(IconRef{uid,version}, HostEvent, anchor,
  ClickOptions)` — `IconRef` has ONLY uid+version. `Callback` has event/wparam/lparam.
- `forward::decide(candidates, me, PickPolicy) -> Action::Forward{target}/Refuse`.
- Note: NIN_BALLOONHIDE=0x404, NIN_BALLOONTIMEOUT=0x403 (one transcription bug was
  fixed; don't re-swap them).

### 2.8 Icon pixels — `crates/platform/src/trayicon_pixels.rs`

HICON→BGRA via GetIconInfo/GetObjectW/GetDIBits, three icon kinds (alpha color,
mask-only, monochrome), logic adapted from rustyfiles' pixels.rs.

**BITMAP layout landmine (cost a debugging cycle):** GDI's BITMAP starts with `bmType`
BEFORE width — dropping it shifts every field and reads width as zero. And GetObjectW
refuses undersized buffers — pass the full BITMAP-sized struct (bmType, width, height,
widthBytes, planes, bitCount, bits-pointer = 32 bytes on x64).

### 2.9 Status cluster — `crates/platform/src/status.rs`

Volume/network/battery feed (Win11's system indicators are NOT tray icons — Explorer
draws them itself, so the band must own them):

- `master_volume() -> Option<(u8, bool)>` — raw COM: CoCreateInstance
  MMDeviceEnumerator `{BCDE0395-E52F-467C-8E3D-C4579291692E}` →
  `GetDefaultAudioEndpoint` (vtable slot 4, eRender=0/eConsole=0) → `Activate` (slot 3)
  IAudioEndpointVolume `{5CDF2C82-841E-4546-9722-0CF74078229A}` →
  `GetMasterVolumeLevelScalar` (slot 9) + `GetMute` (slot 15). Validated live — the
  volume glyph renders.
- `network_connected()` — wininet `InternetGetConnectedState` (legacy, glyph-grade).
- `battery_percent()` — `GetSystemPowerStatus`; None when no battery (desktops).
- `open_settings_page(page)` — `ms-settings:*` jumps.

Band integration: glyphs from "Segoe MDL2 Assets" — network `\u{E701}`, volume
`\u{E767}`, battery `\u{E83F}` — dimmed when off/muted, `TextAlignment::Center` (NOT
`Centered` — vendor/windows-canvas naming) + `ParagraphAlignment::Center`. Clicks open
ms-settings:sound / network / batterysaver. Polled at 2s cadence on the track timer.

### 2.10 Settings — `crates/app/src/app/settings.rs`

`settings.nativeTaskbar` (bool, default false) in `config.json` under
`Roaming\CoreDeskEngine`. The CLI flips it live: `coredesk-cli settings set
nativeTaskbar true|false` — the running app watches the config and opens/closes the
band without restart (validated: flipping to false closed the band and restored the
real taskbar within seconds).

---

## 3. Critical lessons — DO NOT rediscover these the hard way

### 3.1 Input injection is DEAD on this machine — never go back there

`keybd_event`, atomic `SendInput`, and even `InjectKeyboardInput` are all filtered for
shell chords. The evidence matrix (~15 experiments, 2026-12-26): injected input reaches
the input stream (F13 verifiable), custom-registered hotkeys fire when injected, but
shell chords (Win, Win+E, Win+A, Win+N) never do. Physical keys work fine. Explorer
restarts don't fix it. Not UIPI (all medium integrity), no anti-cheat, no hooks.
rustyfiles has the same unsolved problem publicly (issue #3641).

**The immune paths (use only these):** `IImmersiveLauncher` COM for Start;
`ms-actioncenter:`/`ms-settings:*` protocols for panels; `switch_to` for focus. If you
find yourself writing keystroke injection for a shell feature, stop — there is a COM or
protocol path instead.

### 3.2 The silent pre-main hang

A bogus `windows_core::link!` symbol name (`CoCreateInstanceRaw` — the real export is
`CoCreateInstance`) produces a binary that hangs BEFORE main() with zero logs, zero
output — the loader can't resolve the import. If a fresh build ever dies silently with
no log file creation, check static import names first, not the code.

### 3.3 Zombie processes

See §2.3. Creation-time matching is blind to freshly-killed zombies; use
`GetExitCodeProcess`.

### 3.4 Test-rig facts (write them into your scripts)

- Screen: 3840×2160 physical at 300% scaling (dpi 288, scale factor 3.0). Logical DIP
  width 1280.
- Python ctypes is DPI-unaware by default → virtual coordinates, clicks land wrong.
  Always `ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))`
  first, then use PHYSICAL pixel coordinates.
- Mouse click injection via `mouse_event` DOES reach windows (it's keyboard injection
  that's filtered). Band clicks test fine this way.
- Screenshots: `System.Drawing.Graphics.CopyFromScreen` with physical coords.
- The band rect is (0, 2064, 3840, 96) on this machine; clock at the right edge.

### 3.5 Build/test loop facts

- `cargo build --release -p coredesk` ≈ 1.5 min. `-p coredesk-platform` for fast
  iteration on platform-only changes.
- Kill `coredesk.exe` before rebuilding or the linker fails with "Access is denied
  (os error 5)".
- Logs: `%LOCALAPPDATA%\CoreDeskEngine\coredesk.log` — INFO level; DEBUG lines never
  reach the file. Config: `%APPDATA%\CoreDeskEngine\config.json`.
- `cargo test --release -p coredesk-platform` — 232 tests, all green at handoff.

### 3.6 Repo discipline (AGENTS.md — binding rules)

- Every change = one commit, committed AND pushed to main immediately. No batching.
- No Devin signature/trailer in commits.
- Never call the deepseek-v4-pro MCP server (permanent ban).
- Arabic user-facing text wraps English terms in parentheses/quotes (bidi).
- rustyfiles reference copy at `E:\Project\PC-SETAP\rustyfiles-v1.2.2` is READ-ONLY —
  never edit it; it's the authoritative design source (trayhost/, tray_wire/, adopt.rs,
  click.rs, pixels.rs, docs/design/).

---

## 4. What remains — the detailed work list

### 4.1 OPEN BUG — status glyph click doesn't hit (investigate first)

Live test 2026-12-26 ~02:58: clicking the volume glyph at physical (3582, 2112) logged
NOTHING — no `Region::Status` activation, no tray delivery. Either `region_at` missed
(geometry mismatch — but right_layout is shared... check the ±2 DIP tolerance math at
scale 3: 2 DIP = 6 px, slot width 18 DIP = 54 px) or the click landed on a sibling
region. The hover-test screenshot `.cache/tray-hover.png` was captured but never
examined — start there: does hover chrome light up over the glyph? If hover works but
click doesn't, suspect the `was == hit` press pairing. If hover doesn't work either,
dump the actual slot x positions vs the click x (log right_layout output once).

### 4.2 M3 remainder

1. **Hidden-icons overflow panel** — the big one. Design: chevron `^` button in the
   band (new `Region::Overflow`), shown only when hidden icons exist; clicking opens a
   small popup window ABOVE the strip (separate window, own message handler — mini-band)
   with hidden icons in a grid; icons clickable through the same `deliver_tray` path;
   closes on click-outside/second chevron click. Hidden state arrives via NIF_STATE
   (`icon.hidden` already mirrored; the strip already filters hidden icons out — they
   currently have NO UI at all, which is exactly the gap).
2. **Persisted ordering** — icon order by stable identity (GUID or hwnd+uid) in a JSON
   file next to config; applied in `Model::apply`/snapshot. rustyfiles persists per
   stable identity — copy the concept, not the schema.
3. Optional: dead-owner sweeping (rustyfiles drops icons whose owner window dies —
   `dead_dropped` counter), balloon tips (legacy-rare, documented gap).

### 4.3 M4 — parity items (from design §5)

Jump lists with real data (`IApplicationDocumentLists` + automaticDestinations parsing —
rustyfiles implements it, MIT), overlay badges + progress rings on task buttons,
drag-reorder of task buttons and tray icons, multi-monitor bands (secondary strips are
currently deliberately untouched — `Shell_SecondaryTrayWnd` is skipped by the hide),
auto-hide, hover thumbnails (DWM thumbnails API), flash dots for attention demands.

### 4.4 M5 — theme conversion GA

`NativeBandSpec` converter (theme → band spec), PBZ first then the catalog, per-theme
native toggle in settings UI, XAML taskbar styler enters legacy mode for themes without
a native spec. The `BandStyle` struct in `crates/core/src/band_style.rs` is the current
conversion surface — read it before extending.

### 4.5 Known honest gaps (inherited, documented — not bugs)

Icons of programs that never re-add and never fully modify stay missing until the app
changes state (Safely Remove Hardware, Windows Security are the documented examples —
Windows Security's modify was seen live and NOT adopted because it lacked the full
payload; that is correct behavior). Quick Settings (Win+A) has no injection-free trigger
yet — the cluster jumps to ms-settings pages instead (documented fallback in §3.6 of
the design doc); finding the QS protocol/COM path would be a nice win. Notification
center opens top-right instead of above the clock on this build — cosmetic, probe-noted.

---

## 5. Validated-live evidence table (2026-12-26)

| Capability | Evidence |
|---|---|
| Band renders PBZ glass material, red hairline, start logo, clock | screenshots `.cache/bandtest/` |
| Start opens via IImmersiveLauncher (no injection), correctly positioned, themed | log "start opened via immersive launcher" + screenshot |
| Notification center toggles via ms-actioncenter | log + screenshot |
| Task buttons enumerate real windows with real icons | screenshots; log |
| Click task button → `switched=true claimed=true` focus | log |
| MITM host wins FindWindow race, copydata arrives | log "host window up" + probe log |
| Forwarding to Explorer works; self-heals across Explorer restarts | log "forwarded to explorer result=1" |
| Tray icons decode and render (rustyfiles, Ghost Downloader, kbd) | `.cache/tray-check2/3/zoom` |
| Left-click tray icon → app window opens (NIN_SELECT) | Ghost Downloader window screenshot |
| Right-click tray icon → context menu at cursor | menu screenshot (Arabic menu visible) |
| Adoption heuristic fires live | log "modify adopted as the missed add tip=Ghost Downloader" |
| Status cluster renders correct glyphs (wifi E701, volume E767) | `.cache/tray-zoom.png` |
| Volume query works (IAudioEndpointVolume) | glyph present = volume.is_some() |
| Watchdog restores taskbar after kill -9 in <1.5s | watchdog log "host_dead=true" |
| Setting flip closes band + restores real taskbar live | verified visually 2026-12-26 ~03:05 |

## 6. Repo state at handoff

Branch `main`, all pushed. Last commits (newest first):

- `2d23775` band: status cluster wired through one right_layout geometry source
- `6e662e8` platform: status cluster feed (volume/network/battery/settings jumps)
- `1c36a46` trayhost: adoption heuristic + UIPI filter
- `daaa020` trayhost: diagnostics raised to info
- `e201086` band: actually create the tray MITM host (the missing link)
- `4c7b69d` trayicon_pixels: full BITMAP for GetObjectW
- `5f68018` band: M3 tray strip integration
- `d90f841` platform: tray icon pixel decoding
- `6573824` platform: lean tray MITM host
- `f6b0586` platform: tray_wire parser suite ported (108 tests)
- earlier: M2 task buttons (`b310172` switch_to), M1 skeleton (`f2a7e9b`, `1c1f473`),
  watchdog zombie fix (`6704024`), watchdog logging (`8e592d7`)

Config state: `nativeTaskbar=false` — the machine runs the stock styled taskbar.
Everything is behind that flag; nothing here affects users who don't opt in.
