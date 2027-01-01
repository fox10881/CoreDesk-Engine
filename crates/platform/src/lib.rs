//! Thin, safe-ish wrappers over the Win32 / DWM / OLE / shell APIs CoreDesk Engine needs.
//!
//! All `unsafe` in the project lives in this crate and in `coredesk-render`. Every
//! unsafe block carries a `// SAFETY:` note. The generated `bindings` module is private;
//! other crates use the wrappers exported here.

#![allow(clippy::missing_safety_doc)]

#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    clippy::missing_transmute_annotations,
    clippy::useless_transmute,
    clippy::too_many_arguments,
    dead_code,
    unused_imports
)]
mod bindings;
// Windows.Services.Store, kept apart from `bindings` (tools/bindgen/store.txt).
#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    clippy::missing_transmute_annotations,
    clippy::useless_transmute,
    clippy::useless_conversion,
    dead_code,
    unused_imports
)]
mod store_bindings;

#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    clippy::missing_transmute_annotations,
    clippy::useless_transmute,
    dead_code,
    unused_imports
)]
#[allow(clippy::useless_conversion)]
mod capture_bindings;
mod gpu_wallpaper;
// Windows.Win32.Media.Audio — WASAPI loopback capture (tools/bindgen/wasapi.txt).
#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    clippy::missing_transmute_annotations,
    clippy::useless_transmute,
    clippy::useless_conversion,
    clippy::too_many_arguments,
    dead_code,
    unused_imports
)]
mod wasapi_bindings;
#[allow(
    non_snake_case,
    non_upper_case_globals,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    clippy::missing_transmute_annotations,
    clippy::useless_transmute,
    clippy::useless_conversion,
    clippy::too_many_arguments,
    dead_code,
    unused_imports
)]
mod wmf_bindings;

pub mod autostart;
pub mod backdrop_probe;
pub mod bluetooth;
pub mod clipboard;
pub mod com;
pub mod compat_report;
pub mod crashlog;
pub mod d2d;
pub mod desktop;
pub mod dispatcher;
pub mod dragdrop;
pub mod dwm;
pub mod edit;
pub mod file_explorer_styler;
pub mod filedialog;
pub mod fileinfo;
pub mod fonts;
pub mod frameclock;
pub mod frameless;
pub mod hash;
pub mod hotkey;
pub mod hotspot;
pub mod http;
pub mod layered;
pub mod live_wallpaper;
pub mod live_wallpaper_still;
pub mod locale;
pub mod memstats;
pub mod monitors;
pub mod msg;
pub mod nightlight;
pub mod notification_center;
pub mod paint;
pub mod perf_probe;
pub mod pipe;
pub mod power;
pub mod process;
pub mod quicklook;
pub mod rawinput;
pub mod rustyfiles;
pub mod shell;
pub mod shell_icons;
pub mod shell_launcher;
pub mod shell_menu;
pub mod shell_notify;
pub mod start_menu;
pub mod status;
pub mod store;
pub mod sysparams;
pub mod tap;
pub mod taskbar_area;
pub mod taskbar_hide;
pub mod taskbar_styler;
pub mod taskenum;
pub mod theme;
pub mod tooltip;
pub mod tray;
pub mod tray_wire;
pub mod trayhost;
pub mod trayicon_pixels;
pub mod wallpaper;
pub mod wasapi;
pub mod watcher;
pub mod wide;
pub mod window;
pub mod winevent;
pub mod wlan;
pub mod wmf_transcode;
pub mod wmf_wallpaper;

pub use bindings::{HWND, POINT, RECT};
pub use windows_core::{Error, Result};

/// Raw pointer form of an `HWND`, for interop with the windows-* crates.
pub fn hwnd_ptr(hwnd: HWND) -> *mut core::ffi::c_void {
    hwnd.0
}
