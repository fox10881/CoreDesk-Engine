//! Background rustyfiles compatibility bridge.
//!
//! All disk and pipe I/O happens here, never on the UI thread. The worker publishes only small
//! immutable observations; the App remains the single owner of shell-styling state and decides
//! which feature actually pauses or resumes.

use coredesk_core::rustyfiles::{
    self, LiveWallpaperAction, RustyfilesColorState, RustyfilesColorSync, RustyfilesObservation,
    RustyfilesSettings, ThemePlan,
};
use coredesk_platform::window;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(2000);
const PIPE_TIMEOUT: Duration = Duration::from_millis(500);
/// DirectLook's reload line (`look::ipc::Msg::Reload` in rustyfiles 1.2.2). Sending it is
/// best-effort: the preview process is optional and absence is normal.
const DIRECTLOOK_RELOAD: &str = "\u{1}dl:reload";

/// The CoreDesk inputs the bridge needs. It is cloned across the thread boundary; no runtime
/// shell object or user configuration store is shared with the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeConfig {
    pub integration_enabled: bool,
    pub color_sync_enabled: bool,
    pub fe_effect: String,
    pub fe_light_rgba: String,
    pub fe_dark_rgba: String,
    pub video_wallpaper_active: bool,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            integration_enabled: true,
            color_sync_enabled: false,
            fe_effect: String::new(),
            fe_light_rgba: "#A0DCDCDC".into(),
            fe_dark_rgba: "#78000000".into(),
            video_wallpaper_active: false,
        }
    }
}

impl BridgeConfig {
    pub fn from_settings(settings: &coredesk_core::Settings) -> Self {
        Self {
            integration_enabled: settings.rustyfiles_integration,
            color_sync_enabled: settings.rustyfiles_color_sync,
            fe_effect: settings.fe_effect.clone(),
            fe_light_rgba: settings.fe_light_rgba.clone(),
            fe_dark_rgba: settings.fe_dark_rgba.clone(),
            video_wallpaper_active: settings
                .video_wallpaper_path
                .as_deref()
                .is_some_and(|p| !p.is_empty()),
        }
    }
}

enum BridgeControl {
    Configure(BridgeConfig),
    /// The user pressed "give me my desktop back" in Settings: write the cover switch off and
    /// nudge the dock, here on the worker thread where every file and pipe call belongs.
    ReclaimDesktop,
    Stop,
}

/// Owning handle for the worker. `stop` wakes the poll immediately, performs reversible
/// live-wallpaper cleanup, and joins the thread.
pub struct RustyfilesBridge {
    tx: Sender<BridgeControl>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RustyfilesBridge {
    pub fn start(control_hwnd: isize, config: BridgeConfig) -> std::io::Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("coredesk-rustyfiles-bridge".into())
            .spawn(move || run_worker(control_hwnd, config, rx))?;
        Ok(Self {
            tx,
            thread: Some(thread),
        })
    }

    pub fn configure(&self, config: BridgeConfig) {
        let _ = self.tx.send(BridgeControl::Configure(config));
    }

    pub fn reclaim_desktop(&self) {
        let _ = self.tx.send(BridgeControl::ReclaimDesktop);
    }

    pub fn stop(&mut self) {
        let _ = self.tx.send(BridgeControl::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RustyfilesBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

// Latest-update slot. A burst of file/pipe observations collapses to the newest state: the UI
// never needs to replay intermediate pipe states, and no boxed pointer can leak through a
// dropped or forged window message.
static LATEST: std::sync::Mutex<Option<RustyfilesObservation>> = std::sync::Mutex::new(None);

fn publish(control_hwnd: isize, observation: RustyfilesObservation) {
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(observation);
    window::post_message(
        coredesk_platform::HWND(control_hwnd as *mut core::ffi::c_void),
        crate::commands::WM_APP_COMPAT,
        0,
        0,
    );
}

pub fn take_latest() -> Option<RustyfilesObservation> {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn run_worker(control_hwnd: isize, mut config: BridgeConfig, rx: Receiver<BridgeControl>) {
    let mut last: Option<RustyfilesObservation> = None;
    let mut restart_latch = false;
    let mut wait = Duration::ZERO;
    loop {
        match rx.recv_timeout(wait) {
            Ok(BridgeControl::Configure(next)) => {
                config = next;
                while let Ok(control) = rx.try_recv() {
                    match control {
                        BridgeControl::Configure(next) => config = next,
                        BridgeControl::ReclaimDesktop => reclaim_desktop_logged(),
                        BridgeControl::Stop => {
                            cleanup_live_wallpaper(&config);
                            return;
                        }
                    }
                }
            }
            Ok(BridgeControl::ReclaimDesktop) => reclaim_desktop_logged(),
            Ok(BridgeControl::Stop) => {
                cleanup_live_wallpaper(&config);
                return;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }

        wait = POLL_INTERVAL;
        // A panic here must not kill the worker: a silently dead bridge means the coexistence
        // freezes in whatever state it was, with no sign for the user. The poll cadence keeps
        // a one-off fault (a malformed settings file, a transient pipe state) from becoming
        // the end of the integration, and the log keeps a repeating one visible.
        let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            poll_once(control_hwnd, &config, &mut last, &mut restart_latch);
        }));
        if round.is_err() {
            tracing::error!("rustyfiles bridge poll panicked; continuing");
        }
    }
}

/// Only the poll that actually writes the theme or fails a dock reload raises
/// `required_now`, but the processes that started before the write keep showing the stale
/// theme until they exit. The notice therefore stays latched while either one runs; once
/// both are gone the next start reads fresh files and the notice can go.
fn latched_restart_required(
    previous: bool,
    main_running: bool,
    dock_running: bool,
    required_now: bool,
) -> bool {
    if !main_running && !dock_running {
        return false;
    }
    previous || required_now
}

fn reclaim_desktop_logged() {
    let scan = coredesk_platform::rustyfiles::scan();
    match reclaim_desktop_now(&scan) {
        Ok(true) => tracing::info!("rustyfiles desktop cover disabled at the user's request"),
        Ok(false) => {
            tracing::info!("rustyfiles desktop cover was already off; the dock was nudged anyway")
        }
        Err(e) => tracing::warn!(%e, "reclaim-desktop failed"),
    }
}

/// The settings-button action "give me my desktop back": writes `shell_desktop_cover = false`
/// through the same lock + backup + atomic-write discipline as the synchronizer, then asks
/// the dock to reload so the cover comes down now instead of at the next restart. This is a
/// deliberate user command — the result is exactly what flipping the switch in rustyfiles'
/// own Settings would write, so no ownership markers. `Ok(false)` when the cover was already
/// off in the file and there was nothing to write.
fn reclaim_desktop_now(scan: &coredesk_platform::rustyfiles::Scan) -> Result<bool, String> {
    if !scan.settings_present {
        return Err("rustyfiles settings.toml not found".into());
    }
    let Some(_lock) = coredesk_platform::rustyfiles::lock_settings(&scan.settings_path, 1000)
    else {
        return Err("rustyfiles settings are busy".into());
    };
    coredesk_platform::rustyfiles::backup_settings_once(&scan.settings_path)
        .map_err(|e| format!("settings backup failed: {e}"))?;
    // Re-read inside the lock, like the synchronizer: rustyfiles' own writer is a three-way
    // merge, so the freshest text is the only safe base.
    let fresh = std::fs::read_to_string(&scan.settings_path)
        .map_err(|e| format!("settings read failed: {e}"))?;
    let settings = rustyfiles::parse_settings(&fresh);
    // An absent key can still mean a running cover for files that predate the one-switch
    // migration; only an explicit false is certainly off.
    let wrote = if settings.shell_desktop_cover != Some(false) {
        let edited = rustyfiles::set_top_level_bool(&fresh, "shell_desktop_cover", false);
        coredesk_platform::rustyfiles::atomic_write(&scan.settings_path, &edited)
            .map_err(|e| format!("settings write failed: {e}"))?;
        true
    } else {
        false
    };
    if scan.dock_running {
        // Best effort, exactly like the synchronizer's own reload: the next poll rescanning
        // the file is the authoritative signal either way, but a live reload brings the cover
        // down in this second rather than at the dock's own convenience.
        let _ = coredesk_platform::rustyfiles::send_pipe_command(
            &scan.dock_pipe_name,
            "reload",
            PIPE_TIMEOUT,
        );
    }
    Ok(wrote)
}

fn poll_once(
    control_hwnd: isize,
    config: &BridgeConfig,
    last: &mut Option<RustyfilesObservation>,
    restart_latch: &mut bool,
) {
    let scan = coredesk_platform::rustyfiles::scan();
    let sync = synchronize(&scan, config);
    let settings = sync.settings.as_ref().unwrap_or(&scan.settings);
    let conflicts = rustyfiles::desired_conflicts_with_failures(
        settings,
        scan.dock_running,
        &scan.part_failures,
    )
    .into_iter()
    .collect();
    let mut color_sync = sync.color_sync;
    *restart_latch = latched_restart_required(
        *restart_latch,
        scan.main_running,
        scan.dock_running,
        color_sync.restart_required,
    );
    color_sync.restart_required = *restart_latch;
    let observation = RustyfilesObservation {
        installed: scan.installed,
        settings_present: scan.settings_present,
        settings_read: scan.settings_read,
        dock_running: scan.dock_running,
        conflicts,
        color_sync,
        live_wallpaper_transparent: settings.desktop_live_wallpaper.unwrap_or(false),
        live_wallpaper_owned: settings.live_wallpaper_owner,
        catching_explorer: scan.installed
            && scan.main_running
            && settings.catch_explorer_windows == Some(true),
        exe_path: scan.exe_path.clone(),
        error: sync.error,
    };
    if last.as_ref() != Some(&observation) {
        tracing::info!(
            installed = observation.installed,
            dock_running = observation.dock_running,
            conflicts = ?observation.conflicts,
            catching = observation.catching_explorer,
            error = ?observation.error,
            "rustyfiles observation changed"
        );
        publish(control_hwnd, observation.clone());
        *last = Some(observation);
    }
}

/// The CoreDesk-owned live-wallpaper compatibility switch must not outlive the video it was
/// enabled for. Color themes are deliberately left in place: they are static user-visible
/// styling, not a runtime intervention that becomes wrong when CoreDesk exits.
fn cleanup_live_wallpaper(config: &BridgeConfig) {
    if !config.video_wallpaper_active {
        return;
    }
    let mut cleanup = config.clone();
    cleanup.video_wallpaper_active = false;
    let scan = coredesk_platform::rustyfiles::scan();
    let outcome = synchronize(&scan, &cleanup);
    if outcome.settings_changed {
        let _ = coredesk_platform::rustyfiles::send_pipe_command(
            &scan.dock_pipe_name,
            "reload",
            PIPE_TIMEOUT,
        );
    }
}

#[derive(Clone, Debug)]
struct PatchOutcome {
    text: String,
    changed: bool,
    /// The selected theme folder changed. That is the visual part a running main rustyfiles
    /// process cannot pick up by itself; ownership-marker-only edits do not count.
    theme_changed: bool,
    settings: RustyfilesSettings,
    color_state: RustyfilesColorState,
    live_action: LiveWallpaperAction,
}

fn patch_settings_text(
    text: &str,
    config: &BridgeConfig,
    desktop_cover_active: bool,
    theme_target: Option<&str>,
) -> PatchOutcome {
    let settings = rustyfiles::parse_settings(text);
    let mut edited = text.to_string();
    let original = edited.clone();
    // `None` means the generated palette is not known to be byte-exact on disk (usually a
    // write failure). Theme ownership must not be switched to a missing or stale file; live
    // wallpaper negotiation below remains independent and can still be applied.
    // The master integration switch gates every write, color sync included: it is the parent
    // of the color child toggle in the settings UI. With it off, `want_theme` is false and an
    // owned theme is restored rather than kept, exactly like switching color sync itself off.
    let want_theme = config.integration_enabled
        && config.color_sync_enabled
        && !config.fe_effect.is_empty()
        && theme_target.is_some();
    let plan = rustyfiles::theme_plan(
        &settings.theme_folder,
        settings.theme_owner,
        settings.previous_theme_folder.as_deref(),
        want_theme,
        theme_target.unwrap_or(rustyfiles::THEME_NAME),
    );
    match plan {
        ThemePlan::Activate {
            ref previous,
            ref target,
            ..
        } => {
            edited =
                rustyfiles::set_top_level_string(&edited, rustyfiles::PREVIOUS_THEME_KEY, previous);
            edited = rustyfiles::set_top_level_string(&edited, rustyfiles::THEME_OWNER_KEY, "1");
            edited = rustyfiles::set_top_level_string(&edited, "theme_folder", target);
        }
        ThemePlan::Restore { ref previous } => {
            edited = rustyfiles::set_top_level_string(&edited, "theme_folder", previous);
            edited = rustyfiles::remove_top_level_key(&edited, rustyfiles::THEME_OWNER_KEY);
            edited = rustyfiles::remove_top_level_key(&edited, rustyfiles::PREVIOUS_THEME_KEY);
        }
        ThemePlan::ClearMetadata => {
            edited = rustyfiles::remove_top_level_key(&edited, rustyfiles::THEME_OWNER_KEY);
            edited = rustyfiles::remove_top_level_key(&edited, rustyfiles::PREVIOUS_THEME_KEY);
        }
        ThemePlan::UserOverride | ThemePlan::Keep => {}
    }

    let live_needed =
        config.integration_enabled && config.video_wallpaper_active && desktop_cover_active;
    let live_action = rustyfiles::live_wallpaper_action(
        settings.desktop_live_wallpaper.unwrap_or(false),
        settings.live_wallpaper_owner,
        live_needed,
    );
    match live_action {
        LiveWallpaperAction::Enable => {
            edited = rustyfiles::set_top_level_bool(&edited, "desktop_live_wallpaper", true);
            edited = rustyfiles::set_top_level_string(
                &edited,
                rustyfiles::LIVE_WALLPAPER_OWNER_KEY,
                "1",
            );
        }
        LiveWallpaperAction::DisableOwned => {
            edited = rustyfiles::set_top_level_bool(&edited, "desktop_live_wallpaper", false);
            edited =
                rustyfiles::remove_top_level_key(&edited, rustyfiles::LIVE_WALLPAPER_OWNER_KEY);
        }
        LiveWallpaperAction::ClearOwnership => {
            edited =
                rustyfiles::remove_top_level_key(&edited, rustyfiles::LIVE_WALLPAPER_OWNER_KEY);
        }
        LiveWallpaperAction::Nothing => {}
    }

    let color_state = if !config.integration_enabled || !config.color_sync_enabled {
        RustyfilesColorState::Disabled
    } else if config.fe_effect.is_empty() {
        RustyfilesColorState::NoEffect
    } else if matches!(plan, ThemePlan::UserOverride) {
        RustyfilesColorState::UserOverride
    } else {
        RustyfilesColorState::Active
    };
    let changed = edited != original;
    let original_theme = settings.theme_folder.clone();
    let settings = if changed {
        rustyfiles::parse_settings(&edited)
    } else {
        settings
    };
    let theme_changed = settings.theme_folder != original_theme;
    PatchOutcome {
        text: edited,
        changed,
        theme_changed,
        settings,
        color_state,
        live_action,
    }
}

#[derive(Clone, Debug)]
struct SyncOutcome {
    settings: Option<RustyfilesSettings>,
    settings_changed: bool,
    color_sync: RustyfilesColorSync,
    error: Option<String>,
}

fn synchronize(scan: &coredesk_platform::rustyfiles::Scan, config: &BridgeConfig) -> SyncOutcome {
    let mut error = None;
    let mut theme_written = false;
    let want_theme =
        config.integration_enabled && config.color_sync_enabled && !config.fe_effect.is_empty();
    let theme = want_theme.then(|| {
        coredesk_core::rustyfiles_theme::theme_toml(&config.fe_light_rgba, &config.fe_dark_rgba)
    });
    let theme_target = theme.as_ref().map_or(rustyfiles::THEME_NAME, |theme| {
        let current = scan.settings.theme_folder.as_str();
        let current_matches = rustyfiles::is_generated_theme_name(current)
            && std::fs::read_to_string(coredesk_platform::rustyfiles::theme_file_path(
                &scan.themes_dir,
                current,
            ))
            .ok()
            .as_deref()
                == Some(theme.as_str());
        rustyfiles::target_theme_name(current, current_matches)
    });
    let theme_path = theme
        .as_ref()
        .map(|_| coredesk_platform::rustyfiles::theme_file_path(&scan.themes_dir, theme_target));
    if let Some(theme) = theme.as_ref() {
        match coredesk_platform::rustyfiles::write_theme_if_changed(
            &scan.themes_dir,
            theme_target,
            theme,
        ) {
            Ok(written) => theme_written = written,
            Err(e) => error = Some(format!("theme write failed: {e}")),
        }
    }
    let theme_ready = theme.as_ref().is_some_and(|theme| {
        theme_path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .as_deref()
            == Some(theme.as_str())
    });

    let mut settings = None;
    let mut settings_changed = false;
    let mut theme_selection_changed = false;
    let mut color_state = if !config.color_sync_enabled {
        RustyfilesColorState::Disabled
    } else if config.fe_effect.is_empty() {
        RustyfilesColorState::NoEffect
    } else {
        RustyfilesColorState::Active
    };

    if scan.settings_present {
        let desktop_cover_active = scan.dock_running
            && scan
                .settings
                .part_runs(rustyfiles::RustyfilesPart::DesktopCover)
            && !scan
                .part_failures
                .contains(&rustyfiles::RustyfilesPart::DesktopCover);
        let Some(_lock) = coredesk_platform::rustyfiles::lock_settings(&scan.settings_path, 1000)
        else {
            if theme_written && scan.dock_running {
                let _ = coredesk_platform::rustyfiles::send_pipe_command(
                    &scan.dock_pipe_name,
                    "reload",
                    PIPE_TIMEOUT,
                );
            }
            return SyncOutcome {
                settings,
                settings_changed,
                color_sync: RustyfilesColorSync {
                    state: RustyfilesColorState::Error,
                    restart_required: false,
                    theme_path: theme_path
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned()),
                    error: Some("rustyfiles settings are busy".into()),
                },
                error: Some("rustyfiles settings are busy".into()),
            };
        };
        let backup_ok =
            match coredesk_platform::rustyfiles::backup_settings_once(&scan.settings_path) {
                Err(e) => {
                    error = Some(format!("settings backup failed: {e}"));
                    false
                }
                Ok(()) => true,
            };
        if backup_ok {
            match std::fs::read_to_string(&scan.settings_path) {
                Ok(fresh) => {
                    let patch = patch_settings_text(
                        &fresh,
                        config,
                        desktop_cover_active,
                        theme_ready.then_some(theme_target),
                    );
                    color_state = patch.color_state;
                    if patch.live_action != LiveWallpaperAction::Nothing {
                        tracing::info!(action = ?patch.live_action, "rustyfiles live-wallpaper compatibility changed");
                    }
                    if patch.changed {
                        match coredesk_platform::rustyfiles::atomic_write(
                            &scan.settings_path,
                            &patch.text,
                        ) {
                            Ok(()) => {
                                settings_changed = true;
                                theme_selection_changed = patch.theme_changed;
                                settings = Some(patch.settings);
                            }
                            Err(e) => {
                                error = Some(format!("settings write failed: {e}"));
                                settings = Some(rustyfiles::parse_settings(&fresh));
                            }
                        }
                    } else {
                        settings = Some(patch.settings);
                    }
                }
                Err(e) => error = Some(format!("settings read failed: {e}")),
            }
        }
    }

    // The Dock has a reload command; the primary rustyfiles file-manager process does not.
    // It reads the settings and theme once at start-up, so a real folder selection change can
    // only be guaranteed there after that process is started again.
    let mut restart_required = theme_selection_changed && scan.main_running;
    if (settings_changed || theme_written) && scan.dock_running {
        match coredesk_platform::rustyfiles::send_pipe_command(
            &scan.dock_pipe_name,
            "reload",
            PIPE_TIMEOUT,
        ) {
            Ok(true) => {}
            Ok(false) => restart_required = true,
            Err(e) => {
                restart_required = true;
                error = Some(format!("dock reload failed: {e}"));
            }
        }
    }

    // DirectLook is a separate optional preview process with its own reload command. Unlike
    // the primary file manager it can pick the theme up live, so give it the same opportunity;
    // a missing or busy preview is not a synchronization failure.
    if theme_selection_changed || theme_written {
        if let Err(e) = coredesk_platform::rustyfiles::send_pipe_command(
            &scan.directlook_pipe_name,
            DIRECTLOOK_RELOAD,
            PIPE_TIMEOUT,
        ) {
            tracing::debug!(%e, "rustyfiles DirectLook reload could not be sent");
        }
    }

    SyncOutcome {
        settings,
        settings_changed,
        color_sync: RustyfilesColorSync {
            state: if error.is_some() && matches!(color_state, RustyfilesColorState::Active) {
                RustyfilesColorState::Error
            } else {
                color_state
            },
            restart_required,
            theme_path: theme_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            error: error.clone(),
        },
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HANDLE;

    windows_core::link!("kernel32.dll" "system" fn CreateNamedPipeW(lpname: windows_core::PCWSTR, dwopenmode: u32, dwpipemode: u32, nmaxinstances: u32, noutbuffersize: u32, ninbuffersize: u32, ndefaulttimeout: u32, lpsecurityattributes: *const core::ffi::c_void) -> HANDLE);
    windows_core::link!("kernel32.dll" "system" fn ConnectNamedPipe(hnamedpipe: HANDLE, lpoverlapped: *const core::ffi::c_void) -> windows_core::BOOL);

    /// A one-client byte pipe shaped like rustyfiles' dock server. It records exactly what the
    /// client wrote, including the immediate close that follows a one-way `reload` command.
    fn pipe_message_server(
        name: &str,
    ) -> (
        std::thread::JoinHandle<()>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        use std::io::Read;
        use std::os::windows::io::FromRawHandle;

        const PIPE_ACCESS_INBOUND: u32 = 1;
        const PIPE_TYPE_BYTE: u32 = 0;
        const PIPE_READMODE_BYTE: u32 = 0;
        const PIPE_WAIT: u32 = 0;
        const PIPE_REJECT_REMOTE_CLIENTS: u32 = 8;
        const PIPE_UNLIMITED_INSTANCES: u32 = 255;
        let name = name.to_string();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let wide = coredesk_platform::wide::to_wide(&name);
            // SAFETY: `wide` is NUL-terminated and lives for the call; the resulting handle is
            // moved into an owned File below and closed exactly once.
            let raw = unsafe {
                CreateNamedPipeW(
                    windows_core::PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    0,
                    64 * 1024,
                    0,
                    core::ptr::null(),
                )
            };
            if raw.0.is_null() || raw.0 == (-1isize) as *mut core::ffi::c_void {
                ready_tx.send(false).unwrap();
                return;
            }
            ready_tx.send(true).unwrap();
            // SAFETY: `raw` is our pipe instance. The result is ignored deliberately, matching
            // rustyfiles: a fast client may already be closing while its bytes remain readable.
            unsafe {
                let _ = ConnectNamedPipe(raw, core::ptr::null());
            }
            // SAFETY: ownership of `raw` moves into the File.
            let mut connection = unsafe { std::fs::File::from_raw_handle(raw.0 as _) };
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match connection.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                }
            }
            tx.send(bytes).unwrap();
        });
        assert!(ready_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        (server, rx)
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "coredesk-rustyfiles-bridge-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config() -> BridgeConfig {
        BridgeConfig {
            integration_enabled: true,
            color_sync_enabled: true,
            fe_effect: "blur".into(),
            video_wallpaper_active: true,
            ..Default::default()
        }
    }

    #[test]
    fn synchronization_aborts_the_settings_write_when_the_backup_fails() {
        let dir = temp_dir("backup-fails");
        let pipe = format!(
            r"\\.\pipe\coredesk-rustyfiles-bridge-test-{}-backup",
            std::process::id()
        );
        let original = "theme_folder = \"Mine\"\ndock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        std::fs::create_dir(dir.join("settings.toml.coredesk-backup")).unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path: settings_path.clone(),
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: false,
            main_running: false,
            dock_pipe_name: pipe,
            directlook_pipe_name: String::new(),
            part_failures: Default::default(),
            exe_path: None,
        };

        let outcome = synchronize(&scan, &config());
        assert!(outcome.error.is_some(), "the failed backup is reported");
        assert_eq!(
            std::fs::read_to_string(&settings_path).unwrap(),
            original,
            "third-party settings must not be rewritten without the pristine backup"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn synchronization_writes_isolated_files_and_reloads_the_scans_pipe() {
        let dir = temp_dir("synchronize");
        let pipe = format!(
            r"\\.\pipe\coredesk-rustyfiles-bridge-test-{}-reload",
            std::process::id()
        );
        let (server, messages) = pipe_message_server(&pipe);
        let directlook_pipe = format!(
            r"\\.\pipe\coredesk-rustyfiles-bridge-test-{}-directlook",
            std::process::id()
        );
        let (directlook_server, directlook_messages) = pipe_message_server(&directlook_pipe);
        let original = "theme_folder = \"Mine\"\ndock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\ndesktop_live_wallpaper = false\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path: settings_path.clone(),
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: true,
            main_running: false,
            dock_pipe_name: pipe.clone(),
            directlook_pipe_name: directlook_pipe.clone(),
            part_failures: Default::default(),
            exe_path: None,
        };

        let outcome = synchronize(&scan, &config());
        assert!(outcome.settings_changed, "the first negotiation writes");
        assert!(outcome.error.is_none(), "{:?}", outcome.error);
        assert!(!outcome.color_sync.restart_required);
        assert_eq!(
            messages.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"reload\n"
        );
        assert_eq!(
            directlook_messages
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            b"\x01dl:reload\n"
        );
        server.join().unwrap();
        directlook_server.join().unwrap();

        let settings = std::fs::read_to_string(&settings_path).unwrap();
        assert!(settings.contains("theme_folder = \"CoreDesk\""));
        assert!(settings.contains("_coredesk_theme_owner = \"1\""));
        assert!(settings.contains("_coredesk_previous_theme_folder = \"Mine\""));
        assert!(settings.contains("desktop_live_wallpaper = true"));
        assert!(settings.contains("_coredesk_live_wallpaper_owner = \"1\""));
        assert!(
            dir.join("themes")
                .join("CoreDesk")
                .join("theme.toml")
                .is_file()
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.toml.coredesk-backup")).unwrap(),
            original
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_activation_reports_restart_when_the_main_file_manager_is_running() {
        let dir = temp_dir("main-restart");
        let original = "theme_folder = \"Mine\"\ndock_enabled = false\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path,
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: false,
            main_running: true,
            dock_pipe_name: String::new(),
            directlook_pipe_name: String::new(),
            part_failures: Default::default(),
            exe_path: None,
        };
        let mut cfg = config();
        cfg.video_wallpaper_active = false;

        let outcome = synchronize(&scan, &cfg);
        assert!(outcome.settings_changed);
        assert!(
            outcome.color_sync.restart_required,
            "the main rustyfiles process has no reload command, unlike the dock"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_color_change_rotates_the_generated_theme_folder_and_preserves_restore_memory() {
        let dir = temp_dir("rotate-theme");
        let pipe = format!(
            r"\\.\pipe\coredesk-rustyfiles-bridge-test-{}-rotate",
            std::process::id()
        );
        let (server, messages) = pipe_message_server(&pipe);
        let original = "theme_folder = \"CoreDesk\"\n_coredesk_theme_owner = \"1\"\n_coredesk_previous_theme_folder = \"Mine\"\ndock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = false\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        let old_theme = coredesk_core::rustyfiles_theme::theme_toml("#A0DCDCDC", "#78000000");
        coredesk_platform::rustyfiles::write_theme_if_changed(
            &dir.join("themes"),
            rustyfiles::THEME_NAME,
            &old_theme,
        )
        .unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path: settings_path.clone(),
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: true,
            main_running: false,
            dock_pipe_name: pipe.clone(),
            directlook_pipe_name: String::new(),
            part_failures: Default::default(),
            exe_path: None,
        };
        let mut changed = config();
        changed.video_wallpaper_active = false;
        changed.fe_light_rgba = "#A045B8FF".into();
        changed.fe_dark_rgba = "#78301050".into();

        let outcome = synchronize(&scan, &changed);
        assert!(outcome.error.is_none(), "{:?}", outcome.error);
        assert!(outcome.settings_changed);
        assert_eq!(
            messages.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"reload\n"
        );
        server.join().unwrap();

        let settings = std::fs::read_to_string(&settings_path).unwrap();
        assert!(
            settings.contains("theme_folder = \"CoreDesk Refresh\""),
            "{settings}"
        );
        assert!(
            settings.contains("_coredesk_previous_theme_folder = \"Mine\""),
            "the generated old name must not replace the user's own theme memory: {settings}"
        );
        assert!(
            !settings.contains("_coredesk_previous_theme_folder = \"CoreDesk\""),
            "{settings}"
        );
        assert!(
            dir.join("themes")
                .join(rustyfiles::THEME_NAME_REFRESH)
                .join("theme.toml")
                .is_file()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_theme_write_does_not_activate_a_missing_theme() {
        let dir = temp_dir("theme-write-fails");
        let original = "theme_folder = \"Mine\"\ndock_enabled = false\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(
            dir.join("themes").join(rustyfiles::THEME_NAME),
            "not a directory",
        )
        .unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path: settings_path.clone(),
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: false,
            main_running: false,
            dock_pipe_name: String::new(),
            directlook_pipe_name: String::new(),
            part_failures: Default::default(),
            exe_path: None,
        };
        let mut cfg = config();
        cfg.video_wallpaper_active = false;

        let outcome = synchronize(&scan, &cfg);
        assert!(
            outcome.error.is_some(),
            "the theme write failure is reported"
        );
        let settings = std::fs::read_to_string(&settings_path).unwrap();
        assert!(
            settings.contains("theme_folder = \"Mine\""),
            "settings must not point at a theme whose bytes could not be written: {settings}"
        );
        assert!(!settings.contains("_coredesk_theme_owner"), "{settings}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn activation_records_the_previous_theme_without_touching_tables() {
        let input = "theme_folder = \"Mine\"\nunknown = true\n\n[columns]\nname = true\n";
        let patch = patch_settings_text(input, &config(), false, Some(rustyfiles::THEME_NAME));
        assert!(patch.changed);
        assert!(patch.text.contains("theme_folder = \"CoreDesk\""));
        assert!(
            patch
                .text
                .contains("_coredesk_previous_theme_folder = \"Mine\"")
        );
        assert!(patch.text.contains("_coredesk_theme_owner = \"1\""));
        assert!(patch.text.contains("\n[columns]\nname = true\n"));
        assert_eq!(patch.color_state, RustyfilesColorState::Active);
    }

    #[test]
    fn a_user_theme_choice_is_not_fought() {
        let input = "theme_folder = \"Mine\"\n_coredesk_theme_owner = \"1\"\n";
        let patch = patch_settings_text(input, &config(), false, Some(rustyfiles::THEME_NAME));
        assert!(!patch.changed);
        assert_eq!(patch.color_state, RustyfilesColorState::UserOverride);
        assert!(patch.text.contains("theme_folder = \"Mine\""));
    }

    #[test]
    fn disabling_sync_restores_the_recorded_theme_and_clears_metadata() {
        let mut off = config();
        off.color_sync_enabled = false;
        let input = "theme_folder = \"CoreDesk\"\n_coredesk_theme_owner = \"1\"\n_coredesk_previous_theme_folder = \"Mine\"\n";
        let patch = patch_settings_text(input, &off, false, Some(rustyfiles::THEME_NAME));
        assert!(patch.changed);
        assert!(patch.text.contains("theme_folder = \"Mine\""));
        assert!(!patch.text.contains("_coredesk_theme_owner"));
        assert!(!patch.text.contains("_coredesk_previous_theme_folder"));
    }

    #[test]
    fn live_wallpaper_negotiation_is_marked_and_reversible() {
        let input = "desktop_live_wallpaper = false\n";
        let patch = patch_settings_text(input, &config(), true, Some(rustyfiles::THEME_NAME));
        assert_eq!(patch.live_action, LiveWallpaperAction::Enable);
        assert!(patch.text.contains("desktop_live_wallpaper = true"));
        assert!(
            patch
                .text
                .contains("_coredesk_live_wallpaper_owner = \"1\"")
        );

        let reverse_input = patch.text.clone();
        let reverse = patch_settings_text(
            &reverse_input,
            &config(),
            true,
            Some(rustyfiles::THEME_NAME),
        );
        assert!(!reverse.changed, "do not rewrite the same negotiated state");

        let mut no_video = config();
        no_video.video_wallpaper_active = false;
        let cleanup = patch_settings_text(
            &reverse_input,
            &no_video,
            true,
            Some(rustyfiles::THEME_NAME),
        );
        assert_eq!(cleanup.live_action, LiveWallpaperAction::DisableOwned);
        assert!(cleanup.text.contains("desktop_live_wallpaper = false"));
        assert!(!cleanup.text.contains("_coredesk_live_wallpaper_owner"));
    }

    #[test]
    fn a_manual_live_wallpaper_rejection_is_respected() {
        let input = "desktop_live_wallpaper = false\n_coredesk_live_wallpaper_owner = \"1\"\n";
        let mut live_only = config();
        live_only.color_sync_enabled = false;
        let patch = patch_settings_text(input, &live_only, true, Some(rustyfiles::THEME_NAME));
        assert_eq!(patch.live_action, LiveWallpaperAction::Nothing);
        assert!(!patch.changed);
    }

    #[test]
    fn the_integration_master_switch_gates_and_restores_color_sync() {
        let mut master_off = config();
        master_off.integration_enabled = false;
        // The child color toggle stays on: it must mean nothing while the parent is off, and
        // an owned theme is handed back exactly as when color sync itself is switched off.
        let input = "theme_folder = \"CoreDesk\"\n_coredesk_theme_owner = \"1\"\n_coredesk_previous_theme_folder = \"Mine\"\n";
        let patch = patch_settings_text(input, &master_off, false, Some(rustyfiles::THEME_NAME));
        assert!(
            patch.changed,
            "turning the integration off hands the theme back"
        );
        assert!(patch.text.contains("theme_folder = \"Mine\""));
        assert_eq!(patch.color_state, RustyfilesColorState::Disabled);

        // A foreign theme is never adopted while the integration is off either.
        let foreign = "theme_folder = \"Mine\"\n";
        let patch = patch_settings_text(foreign, &master_off, false, Some(rustyfiles::THEME_NAME));
        assert!(
            !patch.text.contains("theme_folder = \"CoreDesk\""),
            "{}",
            patch.text
        );
    }

    #[test]
    fn reclaim_desktop_writes_cover_off_once_and_reloads_the_dock() {
        let dir = temp_dir("reclaim");
        let pipe = format!(
            r"\\.\pipe\coredesk-rustyfiles-bridge-test-{}-reclaim",
            std::process::id()
        );
        let (server, messages) = pipe_message_server(&pipe);
        let original = "theme_folder = \"Mine\"\ndock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\n";
        let settings_path = dir.join("settings.toml");
        std::fs::write(&settings_path, original).unwrap();
        let scan = coredesk_platform::rustyfiles::Scan {
            installed: true,
            settings_path: settings_path.clone(),
            settings_present: true,
            settings_read: true,
            settings_text: original.to_string(),
            settings: rustyfiles::parse_settings(original),
            themes_dir: dir.join("themes"),
            dock_running: true,
            main_running: false,
            dock_pipe_name: pipe,
            directlook_pipe_name: String::new(),
            part_failures: Default::default(),
            exe_path: None,
        };

        // The first click writes the key with the backup discipline and nudges the dock.
        assert_eq!(reclaim_desktop_now(&scan), Ok(true));
        let written = std::fs::read_to_string(&settings_path).unwrap();
        assert!(written.contains("shell_desktop_cover = false"), "{written}");
        assert!(
            written.contains("theme_folder = \"Mine\""),
            "untouched keys survive: {written}"
        );
        assert!(
            !written.contains("_coredesk"),
            "a deliberate user command carries no ownership markers: {written}"
        );
        assert_eq!(
            messages.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"reload\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.toml.coredesk-backup")).unwrap(),
            original,
            "the pristine backup is taken before the write"
        );

        // Already off: nothing to write, the dock is still nudged in case a stale cover is up.
        // The one-connection test server is gone by now, so the nudge lands on a fresh one.
        server.join().unwrap();
        let (server2, messages2) = pipe_message_server(&scan.dock_pipe_name);
        assert_eq!(reclaim_desktop_now(&scan), Ok(false));
        assert_eq!(
            messages2.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"reload\n"
        );
        server2.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_restart_notice_stays_latched_while_a_stale_process_runs() {
        // The poll that writes the theme is the only one whose `required_now` is true; the
        // notice must survive every later poll for as long as a process that started before
        // the write is still around.
        assert!(latched_restart_required(false, true, false, true));
        assert!(
            latched_restart_required(true, true, false, false),
            "the poll after the write must not clear the notice"
        );
        assert!(
            latched_restart_required(true, false, true, false),
            "a surviving dock can still show the stale theme"
        );
        assert!(
            !latched_restart_required(true, false, false, false),
            "once every process is gone the next start reads fresh files"
        );
        assert!(!latched_restart_required(false, true, true, false));
    }
}
