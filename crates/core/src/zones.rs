//! Zone sovereignty — the surfaces of Windows CoreDesk touches, and the user's control over them.
//!
//! The coexistence model generalises what the rustyfiles bridge started: instead of one bridge
//! per competing program, CoreDesk declares every zone it touches and the user owns the decision
//! per zone. Auto-detection (the rustyfiles bridge today) is then just one *source* feeding the
//! same machinery — a program nobody wrote a bridge for is handled by the user flipping the zone
//! off by hand.
//!
//! Three controls per zone, exactly one of them persisted:
//!
//! * **active** — the default. Nothing changes for any existing configuration.
//! * **off** — persisted withdrawal. The zone's features never come up, not even for a frame at
//!   startup, until the user turns the zone back on.
//! * **until restart** — a runtime-only snooze: the zone withdraws now and the choice is never
//!   written to disk, so the next launch (even a crash-recovery one) starts active again.
//!
//! Auto yields are information, not control: they never write settings and never outlive the
//! detector that raised them. A zone is *withdrawn* when any of the three says so — manual off,
//! the snooze, or at least one live auto source.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A surface of Windows CoreDesk touches. Order is presentation order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Zone {
    /// Desktop icons layer: the fences, their rolls and the desktop effects behind them.
    DesktopFences,
    /// The video-wallpaper layer inside `WorkerW`.
    DesktopWallpaper,
    /// The desktop widgets — clock and visualizer hosts.
    DesktopWidgets,
    /// Explorer's taskbar: the injected XAML style and the band widget riding it.
    Taskbar,
    /// Start Menu XAML styling.
    StartMenu,
    /// Notification Center / Quick Settings XAML styling.
    NotificationCenter,
    /// File Explorer window glass (the `fe_*` recipe).
    ExplorerWindows,
}

impl Zone {
    pub const ALL: [Zone; 7] = [
        Zone::DesktopFences,
        Zone::DesktopWallpaper,
        Zone::DesktopWidgets,
        Zone::Taskbar,
        Zone::StartMenu,
        Zone::NotificationCenter,
        Zone::ExplorerWindows,
    ];

    /// Stable camelCase token for status payloads and logs (never shown to users).
    pub fn token(self) -> &'static str {
        match self {
            Zone::DesktopFences => "desktopFences",
            Zone::DesktopWallpaper => "desktopWallpaper",
            Zone::DesktopWidgets => "desktopWidgets",
            Zone::Taskbar => "taskbar",
            Zone::StartMenu => "startMenu",
            Zone::NotificationCenter => "notificationCenter",
            Zone::ExplorerWindows => "explorerWindows",
        }
    }

    pub fn from_token(token: &str) -> Option<Zone> {
        Zone::ALL.into_iter().find(|z| z.token() == token)
    }
}

/// The user's per-zone choice as written to disk. `UntilRestart` is deliberately absent here:
/// it is a runtime snooze that must not survive a crash, so it is never persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ZoneMode {
    #[default]
    Active,
    Off,
}

/// Per-zone user control, all seven explicit so a malformed or partial file degrades to active
/// zone by zone instead of dropping the whole table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, rename_all = "camelCase")]
pub struct ZoneSettings {
    pub desktop_fences: ZoneMode,
    pub desktop_wallpaper: ZoneMode,
    pub desktop_widgets: ZoneMode,
    pub taskbar: ZoneMode,
    pub start_menu: ZoneMode,
    pub notification_center: ZoneMode,
    pub explorer_windows: ZoneMode,
}

impl ZoneSettings {
    pub fn mode(&self, zone: Zone) -> ZoneMode {
        match zone {
            Zone::DesktopFences => self.desktop_fences,
            Zone::DesktopWallpaper => self.desktop_wallpaper,
            Zone::DesktopWidgets => self.desktop_widgets,
            Zone::Taskbar => self.taskbar,
            Zone::StartMenu => self.start_menu,
            Zone::NotificationCenter => self.notification_center,
            Zone::ExplorerWindows => self.explorer_windows,
        }
    }

    pub fn set(&mut self, zone: Zone, mode: ZoneMode) {
        match zone {
            Zone::DesktopFences => self.desktop_fences = mode,
            Zone::DesktopWallpaper => self.desktop_wallpaper = mode,
            Zone::DesktopWidgets => self.desktop_widgets = mode,
            Zone::Taskbar => self.taskbar = mode,
            Zone::StartMenu => self.start_menu = mode,
            Zone::NotificationCenter => self.notification_center = mode,
            Zone::ExplorerWindows => self.explorer_windows = mode,
        }
    }
}

/// `skip_serializing_if` helper: an all-active table writes nothing, so the config file of a
/// user who never opens the zones page stays exactly as it was.
pub fn zone_settings_is_default(zones: &ZoneSettings) -> bool {
    Zone::ALL.iter().all(|z| zones.mode(*z) == ZoneMode::Active)
}

/// Who is automatically holding a zone right now. Extensible: a future detector for another
/// shell tool is a new variant, and the zone machinery does not change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ZoneSource {
    /// The rustyfiles coexistence bridge — its Dock owns the surface.
    Rustyfiles,
}

impl ZoneSource {
    pub fn token(self) -> &'static str {
        match self {
            ZoneSource::Rustyfiles => "rustyfiles",
        }
    }
}

/// The effective state of one zone: what the user chose (persisted mode + runtime snooze) and
/// who is auto-holding it. Pure and total so every interaction rule is a testable function.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ZoneState {
    pub manual_off: bool,
    pub snoozed: bool,
    pub auto: BTreeSet<ZoneSource>,
}

impl ZoneState {
    /// The zone is withdrawn — CoreDesk must not touch the surface — when any control says so.
    pub fn withdrawn(&self) -> bool {
        self.manual_off || self.snoozed || !self.auto.is_empty()
    }

    /// The choice the zone's dropdown shows. Independent of auto yields: those are status text,
    /// never the user's control. `"active"` / `"off"` / `"untilRestart"` — the same tokens the
    /// settings page posts back.
    pub fn control_token(&self) -> &'static str {
        if self.snoozed {
            "untilRestart"
        } else if self.manual_off {
            "off"
        } else {
            "active"
        }
    }
}

/// Applying a user's dropdown choice to a zone's state. Returns the mode to persist:
/// `untilRestart` writes `Active` — the snooze is deliberately session-only, so a crash does not
/// strand the zone off — while `off` clears any live snooze (persisted off is the stronger word).
pub fn apply_control_choice(state: &mut ZoneState, choice: &str) -> ZoneMode {
    match choice {
        "off" => {
            state.manual_off = true;
            state.snoozed = false;
            ZoneMode::Off
        }
        "untilRestart" => {
            state.manual_off = false;
            state.snoozed = true;
            ZoneMode::Active
        }
        _ => {
            state.manual_off = false;
            state.snoozed = false;
            ZoneMode::Active
        }
    }
}

/// What a zone-state change means for the shell thread: enter withdrawal, leave it, or nothing
/// visible changed (a second auto source arriving while already withdrawn, the snooze ending
/// while a manual off still holds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneTransition {
    Withdraw,
    Resume,
    Unchanged,
}

pub fn transition(before: &ZoneState, after: &ZoneState) -> ZoneTransition {
    match (before.withdrawn(), after.withdrawn()) {
        (false, true) => ZoneTransition::Withdraw,
        (true, false) => ZoneTransition::Resume,
        _ => ZoneTransition::Unchanged,
    }
}

/// The rustyfiles bridge's view: which zones its conflicts auto-hold. The desktop conflict holds
/// the icons layer only — the video wallpaper is not yielded but negotiated (the transparent
/// cover keeps it alive), and widgets are untouched exactly as the original bridge behaved.
pub fn zones_for_rustyfiles_conflicts(
    conflicts: &BTreeSet<crate::rustyfiles::RustyfilesConflict>,
) -> BTreeSet<Zone> {
    use crate::rustyfiles::RustyfilesConflict as C;
    let mut zones = BTreeSet::new();
    for conflict in conflicts {
        match conflict {
            C::Desktop => {
                zones.insert(Zone::DesktopFences);
            }
            C::Taskbar => {
                zones.insert(Zone::Taskbar);
            }
            C::StartMenu => {
                zones.insert(Zone::StartMenu);
            }
            C::NotificationCenter => {
                zones.insert(Zone::NotificationCenter);
            }
        }
    }
    zones
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(manual: bool, snoozed: bool, auto: &[ZoneSource]) -> ZoneState {
        ZoneState {
            manual_off: manual,
            snoozed,
            auto: auto.iter().copied().collect(),
        }
    }

    #[test]
    fn withdrawal_is_the_union_of_every_control() {
        assert!(!state(false, false, &[]).withdrawn());
        assert!(state(true, false, &[]).withdrawn());
        assert!(state(false, true, &[]).withdrawn());
        assert!(state(false, false, &[ZoneSource::Rustyfiles]).withdrawn());
    }

    #[test]
    fn the_control_token_never_leaks_auto_yields() {
        // Auto-held but untouched by the user: the dropdown still says active — the yield is
        // status text, not the user's choice.
        assert_eq!(
            state(false, false, &[ZoneSource::Rustyfiles]).control_token(),
            "active"
        );
        assert_eq!(state(true, false, &[]).control_token(), "off");
        assert_eq!(state(false, true, &[]).control_token(), "untilRestart");
    }

    #[test]
    fn off_clears_the_snooze_but_the_snooze_persists_active() {
        let mut s = state(false, true, &[]);
        assert_eq!(apply_control_choice(&mut s, "off"), ZoneMode::Off);
        assert!(s.manual_off && !s.snoozed);

        let mut s = state(true, false, &[]);
        assert_eq!(
            apply_control_choice(&mut s, "untilRestart"),
            ZoneMode::Active
        );
        assert!(
            !s.manual_off && s.snoozed,
            "the file keeps active — the snooze is session-only"
        );

        let mut s = state(false, true, &[]);
        assert_eq!(apply_control_choice(&mut s, "active"), ZoneMode::Active);
        assert!(!s.manual_off && !s.snoozed);
    }

    #[test]
    fn transitions_fire_only_on_visible_edges() {
        let quiet = state(false, false, &[]);
        let held = state(false, false, &[ZoneSource::Rustyfiles]);
        assert_eq!(transition(&quiet, &held), ZoneTransition::Withdraw);
        assert_eq!(transition(&held, &quiet), ZoneTransition::Resume);
        // A manual off arriving while already auto-held changes nothing visible.
        let manual_too = state(true, false, &[ZoneSource::Rustyfiles]);
        assert_eq!(transition(&held, &manual_too), ZoneTransition::Unchanged);
        // And the auto source leaving afterwards still does not resume — the manual off holds.
        let manual_only = state(true, false, &[]);
        assert_eq!(
            transition(&manual_too, &manual_only),
            ZoneTransition::Unchanged
        );
    }

    #[test]
    fn rustyfiles_desktop_conflict_holds_the_icons_layer_only() {
        use crate::rustyfiles::RustyfilesConflict as C;
        let zones = zones_for_rustyfiles_conflicts(&[C::Desktop].into_iter().collect());
        assert!(zones.contains(&Zone::DesktopFences));
        assert!(
            !zones.contains(&Zone::DesktopWallpaper),
            "the video is negotiated, not yielded"
        );
        assert!(
            !zones.contains(&Zone::DesktopWidgets),
            "widgets were never hidden by the bridge"
        );
    }

    #[test]
    fn zone_settings_round_trip_and_default_active() {
        let mut zs = ZoneSettings::default();
        assert_eq!(zs.mode(Zone::Taskbar), ZoneMode::Active);
        zs.set(Zone::Taskbar, ZoneMode::Off);
        let json = serde_json::to_string(&zs).unwrap();
        let back: ZoneSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.mode(Zone::Taskbar), ZoneMode::Off);
        assert_eq!(back.mode(Zone::StartMenu), ZoneMode::Active);
        // A partial file degrades zone by zone instead of dropping the table.
        let partial: ZoneSettings = serde_json::from_str("{\"taskbar\":\"off\"}").unwrap();
        assert_eq!(partial.mode(Zone::Taskbar), ZoneMode::Off);
        assert_eq!(partial.mode(Zone::ExplorerWindows), ZoneMode::Active);
    }

    #[test]
    fn tokens_round_trip() {
        for zone in Zone::ALL {
            assert_eq!(Zone::from_token(zone.token()), Some(zone));
        }
        assert_eq!(Zone::from_token("nope"), None);
    }
}
