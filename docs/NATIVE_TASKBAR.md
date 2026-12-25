# Native taskbar — replacing the shell band instead of restyling it

Status: **design, pre-code** (2026-12-26). Origin: the observation that
rustyfiles (MIT, `github.com/gelenmedya/rustyfiles`) hides Explorer's taskbar
outright and draws its own, instead of patching the XAML tree in place the way
our styler does. This document is the full plan for converting CoreDesk
themes to that model — written before the first line of code, including the
tray problem and the risks.

## 1. Why the question exists

The current taskbar styling is XAML property injection: `coredesk_tap.dll`
lives inside `explorer.exe` and rewrites properties on the live visual tree
(targets like `Taskbar.TaskListButtonPanel@CommonStates > Grid >
Border#BackgroundElement`). It works, and the theme catalog is built on it,
but the cost is structural:

- The targets are ** Microsoft's private layout**. A Windows update that
  rearranges the tree silently breaks rules or, worse, hangs the shell UI
  thread when the tree churns (the vertical-taskbar freeze is the documented
  example; the probe-window gate in `taskbar_styler.rs` exists because of
  that class of failure).
- Visual reach is limited to what the existing tree can express: no real
  layout changes, no free positioning, no shadows that escape the band, no
  animations beyond what XAML states already do.
- Every write is a cross-process edit inside a thread we do not own, with a
  death-watch and restore protocol to match.

The replacement model inverts the trade: we stop touching explorer.exe at
all, hide its taskbar window, and draw our own band. The visual tree becomes
ours — every pixel, every animation, every layout — and Windows updates can
no longer break a tree we do not depend on. The price is functional: the
band is not decoration, it is a shell component, and everything it *does*
has to be done by us now.

## 2. What the live probe established (2026-12-26, user's machine, build with PBZ active)

Experiment: `Shell_TrayWnd` hidden via `SWP_HIDEWINDOW` (async, the
rustyfiles mechanism) for ~50 s while Win / Win+A / Win+N / Win+S / Win+W
were pressed programmatically; screenshots and window rects captured.
Full artifacts in `.cache/tbprobe/out/`.

| Question | Answer (measured, not guessed) |
|---|---|
| Does Windows' **Start menu** still open? | **Yes** — correctly centered, visually normal, *fully PBZ-styled* (dark glass, red accents). It is hosted by `StartMenuExperienceHost.exe`, a separate process the hide never touches. |
| **Quick settings** (Win+A)? | **Yes** — bottom-right, fully styled (red Wi-Fi tile, red volume slider). Anchored to the screen's bottom-right exactly as if the taskbar were there. |
| **Notification center + calendar** (Win+N)? | **Yes** — fully styled. Position quirk: it opened anchored to the **top-right** instead of sliding up above the clock. Cosmetic, usable; needs one more look at anchoring behavior. |
| **Search** (Win+S)? | **Yes** — opens with the theme's background image and styling. |
| Widgets (Win+W)? | Inconclusive in the probe (the search panel kept focus). Not critical: themes hide or keep the button; a trigger exists either way. |
| Work area while hidden | **The hidden taskbar keeps its strip reserved** (measured identical `SPI_GETWORKAREA` before/during/after). Hiding alone leaves dead space — the replacement must either fill that strip (it will: it *is* the new band) or manage `SPI_SETWORKAREA` itself for bands of a different height. |
| Our taskbar resource widget | Stayed parked where the band was — it re-anchors trivially (it is ours; in the replacement it becomes a docked element *inside* the band). |
| Restore | Clean: `SWP_SHOWWINDOW` brings the stock taskbar back within a second, styling intact. The probe also ran a backstop guardian process; nothing stuck. |

**The decisive architectural fact** (already true in today's code):
Start-menu styling is injected into `StartMenuExperienceHost.exe` and
notification-center styling into `ShellExperienceHost.exe`/`ShellHost.exe` —
**separate processes that have nothing to do with `Shell_TrayWnd`**. They
keep working, and keep their theme styling, with the taskbar gone. The
replacement scope therefore collapses to exactly one component: the band
itself. Nothing else has to be rebuilt.

## 3. Architecture: the hybrid replacement

```
        ┌───────────────────────── explorer.exe ─────────────────────────┐
        │  Shell_TrayWnd  →  HIDDEN (SWP_HIDEWINDOW, guarded)            │
        │  keeps running: appbar service, tray service, TaskbarCreated   │
        └────────────────────────────────────────────────────────────────┘
        ┌──────────── separate processes, untouched, still themed ───────┐
        │  StartMenuExperienceHost  ShellExperienceHost  ShellHost       │
        │  (Start, quick settings, notification center, search)          │
        └────────────────────────────────────────────────────────────────┘
        ┌──────────────────────── coredesk.exe ──────────────────────────┐
        │  Native band window (DirectComposition, existing Panel stack)  │
        │   ├ start button (theme image) → opens Windows Start           │
        │   ├ task buttons (enum/watch/activate, our renderer)           │
        │   ├ tray strip (fed by the MITM tray host)                     │
        │   ├ clock / media / resource widget (already ours)             │
        │   └ search / widgets buttons → open Windows' own panels        │
        │  Tray MITM host window (class Shell_TrayWnd, forwards all)     │
        │  Guard: taskbar-hide state + watchdog restore                  │
        └────────────────────────────────────────────────────────────────┘
```

The design rule rustyfiles validates and we adopt: **Explorer keeps
running.** It still owns the appbar service, the real tray service, jump
lists storage, `ITaskbarList` bookkeeping. We hide its pixels, not its
brain. Every hard problem that can be forwarded to it, is.

### 3.1 Hiding, and never stranding the user

Adopted mechanism-for-mechanism from rustyfiles' proven design
(`docs/design/taskbar-hide.md` in their repo, cross-checked live in the
probe):

- Hide `Shell_TrayWnd` + every `Shell_SecondaryTrayWnd` with
  `SetWindowPos(SWP_HIDEWINDOW | SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE |
  SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER)`. Async because a synchronous
  cross-process call can hang exactly when Explorer is hung — the moment
  you most need a restore.
- **Record before hide**: a state file with handle, class, owner pid **and
  process start time** (pid-reuse defense) written *before* the first
  window is hidden. Corrupt/unreadable record later → sweep-restore every
  hidden Explorer taskbar (fail toward visible).
- **Watchdog**: we already ship `coredesk-watchdog.exe` — extend its role:
  it blocks on the app process handle (zero polling) and restores the
  recorded windows if the app dies. rustyfiles measured 110 ms restore after
  a kill; same expectation here.
- Panic hook in the app restores before unwind. Restart-resilience:
  `TaskbarCreated` broadcast → re-find and re-hide (handles forgotten, never
  re-shown — reuse-protected).
- Preconditions copied wholesale: bottom-edge taskbars only, no hide while a
  vertical taskbar exists (matches today's styler suppression), refuse when
  another appbar owns the edge, confirm hide via `IsWindowVisible` polling
  with bounded retries.
- First-run UX: the feature is opt-in per theme conversion ("native band"
  toggle), off by default until milestones M1–M3 are complete.

### 3.2 The band window

Built on infrastructure that already exists and is battle-tested in the
fences and the taskbar resource widget:

- `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, topmost, per-monitor
  (mirrors the widget and cover-window precedent), DPI-aware per monitor.
- Rendering: `coredesk_render::Panel` (DirectComposition sprite + D2D
  surface) — the same stack as the resource widget, plus `RenderStack` for
  layered elements. Backdrop: the acrylic/blur path already used for fence
  glass (`backdrop.rs`, `gpu_glass.rs`) — the theme materials are literally
  tint+blur definitions, so the material system is a port, not an invention.
- Hit-testing: theme layouts with transparent margins use `SetWindowRgn`
  (rustyfiles' hit.rs validates this over HTTRANSPARENT).
- Z-order/fullscreen: auto-hide behavior option; raise-on-flash; hide under
  fullscreen apps is a per-theme choice (many themes want the band always
  visible — stock behavior).
- Height/layout come from the **theme**, not from Windows: centered dock,
  full-width bar, floating pill — the conversion layer's layout section
  decides. This is the visual freedom the XAML model could never give.

### 3.3 The theme conversion layer (the heart of this document)

A `.cde` taskbar style today is `targetStyles`: XAML-target → property
patches. None of the targets exist in the native world. What survives
translation is the theme's **visual language**, and the analysis of the
Phantom Blade Zero style shows the language is already semantic:

```
styleConstants (PBZ):
  Frosted  = blur 20, tint #0A0C10 @ 78%      <- materials: direct port to our glass pipeline
  Acrylic  = blur 30, tint #0A0C10 @ 85%
  AccentColor   = acrylic #C1272D @ 90%       <- red accent: a color, ours to paint anywhere
  ActiveColor   = acrylic #8C1B20             <- pressed/active state color
  BorderBrush   = vertical gradient #66C1272D -> #33505055
  BorderThickness, R1 = 6                     <- geometry vocabulary
```

Conversion design, three layers:

1. **Constant extraction** — parse `styleConstants` into a material/color/
   metric table: `WindhawkBlur`/`AcrylicBrush` → our glass parameters
   (blur radius, tint, opacity, luminosity); solid/gradient brushes → D2D
   brushes verbatim; thicknesses/radii → floats. This layer is mechanical
   and total.

2. **Semantic role mapping** — classify each `targetStyles` rule by the
   shell element it targets (a curated pattern table: `TaskListButtonPanel`
   → task-button, `SearchUx.*` → search-button, `SystemTray.*` → tray,
   `TaskbarFrame`/`TaskbarBackground` → frame, `MenuFlyout*` → flyout
   chrome, snap layouts → out of scope) and harvest the *state-colored*
   properties (`Background@ActiveNormal`, `@InactivePointerOver`, …) into
   per-role visual descriptors. Unknown targets are skipped and logged —
   the mapping table grows with the catalog, but partial conversion degrades
   gracefully instead of failing.

3. **Native layout intent** — the XAML model had no way to say what the
   theme *means* structurally, so the converter derives layout hints:
   `Visibility=Collapsed` on the search box → omit the search button;
   width/height/padding patterns → button sizing; the presence of a start
   image resource (`pbz-start-button.png`/`icone-windows-rouge.png`) →
   custom start glyph. A small hand-authored per-theme override file may
   supplement (dock vs bar, floating margins) where inference is ambiguous —
   the catalog is ours, so curating the top themes is realistic.

Output: a `NativeBandSpec` (serde) — frame material, button geometry and
state colors, tray strip parameters, clock font/colors, start-button image
+ sizing, layout mode, flyout chrome hints. The renderer consumes only the
spec; the XAML knowledge ends at the converter.

**Honest fidelity expectation**: role-level, not pixel-level. PBZ-native
will read instantly as PBZ — frosted dark glass, red accents, pill buttons,
red start glyph — but it will not be a screenshot match of the XAML version,
and some things become *better* (real shadows, correct animations, no
flicker on explorer restart). Themes whose artistry lives in materials and
colors (PBZ, macOS Tahoe, Liquid Glass) convert beautifully; themes whose
artistry is XAML-tree surgery (rearranging Microsoft's own elements in
place) convert worst. That spectrum should be documented per theme.

### 3.4 Task buttons

The largest functional piece — a well-understood one:

- Enumeration: `EnumWindows` with Explorer's own rules (visible top-level,
  `WS_EX_APPWINDOW` / toolwindow exclusion, `DWMWA_CLOAKED` filtering,
  empty-title heuristics, `ITaskList_Deleted` property for
  `ITaskbarList::DeleteTab`). Grouping key: `AppUserModelID` via
  `SHGetPropertyStoreForWindow`, else exe path — matching Explorer.
- Watching: `SetWinEventHook` (out-of-context) for create/destroy/show/hide/
  cloak/namechange/foreground/minimize events, coalesced — exactly the
  pattern rustyfiles uses, no polling.
- Behavior: click raise/front-minimize, middle-click new instance,
  right-click menu. Drag-reorder within the strip.
- Icons: the same shell-icon pipeline the fences already use.
- **Previews**: `DwmRegisterThumbnail` live thumbnails on hover — real
  DWM content, documented API. This is the piece rustyfiles proves works
  outside Explorer.
- **Flash/attention**: `RegisterShellHookWindow` + `HSHELL_FLASH` tracking.
- **Progress / overlay icons** (`ITaskbarList3/4`): the one true loss of the
  first version. Apps send these to the *taskband* window inside Explorer.
  rustyfiles intercepts them by publishing a `TaskbandHWND` window property
  on their tray-host window — a proven trick we adopt in M4 (forward what we
  don't draw, draw overlay badges, progress bars in M4+).
- Jump lists: real data is readable (`IApplicationDocumentLists` +
  `*.automaticDestinations-ms` parsing — rustyfiles implements it, MIT).
  M3 feature; v1 right-click menu is launch/pin/close.

### 3.5 The tray — the hardest piece, honestly scoped

Without the tray the band is a toy: volume, network, security, and every
app's icon live there. rustyfiles' answer is validated and detailed enough
to re-implement without reverse engineering:

- A window of class **`Shell_TrayWnd`** created first in FindWindow order,
  receiving `Shell_NotifyIcon`'s `WM_COPYDATA` (dwData=1, signature
  `0x34753423`, `NOTIFYICONDATAW` at offset 8).
- **Full forwarding MITM**: every message is re-sent to Explorer's real tray
  first (`SendMessageTimeout`, 4 s, abort-if-hung), Explorer's answer is
  returned to the sender, and our model updates only after forwarding.
  Explorer stays the real tray service — we mirror it.
- `TaskbarCreated` broadcast on start/stop makes well-behaved apps re-add
  their icons to us (this is the standard mechanism every replacement shell
  uses).
- The click engine: version-aware callback packing (v0/v3/v4),
  `AllowSetForegroundWindow`, dead-owner detection.
- Hidden-icons overflow panel, drag ordering, persisted by stable identity
  (GUID or exe-path+id).

Known gaps, inherited honestly (rustyfiles' own measurements): icons of
programs that never re-add and never fully modify can be missing until the
app restarts or changes state (Safely Remove Hardware, Windows Security are
the documented examples); elevated senders are blocked by UIPI unless we add
`ChangeWindowMessageFilterEx`; balloon tips are legacy-rare but unsupported
initially. Mitigations: adoption heuristics for modify-unknown-as-add,
documented per-app restart remedy. Windows' *system* indicators (volume/
network/power) are not tray icons on Win11 — they are drawn by Explorer
itself — so the band needs its own status cluster regardless: volume
(WASAPI — we already have `wasapi.rs`), network, battery, and the clock,
each opening the matching Windows flyout/settings page.

### 3.6 Flyout triggers (cheap, because nothing is rebuilt)

| Band element | Action |
|---|---|
| Start button | open Windows Start (send the Win key sequence — probe-verified it opens correctly; also investigate the direct undocumented trigger as a cleaner path) |
| Search button | Win+S sequence |
| Widgets button | Win+W sequence |
| Clock click | Win+N (notification center + calendar) |
| Status cluster | Win+A for quick settings; individual tiles jump to `ms-settings:` pages |
| Show-desktop strip | Win+D semantics via `IShellDispatch4.ToggleDesktop` or the key sequence |

All are key-sequence injections or documented shell calls — no hooking, no
fragility. The band never intercepts the keyboard globally in v1 (the Win
key itself still belongs to Windows; our start button is a mouse surface).

### 3.7 Interaction with existing CoreDesk pieces

- **Resource widget**: becomes a docked element inside the band (its
  park-over-taskbar logic retires in native mode).
- **Clock widget**: unchanged — it is a desktop widget, not a band element.
- **rustyfiles coexistence**: if rustyfiles' dock/cover is active, native
  mode is mutually exclusive — extend the existing yield negotiation
  (`RUSTYFILES_COMPATIBILITY.md`) with a hard refusal, never two bands.
- **XAML styler**: taskbar styling disarms in native mode (nothing to style);
  start/notification/explorer styling continue unchanged — the probe proved
  they are independent.
- **Fences/wallpaper/widgets**: untouched.

## 4. What is gained, what is lost — the honest table

| | XAML injection (today) | Native band (this plan) |
|---|---|---|
| Windows-update fragility | high — private tree targets | none — we own every pixel |
| Visual freedom | property patches on MS layout | total — layout, animation, shadow, position |
| Task buttons, pinning, grouping | free (Windows does it) | reimplemented (well-understood) |
| Tray icons | free | MITM mirror — good, with documented gaps |
| Progress bars / overlay badges | free | lost in v1; badges M4, progress M4+ |
| Jump lists | free | v1 basic menu; full data M3 |
| Aero-peek / hover thumbnails | free | DWM thumbnails M2 — same API Explorer uses |
| Snap-layout hover on maximize | free | not replicated in v1 (button hover flyout is Explorer's own window behavior, unaffected) |
| Start/QS/NC/search/widgets | themed, working | unchanged — still Windows', still themed |
| CPU cost | XAML tree churn inside explorer | our render loop, idle-redraw-only (fences prove near-zero) |
| Crash blast radius | inside explorer.exe (deathwatch restores) | outside the shell entirely — a crash is a missing band + auto-restore of stock |

## 5. Milestones (each independently verifiable, each shippable behind the flag)

- **M0 — probes** — done: hide/restore verified; flyouts verified working
  and themed; work-area behavior measured. Remaining micro-probes: tray-MITM
  capture smoke test, `TaskbandHWND` badge capture, notification-center
  anchor quirk.
- **M1 — skeleton band**: guarded hide + restore integrated into
  coredesk-watchdog; band window renders frame material + start button +
  clock; start/search/widgets buttons trigger Windows' panels. No task
  buttons, no tray — experiment build only.
- **M2 — task buttons**: enumeration+watch+grouping, click behaviors, icons,
  hover thumbnails, flash dots. The band is now usable as a taskbar.
- **M3 — tray MITM**: forwarding host, strip + overflow, click engine,
  status cluster (volume/network/clock). The band is now a *complete*
  taskbar for daily use.
- **M4 — parity items**: jump lists real data, overlay badges, progress
  rings, drag-reorder, multi-monitor bands, auto-hide.
- **M5 — theme conversion GA**: converter + `NativeBandSpec` for PBZ first,
  then the catalog; per-theme fidelity notes; settings UI (per-theme native
  toggle); the XAML taskbar styler enters legacy mode for themes without a
  conversion.

Sequencing note: M1+M2 are pure us (existing render + documented APIs). M3
is the risk item and gates any real-world use. M4 is polish. The theme
converter can be developed against M1 in parallel — it is data
transformation, not shell engineering.

## 6. Risk register (mechanism → mitigation, rustyfiles-validated unless noted)

| Risk | Mitigation |
|---|---|
| App dies with stock taskbar hidden | watchdog blocks on process handle; state file written before hiding; restore measured ~110 ms in their implementation |
| Pid/handle reuse restores a foreign window | class + pid + process-start-time + `explorer.exe`-in-Windows-dir revalidated at call time |
| Explorer restarts while hidden | `TaskbarCreated` → re-find, re-hide; never re-show old handles |
| Hung Explorer drops queued restore | async positioning only; confirm by polling `IsWindowVisible`; bounded retries; sweep on corruption |
| Both app and watchdog die | stale-record detection at next start; manual rescue path (restart Explorer) documented in UI |
| Tray icons missing for non-re-adding apps | adoption-on-modify heuristic; per-app restart remedy; honest docs |
| UIPI blocks elevated tray senders | `ChangeWindowMessageFilterEx` for the copydata message (evaluate; rustyfiles flags it open) |
| Another shell tool (rustyfiles dock, Windhawk mods) conflicts | extend yield negotiation; hard mutual exclusion, never two bands |
| Windows changes tray wire format | format is 20+ years stable (XP→Win11 unchanged in practice); parser isolated, fuzz-tested, forwarding means a parse failure never corrupts Explorer's tray |
| Performance regression vs stock | idle-redraw-only rendering (fences precedent: ~0 CPU at rest); measure before GA; the M5 gate includes a 24 h self-profile |
| Notification-center top-anchor quirk | cosmetic; investigate anchor hints in M1; worst case it is a known cosmetic difference |

## 7. Open questions for the M0 probe batch (before M1 code)

1. Tray MITM smoke: does our own `Shell_TrayWnd` window on *this* build
   receive a real app's `Shell_NotifyIcon`? (rustyfiles says yes on 26H2;
   verify on the user's build — one evening probe.)
2. Does `TaskbandHWND` redirection capture `SetOverlayIcon` on this build?
3. Notification center anchor: why top-right? Does `ABM` state or the hidden
   taskbar's rect drive it; can a placement hint restore bottom anchoring?
4. Start-menu opening path: key injection vs direct trigger — measure
   latency/reliability of both.
5. Widgets Win+W behavior with hidden taskbar (probe was inconclusive).

## 8. Explicitly out of scope

- Replacing Explorer as the system shell (Winlogon Shell). rustyfiles'
  shell-mode gaps (dead Win+R, file-op restrictions, startup-program
  reimplementation) are exactly the cost we avoid by the hybrid model.
- Replacing the start menu, quick settings, notification center, or search.
  They work, they are themed, they are not the problem.
- Win32/legacy taskbar layouts (vertical bands) in v1 — bottom edge only,
  matching today's styler suppression.
