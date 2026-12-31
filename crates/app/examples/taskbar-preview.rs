//! Run independently with cargo run -p coredesk --example taskbar-preview.
//! Right-click anywhere on the preview to dismiss it.
#![windows_subsystem = "windows"]

#[allow(dead_code)]
#[path = "../src/accent.rs"]
mod accent;

#[allow(dead_code)]
#[path = "../src/band.rs"]
mod band;

use coredesk_platform::{HWND, com::OleGuard, window};
use coredesk_render::RenderStack;
use std::rc::Rc;

#[allow(dead_code)]
#[path = "../src/panels/mod.rs"]
mod panels;

const STYLE_ID: &str = "Phantom Blade Zero";

struct Preview {
    pins: Rc<std::cell::RefCell<Vec<std::path::PathBuf>>>,
    popup: std::cell::RefCell<Option<panels::popup::Popup>>,
    class: window::WindowClass,
    stack: Rc<RenderStack>,
}

impl band::BandEvents for Preview {
    fn preview_panel(&self, bar: HWND, kind: band::PreviewPanel) {
        let Ok(mut slot) = self.popup.try_borrow_mut() else {
            return;
        };
        let old = slot.take();
        let toggle = old
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.window.is_visible());
        drop(old);
        if !toggle {
            *slot = panels::popup::Popup::open(
                &self.class,
                &self.stack,
                bar,
                kind,
                self.pins.clone(),
                STYLE_ID,
                None,
            )
            .ok();
        }
    }

    fn window_gone(&self, _: HWND) {
        window::post_quit(0);
    }

    fn device_lost(&self) {
        window::post_quit(1);
    }
}

fn main() -> windows_core::Result<()> {
    let Some(_instance) = window::SingleInstance::acquire("CoreDeskEngine.TaskbarPreview") else {
        return Ok(());
    };
    window::set_process_dpi_awareness_v2();
    let _ole = OleGuard::init()?;
    let class = band::BandHost::register_class()?;
    let stack = Rc::new(RenderStack::new()?);
    let preview = Preview {
        pins: Default::default(),
        stack: stack.clone(),
        class: window::WindowClass::register("CoreDeskEngine.PreviewPanel", Default::default())?,
        popup: Default::default(),
    };
    let host = band::BandHost::new(class, stack, preview);
    let root = coredesk_platform::shell::roaming_appdata()
        .unwrap_or_default()
        .join("CoreDeskEngine")
        .join("Styles");
    coredesk_core::styles_fs::set_user_styles_root(root);
    let path = panels::style_path(coredesk_core::styles_fs::TASKBAR_DIR, STYLE_ID);
    let style = coredesk_core::band_style::distill(&panels::theme_json(&path));
    let image = style
        .start_image
        .as_ref()
        .map(|name| path.with_file_name(name));
    // Read the user's shortcut folder without modifying Windows' pin store.
    let links = coredesk_platform::shell::roaming_appdata()
        .and_then(|dir| {
            dir.join("Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar")
                .read_dir()
                .ok()
        })
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
        .collect();
    host.preview(style, image, links)?;
    if host.is_open() {
        let ttl = std::env::var("COREDESK_PREVIEW_TTL_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(120_000);
        window::quit_after(ttl);
        let code = window::run_message_loop();
        host.close();
        if code != 0 {
            std::process::exit(code);
        }
    }
    Ok(())
}
