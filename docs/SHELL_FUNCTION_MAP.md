# Shell Function Map — Windows shell surfaces vs. the CoreDesk engine

Status: **reference, pre-implementation** (2026-12-31). Research basis: Windows 11
23H2/24H2 (builds 22631/26100), Microsoft Learn documentation, and the reverse-
engineering references cited inline. This document is the implementation contract
for the 2.0 shell replacement: every interactive element of the Windows shell,
the mechanism Windows itself uses to implement it, and how the CoreDesk engine
implements the equivalent. Accuracy was prioritized over speed — anything we
could not pin to a documented or credibly reverse-engineered mechanism is marked
honestly and carries a fallback plan.

Related documents:

- `NATIVE_TASKBAR.md` — design of the replacement band, live-probe results,
  hardening rules.
- `NATIVE_TASKBAR_HANDOFF.md` — what is already built (M0–M2 done, tray MITM
  ~85%), including the working `IImmersiveLauncher10RS` Start activation.
- `STYLER_ENGINE_AUDIT.md` — who owns which shell surface today
  (`explorer.exe`, `ShellHost.exe`, experience hosts).

---

## 0. How to read this document

Every mechanism carries one confidence tag:

| Tag | Meaning |
| --- | --- |
| **[doc]** | Documented Microsoft API (Microsoft Learn). Stable contract. |
| **[doc-restricted]** | Documented but gated: package identity, capability declaration, elevation, foreground requirement, or mandatory user-consent UI. The exact gate is named in the row. |
| **[undoc-stable]** | Undocumented but reverse-engineered and stable for years across many builds, with production usage in well-known open-source software. Reliable in practice; still verify per build. |
| **[undoc-fragile]** | Undocumented with known per-build drift (vtable shifts, binary formats, behavior changes). Requires per-(build, UBR) verification, runtime negotiation, and a graceful degradation path. |
| **[no-api]** | No known programmatic path at any trust level. The fallback plan is part of the contract. |

Column semantics:

- **Standard behavior** — what the element does for the user in stock Windows 11.
- **Windows mechanism** — what Windows itself uses: the API/COM/WinRT/URI/store
  the shell or Settings app actually calls, documented or not.
- **Engine implementation** — what CoreDesk 2.0 does. Where several paths exist
  the chosen primary is first, alternatives after. "Own" means we implement the
  behavior ourselves with no dependency on the shell (the end-state goal for
  everything visual).

Three cross-cutting rules apply to every row:

1. **x64/ARM64 only.** `Windows.Devices.Radios` enumeration returns an empty
   list from an x86 process on an x64 system, and the Magnification API does not
   work under WOW64. The shell engine never ships as a 32-bit process.
2. **Sparse package identity is the blanket unlock.** Several WinRT APIs fail
   with `E_ILLEGAL_METHOD_CALL`/`APPMODEL_ERROR_NO_PACKAGE` in unpackaged
   processes. A sparse MSIX package (external-location packaging,
   `RuntimeBehavior=win32App`, `TrustLevel=mediumIL`) grants identity without
   changing the app model. Rows that need it say so; packaging is a one-time
   installer investment.
3. **Undocumented COM is negotiated, never assumed.** IIDs are obtained through
   `IServiceProvider::QueryService`, vtable slot maps are keyed by
   (build, UBR), and every binding is smoke-tested once per session before use —
   the same live-verify discipline the repo already applies to `taskbar_styler`.

---

## 1. Who owns each surface today (what we are replacing)

| Surface | Owning process | Notes |
| --- | --- | --- |
| Taskbar (`Shell_TrayWnd`) | `explorer.exe` | Hiding it does not break Start/QS/NC/Search (live-proven, `NATIVE_TASKBAR.md` §2), but its work-area reservation remains until the band is destroyed or the reservation is otherwise released. |
| Secondary taskbars (`Shell_SecondaryTrayWnd`) | `explorer.exe` | Per-monitor. |
| Quick Settings + Notification Center | `ShellHost.exe` (`ControlCenter.ControlCenterPage` XAML) | One surface, two flyouts. Lives on the immersive desktop — invisible to `EnumWindows`/UIA. |
| Start menu | `StartMenuExperienceHost.exe` | Activated through `IImmersiveLauncher`. |
| Search panel | `SearchHost.exe` | No documented invocation API. |
| Widgets board | `Widgets.exe` / `ms-widgets:` | — |
| Toast banners + notification store | `WpnUserService_*` (per-user service) + `ShellHost.exe` rendering | The store is what `UserNotificationListener` reads. |
| Virtual desktops / Task View | `explorer.exe` (+`twinui` internals) | — |

The 2.0 engine replaces the *rendering and interaction* of rows 1–4 with its own
Composition/Direct2D surfaces, and substitutes its own search UI for row 5's
panel. What stays external is the data plane underneath: the Windows Search
indexer service, the notification store (`WpnUserService`), the widgets board,
and the desktop window manager — we interoperate with those (read/control where
possible) rather than re-implement them.

---

## 2. Taskbar — element by element

### 2.1 Activation and navigation elements

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Start button (click) | Opens/closes Start menu | `IImmersiveLauncher10RS::ShowStartView(11, 0)` (11 = `ILSM_STARTBUTTON`) — **[undoc-stable]**, already implemented and live-verified in `crates/platform/src/shell_launcher.rs` | Engine draws its own Start menu (section 3); the launcher binding stays as the compatibility-mode trigger. |
| Start button (right-click) | Win+X power-user menu | Menu of `.lnk` shortcuts in `%LOCALAPPDATA%\Microsoft\Windows\WinX\Group{1..3}` — **[undoc-stable]** filesystem convention (not an API, but unchanged since Windows 8) | Own menu; enumerate the same folders so user customizations carry over, execute links via `ShellExecuteEx` **[doc]**. |
| Search button | Opens the search panel | No documented invocation API; `ms-search:` unreliable **[no-api]**. Internally `SearchHost.exe` + Windows Search indexer | Own search surface: query the documented indexer (`ISearchQueryHelper` + OLE DB provider `Search.CollatorDSO` — **[doc]**) plus `shell:AppsFolder` enumeration for apps. Optional compat: `SendInput` Win+S (foreground-limited, last resort). |
| Task View button | Opens/closes Task View | Launch `shell:::{3080F90E-D7AD-11D9-BD98-0000947B0257}` — **[undoc-stable]**; state detectable via foreground window class `MultitaskingViewFrame` | Same invocation initially; long-term own Task View using virtual-desktop APIs below. |
| Virtual desktop switching | Per-desktop windows, move/switch/create/remove | `IVirtualDesktopManager` — **[doc]** but limited to `IsWindowOnCurrentVirtualDesktop`/`GetWindowDesktopId`/`MoveWindowToDesktop`. Creation/switching/rename live in `IVirtualDesktopManagerInternal` + `IApplicationView` — **[undoc-fragile]**: vtable slots shift between builds (e.g. `CreateDesktop` moved to slot 11 on 26100.2605+; reference: MScholtes/VirtualDesktop) | Use documented subset where sufficient; internal interfaces behind a per-(build, UBR) vtable table negotiated via `QueryService`. Degrade to single-desktop if negotiation fails. |
| Widgets button | Opens widgets board | `ms-widgets:` / `ms-widgetboard` URI — **[undoc-stable]** | Optional tile launching the URI **[doc-restricted]** (URI launch itself is documented `ShellExecute`); engine may omit the button entirely (config). |
| Copilot button | Launched Copilot | Removed/absorbed into an app in 24H2 | Not implemented. |

### 2.2 Task buttons (running and pinned apps)

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Enumerating windows | One button per window (optionally grouped per app) | `EnumWindows` **[doc]** + `SetWinEventHook` (`EVENT_OBJECT_CREATE/DESTROY/SHOW/HIDE`, `EVENT_SYSTEM_FOREGROUND`) **[doc]** + `RegisterShellHookWindow` with the dynamically registered `SHELLHOOK` message (`HSHELL_WINDOWCREATED/WINDOWDESTROYED/WINDOWACTIVATED/REDRAW/FLASH/GETMINRECT`…) **[doc]** | Already the basis of the existing band (`crates/app/src/band.rs`); carry forward. |
| Click to focus/activate | Foregrounds the window, or minimizes if already foreground (single-window apps) | `SetForegroundWindow` **[doc-restricted]** (foreground-lock rules), `SwitchToThisWindow` **[undoc-stable]**; repo already uses a `switch_to` path | Existing implementation carries forward. |
| Middle-click | New instance of the app | Shell resolves the app identity and launches it | Resolve `AppUserModelID` **[doc]** and activate via `IApplicationActivationManager::ActivateApplication` **[doc]** for packaged apps, `ShellExecuteEx` on the pinned `.lnk`/exe otherwise. |
| Live thumbnail preview | Hover shows live miniature of the window | `DwmRegisterThumbnail`/`DwmUpdateThumbnailProperties`/`DwmQueryThumbnailSourceSize`/`DwmUnregisterThumbnail` — **[doc]** (same API Explorer uses; destination window must be owned by the calling process — satisfied, the band is ours) | Direct implementation in the Composition layer. |
| Thumbnail close button / hover peek | Close window from preview; peek window on hover | `WM_CLOSE`/`SC_CLOSE` **[doc]**; peek via DWM thumbnails **[doc]** | Own. |
| Jump list (right-click) | Pinned/Recent/Frequent items + tasks | Reading: `IApplicationDocumentLists::GetList(ADLT_RECENT/ADLT_FREQUENT)` + `SetAppID` — **[doc]**. **Pinned items are not retrievable programmatically at all** (user-exclusive) **[no-api]**. Custom destinations binary files undocumented | Own jump-list menu: merged view = engine-side pinned store + documented Recent/Frequent + app tasks where resolvable. Migration note: users re-pin once. |
| Progress bar / overlay icon on task buttons | App-reported progress and badges | `ITaskbarList3::SetProgressState/SetProgressValue/SetOverlayIcon` — **[doc]** but per-window from the owning app; observing *other* apps' progress requires intercepting their calls to the real taskband (`TaskbandHWND` redirection — open research item in `NATIVE_TASKBAR.md`) **[undoc-fragile]** | Phase 1: no progress display (honest gap). Phase 2: taskband proxy experiment; do not block the milestone on it. `HSHELL_FLASH` **[doc]** covers attention flashing, which *is* observable. |
| Flashing attention button | Button pulses when app requests attention | `HSHELL_FLASH` shell-hook message — **[doc]** | Own animation driven by the hook. |
| UWP badges on task buttons | Numeric badges | `IShellUiHelper`/badge broker internal **[no-api]** for reading others' badges | Not implemented phase 1; notification count can be approximated from `UserNotificationListener` per-app counts. |
| Drag file onto task button | Hover raises the window, drop targets it | Shell-internal drag routing; `IDropTarget` activation on hover is app-side **[doc]** for our own windows | Own implementation: on hover activate via existing focus path, then forward the drop. |
| Button grouping/ordering/drag-reorder | Configurable grouping; drag to reorder | Shell-internal | Own — full freedom, this is a 2.0 feature opportunity. |
| Window context menu (shift-right-click) | Restore/Move/Size/Minimize/Maximize/Close | `GetSystemMenu`/`TrackPopupMenuEx` with `TPM_SYSTEM_MENU` — **[doc-restricted]** (semi-documented pattern) | Own menu invoking `PostMessage(WM_SYSCOMMAND, SC_*)` **[doc]**. |

### 2.3 Pinned apps area

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Reading existing pinned items + order | User's pins persist across sessions | `.lnk` files in `%APPDATA%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar` (filesystem convention, **[undoc-stable]**) + order/bitmask in registry `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband` `Favorites` binary **[undoc-fragile]** | Migration import: enumerate the `.lnk` folder (filenames only, order best-effort from registry or alphabetical). Thereafter the engine owns its own pin store. |
| Pinning our own app | Pin icon appears | `TaskbarManager.RequestPinCurrentAppAsync` + `ITaskbarManagerDesktopAppSupportStatics` marker — **[doc-restricted]**: requires package identity, foreground app, and shows a user-consent dialog | Used once at install/first-run to pin *the engine itself* (compat scenarios). |
| Pinning arbitrary apps programmatically | — | Explicitly blocked by Microsoft since Windows 10 1803; pin verbs removed **[no-api]** | Not applicable — the engine's own band has its own pin/unpin verbs, no OS involvement. |

### 2.4 Notification area (system tray)

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Hosting third-party tray icons | Apps register icons; shell renders, forwards clicks, shows tooltips | `Shell_NotifyIcon`/`NOTIFYICONDATA` **[doc]** from the app's side; the wire protocol between app and tray (`WM_COPYDATA`, `dwData=1`, `NIM_*`) is **[undoc-stable]** (geoffchappell.com) | Tray MITM already built (~85%): `crates/platform/src/trayhost.rs` + `crates/platform/src/tray_wire/` — intercept, host, render in our band. This is the single hardest piece of the whole replacement; keep the M3 hardening rules. |
| Left/right-click on tray icon | Activation / context menu forwarded | Forwarded `NIN_BALLOON*`/`WM_CONTEXTMENU`/`WM_LBUTTON*` messages over the same undocumented wire | Already handled in trayhost. |
| Hidden-icons overflow | Chevron flyout with overflow icons | Shell-internal | Own overflow panel. `Shell_NotifyIconGetRect` **[doc]** is available for hit-testing the real tray during transition/migration. |
| Balloon notifications from tray icons | Balloon tips | `NIF_INFO` balloons — in Windows 11 they are converted to toasts by the shell | Rendered as toasts in our notification surface (icon payloads arrive over the wire protocol). |

### 2.5 System status area, clock, and edge zones

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Network/volume/battery combo icon (click) | Opens Quick Settings | `ControlCenter` experience in `ShellHost.exe`; no documented trigger. URI `ms-actioncenter:controlcenter/true` — **[undoc-stable]** | Engine draws its own QS (section 5). Icon states: network via `INetworkListManager` **[doc]**, volume via `IAudioEndpointVolume` **[doc]** (already in `crates/platform/src/wasapi.rs`, live-verified), battery via `GetSystemPowerStatus` + power-setting notifications **[doc]**. |
| Right-click on the combo | Per-icon settings shortcuts | Shell-internal | Own menu → `ms-settings:` pages **[doc]**. |
| Input indicator (ENG/ARA…) | Shows input language; click opens language picker; switching layouts | TSF: `ITfInputProcessorProfileMgr::EnumProfiles/GetActiveProfile` + `ActivateProfile` with `TF_IPPMF_FORSESSION` — **[doc]** (msctf.dll) | Own indicator + picker driven by TSF. Layout-added/removed changes via `ITfInputProcessorProfileMgr` advising or re-enumeration on activation. |
| Touch keyboard taskbar icon | Toggles touch keyboard | Undocumented COM `ITipInvocation::Toggle(HWND)` on `CLSID_UIHostNoLaunch` (`4CE576FA-83DC-4F88-951C-9D0782B4E376`, IID `37C994E7-432B-4834-A2F7-DCE1F13B834B`) — **[undoc-stable]**, the exact mechanism Explorer uses | Same COM call. `InputPane.TryShow` **[doc]** is not applicable (requires a foreground text control in *our* app; wrong tool for a shell). |
| Pen menu icon | Pen workspace menu | Shell-internal, pen hardware dependent **[no-api]** | Not implemented phase 1. |
| Clock/date (click) | Opens calendar + notification center flyout | `TrayClockFlyout` experience **[undoc-fragile]** internally; URI `ms-actioncenter:` opens NC **[undoc-stable]** | Own calendar flyout (section 4.3). Clock itself trivial. |
| Show-desktop corner strip | Click toggles desktop; hover peeks desktop | `IShellDispatch4.ToggleDesktop` — **[doc]**, "same effect as the Show Desktop button". Peek = `DwmRegisterThumbnail` of the desktop **[doc]** | `ToggleDesktop` for click; own peek implementation. |
| Taskbar context menu | Taskbar settings, cascade/stack/side-by-side, task manager | `IShellDispatch.CascadeWindows/TileHorizontally/TileVertically` — **[doc]**; task manager launch trivial | Own menu using the documented verbs. |
| Multi-monitor bands | Band per monitor, configurable | `SHAppBarMessage` (`ABM_NEW/REMOVE/QUERYPOS/SETPOS`) **[doc]** for screen-space reservation cooperation with the OS; per-monitor enumeration `EnumDisplayMonitors` **[doc]** | Own per-monitor bands; still register appbars so maximized windows respect us (critical: hiding the shell band does not release *its* reservation — see work-area note in `NATIVE_TASKBAR.md` §2, must be solved at destroy/coexistence time). |
| Auto-hide | Band slides away | Shell-internal | Own — trivially better with our renderer. |

---

## 3. Start menu

The engine draws its own Start menu; this table maps what each part must do and
how the data behind it is obtained.

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Open/close, keyboard/mouse/touch, light-dismiss | Start appears anchored above the button | `IImmersiveLauncher` internally **[undoc-stable]** — irrelevant once the menu is ours | Own surface; keep `shell_launcher.rs` binding for compat mode only. |
| Pinned apps grid | User-pinned tiles/folders, drag-reorder, paging | Store: `start2.bin` in StartMenuExperienceHost package `LocalState` — **[no-api]** opaque/encrypted binary, copyable but not editable | Own pin store (new canonical). Migration: import pins from the taskbar `.lnk` folder and (best-effort) recent apps; Start pins themselves cannot be imported — documented limitation, communicate in release notes. |
| Pin/unpin an app to Start | Verb in context menus | `StartScreenManager.RequestAddAppListEntryAsync` — **[doc-restricted]**: package identity + a user-consent dialog every time | Irrelevant for our own menu (own store); the verb exists for compat scenarios only. |
| All apps list | Alphabetical/grouped list of everything installed | `shell:AppsFolder` (`FOLDERID_AppsFolder` `{1e87508d-89c2-42f0-8a7e-645a0f50ca58}`) via `IShellItem`/`IEnumShellItems` + `IPropertyStore` for `AppUserModelID` — **[doc]** (PowerToys Workspaces uses exactly this); classic win32 apps additionally from Start Menu shortcuts folders (`FOLDERID_CommonStartMenu`/`FOLDERID_StartMenu`) **[doc]** | Same enumeration; icons via `IShellItemImageFactory`/`IExtractImage` **[doc]**. |
| Launching apps | Click launches | `IApplicationActivationManager::ActivateApplication` **[doc]** for packaged apps (AUMID); `ShellExecuteEx`/verbs on the `IShellItem` **[doc]** universal | Same. |
| Recommended section | Recently installed + recently used files/apps | Cloud-delivered, shell-internal **[no-api]** for reading Windows' list | Own approximation: `FOLDERID_Recent` shortcut folder **[doc]** + `IApplicationDocumentLists` frequent/recent **[doc]** + newly-installed detection (installer dates in uninstall registry / package inventory). Better than nothing; honestly labeled "Recent". |
| Search-in-Start | Typing filters apps/files/settings/web | Windows Search indexer + shell-internal ranking | Own: `ISearchQueryHelper`/`Search.CollatorDSO` OLE DB **[doc]** for files + AppsFolder filter for apps + `ms-settings:` deep-link table for settings. Web results out of scope. |
| User account button | Menu: account settings, lock, sign out, switch user | `ms-settings:yourinfo` **[doc]**; `LockWorkStation` **[doc]** (lock); `ExitWindowsEx(EWX_LOGOFF)` **[doc-restricted]** (sign out); fast user switching has no clean documented API — `WTSDisconnectSession` needs elevation/service context **[no-api]** for desktop apps | First three direct; "switch user" = lock (the logon screen itself offers switching) — same end state, honest simplification. |
| Power menu | Sleep / hibernate / shut down / restart | `SetSuspendState` **[doc-restricted]** (sleep/hibernate, needs `SE_SHUTDOWN_NAME`); `InitiateShutdown`/`ExitWindowsEx(EWX_SHUTDOWN/EWX_REBOOT)` **[doc-restricted]** (same privilege); hibernate availability via `CallNtPowerInformation`/`GetPwrCapabilities` **[doc]** | Direct; engine requests the privilege at startup. Power menu in its own menu — no Windows dependency. |
| Tile context menus | Pin/unpin, uninstall, run as admin, open file location, jump list entries | Verbs on `IShellItem` (`IContextMenu`) **[doc]**; uninstall = shell verb or `ms-settings:appsfeatures` | Same verb invocation — fully documented path. |
| Folders in pinned area | Grouped tiles | Same opaque `start2.bin` store **[no-api]** | Own grouping. |

---

## 4. Notification center, banners, and the calendar flyout

### 4.1 Reading and managing notifications

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Notification store access (list, per-app grouping) | NC lists notifications per app | `Windows.UI.Notifications.Management.UserNotificationListener` — **[doc-restricted]**: capability `userNotificationListener` + **package identity** (sparse package), and `RequestAccessAsync()` must be called from a UI thread; a later denial returns `Denied` immediately and can only be reversed in Windows Settings | Primary and only sane path. `GetNotificationsAsync` (current + the ones that only flash by) with `NotificationChanged` event for live updates. |
| Toast content (text, images, app identity) | Title/body/app icon rendered | `Notification.Visual.GetBinding(KnownNotificationBindings.ToastGeneric).GetTextElements()`, logo via `AppInfo.DisplayInfo.GetLogo` — **[doc]** | Own rendering in our NC + banner popups. |
| Live banner popups | Banner appears top-right, auto-dismisses to NC | Same listener's `NotificationChanged` (Added) — **[doc-restricted]** | Own banner surface; honor the app's own suppression/DND rules. |
| Dismiss one / clear all | X per notification, Clear all | `RemoveNotification`/`ClearNotificationsAsync` — **[doc-restricted]** | Direct. |
| Activating a notification (click → app/action) | App opens at the right content | Toast activation is COM/protocol-activation internal to the platform; the listener API exposes **no activation method** **[no-api]**. The launch string inside the toast XML is readable | Phase 1: activate the app via its AUMID (`IApplicationActivationManager`) — correct app, wrong deep-link in some cases. Phase 2 research: parse the toast XML `launch` string and perform protocol activation where the string is a URI; COM-activator-based toasts stay best-effort. Mark honestly. |
| Inline actions (reply boxes, buttons) | Buttons inside the toast execute actions | Not exposed by the listener **[no-api]** | Not implemented phase 1 — buttons render as a plain activation. Honest gap, revisited per user feedback. |
| Do-not-disturb bell | Toggles DND | See QS row 5.2 Focus/DND — same mechanism | Same. |

### 4.2 Invoking the *Windows* notification center (compat mode)

| Path | Mechanism |
| --- | --- |
| Open NC | `ms-actioncenter:` — **[undoc-stable]**, explicitly blessed in a PowerToys commit as "the correct shell mechanism" (their Win+N `SendInput` was dropped because it needs foreground focus). |
| Open QS | `ms-actioncenter:controlcenter/true` (or `…/controlcenter/&`) — **[undoc-stable]**. |
| Direct Bluetooth/Volume flyouts | `ms-actioncenter:controlcenter/bluetooth`, `…/volume` — **[undoc-stable]** (tested in windhawk-mods#8223). |
| Internal COM experiences | `CLSID_ImmersiveShell` → `QueryService(CLSID_ShellExperienceManagerFactory)` → `GetExperienceManager(HSTRING)` → `ShowFlyout(rect)`/`HotKeyInvoked` per experience (ExplorerPatcher `ImmersiveFlyouts.c`). **Known broken on 24H2 (26100+)** for `ControlCenter` — `GetExperienceManager` returns null (EP issue #3989); **[undoc-fragile]**, do not depend on it. URIs are the primary compat path. |

### 4.3 Calendar flyout (clock click)

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Month calendar | Dates, today highlight | Trivially owned | Own. |
| Agenda / events | Upcoming events under the calendar | `Windows.ApplicationModel.Appointments`: `AppointmentManager.RequestStoreAsync` + `AppointmentStore.FindAppointmentsAsync` — **[doc-restricted]**: `appointmentsSystem` capability + package identity + user privacy consent for calendar | Own agenda using the documented store. Without consent/capability, render calendar-only. Note: the Microsoft Calendar app is deprecated in favor of New Outlook — appointment data only exists if the user actually has an appointments provider; degrade gracefully. |
| Focus session start from calendar | Clock-app focus timer | No public API **[no-api]** | Engine implements its own focus timer that also flips DND (mechanism in 5.2) — functionally equivalent, independent of the Clock app. |

---

## 5. Quick Settings — tile by tile

Layout notes for context: 24H2 made QS a scrollable, rearrange-only list (order
persisted in `HKCU\Control Panel\Quick Actions\Control Center` `UserLayoutPaginated`).
The engine's own ordering store replaces this — no need to read Microsoft's key.
Media playback controls appear above the tiles in stock Windows; ours too (row 5.10).

### 5.1 Wi-Fi  ← the user's benchmark tile

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle on/off | Radio enable/disable | `Windows.Devices.Radios` (`Radio.GetRadiosAsync`/`SetStateAsync`/`StateChanged`/`RequestAccessAsync`) — **[doc-restricted]**: capabilities `radios` (+`cellularDeviceControl` for some kinds); **critical pitfall: x86 process on x64 Windows enumerates zero radios — x64/ARM64 only**; a hardware radio key can override an accepted request — always confirm the final state via `StateChanged`; `RadioState.Disabled` is system-reserved | Same API. |
| Open networks flyout, scan, list SSIDs with signal/security | Live list of available networks | **Native WiFi API (`wlanapi.dll`) — [doc], no capabilities, no package identity needed**: `WlanOpenHandle` → `WlanEnumInterfaces` → `WlanScan` → `WlanGetAvailableNetworkList` (SSID, signal quality, auth/cipher) → `WlanGetNetworkBssList` for per-BSS detail; live events via `WlanRegisterNotification` (scan complete, connect/disconnect, signal change) | **This is the primary implementation** — full parity with the Windows flyout. WinRT `Windows.Devices.WiFi.WiFiAdapter` (`ScanAsync`/`ConnectAsync`/`AvailableNetworksChanged`) is the richer but restricted alternative: needs `wiFiControl` capability + package identity, and BSSID access additionally needs location consent. Keep as optional upgrade path. |
| Connect to a network (incl. password for new networks) | Click → connect, prompt for key | `WlanConnect` with a profile; new networks: build profile XML → `WlanSetProfile`/`WlanSaveTemporaryProfile` → `WlanConnect`; **[doc]**. Caveat: all-user profile writes need elevation (`ERROR_ACCESS_DENIED` otherwise) — use per-user/temporary profiles to stay non-elevated. Enterprise 802.1X profiles possible but complex | Own flyout UI + profile handling per above. MSM notifications drive connect-progress UI. Disconnect: `WlanDisconnect` **[doc]**. |
| Properties/forget | Per-network context | `WlanDeleteProfile` **[doc]**; open `ms-settings:network-wifi` **[doc]** for the rest | Same. |

### 5.2 Focus / Do not disturb

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Read current DND/profile state | Off / Priority only / Alarms only | WNF state `WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED` via `RtlQueryWnfStateData` **[undoc-stable]**; or CloudStore binary `…\CloudStore\Store\Cache\DefaultAccount\$$windows.data.notifications.quiethourssettings\Current` `Data` — the profile string (`Microsoft.QuietHoursProfile.{Unrestricted,PriorityOnly,AlarmsOnly}`) is embedded UTF-16 **[undoc-fragile]** | WNF query primary (also gives change notifications if we subscribe). |
| Toggle/set DND | QS tile or NC bell toggles | Undocumented COM `IQuietHoursSettings` (IID `6bff4732-81ec-4ffb-ae67-b6c1bc29631f`, QuietHours.dll, hosted by `WpnUserService`): `get/put_UserSelectedProfile` with the profile strings above — **[undoc-fragile]** but currently the only real API; used in production by YASB and reconstructed from PDB symbols in LoudToast (build 26200) | Primary: the COM interface, negotiated and live-verified per build. Fallback: write the CloudStore binary and restart `WpnUserService_*` — disruptive, last resort only. |
| Focus sessions (timed, Clock app) | Timer + auto-DND + taskbar flash suppression | No public API; implemented inside the Clock app **[no-api]** | Engine implements its own timer: start → set DND via the mechanism above + suppress our own flash/badge rendering; end → restore. Functionally equivalent. |

### 5.3 Bluetooth

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle radio | On/off | `Windows.Devices.Radios` — same as Wi-Fi **[doc-restricted]** | Same. |
| Paired-device list + connect/disconnect (the flyout) | Flyout lists paired devices; click connects/disconnects audio devices | Enumeration: Win32 `BluetoothFindFirstRadio`/`BluetoothFindFirstDevice` **[doc]** or WinRT `DeviceInformation` **[doc]**. **Connect/disconnect: no public API** — Windows' own Connect button drives per-endpoint KS property `KSPROPSETID_BtAudio` (Id 0 connect / Id 1 disconnect) through the Core Audio endpoint topology chain (`IMMDeviceEnumerator` → topology → connector) — **[undoc-stable]**, used in production by ToothTray/bluetooth-audio-switch/StarTooth. Documented partial alternative: `BluetoothSetServiceState` **[doc]** enable/disable service drivers (cruder; effectively reconnects classic devices) | Enumerate documented; connect/disconnect via the KS-property path with endpoint matching by Bluetooth MAC + friendly name; fallback `BluetoothSetServiceState`. |
| Pairing new devices | Flyout links to Settings; pairing itself | WinRT `DeviceInformationCustomPairing` with `DevicePairingKinds.ConfirmOnly` minimum (pairing fails without it) — **[doc]**, usable from desktop apps | Offer pairing UI in the flyout (nice-to-have phase 2); phase 1 links to `ms-settings:bluetooth` **[doc]**. |
| LE/GATT data paths | — | `BluetoothLEDevice`/GATT **[doc]**; RFCOMM for classic **[doc]** | Not needed for the tile itself. |

### 5.4 Airplane mode

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle all radios | One switch kills/restores radios | Undocumented COM `IRadioManager` (coclass `CLSID_RadioManagementAPI` = `581333F6-28DB-41BE-BC7A-FF201F12F3F6`, IID `DB3AFBFB-08E6-46C6-AA70-BF9A34C30AB7`, RMApi.dll/RMsvc service). Reverse-engineered vtable: `IsRMSupported`, `GetUIRadioInstances`, `GetSystemRadioState(out enabled, …, reason)`, `SetSystemRadioState(bool)`, `Refresh`, `OnHardwareSliderChange` — **[undoc-stable]** (multiple independent implementations, Windows 10→11) | Primary path. Fallback: iterate `Windows.Devices.Radios` and switch each off — visually similar but *not* the true airplane state (no airplane icon semantics, radios don't auto-restore) — label degradation. |

### 5.5 Night light

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle + temperature + schedule | Warmer colors on/off, strength slider, sunset-to-sunrise or hours schedule | **No public API.** State+settings live as Bond CompactBinary v1 blobs in CloudStore: `…\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.settings\…` and `…bluelightreductionstate\…` (`Data` REG_BINARY). Fully reverse-engineered with write-takes-effect-immediately behavior — **[undoc-fragile]**, but exceptionally well mapped: schema from zomfg/NightLightLibrary + Enyium/sem-reg-rs, and the Rust crate `win-nightlight-lib` (tested on 26100/26300) implements read/write of both values incl. temperature in kelvin and schedules | **Use `win-nightlight-lib` (Rust, MIT) or port its format writer into `crates/platform`.** Verify blob format on each new build class before writing; read-only degrade if the prologue/parse mismatches. |

### 5.6 Energy saver (battery saver) + power mode

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Read state | On/off (+ 24H2 energy-saver modes incl. on-AC) | `RegisterPowerSettingNotification(GUID_ENERGY_SAVER_STATUS)` / legacy `GUID_POWER_SAVING_STATUS` — **[doc]**; `GetSystemPowerStatus.SystemStatusFlag` — **[doc]**; effective mode via `PowerRegisterForEffectivePowerModeNotifications`/`EFFECTIVE_POWER_MODE` — **[doc]** | Direct. |
| Toggle energy saver | Tile switches it even on AC (24H2) | **No documented setter.** Two working paths: (a) WNF publish `RtlPublishWnfStateData(0x41C6013DA3BC3075, …, value 1=on/2=off, 4 bytes)` — **[undoc-fragile]**, in production use in g-helper; (b) documented-but-indirect hack: temporarily write the energy-saver threshold to 100% (on) / 0% (off) via `PowerWrite{AC,DC}ValueIndex` + `PowerSetActiveScheme`, then restore the user's threshold — works with documented APIs only, but races the user's policy and reverts on plan reload | Try (a) first with live verify + rollback; (b) as fallback. Either way, confirm the outcome through the documented notification before updating tile state. |
| Power mode slider (battery flyout) | Best power efficiency / Balanced / Best performance | **Documented since the 2025 powrprof additions** (Windows 11): `PowerSetUserConfiguredACPowerMode`/`PowerSetUserConfiguredDCPowerMode` + `PowerGetUserConfigured{AC,DC}PowerMode` with official GUIDs — `GUID_POWER_MODE_BEST_EFFICIENCY` `961cc777-2547-4f9d-8174-7d86181b8a7a`, `GUID_POWER_MODE_NONE` (zeros = balanced), `GUID_POWER_MODE_BEST_PERFORMANCE` `ded574b5-45a0-4f42-8737-46345c09c238` — **[doc]**. Effective-mode read-back: `PowerRegisterForEffectivePowerModeNotifications` **[doc]** (the user mode is a *vote* — system signals can override it, so always confirm through the effective channel). Legacy path on older builds: undocumented `powrprof!PowerSetActiveOverlayScheme` **[undoc-stable]**, no longer needed on 24H2+ | Direct on documented APIs — full parity. Note the vote-vs-effective semantics in the UI (show the effective mode as truth). |

### 5.7 Brightness slider

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Internal panel brightness | Slider dims/brightens laptop panel | WMI `root\wmi`: `WmiMonitorBrightness` (read current/levels) + `WmiMonitorBrightnessMethods.WmiSetBrightness` — **[doc]** (this is the interface `Monitor.sys` exposes for exactly this purpose); change events observable via WMI brightness event classes | Primary for internal panels. |
| External monitor brightness (DDC/CI) | — (stock Windows slider covers internal only) | Monitor Configuration API in `dxva2.dll`: `GetPhysicalMonitorsFromHMONITOR`/`GetMonitorBrightness`/`SetMonitorBrightness`/`GetMonitorCapabilities` — **[doc]** (caveat documented by Microsoft: MCCS support is monitor-dependent; check `MC_CAPS_BRIGHTNESS`) | Optional differentiating feature: per-external-monitor brightness — verify per monitor. |
| System-level override path | — | WinRT `Windows.Graphics.Display.BrightnessOverride` (`GetDefaultForSystem`/`SetBrightnessLevel`/`StartOverride`) — **[doc-restricted]** (override semantics aimed at video-reading apps, *not* the user's slider; can fight auto-brightness) | Not the primary path; keep for special modes only. |

### 5.8 Volume slider + output devices + mixer

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Master volume/mute | Slider + mute toggle | Core Audio `IAudioEndpointVolume` (master scalar, mute, `AudioEndpointVolumeCallback` change events) — **[doc]**, already implemented and live-verified in `crates/platform/src/wasapi.rs` | Done — carry forward. |
| Output/input device list + switching (the `>` flyout) | Pick default render/capture device | Enumeration: `IMMDeviceEnumerator::EnumAudioEndpoints` + `GetDefaultAudioEndpoint` — **[doc]**. **Writing the default: intentionally no documented API.** Undocumented COM `IPolicyConfig::SetDefaultEndpoint(deviceId, eRole)` — IID `F8679F50-850A-41CF-9C72-430F290290C8` on coclass `CPolicyConfigClient` `870AF99C-171D-4F9E-AF0D-E63DF40C2BC9`, vtable slot 11 with 10 opaque placeholders before it — **[undoc-stable]** (present since Vista, still in 25H2; canonical reference EarTrumpet, a Microsoft-store app) | Enumeration documented; switching via `IPolicyConfig` per role (console/default communications), with read-back verification through `GetDefaultAudioEndpoint`. |
| Per-app volume mixer | Per-app sliders | `IAudioSessionManager2::GetSessionEnumerator` → `IAudioSessionControl2` (per-process) → `ISimpleAudioVolume` — **[doc]** (the API EarTrumpet is built on) | Own mixer — a genuine upgrade over stock QS. |
| Per-app output routing | Move one app to another device | Undocumented WinRT `IAudioPolicyConfigFactory` in `audioses.dll`, IIDs vary per Windows version — **[undoc-fragile]** (EarTrumpet reverse engineering) | Phase 2+, behind per-build negotiation. |

### 5.9 Battery indicator + flyout

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Percentage/charging/state + time estimates | Icon + flyout details | `GetSystemPowerStatus` **[doc]** + `WM_POWERBROADCAST` (`PBT_APMPOWERSTATUSCHANGE`) **[doc]** + `CallNtPowerInformation(SystemBatteryState)` for richer detail **[doc]**; per-battery granularity via `SetupDi*`+`IOCTL_BATTERY_QUERY_STATUS` **[doc]** | Direct. Power-mode selection inside the flyout per 5.6. Link out to `ms-settings:powersleep` **[doc]**. |

### 5.10 Media controls (SMTC)

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Now-playing strip: title/artist/art, play/pause/next/prev, per-app sessions | Controls appear above tiles when media plays | `Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager` — **[doc]**: sessions enumeration, `MediaProperties` incl. thumbnail, playback status, timeline, transport controls (`TryPlayAsync` etc.), `SessionsChanged`/`CurrentSessionChanged` events. Works from desktop apps, no special capability | Direct — full parity, plus per-session volume cross-linking with 5.8 as a differentiator. |

### 5.11 Mobile hotspot

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle + client count + configure | Shares the internet connection over Wi-Fi | `Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager`: `CreateFromConnectionProfile`/`StartTetheringAsync`/`StopTetheringAsync`/`ClientCount`/`TetheringOperationalState`/`ConfigureAccessPointAsync` — **[doc-restricted]**: `wiFiControl` capability + package identity | Direct once sparse packaging lands; before that the tile falls back to `ms-settings:network-mobilehotspot` **[doc]**. |

### 5.12 Nearby sharing

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Tile state (Off / My devices / Everyone) | Receiving posture | Registry `HKCU\Software\Microsoft\Windows\CurrentVersion\CDP`: `NearShareChannelUserAuthzPolicy` (0/1/2) + `RomeSdkChannelUserAuthzPolicy`/`CdpSessionUserAuthzPolicy` — **[undoc-stable]** (matches what Settings itself writes; confirmed in system-component reverse engineering) | Read/write those values; verify whether the CDP service picks it up live or needs nudging (verify live; worst case the setting applies to the next share operation). |
| Sending files/links | Share UI with nearby targets | In-box sending lives in `cdprt.dll` (`ShareSenderBroker.ShareDataWithProgressAsync`) — **[no-api]** (active community reverse engineering, struct layouts brute-forced from WinRT IID hashing) | **Use the documented share sheet instead**: `IDataTransferManagerInterop` (desktop bridge for `Windows.ApplicationModel.DataTransfer.DataTransferManager`) — **[doc]** — which surfaces Nearby Sharing targets natively. The tile itself only controls posture. |

### 5.13 Cast / Project

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Cast (connect to wireless display/audio) | Lists Miracast receivers, connects | No public API to initiate system projection **[no-api]**; `Windows.Media.Miracast` is receiver-side only; `Windows.Media.Casting` is for casting app media, not desktop projection | Fallback tile → `ms-settings-connectabledevices:devicediscovery` **[undoc-stable]** URI, which opens the exact same connect pane. (Win+K injection only as last resort.) |
| Project (PC screen only / Duplicate / Extend / Second screen only) | Display topology flyout | `SetDisplayConfig(0,NULL,0,NULL, SDC_APPLY | SDC_TOPOLOGY_{INTERNAL,CLONE,EXTEND,EXTERNAL})` — **[doc]**; current topology via `QueryDisplayConfig`/`GetDisplayConfigBufferSizes` **[doc]** | Own flyout on documented APIs — full parity. |

### 5.14 Rotation lock

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle (convertible/tablet hardware only) | Locks auto-rotation | Read state: `GetAutoRotationState` (`AR_ENABLED`/`AR_DISABLED`/`AR_NOSENSOR`…) **[doc]**. Write: undocumented `user32` export ordinal `#2507` `SetAutoRotation(BOOL)` — **[undoc-stable]**; registry mirror `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\AutoRotation` (`Enable`, `SensorPresent`) | Tile only when a sensor is present (`GetAutoRotationState`/`SensorPresent`); toggle via the ordinal export with read-back verification; fallback `ms-settings:display`. |

### 5.15 Live captions

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Toggle live captions | On-device captions overlay | No public API **[no-api]**; user-facing invocation is Win+Ctrl+L or the LiveCaptions app; state lives in accessibility settings | Tile launches/injects: first choice `SendInput` Win+Ctrl+L when the shortcut is enabled; else spawn `LiveCaptions.exe` (undocumented process contract); link to `ms-settings:easeofaccess-closedcaptioning` **[doc]**. Honest degradation: tile may be "open the experience" rather than a clean toggle — verify live. |

### 5.16 Accessibility flyout (Magnifier, Color filters, Narrator, Mono audio, Live captions, Sticky keys)

| Sub-toggle | Windows mechanism | Engine implementation |
| --- | --- | --- |
| Magnifier | Launch/exit `magnify.exe` (process contract); runtime zoom control via the documented Magnification API (`MagInitialize`/`MagSetFullscreenTransform`…) — **[doc]** for control, note **no WOW64**; running state detectable in `HKCU\Software\Microsoft\ScreenMagnifier` `RunningState` **[undoc-stable]** | Process spawn for start/stop; Magnification API for in-session control. |
| Color filters | Registry `HKCU\Software\Microsoft\ColorFiltering` `Active` + filter type **[undoc-stable]** — but writing the registry alone does not apply; the apply trigger is `atbroker.exe` internal invocation **[undoc-fragile]**. Win+Ctrl+C hotkey (if user enabled it) is the stable end-user path | Write registry + trigger; verify visually/by re-read; fallback hotkey injection. Reading state is safe (Chromium ships exactly this registry watch). |
| Narrator | `narrator.exe` start / process exit; state via `HKCU\Software\Microsoft\Narrator\NoRoam` `RunningState` **[undoc-stable]** (Chromium uses this) or mutex `NarratorRunning` | Process management + state read. |
| Mono audio | Registry `HKCU\Software\Microsoft\Multimedia\Audio` `AccessibilityMonoMixState` — but applying requires restarting `audiosrv` (elevated, disruptive) **[undoc-fragile]** | Honest degradation: attempt write + service restart only with explicit user opt-in; otherwise link `ms-settings:easeofaccess-audio` **[doc]**. Re-evaluate — possibly implementable as a per-engine DSP for *our* sessions instead. |
| Sticky keys / Toggle keys / Filter keys | `SystemParametersInfo` `SPI_GET/SETSTICKYKEYS` (+`TOGGLEKEYS`/`FILTERKEYS` structs) — **[doc]** | Direct — fully documented. |
| High contrast themes | `SystemParametersInfo` `SPI_SETHIGHCONTRAST` — **[doc]** | Direct. |

### 5.17 VPN tile (24H2)

| Aspect | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| List/connect/disconnect VPNs | Per-profile toggle | RAS API: `RasEnumEntries`/`RasDial`/`RasHangUp`/`RasGetConnectStatus`/`RasEnumConnections` — **[doc]** (legacy but documented and functional); modern plugin-based VPNs surface through `Windows.Networking.Vpn` management classes **[doc-restricted]** where applicable | RAS primary; settings deep-link `ms-settings:network-vpn` **[doc]**. |

### 5.18 QS furniture (non-tile elements)

| Element | Windows mechanism | Engine implementation |
| --- | --- | --- |
| Edit/reorder tiles | 24H2: drag-reorder persisted to `UserLayoutPaginated` registry — shell-internal | Own store, drag-reorder — trivially owned. |
| Settings gear | Opens Settings home | `ms-settings:` **[doc]**. |
| Battery shortcut | Opens power page | `ms-settings:powersleep` **[doc]**. |
| Network status text/internet state | `INetworkListManager`/`GetNetworkConnectivityLevel` + `NetworkInformation.GetInternetConnectionProfile` + `NetworkStatusChanged` — **[doc]** | Direct. |
| Ethernet connect/disconnect | `INetConnection` (netcon) Connect/Disconnect — **[doc-restricted]** (legacy ICF-adjacent, effectively always-connected in practice) | Mostly display-only; use `INetConnection` where meaningful. |
| Cellular | `MobileBroadbandModem`/`Network` — **[doc-restricted]**: `cellularDeviceControl`/`cellularDeviceIdentity` are mobile-operator-privileged; `ConnectivityManager.AcquireConnectionAsync` is the consumer-grade alternative **[doc-restricted]** | Hardware-dependent; implement only if target users have WWAN. Low priority. |

---

## 6. Adjacent keyboard-shell experiences (Win+* layer)

| Element | Standard behavior | Windows mechanism | Engine implementation |
| --- | --- | --- | --- |
| Clipboard history (Win+V) | History panel, paste entries | `Windows.ApplicationModel.DataTransfer.Clipboard`: `GetHistoryItemsAsync`/`SetHistoryItemAsContent`/`ClearHistory`/`DeleteItemFromHistory`/`IsHistoryEnabled`/`HistoryChanged` — **[doc-restricted]**: **caller must be foreground** (fine: our panel is foreground when open); requires user opt-in to history in Settings | Own panel on the documented API — full parity. |
| Emoji/GIF/symbol panel (Win+.) | Picker panel | No public API to summon the OS panel **[no-api]** | Either own emoji picker (Unicode data is public) or `SendInput` injection; own picker preferred. |
| Voice typing (Win+H) | Dictation overlay | No public API **[no-api]** | `SendInput` fallback; not a milestone blocker. |
| Screen snipping (Win+Shift+S) | Snip overlay | `ms-screenclip:` protocol — **[doc]** (new structured protocol as of 2025; legacy variant deprecated) | Invoke documented URI. |
| Game bar (Win+G) | Xbox overlay | `ms-gamebar` URI — **[undoc-stable]** | Optional passthrough. |
| Lock screen | Win+L | `LockWorkStation` — **[doc]** | Direct. |
| Alt+Tab switcher | Window switching | Not a shell-surface element per se; replacing it requires a low-level keyboard hook (fragile) — out of scope for 2.0 milestones, revisit later | Own switcher optional/never; document as excluded. |

---

## 7. Cross-cutting implementation notes (the contract's fine print)

### 7.1 WinRT from a desktop engine

- Plain Win32 processes can call most WinRT APIs directly; the ones that check
  package identity fail with `E_ILLEGAL_METHOD_CALL`/`APPMODEL_ERROR_NO_PACKAGE`.
  Rows affected: `UserNotificationListener` (hard requirement), tethering,
  `WiFiAdapter` (`wiFiControl`), clipboard history (foreground check, not
  identity), TaskbarManager pinning, appointments store.
- Solution: sparse MSIX package with external location (`TrustLevel=mediumIL`,
  `RuntimeBehavior=win32App`). One-time installer work; unlocks every row above
  without converting the app to UWP. Capabilities to declare: `wiFiControl`,
  `userNotificationListener`, `appointmentsSystem`, `radios`,
  `cellularDeviceControl` (only if WWAN is in scope), `bluetooth`.
- Some accesses are *user-consent* gated even with capabilities: radios access
  (`RequestAccessAsync`), notification listener access (reversible only in
  Settings after denial), calendar privacy. The engine must treat consent states
  as first-class UI states, not errors.

### 7.2 Undocumented COM discipline

- Negotiate IIDs through `CLSID_ImmersiveShell`'s `IServiceProvider::QueryService`;
  never assume static registration.
- Vtable layouts are keyed by (build, UBR) in a checked-in table — precedent:
  `shell_launcher.rs` in this repo, MScholtes/VirtualDesktop, ExplorerPatcher.
- Every binding is smoke-verified once per session before first use and has a
  degradation path (the tile/flyout degrades to a `ms-settings:` deep link).
- Known 24H2 breakage to respect: `ControlCenter` experience lookup returns null
  on 26100+ (EP#3989) — the internal-COM flyout path for QS is dead on modern
  builds; our own QS surface makes this irrelevant, and the compat-mode trigger
  uses URIs instead.

### 7.3 WNF usage

`RtlQueryWnfStateData`/`RtlPublishWnfStateData` (ntdll) are undocumented system
infrastructure. The two names this project relies on — quiet-hours profile
(`WNF_SHEL_QUIETHOURS_ACTIVE_PROFILE_CHANGED`) and energy saver
(`0x41C6013DA3BC3075` as published) — are both in production use in major OSS
(YASB, g-helper). Treat as **[undoc-fragile]**: verify per build, always pair a
write with a read-back confirmation, and keep the documented-notification
fallbacks registered so tile state never lies even if WNF misbehaves.

### 7.4 Registry-write mechanisms — common cautions

CloudStore blobs (night light, quiet hours) use a Bond CompactBinary prologue;
writing malformed data can wedge the owning feature until sign-out. Rules:
parse-before-write validation, exact-length round-trip checks, first write in a
test VM/build-matched environment, read-back confirmation, and a "restore
original bytes" escape hatch kept in memory.

### 7.5 Light-dismiss, activation, and focus

Flyouts are owned top-most layered windows with `WS_EX_NOACTIVATE` where
appropriate; light-dismiss via foreground-window change tracking rather than
focus loss (our windows often don't take focus). The existing repo machinery for
band z-order and appbar interaction carries over.

### 7.6 What is explicitly NOT attempted in 2.0

- Reading/intercepting other apps' taskbar progress+overlay state (taskband
  MITM is a research item, not a milestone).
- Pinned jump-list items of other apps (platform-impossible).
- Windows' own Start pinned-grid contents (opaque `start2.bin`).
- Toast action-button invocation (no platform surface).
- The system share sheet's Nearby Sharing internals (we invoke the sheet
  instead).
- Replacing Alt+Tab.

---

## 8. Source index

Documentation (Microsoft Learn unless noted):

- Native WiFi: `WlanOpenHandle`/`WlanScan`/`WlanGetAvailableNetworkList`/`WlanConnect`/`WlanRegisterNotification`/`WlanSetProfile` (`/windows/win32/api/wlanapi/`)
- WinRT Wi-Fi: `Windows.Devices.WiFi.WiFiAdapter` (`/uwp/api/windows.devices.wifi`)
- Radios: `Windows.Devices.Radios` (`/uwp/api/windows.devices.radios`) + API-behavior notes (architecture, hardware key)
- Bluetooth: `BluetoothFindFirstDevice`/`BluetoothSetServiceState` (`/windows/win32/api/bluetoothapis/`); pairing `DeviceInformationCustomPairing` (`/uwp/api/windows.devices.enumeration`)
- Tethering: `NetworkOperatorTetheringManager` (`/uwp/api/windows.networking.networkoperators`)
- Notifications: `UserNotificationListener` (`/uwp/api/windows.ui.notifications.management`)
- SMTC: `GlobalSystemMediaTransportControlsSessionManager` (`/uwp/api/windows.media.control`)
- Core Audio: `IAudioEndpointVolume`, `IAudioSessionManager2`, `IMMDeviceEnumerator` (`/windows/win32/api/`)
- Brightness: WMI `WmiMonitorBrightnessMethods` (`/windows/win32/wmicoreprov/`); monitor config (`/windows/win32/api/highlevelmonitorconfigurationapi/`); hardware background (`/windows-hardware/drivers/display/supporting-brightness-controls-on-integrated-display-panels`); `BrightnessOverride` (`/uwp/api/windows.graphics.display.brightnessoverride`)
- Power: power setting GUIDs (`/windows/win32/power/power-setting-guids`), `PowerRegisterForEffectivePowerModeNotifications` (`/windows/win32/api/powersetting/`), `CallNtPowerInformation` (`/windows/win32/api/powerbase/`), `GetSystemPowerStatus`
- Projection: `SetDisplayConfig` (`/windows/win32/api/winuser/nf-winuser-setdisplayconfig`)
- Rotation: `GetAutoRotationState`/`SetDisplayAutoRotationPreferences` (`/windows/win32/api/winuser/`)
- TSF input language: `ITfInputProcessorProfileMgr` (`/windows/win32/api/msctf/`)
- Clipboard: `Windows.ApplicationModel.DataTransfer.Clipboard` (`/uwp/api/windows.applicationmodel.datatransfer.clipboard`)
- Appointments: `Windows.ApplicationModel.Appointments` (`/uwp/api/windows.applicationmodel.appointments`)
- Shell object: `IShellDispatch4.ToggleDesktop`, `CascadeWindows`… (`/windows/win32/shell/`)
- Search: `ISearchQueryHelper`/`Search.CollatorDSO` (`/windows/win32/search/`)
- Thumbnails: `DwmRegisterThumbnail` (`/windows/win32/api/dwmapi/`)
- Jump lists: `IApplicationDocumentLists` (`/windows/win32/api/shobjidl_core/`)
- Snipping: `ms-screenclip` protocol (`/windows/apps/develop/launch/launch-snipping-tool`)
- WinRT-in-desktop + sparse packaging: (`/windows/apps/desktop/modernize/`, `/windows/apps/develop/launch/launch-settings.md` for `ms-settings:` URIs)
- RAS/VPN: `/windows/win32/api/ras/`
- Appbars: `SHAppBarMessage`; tray: `Shell_NotifyIcon`; hooks: `RegisterShellHookWindow`/`SetWinEventHook` (`/windows/win32/api/`)

Reverse-engineering / community references:

- ExplorerPatcher (valinet): `ExplorerPatcher/ImmersiveFlyouts.c/.h`, `StartMenu.c/h` — experience-manager COM chain, flyout IIDs (`NetworkFlyout` `C9DDC674-B44B-4C67-9D79-2B237D9BE05A`, `TrayClockFlyout` `B1604325-6B59-427B-BF1B-80A2DB02D3D8`, `TrayBatteryFlyout` `0A73AEDC-1C68-410D-8D53-63AF80951E8F`, `MtcUvc` `7154C95D-C519-49BD-A97E-645BBFABE111`, `ControlCenter` `D669A58E-6B18-4D1D-9004-A8862ADB0A20`), and issue #3989 (24H2 ControlCenter breakage). Blog: valinet.ro, "Functional Windows 10 flyouts in Windows 11".
- Airplane mode: fafalone/RadioMan + StackOverflow #30814580 — `IRadioManager` vtable and GUIDs.
- Default audio device: File-New-Project/EarTrumpet (`IPolicyConfig` variants, per-version `IAudioPolicyConfigFactory` IIDs); riverar's windows-rs issue #1355 comment.
- Bluetooth connect: chrispoulter/bluetooth-audio-switch, ToothTray, slohmaier/StarTooth — `KSPROPSETID_BtAudio` path.
- Night light: kvnxiao/win-nightlight-cli + `win-nightlight-lib` (crates.io), zomfg/NightLightLibrary (bond schema), Enyium/sem-reg-rs (format writeup).
- DND/quiet hours: YASB dnd widget, LoudToast (PowerShell Gallery) — `IQuietHoursSettings` reconstruction; Neitsa's WNF answer (SO #53407374).
- Energy saver: seerge/g-helper `PowerNative.cs` (WNF publish), SumirSeth/wisp PR #134 (threshold-write method).
- Virtual desktops: MScholtes/VirtualDesktop (per-build vtable offsets).
- Nearby sharing: nearby-sharing/windows (cdprt.dll reversing), CDP registry values from community config research.
- Tray wire protocol: geoffchappell.com (`WM_COPYDATA`/`dwData=1`); local implementation `crates/platform/src/tray_wire/`.
- Touch keyboard: torvin's `ITipInvocation` answer (SO #38774139).
- Quick settings inventory/behavior: Microsoft Support taskbar pages, elevenforum quick-settings threads (24H2 scrollable change, `UserLayoutPaginated`), Windows Central/Thurrott field guides.
