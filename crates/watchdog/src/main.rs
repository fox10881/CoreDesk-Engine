//! coredesk-watchdog: waits for the main process to exit and, if it died without restoring the
//! desktop icons (marker file still present), sends the "show desktop icons" toggle itself.
//! It also owns the native band's crash path: a `shell-state.json` next to the marker whose
//! host is the dead parent means Explorer's taskbar is hidden with nobody left to show it —
//! restore the recorded windows (a corrupt record sweeps: fail toward visible).
//!
//! Usage: `coredesk-watchdog <parent-pid> <marker-path>`

#![windows_subsystem = "windows"]

use coredesk_platform::{desktop, process, shell_icons, taskbar_hide, window};
use std::path::PathBuf;

/// One line in `watchdog.log` next to the marker: the guardian is otherwise invisible, and a
/// silent bail-out is indistinguishable from never having run. Best effort — never fatal.
fn logline(config_dir: &std::path::Path, line: &str) {
    use std::io::Write;
    let path = config_dir.join("watchdog.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{}] [pid {}] {}", now, std::process::id(), line);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(pid) = args.first().and_then(|a| a.parse::<u32>().ok()) else {
        return;
    };
    let Some(marker) = args.get(1).map(PathBuf::from) else {
        return;
    };
    let logdir = marker.parent().map(|p| p.to_path_buf());
    if let Some(d) = &logdir {
        logline(d, &format!("spawned, watching parent pid {pid}"));
    }

    // Block until the parent exits (or fails to open → it is already gone).
    let ready = format!("CoreDeskEngine.Guard.{}.{}", pid, std::process::id());
    process::wait_with_ready_signal(pid, Some(&ready));
    if let Some(d) = &logdir {
        logline(
            d,
            &format!("parent pid {pid} exited — entering restore logic"),
        );
    }

    // The taskbar restore never waits on the icon logic below: a hidden taskbar is the more
    // visible damage, and its record validation is independent of Explorer's desktop state.
    if let Some(config_dir) = marker.parent() {
        restore_hidden_taskbars(config_dir, pid);
    }

    if !marker.exists() {
        return; // clean shutdown restored the icons already
    }
    // Give Explorer a moment, then restore if still hidden. Explorer may be restarting or hung,
    // so keep trying for a while; if it never works the marker stays, and the next start adopts
    // the hidden icons and restores them at exit. A CoreDesk Engine started meanwhile takes them
    // over: the icons and the marker are its own then.
    let instance = coredesk_core::brand::var("COREDESK_INSTANCE").ok();
    let mutex = coredesk_core::brand::instance_mutex_name(instance.as_deref());
    std::thread::sleep(std::time::Duration::from_millis(300));
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if window::SingleInstance::is_held(&mutex) {
            return;
        }
        let restored = !shell_icons::desktop_icons_hidden()
            || desktop::resolve_icon_host(desktop::detect_generation()).is_some_and(|host| {
                shell_icons::set_desktop_icons_hidden(false, host.def_view, host.host)
                    == Some(false)
            });
        if restored {
            let _ = std::fs::remove_file(&marker);
            return;
        }
    }
}

/// Restores the hidden taskbar recorded next to the marker, but only when the record belongs
/// to the parent we watched: a newer CoreDesk that started in the meantime owns its own hide
/// (its live host pid fails the dead-host test, and a different host pid is not ours to undo).
fn restore_hidden_taskbars(config_dir: &std::path::Path, parent_pid: u32) {
    match taskbar_hide::read_state(config_dir) {
        Ok(None) => {
            logline(config_dir, "taskbar restore: no state file — nothing owed");
        }
        Ok(Some(state)) => {
            let dead = taskbar_hide::host_is_dead(&state);
            logline(
                config_dir,
                &format!(
                    "taskbar state: host_pid={} (mine {parent_pid}, match={}) pending_restore={} host_dead={dead} windows={}",
                    state.host_pid,
                    state.host_pid == parent_pid,
                    state.pending_restore,
                    state.windows.len()
                ),
            );
            if state.host_pid == parent_pid && state.pending_restore && dead {
                let restored = taskbar_hide::restore_records(&state.windows);
                logline(
                    config_dir,
                    &format!("restore_records → {restored} window(s) shown"),
                );
                taskbar_hide::clear_state(config_dir);
            } else {
                logline(
                    config_dir,
                    "taskbar restore: validation rejected — leaving state",
                );
            }
        }
        Err(e) => {
            logline(config_dir, &format!("taskbar state unreadable: {e}"));
            // A corrupt record means we cannot know what is hidden — fail toward visible.
            // But never sweep while a new instance is running: it owns the hide now, and its
            // state is simply unreadable to this build.
            let instance = coredesk_core::brand::var("COREDESK_INSTANCE").ok();
            let mutex = coredesk_core::brand::instance_mutex_name(instance.as_deref());
            if !window::SingleInstance::is_held(&mutex) && taskbar_hide::sweep_restore() > 0 {
                taskbar_hide::clear_state(config_dir);
            }
        }
    }
}
