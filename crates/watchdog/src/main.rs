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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(pid) = args.first().and_then(|a| a.parse::<u32>().ok()) else {
        return;
    };
    let Some(marker) = args.get(1).map(PathBuf::from) else {
        return;
    };

    // Block until the parent exits (or fails to open → it is already gone).
    process::wait_for_process_exit(pid);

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
        Ok(None) => {}
        Ok(Some(state)) => {
            if state.host_pid == parent_pid
                && state.pending_restore
                && taskbar_hide::host_is_dead(&state)
            {
                taskbar_hide::restore_records(&state.windows);
                taskbar_hide::clear_state(config_dir);
            }
        }
        Err(_) => {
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
