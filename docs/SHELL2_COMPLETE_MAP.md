# Shell 2.0 — The Complete Map

> **للمستخدم (الملخص العربي):** هذا الملف هو الخريطة الكاملة لكل ما بُني في مشروع شل 2.0
> حتى 2027-01-01: كل ميزة بآليتها وملفاتها وحالة تحققها، وكل ما هو محظور ولماذا،
> ونتائج بحث (`smooth`) — المشروع المفتوح الذي ينفذ كل المحظورات — مع القيد القانوني
> الحاسم: مشروعنا (Apache 2.0) ومشروعهم (GPL-3.0)، **فنسخ شفرتهم ممنوع قانونيًا**،
> لكن الآليات والمعرفة حرة — ننفذ بأنفسنا ما تعلمناه. القسم 6 يوثق كل آلية بالتفصيل.

**For the model picking this up:** this is the single authoritative inventory of the
shell-2.0 work. Read it before the handoff document — it is broader in scope and newer.
The handoff (`NATIVE_TASKBAR_HANDOFF.md`) carries the operational lessons; this file
carries the complete feature/mechanism/verification map.

---

## 1. Product identity and packaging

| Fact | Detail |
|---|---|
| Flavor mechanism | `shell2` cargo feature on `coredesk-core` — gates `brand::NAME` / `brand::ID` in `crates/core/src/brand.rs`. Everything else derives: config dir, mutexes, pipes, startup entries. Both editions run side-by-side on one machine, never sharing state. |
| Identity values | classic: `CoreDesk Engine` / `CoreDeskEngine` — shell2: `CoreDesk Engine 2.0` / `CoreDeskEngine2` |
| Build command | `cargo build --features coredesk/shell2,coredesk-watchdog/shell2` — the watchdog MUST carry the same flavor or it restores the wrong product's state |
| Packaging | `scripts/make-windows.ps1 -Flavor shell2` — isolated target dir `target/package-shell2` (flavors never overwrite each other), dist artifacts named `coredesk2-vX-x64-*` |
| Installer identity | `packaging/inno/coredesk.iss` — `#ifdef Shell2` block: own AppId (`DayuanJiang.CoreDesk2`), install folder, startup entry, mutexes, theme progid |
| CI coverage | `ci.yml`: cargo check with both flavor features (the flavor-gated constants would otherwise never compile in CI). `release.yml`: full shell2 build + package + smoke test chain |
| Packaging tests | `scripts/test-windows-packaging.py --flavor shell2` — artifact names, checksums, zip payload shape, identity bytes: `CoreDeskEngine2` in app+watchdog binaries, `CoreDesk Engine 2.0` as UTF-16-LE in the installer (Inno compresses script data but keeps UI resource strings; mutex names are format!-assembled at runtime so only the constant fragment is detectable) |

### Machine-specific operational traps (verified on this machine)

1. **`PSModulePath` is hijacked** by a foreign module shadowing `Microsoft.PowerShell.Utility` — `Get-FileHash` is unreliable. Packaging computes SHA256 through raw .NET instead.
2. **PowerShell 5.1 argument merging** breaks Inno `-d` defines when splatted loose — pass one array.
3. **Process cleanup order**: kill the app first, let the watchdog restore, never mass-kill — the restore chain breaks and leaves the real taskbar hidden with no band.
4. **Never hand-edit `*bindings*.rs`** — regenerated from `tools/bindgen/*.txt` by `cargo run -p tool_bindgen`; CI diffs them. Add the name to the manifest, regenerate, adapt consumers to the metadata-accurate signatures. The DWM thumbnail struct is `packed(1)` in metadata — a hand-written `repr(C)` version only survived through a padding coincidence.

---

## 2. The band — `crates/app/src/band.rs` (~2450 lines)

The replacement taskbar. One file, one `Model` behind a `RefCell`, procedural wndproc.

### 2.1 Verified live (this machine, screenshots/logs as evidence)

| Feature | Mechanism | Notes |
|---|---|---|
| Rendering | D2D/DComp through `coredesk-render` — glass material, theme colors | |
| Start button | click → `PreviewPanel::Start` (own panel) | |
| Task buttons | `taskenum` enumeration, icons, click-to-focus/minimize contract | foreground window minimizes, anything else comes forward |
| Drag-reorder | capture-based drag with reorder commit, persisted order | |
| Jump lists | right-click → Win32 popup: pin/unpin read live, minimize/restore/close adaptive to window state; dark-theme-native on Windows 11 | |
| Live thumbnails | DWM `DwmRegisterThumbnail` family — dwell-then-show, retarget while dwelling, hide on leave | hover over a task button |
| Status cluster | network/volume/battery glyphs, dimmed when off | click → controls panel |
| Tray strip | MITM host (see §4.3) — visible icons with pixels, click delivery with version-correct callback packing | |
| Clock | click → notifications panel | |
| System accent | `app/accent.rs` reads the real system accent — panels and band follow it instead of PBZ's crimson | verified: borders glow the user's blue |
| Occlusion handling | band hides when a fullscreen window covers it — root-fixed: the MITM window impersonating `Shell_TrayWnd` was captured by the band's own measurement, returning a zero rect; Explorer-ownership proof now gates it | the intermittent invisible-band bug |

### 2.2 Gate-verified only — NOT yet live-verified (smoke-test these first)

| Feature | Commit | What to verify |
|---|---|---|
| Win+X menu | `4ff847d` | right-click start button → real `%LOCALAPPDATA%\Microsoft\Windows\WinX` groups, nested flat in group order, `(disabled)` entries skipped |
| Overflow chevron | `0110d57` | hidden tray icons → chevron at strip's left edge → menu of tooltips → click delivers left-click |
| Middle-click | `0110d57` | new instance: merged button → pin's link, else running executable |
| Dead-owner sweep | `9d9fb3a` | killed apps' icons vanish from the strip within a snapshot cadence |
| Power modes page | `58e2e35`+`5cf6a73` | 24H2 `Power*EffectiveOverlayMode` trio — three-row page |
| Start pins persistence | `bb6d2f2` | pin order survives restart |

(The start power menu `f9f9107` and system accent are already live-verified visually — they live in §2.1's evidence base.)

### 2.3 Known gaps in the band

- Multi-monitor bands — secondary strips deliberately untouched
- Auto-hide — not started
- Badges/progress rings — `[no-api]`: `ITaskbarList3` progress cannot be read back through any documented path
- Flash/attention dots — no clean detection path
- Tray icon drag-reorder + persisted ordering — needs visual work, not blind-safe
- Tray overflow grid flyout with right-click delivery — the menu baseline works; the grid is the upgrade

---

## 3. The panels — `crates/app/src/panels/`

### 3.1 Start panel — `popup.rs` (~950 lines)

- Own-rendered panel, replaces Windows start when the band owns the shell
- App grid: real installed apps with correct icons, paging, pinned/all-apps tabs
- **Search**: fully implemented — type-to-filter, keyboard navigation (arrows/page), the query filters by title
- Power menu: three-row vertical flyout (sleep/shutdown/restart) — sleep immediate, destructive confirm-first
- Account row, pin persistence across sessions

### 3.2 Controls panel — `controls.rs` (~690 lines)

Quick-settings replacement. Fixed-coordinate layout (the bluetooth blocker, see §6).

- **WiFi tile** → own networks page: real scan (`wlanapi`), signal-sorted, lock glyphs for secured, connected network marked, connect/disconnect plumbing probe-verified. No-profile secured networks fall back honestly to `ms-settings:network-wifi` (password flow lives there for now)
- **Power tile** → own power-modes page: BestEfficiency/Balanced/BestPerformance via the documented 24H2 `PowerGetEffectiveOverlayMode`/`PowerSetActiveOverlayScheme` trio
- Volume slider with mute, audio state live
- Tiles for airplane/ease-of-access/captions/night-light → degrade to their ms-settings page — honest degradation, not a defect

### 3.3 Notification center — `center.rs` + `feed.rs`

- REAL notifications through the documented `UserNotificationListener` WinRT API (adapted from rustyfiles, MIT)
- Full calendar with month navigation, week scrolling, Gregorian-correct math
- Notification list with scroll capacity adapting to panel height

---

## 4. Platform services — `crates/platform/src/`

### 4.1 WLAN — `wlan.rs`

`wlanapi.dll` original path (no restrictions): open handle, enumerate interfaces, scan, list networks with signal/encryption/profile, connect/disconnect by profile. Probe-verified live: 12 real networks with correct signal ordering and encryption detection.

### 4.2 Power — `power.rs`

- `PowerGetEffectiveOverlayMode`/`PowerSetActiveOverlayScheme`/`PowerGetActiveOverlayScheme` — documented since 24H2, declared manually (not in windows crate 0.62 metadata)
- AC/battery state
- Sleep with privilege enabling (`SeShutdownPrivilege` dance — the documented pattern)

### 4.3 Tray MITM — `trayhost.rs` + `tray_wire/` (9 files)

The man-in-the-middle tray host: our window impersonates `Shell_TrayWnd` for `Shell_NotifyIcon` copydata, mirrors every icon, forwards verbatim to Explorer's real tray. Version-correct click delivery (the rustyfiles issue-22 hybrid packing for version-unknown icons). Dead-owner sweeping since `9d9fb3a`.

### 4.4 Shell plumbing — `shell.rs`, `shell_launcher.rs`, `shell_menu.rs`, `shell_icons.rs`

`shell_execute`, shortcut creation/resolution (`.lnk` read/write), file icons with pixels, jump-list menu helpers, `track_popup_menu` with owner-drawn dark support through Windows' own theming.

### 4.5 Window helpers — `window.rs`, `process.rs`, `dwm.rs`

Foreground management with the input-dance (`claim_foreground`), window state queries, DWM thumbnail wrapper (bindings now generated from the manifest, `packed(1)` struct layout).

### 4.6 Status — `status.rs`

Volume/mute read-write, network state, battery, `open_settings_page` for honest degradation.

### 4.7 WinX

`%LOCALAPPDATA%\Microsoft\Windows\WinX` enumeration: Group1/2/3 folders, `.lnk` resolution, `(disabled)` suffix filtering.

---

## 5. Verification status matrix

| Layer | State |
|---|---|
| Band core (render/start/tasks/tray/clock) | live-verified repeatedly |
| Jump lists, thumbnails, drag-reorder | live-verified 2026-12-31 |
| Power menu, system accent | live-verified visually 2026-12-31 |
| WiFi page read path | live-verified (scan/display) |
| WiFi connect/disconnect | probe-verified only (not end-to-end — dropping the machine's internet mid-test was deemed impolite) |
| Power modes page | gate-verified only |
| Win+X, overflow chevron, middle-click, dead-owner sweep, pins persistence | gate-verified only |
| Packaging chain | structurally verified — artifacts built, identity bytes confirmed, smoke tests pass |
| The whole 2.0 product side-by-side with 1.x | **never live-verified as a product** — postponed at user request |

---

## 6. The blocked features — and what smooth taught us

### 6.1 The license constraint — READ FIRST

**CoreDesk is Apache-2.0. smooth is GPL-3.0. Copying smooth's code into CoreDesk is
legally impossible** — GPL copyleft would infect the whole product, and the project
cannot be relicensed (multiple contributors). What IS free: mechanisms, API knowledge,
registry paths, binary formats, property keys — facts are not copyrightable. The clean
path: study smooth as the reference implementation, write our own code following
CoreDesk's architecture and conventions. This section documents the mechanisms at the
level of detail needed for that clean reimplementation. The precedent that IS copyable
is rustyfiles (MIT) — already vendored under `third_party/rustyfiles`.

smooth reference clone: `E:\Project\smooth-ref` (depth-1, GPL — do not copy files into the repo).

### 6.2 Bluetooth — fully solved there, biggest win

**Enumeration** (`net.rs`): `DeviceInformation.FindAllAsyncAqsFilterAndAdditionalProperties`
with selectors from BOTH `BluetoothDevice.GetDeviceSelectorFromPairingState(true)` and
`BluetoothLEDevice.GetDeviceSelectorFromPairingState(true)` — classic and LE are separate
namespaces and the same physical device often appears once in each. Properties requested:

- `System.Devices.Aep.IsConnected` — connection state
- `System.Devices.Aep.ContainerId` — the GUID grouping a device's halves (KEY: dedupe by this, not by name)
- `System.Devices.Aep.Bluetooth.Cod.Major` / `.Minor` — class-of-device for kind detection
- `System.Devices.Aep.Bluetooth.Le.Appearance` — LE appearance as fallback kind detection

**Batteries**: a SECOND query — `FindAllAsync` with kind `Device`, AQS
`System.Devices.DeviceInstanceId:~<"BTH"`, property `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`
(the battery-percent property key) plus `System.Devices.ContainerId` for matching.
Windows itself reads the battery service; nothing is asked of the device. Matching
battery→device is heuristic art: container-id first, then longest-device-name-prefix
among CONNECTED devices only, ambiguous prefixes belong to nobody (extensively unit-tested
in their `core/bluetooth.rs`).

**Connect/disconnect — the crown jewel** (`headset.rs`): Windows has NO public API.
What its own list does: ask the audio driver. Mechanism:

1. Enumerate audio endpoints via `MMDeviceEnumerator` (`eAll`, ACTIVE+UNPLUGGED states)
2. Per endpoint read `DEVPKEY_Device_ContainerId` from its property store → the device GUID
3. Activate `IKsControl` on the driver's connected device id (via `IDeviceTopology.GetConnector(0).GetDeviceIdConnectedTo`)
4. Send `KSPROPERTY_ONESHOT_RECONNECT` / `KSPROPERTY_ONESHOT_DISCONNECT` on `KSPROPSETID_BtAudio`
5. Success is polled back through endpoint state (`DEVICE_STATE_ACTIVE`), retries ~11×800ms

Non-audio devices (keyboards/mice) connect by themselves when the radio is on — nothing to do.

**Radio toggle** (`net.rs` `power()`): `Radio.RequestAccessAsync()` once, then per-radio
`SetStateAsync(RadioState.On/Off)` — `Radio::GetRadiosAsync` filters `Kind == Bluetooth`/`WiFi`.

### 6.3 Night light — fully solved, small and self-contained

The mechanism (`core/night.rs` + `platform/night.rs`):

- Registry: `HKCU\Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate`, value `Data` (binary)
- The blob is **Bond Compact Binary**: fields in number order, each type-prefixed. Their `read`/`switched` implement the exact layout with varint encoding
- **Conservative rule**: anything not fully understood → `None` → never written. Unknown fields refuse the write
- **Windows only honors a record NEWER than the previous one** — the timestamp must strictly increase (their `switched` uses `now.max(before+1)`)
- Writing the registry value is enough — **Windows notices at once**, no service restart, no broadcast
- Fully unit-tested against real Windows 11 25H2 bytes

This is a weekend-sized clean-room implementation: the format constants and semantics
are documented above, the parsing discipline (strict/refuse-unknown) is the engineering
requirement, and the registry write path is trivial.

### 6.4 Airplane mode — solved with a state-memory trick

- READING: `HKLM\SYSTEM\CurrentControlSet\Control\RadioManagement\SystemRadioState` = 1 means on. There is no function that tells it; the key can also be watched with `RegNotifyChangeKeyValue` (radios report their own changes, but this one is written later)
- TOGGLING: no API at all. Their answer:
  1. Snapshot which radios are currently off (name+off pairs)
  2. To enter airplane: power off every radio that is on; REMEMBER which ones were on
  3. To leave: power back on exactly the remembered set — radios the user had off stay off
  4. WiFi/Bluetooth can individually be re-enabled inside airplane mode (matching Windows semantics — the flight state composes registry state with per-radio overrides)

### 6.5 Hotspot — documented WinRT all along

`NetworkOperatorTetheringManager.CreateFromConnectionProfile(NetworkInformation.GetInternetConnectionProfile())`
→ `TetheringOperationalState` for read, `StartTetheringAsync`/`StopTetheringAsync` for toggle,
status `TetheringOperationStatus::Success`. Fall back to `ms-settings:network-mobilehotspot`
when it cannot work (no shareable connection). Twenty-seven lines total in their tree.

### 6.6 WiFi with passwords — the missing piece of our page

They build the WLAN profile XML themselves: auth/encryption names from
the scan entry, hex-encoded SSID, `connectionMode` auto/manual, then `WlanSetProfile`
followed by `WlanConnect` with `wlan_connection_mode_profile`. Wrong-password hygiene:
if the network was NOT previously known and the join fails, forget the profile again so
the user is asked cleanly next time. Join success is polled through the scan list
(10 × 1.5s), with an attempt-counter so an older attempt never disturbs a newer one.

### 6.6b Audio output switching — implemented in CoreDesk (`audio_out.rs`)

Enumeration is documented WASAPI: `IMMDeviceEnumerator.EnumAudioEndpoints(eRender,
DEVICE_STATE_ACTIVE)`, friendly name from the endpoint property store
(`DEVPKEY_Device_FriendlyName`), the endpoint id string is the stable handle.
**Switching the default is the undocumented part:** `IPolicyConfig::SetDefaultEndpoint`
— the COM call Windows' own sound page makes, binary-stable since Vista. vtable:
three IUnknown slots, ten padding methods, then the setter
`(this, PCWSTR endpoint_id, ERole)`. CLSID `870af99c-171d-4f9e-af0d-e63df40c2bc9`,
IID `f8679f50-850a-41cf-9c72-430f290290c8`.

Implementation notes from the landing, not the survey: undocumented COM is spoken
in raw FFI in CoreDesk — no crate-generation interface machinery, because the
`windows`/`windows-core` generations in the tree disagree and interface traits are
generation-locked. Also the hard-won one: **the `windows::core::link!` declared
function name IS the import name** — naming the Rust declaration anything but
`CoCreateInstance` produces a binary that dies at load with
STATUS_ENTRYPOINT_NOT_FOUND.

Live-verified on real hardware: enumeration, default detection, and a round-trip
switch (device A -> B -> A) driven both programmatically and through the panel UI.

### 6.7 Per-app volume, brightness, VPN — noted for later

- Per-app volume: `IAudioSessionManager2`/`ISimpleAudioVolume` — documented, their `audio.rs` (~700 lines)
- Brightness incl. external monitors: WMI `WmiSetBrightness` + DDC/CI — their `power.rs`
- VPN: `VpnManagementAgent` WinRT — connect/disconnect by profile name

---


### 6.8 Beyond the blocked list — mechanisms smooth proves out that we never attempted

These were not on our parity gap list at all. Each is validated by a working
GPL implementation; the facts are extracted here, the code is not copied.

#### Media controls (SMTC) — already shipped in CoreDesk; smooth confirms the approach

Correction: this mechanism was never missing — `crates/app/src/media.rs` implements
GSMTC end-to-end (worker thread, diff-polling at 1.2 s, transport commands,
album art relayed to the visualizer widget). What the reference survey adds is
confirmation plus refinement ideas, not a new capability. Where the two differ:
ours polls (no WinRT dispatcher on the worker — a deliberate, simpler choice);
theirs is event-driven with a 40 ms settle. Their quiet-player filtering and
the 1.5 s position-equality trick are candidate refinements, not gaps.

The documented surface for the record:

`Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager` — the
same API Windows' own quick-settings media widget uses. Operational facts that
only a working implementation teaches:

- **Manager acquisition must retry.** `RequestAsync()` fails while players come
  and go; smooth retries with backoff at 0/1/2/5/15/60/300 seconds. Without the
  retry there is simply no media integration until restart.
- **Events arrive in bursts on threads still busy with the session.** The first
  notification fires while Windows' own thread is mid-update; querying the
  session immediately races it. Settle ~40 ms, coalescing the burst into one
  news flag set (sessions/players/song) before reading.
- **Answers can hang forever.** Every `IAsyncOperation` read is wrapped with a
  3-second timeout + `Cancel()` — a hung player must not hang the shell thread.
- **Check `IsXEnabled` before every press.** Transport controls enable/disable
  dynamically per track; prefer explicit `TryPlayAsync`/`TryPauseAsync` by
  current state, fall back to `TryTogglePlayPauseAsync` when only the toggle is
  offered.
- **Position is extrapolated, not polled:** `position + elapsed_since_read`
  when playing, clamped to duration. Track equality treats positions within
  1.5 s as equal — otherwise the widget repaints every second for nothing.
- **Cover art** streams in chunks (some players never report a size), capped
  at 20 MB, decoded at 400 px.
- **Quiet players** (browsers holding idle tabs) are followed only when nothing
  louder plays — a configurable app list.

#### Virtual desktops — registry truth + shortcut synthesis

Windows writes the desktop list for all comers at
`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops`:
`VirtualDesktopIDs` (REG_BINARY, concatenated 16-byte GUIDs in order) and the
current one in `CurrentVirtualDesktop` when present; names live parallel under
`Desktops\{guid}\Name`. Changes are watchable with `RegNotifyChangeKeyValue`
on a worker thread — no undocumented COM interfaces (`IVirtualDesktopManager`
is deliberately avoided). **Switching** has no public API at all: smooth
synthesizes the shortcuts (`Win+Ctrl+Left/Right`, `Win+Ctrl+D` new,
`Win+Ctrl+F4` close) through `SendInput`. Reading is truth; writing is the
same keystrokes the user would press.

#### Taskbar badges — the notification database already knows

Store apps never talk to the taskbar about their badges: Windows keeps badge
updates as notification records in the same `wpndatabase.db` SQLite database
the notification center reads. Query: `Notification` joined to
`NotificationHandler`, `WHERE n.Type='badge'` and not expired, ordered by
arrival — the last payload per app wins, including the empty one that clears
the number. Our earlier "badges: [no-api]" verdict was wrong — the data path
exists wherever the notification database does. Progress bars on taskbar
buttons remain genuinely API-less.

#### Mobile hotspot — documented, one-shot

`Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager`:
`CreateFromConnectionProfile(NetworkInformation.GetInternetConnectionProfile())`,
`TetheringOperationalState` (treat `InTransition` as on), `StartTetheringAsync`/
`StopTetheringAsync` returning a status enum. `None` means no shareable
connection — the tile hides rather than greys. Settings page:
`ms-settings:network-mobilehotspot`.

---

## 7. Architecture notes for the reimplementation

How smooth is shaped vs how CoreDesk is shaped — the adaptation must bridge this:

| | smooth | CoreDesk |
|---|---|---|
| Threading | dedicated worker thread per subsystem with a command enum + channel (`start(post, changed) -> Sender<Cmd>`); WinRT async `.join()`-blocked on the worker | mostly synchronous calls on the UI thread or short-lived probes |
| WinRT usage | heavy — `windows` crate async joined inline | light so far — wlanapi flat API + a few WinRT reads |
| Async discipline | never block UI: all WinRT joins on workers | the controls panel currently runs queries in its refresh tick |

**Design guidance for CoreDesk adoption:** keep the platform crate synchronous-API-shaped,
but run slow WinRT work on a dedicated thread inside the platform layer and expose
snapshot semantics — do NOT transplant smooth's command-loop architecture wholesale.
The controls panel consumes snapshots; it must never wait on WinRT.

Priorities when live verification resumes (platform layers all landed — what
remains is wiring them into pixels, which is exactly what needs the live session):

1. **The verified smoke pass over yesterday's gate-only batch** — start-menu pins,
   middle-click, chevron flyout, Win+X, power menu, accent-following paint
2. **Tile grid redesign** — third row collides with the slider at y 234 (tile row
   bottoms at 217 minimum); the bluetooth/airplane/hotspot tiles all wait on this
   single piece of visual work, and their platform layers are ready TODAY
3. **WiFi password input field** — the profile XML layer is done and unit-tested;
   what remains is text input in the networks page
4. **Night light live toggle** — wired blind; one click in the live session proves it

---

## 8. The complete remaining-work inventory

### Blind-safe NOW (no live verification needed)

- ~~Night light platform layer + unit tests~~ — **DONE** (`crates/platform/src/nightlight.rs`,
  wired to tile 5 of the controls panel, falls back to the settings page when the record is unreadable)
- ~~Bluetooth enumeration probe binary~~ — **DONE** (`crates/platform/src/bluetooth.rs` +
  `bluetooth_probe`; the probe established this machine has NO bluetooth hardware —
  the tile must hide or degrade on exactly this answer)
- ~~WiFi password profile XML construction~~ — **DONE** (`profile_xml` in wlan.rs, ten unit tests;
  what remains is the password input field in the networks page — visual, deferred)
- ~~Airplane mode platform layer~~ — **DONE** (`radios`/`airplane_on`/`set_airplane` in bluetooth.rs;
  probe-validated: the WiFi radio enumerates correctly)
- ~~Hotspot platform layer~~ — **DONE** (`crates/platform/src/hotspot.rs`; probe-validated:
  this machine HAS a shareable connection, hotspot reads off)
- ~~Audio output device picker~~ — **DONE** end-to-end (`crates/platform/src/audio_out.rs`
  + the chevron beside the panel's volume slider opens a device page; row click switches
  the machine's default). Live-verified in both directions: panel clicks changed the
  Windows default output as measured independently
- Virtual desktops read layer (registry enumeration, §6.8) — not started; no consumer
  exists in the near-term roadmap, the mechanism documentation stands ready

### Needs live verification first

- Everything in §2.2 — the gate-verified batch
- Bluetooth tile visual layout redesign (third row collides with the audio slider zone)
- Tray overflow grid flyout

### Blocked structurally

- Badges: readable from the notification database (section 6.8) — progress bars: still `[no-api]`
- Flash detection: fragile/undocumented
- Quick-settings triggered as Windows' own flyout: injection-free path unknown — moot, ours replaces it

### Large, later

- Multi-monitor bands
- Auto-hide
- M5 theme conversion GA (per-theme native specs for the catalog)
- Per-app volume mixer page, brightness tile, VPN tile, hotspot tile — all mechanisms documented in §6.5/§6.7
