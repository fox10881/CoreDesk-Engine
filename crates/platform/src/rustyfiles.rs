//! Windows-side discovery and careful file interop for rustyfiles.
//!
//! rustyfiles has no supported live external theme API. The safe interop surface is therefore
//! narrow and explicit: read its documented settings file, write generated files only under its
//! theme folder, serialize settings writes through the same named mutex its own writer uses,
//! and ask the Dock process to reload through its documented newline command pipe.

use crate::bindings::{CloseHandle, CreateMutexW, HANDLE, WaitForSingleObject};
use crate::wide::to_wide;
use coredesk_core::rustyfiles::{RustyfilesPart, RustyfilesSettings};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

windows_core::link!("kernel32.dll" "system" fn ReleaseMutex(hhandle: HANDLE) -> windows_core::BOOL);
windows_core::link!("kernel32.dll" "system" fn ProcessIdToSessionId(dwprocessid: u32, psessionid: *mut u32) -> windows_core::BOOL);
windows_core::link!("kernel32.dll" "system" fn GetCurrentProcessId() -> u32);

const WAIT_OBJECT_ZERO: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;
const ERROR_PIPE_BUSY: i32 = 231;

/// One read of the externally visible rustyfiles world.
#[derive(Clone, Debug)]
pub struct Scan {
    pub installed: bool,
    pub settings_path: PathBuf,
    pub settings_present: bool,
    pub settings_read: bool,
    pub settings_text: String,
    pub settings: RustyfilesSettings,
    pub themes_dir: PathBuf,
    pub dock_running: bool,
    /// The primary file-manager process is running. It has no reload command, so visual theme
    /// updates that arrive while it is up are only guaranteed after that process starts again.
    pub main_running: bool,
    /// The exact pipe this scan answered on; reloads must return to the same isolated instance.
    pub dock_pipe_name: String,
    /// DirectLook's best-effort reload pipe for the same isolated configuration.
    pub directlook_pipe_name: String,
    /// Parts the running dock itself reports as failed in `dock-parts.txt`.
    pub part_failures: BTreeSet<RustyfilesPart>,
    /// The installed program, when it exists on disk. Opening a folder through this binary is
    /// what rustyfiles itself does with a caught Explorer window, so it is the flicker-free
    /// route while its catch is active.
    pub exe_path: Option<PathBuf>,
}

/// rustyfiles' roaming configuration directory for the standard install. The environment
/// override is for isolated CoreDesk integration tests, matching rustyfiles' own portable-test
/// variable without confusing the two names.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(shared_test) = std::env::var_os("RUSTYFILES_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(shared_test));
    }
    if let Some(test) = std::env::var_os("COREDESK_RUSTYFILES_CONFIG_DIR").filter(|d| !d.is_empty())
    {
        return Some(PathBuf::from(test));
    }
    if let Some(portable) = installed_exe_path().and_then(|exe| portable_data_dir_for(&exe)) {
        return Some(portable);
    }
    // rustyfiles resolves this through `dirs::config_dir` (the RoamingAppData known folder),
    // not the `%APPDATA%` environment variable. Matching it exactly matters beyond discovery:
    // the settings-save mutex name is a hash of this path string, so a different spelling of
    // the same folder would silently not be the same lock.
    crate::shell::roaming_appdata()
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .map(|base| base.join("rustyfiles"))
}

/// `<root>\data` when `exe` is a real rustyfiles portable copy (`<root>\current\rustyfiles.exe`
/// beside `<root>\.portable`), the exact Velopack layout rustyfiles itself recognizes.
fn portable_data_dir_for(exe: &Path) -> Option<PathBuf> {
    if !exe.is_file() {
        return None;
    }
    let current = exe.parent()?;
    if !current
        .file_name()?
        .to_string_lossy()
        .eq_ignore_ascii_case("current")
    {
        return None;
    }
    let root = current.parent()?;
    root.join(".portable").is_file().then(|| root.join("data"))
}

pub fn local_dir() -> Option<PathBuf> {
    crate::shell::local_appdata()
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .map(|base| base.join("rustyfiles"))
}

pub fn settings_path() -> Option<PathBuf> {
    Some(config_dir()?.join("settings.toml"))
}

pub fn installed_exe_path() -> Option<PathBuf> {
    Some(local_dir()?.join("current").join("rustyfiles.exe"))
}

/// FNV-1a over the lowercase UTF-8 path, exactly rustyfiles' settings-save lock algorithm.
pub fn config_tag(path: &Path) -> u32 {
    let lower = path.to_string_lossy().to_lowercase();
    let mut hash = 2_166_136_261u32;
    for b in lower.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

/// rustyfiles' instance-group config suffix hash (`DefaultHasher` over the lowercase path).
/// This is a different hash from the FNV settings-lock name; conflating them makes portable or
/// test-config docks unreachable even though their pipe exists.
pub fn instance_config_tag(path: &Path) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    path.to_string_lossy().to_lowercase().hash(&mut hash);
    hash.finish() as u32
}

fn current_session() -> u32 {
    let mut session = 0;
    // SAFETY: plain FFI calls; `session` is a valid out-pointer.
    unsafe {
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut session).0 == 0 {
            0
        } else {
            session
        }
    }
}

/// The config-dir component of rustyfiles' instance group. Unlike `config_dir`, the CoreDesk-only
/// test override deliberately does not count here: it tells CoreDesk where to look, but it is not
/// the variable a real rustyfiles process used when choosing its pipe name.
fn pipe_config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUSTYFILES_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    installed_exe_path().and_then(|exe| portable_data_dir_for(&exe))
}

fn instance_suffix(config: Option<&Path>) -> String {
    config.map_or_else(String::new, |config| {
        format!("-{:08x}", instance_config_tag(config))
    })
}

fn pipe_name_for_app(app: &str, user: &str, config: Option<&Path>, session: u32) -> String {
    let mut name = format!(r"\\.\pipe\{app}-{user}");
    name.push_str(&instance_suffix(config));
    if app == "rustyfiles-dock" && session > 1 {
        name.push_str(&format!("-s{session}"));
    }
    name
}

fn pipe_name_for(user: &str, config: Option<&Path>, session: u32) -> String {
    pipe_name_for_app("rustyfiles-dock", user, config, session)
}

fn directlook_pipe_name_for(user: &str, config: Option<&Path>) -> String {
    // DirectLook is deliberately not session-scoped in rustyfiles; only the dock carries the
    // `-sN` suffix because stopping/reloading the wrong desktop session would be harmful.
    pipe_name_for_app("directlook", user, config, 1)
}

fn main_mutex_name_for(user: &str, config: Option<&Path>) -> String {
    format!(r"Local\rustyfiles-{user}{}", instance_suffix(config))
}

fn main_mutex_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    main_mutex_name_for(&user, pipe_config_dir().as_deref())
}

/// Whether rustyfiles' primary file-manager process holds its single-instance mutex.
/// `SingleInstance::is_held` never creates the object and counts an elevated holder as present.
pub fn main_running() -> bool {
    crate::window::SingleInstance::is_held(&main_mutex_name())
}

/// Dock command pipe name for this user/config/session. rustyfiles deliberately does not
/// authenticate this pipe beyond the user's own session; CoreDesk only sends the documented
/// `ping`/`reload` commands and never uses it as a trusted channel.
pub fn dock_pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    pipe_name_for(&user, pipe_config_dir().as_deref(), current_session())
}

/// DirectLook's newline command pipe for this user/config. It is optional: previews are often
/// not running, and absence is a normal `Ok(false)` from `send_pipe_command`.
pub fn directlook_pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    directlook_pipe_name_for(&user, pipe_config_dir().as_deref())
}

fn write_pipe_once(name: &str, command: &str) -> std::io::Result<()> {
    let mut pipe = std::fs::OpenOptions::new().write(true).open(name)?;
    pipe.write_all(command.as_bytes())?;
    pipe.write_all(b"\n")?;
    pipe.flush()
}

/// Sends one newline command to an explicit rustyfiles pipe, briefly waiting out
/// `ERROR_PIPE_BUSY` just as rustyfiles' own client helper does. `Ok(false)` means no pipe
/// exists. Tests use this directly with an isolated pipe name; production callers should use
/// [`send_dock_command`].
pub fn send_pipe_command(
    name: &str,
    command: &str,
    timeout: std::time::Duration,
) -> std::io::Result<bool> {
    let started = std::time::Instant::now();
    loop {
        match write_pipe_once(name, command) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                if started.elapsed() >= timeout {
                    return Ok(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return Ok(false),
            Err(error) => return Err(error),
        }
    }
}

/// Sends one newline command to the dock pipe. `Ok(false)` means no pipe exists.
pub fn send_dock_command(command: &str, timeout: std::time::Duration) -> std::io::Result<bool> {
    send_pipe_command(&dock_pipe_name(), command, timeout)
}

pub fn dock_running() -> bool {
    send_dock_command("ping", std::time::Duration::from_millis(500)).unwrap_or(false)
}

/// The program that owns the scanned configuration. A portable copy's data dir is `<root>\data`
/// beside `<root>\current\rustyfiles.exe`; the installed copy is the Velopack layout under the
/// local AppData. Matching the exe to the scanned config keeps a portable copy's folders from
/// being opened by a different installed copy with different settings.
fn exe_for_config(config: &Path) -> Option<PathBuf> {
    if config
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("data"))
        && let Some(root) = config.parent()
    {
        let exe = root.join("current").join("rustyfiles.exe");
        if exe.is_file() && root.join(".portable").is_file() {
            return Some(exe);
        }
    }
    installed_exe_path().filter(|p| p.is_file())
}

fn scan_at(config: &Path, pipe_name: &str, directlook_pipe_name: &str, main_running: bool) -> Scan {
    let settings_path = config.join("settings.toml");
    let read = std::fs::read_to_string(&settings_path);
    let settings_present = settings_path.is_file();
    let settings_read = read.is_ok();
    let settings_text = read.unwrap_or_default();
    let settings = if settings_read {
        coredesk_core::rustyfiles::parse_settings(&settings_text)
    } else {
        RustyfilesSettings::default()
    };
    let exe_path = exe_for_config(config);
    let dock_running = send_pipe_command(pipe_name, "ping", std::time::Duration::from_millis(500))
        .unwrap_or(false);
    // The dock removes this file on a graceful stop, but a crash can leave it behind. Like
    // rustyfiles' own Dock page, trust it only while the dock pipe answers.
    let part_failures = if dock_running {
        settings_path
            .parent()
            .map(|dir| dir.join("dock-parts.txt"))
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| coredesk_core::rustyfiles::parse_part_failures(&text))
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    Scan {
        installed: exe_path.is_some() || settings_present || dock_running,
        settings_path,
        settings_present,
        settings_read,
        settings_text,
        settings,
        themes_dir: config.join("themes"),
        dock_running,
        main_running,
        dock_pipe_name: pipe_name.to_string(),
        directlook_pipe_name: directlook_pipe_name.to_string(),
        part_failures,
        exe_path,
    }
}

pub fn scan() -> Scan {
    let config = config_dir().unwrap_or_else(|| PathBuf::from("rustyfiles"));
    scan_at(
        &config,
        &dock_pipe_name(),
        &directlook_pipe_name(),
        main_running(),
    )
}

/// Atomically replaces a small text file by writing a sibling temporary file and renaming it.
/// The temporary file is in the same directory, as atomic renames require on Windows volumes.
pub fn atomic_write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let unique = format!(
        "{}.coredesk-{}-{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let temp = path.with_file_name(unique);
    std::fs::write(&temp, text)?;
    match std::fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            Err(error)
        }
    }
}

/// Keeps one untouched pre-CoreDesk copy next to rustyfiles' settings before the first write.
pub fn backup_settings_once(settings_path: &Path) -> std::io::Result<()> {
    let backup = settings_path.with_file_name("settings.toml.coredesk-backup");
    if backup.exists() {
        return backup.is_file().then_some(()).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "the rustyfiles settings backup path is not a file",
            )
        });
    }
    if settings_path.is_file() {
        std::fs::copy(settings_path, backup)?;
    }
    Ok(())
}

struct SettingsMutex(HANDLE, bool);

impl Drop for SettingsMutex {
    fn drop(&mut self) {
        // SAFETY: the handle was created by CreateMutexW and is owned here. Release is needed
        // only when WaitForSingleObject acquired it.
        unsafe {
            if self.1 {
                let _ = ReleaseMutex(self.0);
            }
            let _ = CloseHandle(self.0);
        }
    }
}

/// Serializes with rustyfiles' own settings writer. The name is the same documented local
/// mutex: `Local\rustyfiles-settings-<fnv1a(lowercase settings path)>`.
pub struct SettingsLock {
    _mutex: SettingsMutex,
}

pub fn lock_settings(settings_path: &Path, timeout_ms: u32) -> Option<SettingsLock> {
    let name = format!(
        r"Local\rustyfiles-settings-{:08x}",
        config_tag(settings_path)
    );
    let wide = to_wide(&name);
    // SAFETY: plain FFI calls. The mutex handle is owned by the guard and closed in Drop.
    let handle = unsafe { CreateMutexW(None, false, windows_core::PCWSTR(wide.as_ptr())) };
    if handle.0.is_null() {
        return None;
    }
    // SAFETY: `handle` is a live mutex handle owned above. rustyfiles counts WAIT_ABANDONED
    // as acquired too: it means the previous writer died while holding the mutex, so this
    // waiter now owns it and must serialize the file write rather than report it busy forever.
    let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
    let acquired = wait == WAIT_OBJECT_ZERO || wait == WAIT_ABANDONED;
    if !acquired {
        // SAFETY: owned handle, never acquired.
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    Some(SettingsLock {
        _mutex: SettingsMutex(handle, true),
    })
}

/// Writes one generated theme only when its bytes actually change. Returns whether it wrote.
/// The caller chooses the folder name because color updates ping-pong between two generated
/// names to defeat rustyfiles' same-name theme cache.
pub fn write_theme_if_changed(
    themes_dir: &Path,
    theme_name: &str,
    theme_toml: &str,
) -> std::io::Result<bool> {
    let path = theme_file_path(themes_dir, theme_name);
    if std::fs::read_to_string(&path).ok().as_deref() == Some(theme_toml) {
        return Ok(false);
    }
    atomic_write(&path, theme_toml)?;
    Ok(true)
}

pub fn theme_file_path(themes_dir: &Path, theme_name: &str) -> PathBuf {
    themes_dir.join(theme_name).join("theme.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-client byte pipe server shaped like rustyfiles' own: even a client that writes and
    /// closes immediately is still read. `PipeListener` is CoreDesk's stricter duplex IPC server
    /// and intentionally reports that closing state as an accept error, so it is not the right fake.
    fn pipe_message_server(
        name: &str,
    ) -> (
        std::thread::JoinHandle<()>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        use crate::bindings::{
            ConnectNamedPipe, CreateNamedPipeW, INVALID_HANDLE_VALUE, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        };
        use std::io::Read;
        use std::os::windows::io::FromRawHandle;

        const PIPE_ACCESS_INBOUND: u32 = 1;
        let name = name.to_string();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let wide = to_wide(&name);
            // SAFETY: `wide` is NUL-terminated and lives for the call; the handle is converted
            // into an owned File below and closed exactly once.
            let raw = unsafe {
                CreateNamedPipeW(
                    windows_core::PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_INBOUND,
                    (PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS)
                        as u32,
                    PIPE_UNLIMITED_INSTANCES as u32,
                    0,
                    64 * 1024,
                    0,
                    None,
                )
            };
            if raw == INVALID_HANDLE_VALUE || raw.0.is_null() {
                ready_tx.send(false).unwrap();
                return;
            }
            ready_tx.send(true).unwrap();
            // SAFETY: `raw` is our unconnected pipe instance. As in rustyfiles, the result is
            // deliberately ignored: a fast client may already be closing while its bytes are
            // still available to read.
            unsafe {
                let _ = ConnectNamedPipe(raw, None);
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
        assert!(
            ready_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
        );
        (server, rx)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "coredesk-rustyfiles-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dock_pipe_naming_matches_rustyfiles_session_contract() {
        assert_eq!(
            pipe_name_for("user", None, 1),
            r"\\.\pipe\rustyfiles-dock-user"
        );
        assert_eq!(
            pipe_name_for("user", None, 0),
            r"\\.\pipe\rustyfiles-dock-user",
            "session 0 keeps the legacy name so older rustyfiles copies still reach the dock"
        );
        assert_eq!(
            pipe_name_for("user", None, 2),
            r"\\.\pipe\rustyfiles-dock-user-s2"
        );
        assert_eq!(
            pipe_name_for("user", Some(Path::new(r"c:\test")), 1),
            r"\\.\pipe\rustyfiles-dock-user-4ac83bfb"
        );
        assert_eq!(
            pipe_name_for("user", Some(Path::new(r"c:\test")), 3),
            r"\\.\pipe\rustyfiles-dock-user-4ac83bfb-s3"
        );
        assert_eq!(main_mutex_name_for("user", None), r"Local\rustyfiles-user");
        assert_eq!(
            main_mutex_name_for("user", Some(Path::new(r"c:\test"))),
            r"Local\rustyfiles-user-4ac83bfb"
        );
        assert_eq!(
            directlook_pipe_name_for("user", None),
            r"\\.\pipe\directlook-user"
        );
        assert_eq!(
            directlook_pipe_name_for("user", Some(Path::new(r"c:\test"))),
            r"\\.\pipe\directlook-user-4ac83bfb"
        );
    }

    #[test]
    fn portable_data_dir_follows_rustyfiles_velopack_layout() {
        let dir = temp_dir("portable");
        let root = dir.join("copy");
        let current = root.join("current");
        std::fs::create_dir_all(&current).unwrap();
        let exe = current.join("rustyfiles.exe");
        assert_eq!(portable_data_dir_for(&exe), None);
        std::fs::write(&exe, "exe").unwrap();
        assert_eq!(portable_data_dir_for(&exe), None);
        std::fs::write(root.join(".portable"), "").unwrap();
        assert_eq!(portable_data_dir_for(&exe), Some(root.join("data")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_tag_matches_rustyfiles_fnv1a_contract() {
        assert_eq!(config_tag(Path::new(r"c:\test\settings.toml")), 0xe4140a0d);
        assert_eq!(
            config_tag(Path::new("a305")),
            0x0fa1f076,
            "the settings mutex name needs this leading zero"
        );
    }

    #[test]
    fn instance_config_tag_matches_rustyfiles_default_hasher_contract() {
        assert_eq!(instance_config_tag(Path::new("a305")), 0x5c527b22);
        assert_eq!(instance_config_tag(Path::new(r"c:\test")), 0x4ac83bfb);
    }

    #[test]
    fn pipe_commands_are_newline_framed_and_absence_is_false() {
        let name = format!(
            r"\\.\pipe\coredesk-rustyfiles-test-{}-pipe",
            std::process::id()
        );
        assert!(matches!(
            send_pipe_command(&name, "ping", std::time::Duration::from_millis(40)),
            Ok(false)
        ));

        let (server, rx) = pipe_message_server(&name);
        assert!(matches!(
            send_pipe_command(&name, "reload", std::time::Duration::from_millis(500)),
            Ok(true)
        ));
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            b"reload\n"
        );
        server.join().unwrap();
    }

    #[test]
    fn an_isolated_scan_reads_settings_and_part_failures() {
        let dir = temp_dir("scan");
        let settings = dir.join("settings.toml");
        std::fs::write(
            &settings,
            "dock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\nshell_hide_taskbar = true\n",
        )
        .unwrap();
        std::fs::write(dir.join("dock-parts.txt"), "desktop not-started\n").unwrap();
        let name = format!(
            r"\\.\pipe\coredesk-rustyfiles-test-{}-scan",
            std::process::id()
        );
        let (server, _messages) = pipe_message_server(&name);

        let scan = scan_at(&dir, &name, "directlook-test-pipe", false);
        assert!(!scan.main_running);
        assert!(scan.settings_present);
        assert!(scan.settings_read);
        assert!(scan.dock_running);
        assert!(scan.part_failures.contains(&RustyfilesPart::DesktopCover));
        assert!(scan.settings.part_runs(RustyfilesPart::DesktopCover));
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unusable_backup_path_is_an_error_not_a_successful_backup() {
        let dir = temp_dir("backup-blocked");
        let settings = dir.join("settings.toml");
        std::fs::write(&settings, "theme_folder = \"Mine\"\n").unwrap();
        std::fs::create_dir(dir.join("settings.toml.coredesk-backup")).unwrap();
        assert!(
            backup_settings_once(&settings).is_err(),
            "a directory cannot be the pristine backup copy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_replaces_an_existing_file() {
        let dir = temp_dir("atomic");
        let file = dir.join("settings.toml");
        atomic_write(&file, "one = 1\n").unwrap();
        atomic_write(&file, "one = 2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one = 2\n");
        assert_eq!(
            std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
                .count(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_write_is_idempotent() {
        let dir = temp_dir("theme");
        let theme = coredesk_core::rustyfiles::THEME_NAME;
        let refresh = coredesk_core::rustyfiles::THEME_NAME_REFRESH;
        assert!(write_theme_if_changed(&dir, theme, "[dark]\nwindow_bg = \"00000078\"\n").unwrap());
        assert!(
            !write_theme_if_changed(&dir, theme, "[dark]\nwindow_bg = \"00000078\"\n").unwrap()
        );
        assert!(write_theme_if_changed(&dir, theme, "[dark]\nwindow_bg = \"00000079\"\n").unwrap());
        assert!(
            write_theme_if_changed(&dir, refresh, "[dark]\nwindow_bg = \"0000007A\"\n").unwrap()
        );
        assert_eq!(
            theme_file_path(&dir, refresh),
            dir.join(refresh).join("theme.toml")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_mutex_can_be_acquired_and_reacquired() {
        let dir = temp_dir("lock");
        let file = dir.join("settings.toml");
        std::fs::write(&file, "a = true\n").unwrap();
        {
            let _guard = lock_settings(&file, 500).expect("first lock");
        }
        assert!(
            lock_settings(&file, 500).is_some(),
            "released lock reacquires"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_abandoned_settings_mutex_still_serializes_the_next_writer() {
        let dir = temp_dir("abandoned-lock");
        let file = dir.join("settings.toml");
        std::fs::write(&file, "a = true\n").unwrap();
        let name = format!(r"Local\rustyfiles-settings-{:08x}", config_tag(&file));
        let wide = crate::wide::to_wide(&name);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: the wide name lives for the call; the handle is sent back as a number
            // and closed by the parent after the mutex state has been observed.
            let handle = unsafe { CreateMutexW(None, true, windows_core::PCWSTR(wide.as_ptr())) };
            tx.send(handle.0 as isize).unwrap();
            // Exiting here without ReleaseMutex is exactly what a crashed rustyfiles writer
            // leaves behind: the next waiter receives WAIT_ABANDONED, not WAIT_OBJECT_0.
        });
        let orphan = rx.recv().unwrap();
        assert!(
            lock_settings(&file, 500).is_some(),
            "rustyfiles treats WAIT_ABANDONED as acquired; CoreDesk must do the same"
        );
        // SAFETY: `orphan` is the extra handle created above and is closed exactly once.
        unsafe {
            let _ = CloseHandle(HANDLE(orphan as *mut core::ffi::c_void));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
