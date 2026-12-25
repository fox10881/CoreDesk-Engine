//! rustyfiles coexistence policy on the UI thread.
//!
//! The bridge worker only reports facts. This module owns the user-visible consequence:
//! pausing exactly the CoreDesk surface whose shell ownership rustyfiles took, preserving the
//! user's configured setting underneath, and restoring it when ownership returns.

use super::*;
use crate::rustyfiles_bridge::{self, BridgeConfig, RustyfilesBridge};
use coredesk_core::rustyfiles::{RustyfilesConflict, RustyfilesObservation};
use coredesk_core::zones::{self, Zone, ZoneMode, ZoneSource, ZoneState, ZoneTransition};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct RustyfilesCompat {
    pub observation: Option<RustyfilesObservation>,
    pub yielded: BTreeSet<RustyfilesConflict>,
    live_wallpaper_notice_active: bool,
}

/// Runtime-only zone state — the until-restart snooze and the auto detectors' holds. The
/// persisted half of the user's choice lives in `settings.zones`; nothing here may survive a
/// crash, so nothing here is ever written down.
#[derive(Default)]
pub(super) struct ZoneRuntime {
    pub snoozed: bool,
    pub auto: BTreeSet<ZoneSource>,
}

impl App {
    /// The effective state of one zone: the persisted user mode, the runtime snooze and the
    /// live auto holds, composed on the fly so the settings file stays the single source of
    /// truth for the persisted half.
    pub(super) fn zone_state(&self, zone: Zone) -> ZoneState {
        let rt = self.zone_runtime.get(&zone);
        ZoneState {
            manual_off: self.state.config.settings.zones.mode(zone) == ZoneMode::Off,
            snoozed: rt.is_some_and(|r| r.snoozed),
            auto: rt.map(|r| r.auto.clone()).unwrap_or_default(),
        }
    }

    /// The one question every feature gate asks. Answered live, so applying the current
    /// settings after any state change naturally produces the zone-correct result.
    pub(super) fn zone_withdrawn(&self, zone: Zone) -> bool {
        self.zone_state(zone).withdrawn()
    }

    /// Snapshots every zone, runs the mutation, and reports the visible edges. The edges — not
    /// the inputs — decide both the shell work and the notifications, so a manual off followed
    /// by a rustyfiles claim correctly produces silence: nothing visible happened.
    fn recompute_zone_edges(
        &mut self,
        mutate: impl FnOnce(&mut Self),
    ) -> Vec<(Zone, ZoneTransition)> {
        let before: Vec<(Zone, ZoneState)> = Zone::ALL
            .into_iter()
            .map(|z| (z, self.zone_state(z)))
            .collect();
        mutate(self);
        let mut edges = Vec::new();
        for (zone, before_state) in before {
            let edge = zones::transition(&before_state, &self.zone_state(zone));
            if edge != ZoneTransition::Unchanged {
                edges.push((zone, edge));
            }
        }
        edges
    }

    /// Applies the mutation and every resulting edge. Returns the edges for the caller's
    /// notification decision — auto sources notify, the user's own clicks do not.
    pub(super) fn drive_zone_change(
        &mut self,
        mutate: impl FnOnce(&mut Self),
    ) -> Vec<(Zone, ZoneTransition)> {
        let edges = self.recompute_zone_edges(mutate);
        for (zone, edge) in edges.clone() {
            self.apply_zone_edge(zone, edge);
        }
        edges
    }

    pub(super) fn apply_zone_edge(&mut self, zone: Zone, edge: ZoneTransition) {
        match edge {
            ZoneTransition::Withdraw => {
                tracing::info!(?zone, "withdrawing CoreDesk zone");
                self.withdraw_zone(zone);
            }
            ZoneTransition::Resume => {
                tracing::info!(?zone, "resuming CoreDesk zone");
                self.resume_zone(zone);
            }
            ZoneTransition::Unchanged => {}
        }
    }

    /// The shell work of leaving a surface. Every apply path is gated, so for most zones
    /// withdrawal is simply re-applying the user's own settings — the gates turn them into
    /// the stock result. Only the visibility-driven surfaces need direct work here.
    fn withdraw_zone(&mut self, zone: Zone) {
        let settings = self.state.config.settings.clone();
        match zone {
            Zone::DesktopFences => {
                self.end_peek_now();
                if let Some(a) = self.anchor.borrow_mut().as_mut() {
                    a.set_compat_hidden(true);
                }
                self.apply_desktop_effect(&settings);
            }
            Zone::DesktopWallpaper => self.sync_video_wallpaper(),
            Zone::DesktopWidgets => {
                let clock = settings.clock_style.clone();
                let viz = settings.visualizer_style.clone();
                self.apply_clock_style(&clock);
                self.apply_visualizer_style(&viz);
            }
            Zone::Taskbar => {
                coredesk_platform::taskbar_styler::reset();
                let style = settings.taskbar_widget_style.clone();
                self.apply_taskbar_widget_style(&style);
                self.sync_native_band();
            }
            Zone::StartMenu => {
                let _ = coredesk_platform::start_menu::apply_start_menu_theme("");
            }
            Zone::NotificationCenter => {
                let _ = coredesk_platform::notification_center::apply("");
            }
            Zone::ExplorerWindows => self.apply_explorer_glass_projection(&settings, true),
        }
    }

    fn resume_zone(&mut self, zone: Zone) {
        let settings = self.state.config.settings.clone();
        match zone {
            Zone::DesktopFences => {
                if let Some(a) = self.anchor.borrow_mut().as_mut() {
                    a.set_compat_hidden(false);
                }
                self.apply_desktop_effect(&settings);
            }
            Zone::DesktopWallpaper => self.sync_video_wallpaper(),
            Zone::DesktopWidgets => {
                let clock = settings.clock_style.clone();
                let viz = settings.visualizer_style.clone();
                self.apply_clock_style(&clock);
                self.apply_visualizer_style(&viz);
            }
            Zone::Taskbar => {
                let _ = coredesk_platform::taskbar_styler::apply(&settings.taskbar_style);
                let style = settings.taskbar_widget_style.clone();
                self.apply_taskbar_widget_style(&style);
                self.sync_native_band();
            }
            Zone::StartMenu => {
                let _ = coredesk_platform::start_menu::apply_start_menu_theme(
                    &settings.start_menu_style,
                );
            }
            Zone::NotificationCenter => {
                let _ = coredesk_platform::notification_center::apply(
                    &settings.notification_center_style,
                );
            }
            Zone::ExplorerWindows => self.apply_explorer_glass_projection(&settings, false),
        }
    }

    /// The fe recipe as the zone state projects it: a withdrawn Explorer-windows zone writes
    /// the stock effect while every other material knob rides along untouched.
    fn apply_explorer_glass_projection(
        &mut self,
        settings: &coredesk_core::Settings,
        withdrawn: bool,
    ) {
        let _ = coredesk_platform::file_explorer_styler::apply_effect(
            &coredesk_platform::file_explorer_styler::FeGlassConfig {
                effect: if withdrawn {
                    ""
                } else {
                    settings.fe_effect.as_str()
                },
                clear_address: settings.fe_clear_address,
                clear_bar_bg: settings.fe_clear_bar_bg,
                clear_winui_bg: settings.fe_clear_winui_bg,
                show_line: settings.fe_show_line,
                light_rgba: settings.fe_light_rgba.as_str(),
                dark_rgba: settings.fe_dark_rgba.as_str(),
            },
        );
    }

    /// Zones withdrawn at launch must never come up for even a frame. The gates inside the
    /// apply paths already make the startup calls no-ops; what remains is the visibility-driven
    /// half (the fences' anchor) plus anything the first armed frame would otherwise paint.
    pub(super) fn apply_initial_zone_withdrawals(&mut self) {
        for zone in Zone::ALL {
            if self.zone_withdrawn(zone) {
                self.withdraw_zone(zone);
            }
        }
    }

    /// The zones page's dropdown: `active` / `off` / `untilRestart`. The snooze mutates first
    /// so the `off → untilRestart` path never resumes for a frame in between; the persisted
    /// half then rides the canonical settings write, whose own diff drives the manual edges.
    /// No notification: the user just clicked — the visible result is the confirmation.
    pub(super) fn set_zone_control(&mut self, zone: Zone, choice: &str) {
        let snooze = choice == "untilRestart";
        if self.zone_runtime.get(&zone).is_some_and(|r| r.snoozed) != snooze {
            self.drive_zone_change(|app| {
                app.zone_runtime.entry(zone).or_default().snoozed = snooze;
            });
        }
        let persisted = if choice == "off" {
            ZoneMode::Off
        } else {
            ZoneMode::Active
        };
        if self.state.config.settings.zones.mode(zone) != persisted {
            let mut new = self.state.config.settings.clone();
            new.zones.set(zone, persisted);
            self.apply_settings(new);
        }
        self.push_settings_state();
    }

    pub(super) fn start_rustyfiles_bridge(&mut self) {
        let config = BridgeConfig::from_settings(&self.state.config.settings);
        match RustyfilesBridge::start(self.control.hwnd().0 as isize, config) {
            Ok(bridge) => self.rustyfiles_bridge = Some(bridge),
            Err(error) => tracing::warn!(%error, "rustyfiles compatibility bridge did not start"),
        }
    }

    pub(super) fn sync_rustyfiles_bridge_config(&self) {
        if let Some(bridge) = &self.rustyfiles_bridge {
            bridge.configure(BridgeConfig::from_settings(&self.state.config.settings));
        }
    }

    pub(super) fn rustyfiles_yielded(&self, conflict: RustyfilesConflict) -> bool {
        self.state.config.settings.rustyfiles_integration
            && self.rustyfiles.yielded.contains(&conflict)
    }

    /// Video may stay alive under rustyfiles' desktop cover only when rustyfiles itself is
    /// providing the live-wallpaper host layer that makes its cover transparent there.
    fn rustyfiles_video_suspended(&self) -> bool {
        if !self.rustyfiles_yielded(RustyfilesConflict::Desktop) {
            return false;
        }
        !self
            .rustyfiles
            .observation
            .as_ref()
            .is_some_and(|o| o.live_wallpaper_transparent)
    }

    /// Video-wallpaper suspension is deliberately not part of the conflict enum: the desktop
    /// conflict always covers fences/effects, while the video is negotiated separately.
    pub(super) fn compat_video_suspended(&self) -> bool {
        // A user-withdrawn wallpaper zone suspends the video exactly like an opaque cover
        // does — same pause machinery, same resume path.
        self.zone_withdrawn(Zone::DesktopWallpaper) || self.rustyfiles_video_suspended()
    }

    pub(super) fn stop_rustyfiles_bridge(&mut self) {
        if let Some(mut bridge) = self.rustyfiles_bridge.take() {
            bridge.stop();
        }
    }

    pub(super) fn on_rustyfiles_compat(&mut self) {
        let Some(observation) = rustyfiles_bridge::take_latest() else {
            return;
        };
        tracing::info!(
            conflicts = ?observation.conflicts,
            color = ?observation.color_sync.state,
            "rustyfiles observation reached the shell thread"
        );
        let was_video_suspended = self.rustyfiles_video_suspended();
        let desired: BTreeSet<RustyfilesConflict> =
            if self.state.config.settings.rustyfiles_integration {
                observation.conflicts.iter().copied().collect()
            } else {
                BTreeSet::new()
            };
        self.rustyfiles.yielded = desired.clone();
        self.rustyfiles.observation = Some(observation);

        // The bridge is one auto source feeding the zone machine. Edges — not raw conflicts —
        // drive the shell work: a conflict claiming a zone the user already switched off moves
        // nothing, and a conflict leaving a zone still manually off resumes nothing.
        let zones_wanted = zones::zones_for_rustyfiles_conflicts(&desired);
        let edges = self.drive_zone_change(|app| {
            for zone in Zone::ALL {
                let rt = app.zone_runtime.entry(zone).or_default();
                if zones_wanted.contains(&zone) {
                    rt.auto.insert(ZoneSource::Rustyfiles);
                } else {
                    rt.auto.remove(&ZoneSource::Rustyfiles);
                }
            }
        });
        let paused: Vec<_> = edges
            .iter()
            .filter(|(_, e)| *e == ZoneTransition::Withdraw)
            .map(|(z, _)| *z)
            .collect();
        let resumed: Vec<_> = edges
            .iter()
            .filter(|(_, e)| *e == ZoneTransition::Resume)
            .map(|(z, _)| *z)
            .collect();
        if !paused.is_empty() {
            self.notify_zone_transition(&paused, true);
        }
        if !resumed.is_empty() {
            self.notify_zone_transition(&resumed, false);
        }

        // A negotiated transparent cover can arrive a poll after the desktop conflict did.
        // The conflict set does not change then, but the video's correct state does.
        let video_suspended = self.rustyfiles_video_suspended();
        if video_suspended != was_video_suspended {
            self.sync_video_wallpaper();
        }
        self.notice_live_wallpaper_negotiation();
        self.push_settings_state();
    }

    /// Opens a folder — or one item selected inside its folder — in the file manager the
    /// user actually sees. While rustyfiles takes over foreign Explorer windows, launching
    /// its own binary with the argument contract its catch itself uses to re-open a caught
    /// window skips the flash-and-close round trip entirely. Otherwise the shell's default
    /// verb decides, which is Explorer on a vanilla system. Returns whether any launch was
    /// actually initiated, so callers can keep their open-count bookkeeping honest.
    pub(super) fn open_in_file_manager(&self, target: &Path, select: bool) -> bool {
        if self.state.config.settings.rustyfiles_integration
            && let Some(observation) = &self.rustyfiles.observation
            && observation.catching_explorer
            && let Some(exe) = observation.exe_path.as_deref()
        {
            let mut command = std::process::Command::new(exe);
            if select {
                command.arg(format!("/select,{}", target.display()));
            } else {
                command.arg(target);
            }
            match command.spawn() {
                Ok(_) => {
                    tracing::info!(target = %target.display(), select, "opened through rustyfiles directly");
                    return true;
                }
                Err(e) => {
                    tracing::warn!(%e, "rustyfiles did not launch; falling back to the shell");
                }
            }
        }
        if select {
            use std::os::windows::process::CommandExt;
            // `/select,"<path>"`: quoted as a whole (what `arg` does once a space appears),
            // the argument makes Explorer open Documents instead.
            return std::process::Command::new(
                coredesk_platform::shell::system_root().join("explorer.exe"),
            )
            .raw_arg(format!("/select,\"{}\"", target.display()))
            .spawn()
            .is_ok();
        }
        match coredesk_platform::shell::shell_execute(target, None, None) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(%e, target = %target.display(), "shell folder open failed; trying explorer.exe");
                std::process::Command::new(
                    coredesk_platform::shell::system_root().join("explorer.exe"),
                )
                .arg(target)
                .spawn()
                .is_ok()
            }
        }
    }

    pub(super) fn zone_label(zone: Zone) -> String {
        match zone {
            Zone::DesktopFences => coredesk_core::i18n::text("栅栏和桌面效果").to_string(),
            Zone::DesktopWallpaper => coredesk_core::i18n::text("视频壁纸").to_string(),
            Zone::DesktopWidgets => coredesk_core::i18n::text("桌面小组件").to_string(),
            Zone::Taskbar => coredesk_core::i18n::text("任务栏样式").to_string(),
            Zone::StartMenu => coredesk_core::i18n::text("开始菜单样式").to_string(),
            Zone::NotificationCenter => coredesk_core::i18n::text("通知中心样式").to_string(),
            Zone::ExplorerWindows => coredesk_core::i18n::text("资源管理器背景效果").to_string(),
        }
    }

    fn notify_zone_transition(&self, zones: &[Zone], paused: bool) {
        let labels = zones
            .iter()
            .map(|z| Self::zone_label(*z))
            .collect::<Vec<_>>()
            .join(" / ");
        let text = if paused {
            coredesk_core::i18n::format(
                "rustyfiles Dock 正在管理同一外壳区域，CoreDesk 已暂停：{0}",
                &[labels],
            )
        } else {
            coredesk_core::i18n::format(
                "rustyfiles Dock 已不再管理该区域，CoreDesk 已恢复：{0}",
                &[labels],
            )
        };
        tracing::info!(paused, %text, "rustyfiles compatibility transition");
        if let Some(tray) = &self.tray {
            tray.show_info("CoreDesk Engine", &text, paused);
        }
    }

    fn notice_live_wallpaper_negotiation(&mut self) {
        let active = self.rustyfiles.observation.as_ref().is_some_and(|o| {
            o.live_wallpaper_transparent
                && o.live_wallpaper_owned
                && o.conflicts.contains(&RustyfilesConflict::Desktop)
        }) && self
            .state
            .config
            .settings
            .video_wallpaper_path
            .as_deref()
            .is_some_and(|p| !p.is_empty());
        if !active {
            self.rustyfiles.live_wallpaper_notice_active = false;
            return;
        }
        if std::mem::replace(&mut self.rustyfiles.live_wallpaper_notice_active, true) {
            return;
        }
        let text = coredesk_core::i18n::text(
            "为保持视频壁纸在 rustyfiles 桌面下可见，已启用 rustyfiles 的动态壁纸兼容层。",
        );
        tracing::info!("rustyfiles live-wallpaper compatibility enabled");
        if let Some(tray) = &self.tray {
            tray.show_info("CoreDesk Engine", text, false);
        }
    }

    /// The zones page's live data: every zone's user control, its effective withdrawal, and
    /// who auto-holds it. The dropdown binds to `control` — never to `withdrawn`, which is
    /// status text — so an auto yield never rewrites the user's own choice under their finger.
    pub(super) fn zones_status_json(&self) -> serde_json::Value {
        serde_json::json!(
            Zone::ALL
                .into_iter()
                .map(|z| {
                    let state = self.zone_state(z);
                    serde_json::json!({
                        "id": z.token(),
                        "control": state.control_token(),
                        "withdrawn": state.withdrawn(),
                        "autoSources": state.auto.iter().map(|s| s.token()).collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>()
        )
    }

    pub(super) fn rustyfiles_status_json(&self) -> serde_json::Value {
        let yielded: Vec<_> = self
            .rustyfiles
            .yielded
            .iter()
            .filter_map(|c| serde_json::to_value(c).ok())
            .collect();
        match &self.rustyfiles.observation {
            Some(observation) => serde_json::json!({
                "scanning": false,
                "installed": observation.installed,
                "settingsPresent": observation.settings_present,
                "settingsRead": observation.settings_read,
                "dockRunning": observation.dock_running,
                "conflicts": observation.conflicts,
                "yielded": yielded,
                "colorSync": observation.color_sync,
                "liveWallpaperTransparent": observation.live_wallpaper_transparent,
                "liveWallpaperOwned": observation.live_wallpaper_owned,
                "error": observation.error,
            }),
            None => serde_json::json!({
                "scanning": true,
                "installed": false,
                "settingsPresent": false,
                "settingsRead": false,
                "dockRunning": false,
                "conflicts": [],
                "yielded": yielded,
                "colorSync": coredesk_core::rustyfiles::RustyfilesColorSync::disabled(),
                "liveWallpaperTransparent": false,
                "liveWallpaperOwned": false,
                "error": null,
            }),
        }
    }
}
