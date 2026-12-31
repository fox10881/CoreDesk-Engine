//! Run independently with cargo run -p coredesk --example taskbar-preview.
//! Right-click anywhere on the preview to dismiss it.
#![windows_subsystem = "windows"]

#[allow(dead_code)]
#[path = "../src/band.rs"]
mod band;
#[path = "pbz/center.rs"]
mod center;
#[path = "pbz/controls.rs"]
mod controls;
#[path = "pbz/feed.rs"]
mod feed;

use coredesk_platform::{HWND, com::OleGuard, window};
use coredesk_render::RenderStack;
use std::rc::Rc;

fn theme_path(category: &str) -> std::path::PathBuf {
    const ID: &str = "Phantom Blade Zero";
    coredesk_core::styles_fs::resolve_file(category, ID).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../styles")
            .join(category)
            .join(format!("{ID}.json"))
    })
}

fn theme(path: &std::path::Path) -> serde_json::Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[path = "pbz/panels.rs"]
mod panels;

struct Preview {
    pins: Rc<std::cell::RefCell<Vec<std::path::PathBuf>>>,
    popup: std::cell::RefCell<Option<panels::Popup>>,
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
            *slot =
                panels::Popup::open(&self.class, &self.stack, bar, kind, self.pins.clone()).ok();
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
    let path = theme_path(coredesk_core::styles_fs::TASKBAR_DIR);
    let style = coredesk_core::band_style::distill(&theme(&path));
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

/// Trims `text` with an ellipsis until it lays out inside `max_height` at `width`
/// — the shell's own notification/caption rule, so no glyph is ever clipped
/// mid-stroke by the card edge.
pub(crate) fn ellipsize(
    text: &str,
    format: &coredesk_render::TextFormat,
    width: f32,
    max_height: f32,
) -> String {
    let mut out = text.to_string();
    while out.len() > 3
        && coredesk_render::TextLayout::new(&out, format, width, 1000.)
            .is_ok_and(|l| l.metrics().height > max_height)
    {
        if out.ends_with('…') {
            out.pop();
        }
        out.pop();
        out.push('…');
    }
    out
}

fn outline(
    s: &coredesk_render::DrawingSession<'_>,
    r: coredesk_render::Rect,
    radius: f32,
) -> windows_core::Result<()> {
    use coredesk_render::{ColorF, GradientStop, RoundedRect, Vector2};
    let brush = s.create_linear_gradient(
        Vector2::new(0., r.top),
        Vector2::new(0., r.bottom),
        &[
            GradientStop::new(0., ColorF::new(0.757, 0.153, 0.176, 0.9)),
            GradientStop::new(1., ColorF::new(0.31, 0.31, 0.33, 0.55)),
        ],
    )?;
    s.draw_rounded_rect(&RoundedRect::uniform(r, radius), &brush, 0.8);
    Ok(())
}
