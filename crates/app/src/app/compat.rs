//! rustyfiles coexistence policy on the UI thread.
//!
//! The bridge worker only reports facts. This module owns the user-visible consequence:
//! pausing exactly the CoreDesk surface whose shell ownership rustyfiles took, preserving the
//! user's configured setting underneath, and restoring it when ownership returns.

use super::*;
use crate::rustyfiles_bridge::{self, BridgeConfig, RustyfilesBridge};
use coredesk_core::rustyfiles::{RustyfilesConflict, RustyfilesObservation};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct RustyfilesCompat {
    pub observation: Option<RustyfilesObservation>,
    pub yielded: BTreeSet<RustyfilesConflict>,
    live_wallpaper_notice_active: bool,
}

impl App {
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
        self.rustyfiles_video_suspended()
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
        let before = std::mem::replace(&mut self.rustyfiles.yielded, desired.clone());
        self.rustyfiles.observation = Some(observation);

        let added: Vec<_> = desired.difference(&before).copied().collect();
        let removed: Vec<_> = before.difference(&desired).copied().collect();
        for conflict in &added {
            self.pause_for_rustyfiles(*conflict);
        }
        for conflict in &removed {
            self.resume_from_rustyfiles(*conflict);
        }
        if !added.is_empty() {
            self.notify_rustyfiles_transition(&added, true);
        }
        if !removed.is_empty() {
            self.notify_rustyfiles_transition(&removed, false);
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

    fn pause_for_rustyfiles(&mut self, conflict: RustyfilesConflict) {
        tracing::info!(?conflict, "pausing CoreDesk surface for rustyfiles");
        match conflict {
            RustyfilesConflict::Desktop => {
                self.end_peek_now();
                if let Some(a) = self.anchor.borrow_mut().as_mut() {
                    a.set_compat_hidden(true);
                }
                let mut paused = self.state.config.settings.clone();
                paused.desktop_effect = "none".into();
                self.apply_desktop_effect(&paused);
                self.sync_video_wallpaper();
            }
            RustyfilesConflict::Taskbar => {
                coredesk_platform::taskbar_styler::reset();
                let style = self.state.config.settings.taskbar_widget_style.clone();
                self.apply_taskbar_widget_style(&style);
            }
            RustyfilesConflict::StartMenu => {
                let _ = coredesk_platform::start_menu::apply_start_menu_theme("");
            }
            RustyfilesConflict::NotificationCenter => {
                let _ = coredesk_platform::notification_center::apply("");
            }
        }
    }

    fn resume_from_rustyfiles(&mut self, conflict: RustyfilesConflict) {
        tracing::info!(?conflict, "resuming CoreDesk surface after rustyfiles");
        let settings = self.state.config.settings.clone();
        match conflict {
            RustyfilesConflict::Desktop => {
                if let Some(a) = self.anchor.borrow_mut().as_mut() {
                    a.set_compat_hidden(false);
                }
                self.apply_desktop_effect(&settings);
                self.sync_video_wallpaper();
            }
            RustyfilesConflict::Taskbar => {
                let _ = coredesk_platform::taskbar_styler::apply(&settings.taskbar_style);
                let style = settings.taskbar_widget_style.clone();
                self.apply_taskbar_widget_style(&style);
            }
            RustyfilesConflict::StartMenu => {
                let _ = coredesk_platform::start_menu::apply_start_menu_theme(
                    &settings.start_menu_style,
                );
            }
            RustyfilesConflict::NotificationCenter => {
                let _ = coredesk_platform::notification_center::apply(
                    &settings.notification_center_style,
                );
            }
        }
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

    fn conflict_label(conflict: RustyfilesConflict) -> String {
        match conflict {
            RustyfilesConflict::Desktop => coredesk_core::i18n::text("栅栏和桌面效果").to_string(),
            RustyfilesConflict::Taskbar => coredesk_core::i18n::text("任务栏样式").to_string(),
            RustyfilesConflict::StartMenu => coredesk_core::i18n::text("开始菜单样式").to_string(),
            RustyfilesConflict::NotificationCenter => {
                coredesk_core::i18n::text("通知中心样式").to_string()
            }
        }
    }

    fn notify_rustyfiles_transition(&self, conflicts: &[RustyfilesConflict], paused: bool) {
        let labels = conflicts
            .iter()
            .map(|c| Self::conflict_label(*c))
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
