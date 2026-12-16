//! Pure rules for cooperating with rustyfiles.
//!
//! The Windows-specific half lives in `coredesk_platform::rustyfiles`; this module is kept
//! free of filesystem and Win32 calls so the compatibility policy can be tested exhaustively.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Name of the generated theme folder inside rustyfiles' `themes` directory.
pub const THEME_NAME: &str = "CoreDesk";
/// Second generated theme folder used as a ping-pong target. rustyfiles rereads a theme only
/// when the configured folder NAME changes; rewriting the same `theme.toml` is not enough for a
/// process that already loaded it.
pub const THEME_NAME_REFRESH: &str = "CoreDesk Refresh";
/// Unknown-to-rustyfiles ownership markers. Its merge-on-save writer preserves unknown keys.
pub const THEME_OWNER_KEY: &str = "_coredesk_theme_owner";
pub const PREVIOUS_THEME_KEY: &str = "_coredesk_previous_theme_folder";
pub const LIVE_WALLPAPER_OWNER_KEY: &str = "_coredesk_live_wallpaper_owner";

/// Whether a theme folder name is one of the two names CoreDesk generates and owns.
pub fn is_generated_theme_name(name: &str) -> bool {
    name == THEME_NAME || name == THEME_NAME_REFRESH
}

/// The other generated theme folder. Alternating names makes rustyfiles' `themes::set` see a
/// real setting change and therefore reload the palette instead of keeping its cached `Theme`.
pub fn alternate_theme_name(name: &str) -> &'static str {
    if name == THEME_NAME_REFRESH {
        THEME_NAME
    } else {
        THEME_NAME_REFRESH
    }
}

/// Chooses where the next generated palette goes. A non-generated selection activates the
/// canonical folder; an active generated folder is reused when its bytes already match, and
/// otherwise the write goes to its counterpart so the folder-name change forces a reread.
pub fn target_theme_name(current_folder: &str, current_theme_matches: bool) -> &'static str {
    if is_generated_theme_name(current_folder) {
        if current_theme_matches {
            if current_folder == THEME_NAME_REFRESH {
                THEME_NAME_REFRESH
            } else {
                THEME_NAME
            }
        } else {
            alternate_theme_name(current_folder)
        }
    } else {
        THEME_NAME
    }
}

/// A shell part rustyfiles can own while its dock runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RustyfilesPart {
    DesktopCover,
    Taskbar,
    WinKey,
    Switcher,
    TrayHost,
}

/// CoreDesk surfaces that must yield while a corresponding rustyfiles part owns the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RustyfilesConflict {
    /// rustyfiles' desktop cover owns the icon/desktop layer.
    Desktop,
    /// Explorer's taskbar is hidden and replaced by rustyfiles Dock.
    Taskbar,
    /// The Windows key opens rustyfiles' Start panel instead of Windows Start.
    StartMenu,
    /// rustyfiles owns notification/control-centre entry points.
    NotificationCenter,
}

/// The small top-level subset of `settings.toml` the compatibility bridge needs.
///
/// Missing booleans are kept as `Option` because rustyfiles has a migration rule in which an
/// unnamed part can mean "held off" in files that predate its one-switch Dock migration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RustyfilesSettings {
    pub dock_enabled: bool,
    pub dock_one_switch: Option<bool>,
    /// Whether the key existed at all, even with an invalid value. rustyfiles collects the
    /// legacy unnamed-parts list only when the key is absent, so presence is migration evidence.
    pub dock_one_switch_present: bool,
    pub shell_desktop_cover: Option<bool>,
    pub shell_hide_taskbar: Option<bool>,
    pub shell_win_key: Option<bool>,
    pub shell_own_switcher: Option<bool>,
    pub shell_tray_host: Option<bool>,
    pub dock_own_start: Option<bool>,
    pub dock_own_control_centre: Option<bool>,
    pub dock_own_notifications: Option<bool>,
    pub desktop_live_wallpaper: Option<bool>,
    pub catch_explorer_windows: Option<bool>,
    pub theme_folder: String,
    pub backdrop: String,
    pub theme_owner: bool,
    pub previous_theme_folder: Option<String>,
    pub live_wallpaper_owner: bool,
}

fn bool_value(text: &str) -> Option<bool> {
    match text.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Unquotes the small subset of TOML basic strings rustyfiles writes for these keys.
/// Malformed escape sequences are kept literally rather than failing the whole settings read;
/// a wrong theme path is safer than losing every conflict signal.
pub fn parse_toml_string(text: &str) -> Option<String> {
    let text = text.trim();
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Some(out)
}

fn top_level_assignment(line: &str) -> Option<(&str, &str)> {
    if line.starts_with('[') || line.starts_with('#') || line.starts_with(char::is_whitespace) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    (!key.is_empty()).then_some((key, value.trim()))
}

/// Parses the needed top-level keys. Tables and nested arrays are deliberately ignored: the
/// keys here are scalar top-level settings in rustyfiles' writer, and a partial answer is more
/// useful than rejecting a large evolving settings file.
pub fn parse_settings(text: &str) -> RustyfilesSettings {
    let mut out = RustyfilesSettings::default();
    for line in text.lines() {
        // A column-zero '[' starts a table in the writer's output. Indented '[' lines are
        // nested arrays and remain part of the top-level scalar scan, where they match nothing.
        if line.starts_with('[') {
            break;
        }
        let Some((key, value)) = top_level_assignment(line) else {
            continue;
        };
        match key {
            "dock_enabled" => out.dock_enabled = bool_value(value).unwrap_or(false),
            "dock_one_switch" => {
                out.dock_one_switch = bool_value(value);
                out.dock_one_switch_present = true;
            }
            // rustyfiles' lenient reader treats an invalid value for one of these safety-critical
            // part switches as an explicit false: a typo must never install a keyboard hook or hide
            // the taskbar. Presence therefore matters here, unlike the ordinary optional keys.
            "shell_desktop_cover" => {
                out.shell_desktop_cover = Some(bool_value(value).unwrap_or(false))
            }
            "shell_hide_taskbar" => {
                out.shell_hide_taskbar = Some(bool_value(value).unwrap_or(false))
            }
            "shell_win_key" => out.shell_win_key = Some(bool_value(value).unwrap_or(false)),
            "shell_own_switcher" => {
                out.shell_own_switcher = Some(bool_value(value).unwrap_or(false))
            }
            "shell_tray_host" => out.shell_tray_host = Some(bool_value(value).unwrap_or(false)),
            "dock_own_start" => out.dock_own_start = bool_value(value),
            "dock_own_control_centre" => out.dock_own_control_centre = bool_value(value),
            "dock_own_notifications" => out.dock_own_notifications = bool_value(value),
            "desktop_live_wallpaper" => out.desktop_live_wallpaper = bool_value(value),
            "catch_explorer_windows" => out.catch_explorer_windows = bool_value(value),
            "theme_folder" => out.theme_folder = parse_toml_string(value).unwrap_or_default(),
            "backdrop" => out.backdrop = parse_toml_string(value).unwrap_or_default(),
            THEME_OWNER_KEY => out.theme_owner = parse_toml_string(value).is_some_and(|v| v == "1"),
            PREVIOUS_THEME_KEY => out.previous_theme_folder = parse_toml_string(value),
            LIVE_WALLPAPER_OWNER_KEY => {
                out.live_wallpaper_owner = parse_toml_string(value).is_some_and(|v| v == "1")
            }
            _ => {}
        }
    }
    out
}

impl RustyfilesSettings {
    fn legacy_holds_unnamed_parts_off(&self) -> bool {
        // rustyfiles' migration: a file with the dock on but no one-switch marker holds every
        // part it does not explicitly name off. Once the marker exists — even as false or as
        // an invalid value — the migration is considered already handled and a missing key
        // follows the part's default (on).
        self.dock_enabled && !self.dock_one_switch_present
    }

    fn part_own_value(&self, part: RustyfilesPart) -> bool {
        let explicit = match part {
            RustyfilesPart::DesktopCover => self.shell_desktop_cover,
            RustyfilesPart::Taskbar => self.shell_hide_taskbar,
            RustyfilesPart::WinKey => self.shell_win_key,
            RustyfilesPart::Switcher => self.shell_own_switcher,
            RustyfilesPart::TrayHost => self.shell_tray_host,
        };
        explicit.unwrap_or(!self.legacy_holds_unnamed_parts_off())
    }

    /// Matches rustyfiles' `dock::parts::runs`: the dock master switch and no part override.
    pub fn part_runs(&self, part: RustyfilesPart) -> bool {
        self.dock_enabled && self.part_own_value(part)
    }
}

/// Parses `dock-parts.txt`, the dock process's runtime fault report. The file exists only to
/// report parts that should run but could not start, so a future unknown reason still means the
/// known part is not owning its shell surface.
pub fn parse_part_failures(text: &str) -> BTreeSet<RustyfilesPart> {
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let Some(token) = words.next() else {
            continue;
        };
        if words.next().is_none() {
            continue;
        }
        let part = match token {
            "desktop" => Some(RustyfilesPart::DesktopCover),
            "taskbar" => Some(RustyfilesPart::Taskbar),
            "winkey" => Some(RustyfilesPart::WinKey),
            "switcher" => Some(RustyfilesPart::Switcher),
            "tray" => Some(RustyfilesPart::TrayHost),
            _ => None,
        };
        if let Some(part) = part {
            out.insert(part);
        }
    }
    out
}

/// Computes which CoreDesk surfaces should yield. `dock_running` is runtime truth: settings
/// alone do not mean the parts are on screen yet, and a stopping dock should end the yield.
pub fn desired_conflicts(
    settings: &RustyfilesSettings,
    dock_running: bool,
) -> BTreeSet<RustyfilesConflict> {
    desired_conflicts_with_failures(settings, dock_running, &BTreeSet::new())
}

/// [`desired_conflicts`] with the dock's own part-failure report applied. A part that failed to
/// start never took custody, so pausing CoreDesk then would hand the user a dead zone instead of
/// coexistence.
pub fn desired_conflicts_with_failures(
    settings: &RustyfilesSettings,
    dock_running: bool,
    failures: &BTreeSet<RustyfilesPart>,
) -> BTreeSet<RustyfilesConflict> {
    let mut out = BTreeSet::new();
    if !dock_running {
        return out;
    }
    if settings.part_runs(RustyfilesPart::DesktopCover)
        && !failures.contains(&RustyfilesPart::DesktopCover)
    {
        out.insert(RustyfilesConflict::Desktop);
    }
    if settings.part_runs(RustyfilesPart::Taskbar) && !failures.contains(&RustyfilesPart::Taskbar) {
        out.insert(RustyfilesConflict::Taskbar);
    }
    if settings.part_runs(RustyfilesPart::WinKey)
        && !failures.contains(&RustyfilesPart::WinKey)
        && settings.dock_own_start.unwrap_or(true)
    {
        out.insert(RustyfilesConflict::StartMenu);
    }
    if settings.dock_enabled
        && (settings.dock_own_notifications.unwrap_or(true)
            || settings.dock_own_control_centre.unwrap_or(true))
    {
        out.insert(RustyfilesConflict::NotificationCenter);
    }
    out
}

/// What the theme-folder handoff should do on this poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemePlan {
    /// Select the generated theme and remember what the user had before. `adopt` means a
    /// generated name was already selected without ownership metadata, so there is no
    /// meaningful previous theme. `target` is the generated folder this activation must select;
    /// it can be the refresh counterpart when a color update must force rustyfiles to reread.
    Activate {
        previous: String,
        adopt: bool,
        target: String,
    },
    /// Color sync is off: restore the recorded previous selection and clear ownership metadata.
    Restore { previous: String },
    /// The user moved away from our theme while it was active. Do not fight that choice.
    UserOverride,
    /// Color sync is off and ownership metadata is stale because the user already moved away.
    ClearMetadata,
    /// No write is needed.
    Keep,
}

pub fn theme_plan(
    current_folder: &str,
    owner: bool,
    previous_folder: Option<&str>,
    want_active: bool,
    desired_folder: &str,
) -> ThemePlan {
    if want_active {
        if current_folder == desired_folder {
            if owner {
                ThemePlan::Keep
            } else {
                ThemePlan::Activate {
                    previous: String::new(),
                    adopt: true,
                    target: desired_folder.to_string(),
                }
            }
        } else if owner && is_generated_theme_name(current_folder) {
            // The selection is still ours and only the ping-pong target changed. Preserve the
            // original previous-theme memory verbatim instead of recording a generated folder
            // as if it had been the user's own choice.
            ThemePlan::Activate {
                previous: previous_folder.unwrap_or_default().to_string(),
                adopt: false,
                target: desired_folder.to_string(),
            }
        } else if owner {
            ThemePlan::UserOverride
        } else {
            let generated = is_generated_theme_name(current_folder);
            ThemePlan::Activate {
                previous: if generated {
                    String::new()
                } else {
                    current_folder.to_string()
                },
                adopt: generated,
                target: desired_folder.to_string(),
            }
        }
    } else if owner {
        if is_generated_theme_name(current_folder) {
            ThemePlan::Restore {
                previous: previous_folder.unwrap_or_default().to_string(),
            }
        } else {
            ThemePlan::ClearMetadata
        }
    } else {
        ThemePlan::Keep
    }
}

/// Action for the live-wallpaper compatibility switch in rustyfiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveWallpaperAction {
    /// Set `desktop_live_wallpaper = true` and mark that CoreDesk did it.
    Enable,
    /// CoreDesk previously enabled it and the need ended: restore `false` and clear the mark.
    DisableOwned,
    /// Only clear a stale ownership mark (the user already returned it to false).
    ClearOwnership,
    Nothing,
}

pub fn live_wallpaper_action(current: bool, owner: bool, needed: bool) -> LiveWallpaperAction {
    if needed {
        // A false while the need persists is respected: it may be a deliberate user choice.
        // Rewriting it every poll would fight the user inside their own settings UI.
        if !current && !owner {
            LiveWallpaperAction::Enable
        } else {
            LiveWallpaperAction::Nothing
        }
    } else if owner {
        if current {
            LiveWallpaperAction::DisableOwned
        } else {
            LiveWallpaperAction::ClearOwnership
        }
    } else {
        LiveWallpaperAction::Nothing
    }
}

// ---------------------------------------------------------------------------
// Top-level TOML editing

fn canonical_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let code = c as u32;
                if code <= 0xFFFF {
                    out.push_str(&format!("\\u{code:04X}"));
                } else {
                    out.push_str(&format!("\\U{code:08X}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn replace_top_level(text: &str, key: &str, value: Option<String>) -> String {
    let mut rows: Vec<Option<String>> = text.lines().map(|line| Some(line.to_string())).collect();
    let had_final_newline = text.ends_with('\n') || text.is_empty();
    let insert_at = rows
        .iter()
        .flatten()
        .position(|line| line.starts_with('['))
        .unwrap_or(rows.len());
    let replacement = value.map(|value| format!("{key} = {value}"));
    let mut in_top_level = true;
    let mut written = false;
    for row in &mut rows {
        let Some(line) = row.as_deref() else {
            continue;
        };
        if line.starts_with('[') {
            in_top_level = false;
            continue;
        }
        if !in_top_level || !top_level_assignment(line).is_some_and(|(k, _)| k == key) {
            continue;
        }
        if replacement.is_some() && !written {
            *row = replacement.clone();
            written = true;
        } else {
            *row = None;
        }
    }
    if let Some(replacement) = replacement
        && !written
    {
        rows.insert(insert_at, Some(replacement));
    }
    let mut out = rows
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if had_final_newline && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn set_top_level_string(text: &str, key: &str, value: &str) -> String {
    replace_top_level(text, key, Some(canonical_string(value)))
}

pub fn set_top_level_bool(text: &str, key: &str, value: bool) -> String {
    replace_top_level(
        text,
        key,
        Some(if value { "true".into() } else { "false".into() }),
    )
}

pub fn remove_top_level_key(text: &str, key: &str) -> String {
    replace_top_level(text, key, None)
}

/// State of the safe color bridge as reported to the app and settings page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustyfilesColorSync {
    pub state: RustyfilesColorState,
    pub restart_required: bool,
    pub theme_path: Option<String>,
    pub error: Option<String>,
}

impl RustyfilesColorSync {
    pub fn disabled() -> Self {
        Self {
            state: RustyfilesColorState::Disabled,
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RustyfilesColorState {
    #[default]
    Disabled,
    /// Sync is enabled but CoreDesk's Explorer material is off.
    NoEffect,
    /// The generated theme is selected in rustyfiles.
    Active,
    /// The generated files were written but the user moved rustyfiles to another theme.
    UserOverride,
    Error,
}

/// One observation of the rustyfiles world, produced off the UI thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustyfilesObservation {
    pub installed: bool,
    pub settings_present: bool,
    pub settings_read: bool,
    pub dock_running: bool,
    pub conflicts: Vec<RustyfilesConflict>,
    pub color_sync: RustyfilesColorSync,
    pub live_wallpaper_transparent: bool,
    pub live_wallpaper_owned: bool,
    /// The main file-manager process is up and its settings ask it to take over foreign
    /// Explorer windows. Folders opened through rustyfiles' own binary then skip the
    /// flash-and-close round trip the catch would otherwise put them through.
    #[serde(default)]
    pub catching_explorer: bool,
    /// The binary behind the scanned configuration, for opening folders without the catch's
    /// flash-and-close round trip.
    #[serde(default)]
    pub exe_path: Option<std::path::PathBuf>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_parse_top_level_scalars_and_stop_at_tables() {
        let parsed = parse_settings(
            "dock_enabled = true\nshell_hide_taskbar = false\ntheme_folder = \"My Theme\"\n\
             window = [\n  1.0,\n]\n\n[columns]\nshell_desktop_cover = false\n",
        );
        assert!(parsed.dock_enabled);
        assert_eq!(parsed.shell_hide_taskbar, Some(false));
        assert_eq!(parsed.theme_folder, "My Theme");
        assert_eq!(
            parsed.shell_desktop_cover, None,
            "table keys are not top-level settings"
        );
    }

    #[test]
    fn dock_part_status_marks_failed_parts_not_runtime_ownership() {
        let failures = parse_part_failures(
            "desktop not-started\ntaskbar guard-missing\nwinkey hook-refused\nfuture future-reason\n",
        );
        assert!(failures.contains(&RustyfilesPart::DesktopCover));
        assert!(failures.contains(&RustyfilesPart::Taskbar));
        assert!(failures.contains(&RustyfilesPart::WinKey));
        assert!(!failures.contains(&RustyfilesPart::TrayHost));

        let settings = parse_settings(
            "dock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\n\
             shell_hide_taskbar = true\nshell_win_key = true\ndock_own_start = true\n",
        );
        let conflicts = desired_conflicts_with_failures(&settings, true, &failures);
        assert!(!conflicts.contains(&RustyfilesConflict::Desktop));
        assert!(!conflicts.contains(&RustyfilesConflict::Taskbar));
        assert!(!conflicts.contains(&RustyfilesConflict::StartMenu));
    }

    #[test]
    fn a_stopping_or_disabled_dock_owns_no_shell_surface() {
        let settings = parse_settings(
            "dock_enabled = false\ndock_one_switch = true\ndock_own_notifications = true\n",
        );
        assert!(
            desired_conflicts(&settings, true).is_empty(),
            "the pipe can outlive the settings switch for a moment; the file is the switch"
        );
    }

    #[test]
    fn invalid_shell_part_values_hold_that_part_off_like_rustyfiles() {
        let parsed = parse_settings(
            "dock_enabled = true\ndock_one_switch = true\nshell_hide_taskbar = \"yes\"\n",
        );
        assert_eq!(
            parsed.shell_hide_taskbar,
            Some(false),
            "rustyfiles' lenient settings reader turns an invalid part value into false"
        );
        assert!(!parsed.part_runs(RustyfilesPart::Taskbar));
    }

    #[test]
    fn unnamed_parts_follow_rustyfiles_one_switch_migration_rule() {
        let legacy = parse_settings("dock_enabled = true\n");
        assert!(!legacy.part_runs(RustyfilesPart::Taskbar));
        assert!(!legacy.part_runs(RustyfilesPart::DesktopCover));

        let migrated = parse_settings("dock_enabled = true\ndock_one_switch = true\n");
        assert!(migrated.part_runs(RustyfilesPart::Taskbar));
        assert!(migrated.part_runs(RustyfilesPart::DesktopCover));

        let held = parse_settings(
            "dock_enabled = true\ndock_one_switch = true\nshell_hide_taskbar = false\n",
        );
        assert!(!held.part_runs(RustyfilesPart::Taskbar));

        let explicit_marker = parse_settings("dock_enabled = true\ndock_one_switch = false\n");
        assert!(
            explicit_marker.part_runs(RustyfilesPart::Taskbar),
            "a present marker means the one-switch migration already happened"
        );
        let invalid_marker = parse_settings("dock_enabled = true\ndock_one_switch = \"yes\"\n");
        assert!(
            invalid_marker.part_runs(RustyfilesPart::Taskbar),
            "rustyfiles only collects unnamed legacy parts when the marker key is absent"
        );
    }

    #[test]
    fn conflict_matrix_maps_only_owned_shell_surfaces() {
        let settings = parse_settings(
            "dock_enabled = true\ndock_one_switch = true\nshell_desktop_cover = true\n\
             shell_hide_taskbar = true\nshell_win_key = true\ndock_own_start = true\n\
             dock_own_notifications = true\n",
        );
        let conflicts = desired_conflicts(&settings, true);
        assert!(conflicts.contains(&RustyfilesConflict::Desktop));
        assert!(conflicts.contains(&RustyfilesConflict::Taskbar));
        assert!(conflicts.contains(&RustyfilesConflict::StartMenu));
        assert!(conflicts.contains(&RustyfilesConflict::NotificationCenter));
        assert!(desired_conflicts(&settings, false).is_empty());
    }

    #[test]
    fn theme_folder_handoff_does_not_fight_a_user_override() {
        assert_eq!(
            theme_plan("User Theme", false, None, true, THEME_NAME),
            ThemePlan::Activate {
                previous: "User Theme".into(),
                adopt: false,
                target: THEME_NAME.into(),
            }
        );
        assert_eq!(
            theme_plan("User Theme", true, Some("Older"), true, THEME_NAME),
            ThemePlan::UserOverride
        );
        assert_eq!(
            theme_plan(THEME_NAME, true, Some("Older"), false, THEME_NAME),
            ThemePlan::Restore {
                previous: "Older".into()
            }
        );
        assert_eq!(
            theme_plan("User Theme", true, Some("Older"), false, THEME_NAME),
            ThemePlan::ClearMetadata
        );
    }

    #[test]
    fn generated_theme_names_rotate_to_force_rustyfiles_to_reread_colors() {
        assert!(is_generated_theme_name(THEME_NAME));
        assert!(is_generated_theme_name(THEME_NAME_REFRESH));
        assert!(!is_generated_theme_name("User Theme"));
        assert_eq!(alternate_theme_name(THEME_NAME), THEME_NAME_REFRESH);
        assert_eq!(alternate_theme_name(THEME_NAME_REFRESH), THEME_NAME);
        assert_eq!(target_theme_name(THEME_NAME, true), THEME_NAME);
        assert_eq!(target_theme_name(THEME_NAME, false), THEME_NAME_REFRESH);
        assert_eq!(target_theme_name(THEME_NAME_REFRESH, false), THEME_NAME);
        assert_eq!(target_theme_name("User Theme", false), THEME_NAME);

        assert_eq!(
            theme_plan(THEME_NAME, true, Some("Older"), true, THEME_NAME_REFRESH),
            ThemePlan::Activate {
                previous: "Older".into(),
                adopt: false,
                target: THEME_NAME_REFRESH.into(),
            },
            "rotation is still one owned activation and must not overwrite the user's theme memory"
        );
        assert_eq!(
            theme_plan(THEME_NAME_REFRESH, true, Some("Older"), false, THEME_NAME),
            ThemePlan::Restore {
                previous: "Older".into()
            },
            "both generated names are CoreDesk-owned for restore"
        );
        assert_eq!(
            theme_plan(THEME_NAME, false, None, true, THEME_NAME_REFRESH),
            ThemePlan::Activate {
                previous: String::new(),
                adopt: true,
                target: THEME_NAME_REFRESH.into(),
            },
            "adopting a stale generated folder must not remember that artifact as the user's theme"
        );
    }

    #[test]
    fn live_wallpaper_enablement_is_owned_and_reversible() {
        assert_eq!(
            live_wallpaper_action(false, false, true),
            LiveWallpaperAction::Enable
        );
        assert_eq!(
            live_wallpaper_action(false, true, true),
            LiveWallpaperAction::Nothing
        );
        assert_eq!(
            live_wallpaper_action(true, true, false),
            LiveWallpaperAction::DisableOwned
        );
        assert_eq!(
            live_wallpaper_action(false, true, false),
            LiveWallpaperAction::ClearOwnership
        );
        assert_eq!(
            live_wallpaper_action(true, false, false),
            LiveWallpaperAction::Nothing
        );
    }

    #[test]
    fn toml_editor_escapes_control_characters_in_valid_toml() {
        let edited = set_top_level_string("", "theme_folder", "bad\u{1}\u{1f600}");
        assert!(
            edited.contains("theme_folder = \"bad\\u0001\u{1f600}\""),
            "{edited}"
        );
        assert!(
            !edited.contains("\\u{"),
            "Rust escape syntax is not valid TOML: {edited}"
        );
    }

    #[test]
    fn toml_editor_replaces_only_top_level_keys() {
        let input = "theme_folder = \"Old\"\n[columns]\ntheme_folder = \"not this\"\n";
        let edited = set_top_level_string(input, "theme_folder", "CoreDesk");
        assert!(edited.starts_with("theme_folder = \"CoreDesk\"\n"));
        assert!(edited.contains("[columns]\ntheme_folder = \"not this\""));

        let inserted = set_top_level_bool(
            "a = true\n[columns]\nx = 1\n",
            "desktop_live_wallpaper",
            true,
        );
        assert!(inserted.contains("desktop_live_wallpaper = true\n[columns]"));

        let removed = remove_top_level_key(
            "x = 1\nowner = \"1\"\n[columns]\nowner = \"kept\"\n",
            "owner",
        );
        assert!(!removed.starts_with("x = 1\nowner"));
        assert!(removed.contains("[columns]\nowner = \"kept\""));
    }
}
