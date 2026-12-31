//! Shell-panel replacements — start menu, notification center, quick settings.
//!
//! One source tree serves both the production band (`coredesk` binary) and
//! the standalone design-lab example (`examples/taskbar-preview.rs`, which
//! includes this module through `#[path]`). Keep every cross-module reference
//! `super::`-relative so both compilation roots resolve identically.

pub mod center;
pub mod controls;
pub mod feed;
pub mod popup;

use coredesk_render::{ColorF, DrawingSession, GradientStop, Rect, RoundedRect, Vector2};

/// Resolves a shell-style category file for `id`, falling back to the
/// repository's own style catalog when the user catalog lacks the style.
pub fn style_path(category: &str, id: &str) -> std::path::PathBuf {
    coredesk_core::styles_fs::resolve_file(category, id).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../styles")
            .join(category)
            .join(format!("{id}.json"))
    })
}

/// Start-menu pin persistence: a plain JSON array of shortcut/exe paths
/// beside the product configuration — the same atomicity standards as the
/// config itself are overkill for a list that a right-click can rebuild.
pub fn load_start_pins(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read(dir.join("shell-start-pins.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .map(std::path::PathBuf::from)
        .collect()
}

/// Writes the pin list — best effort: a right-click never reports errors,
/// and a failed write simply means the pins revert next session.
pub fn save_start_pins(dir: &std::path::Path, pins: &[std::path::PathBuf]) {
    let strings: Vec<String> = pins
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if let Ok(json) = serde_json::to_vec_pretty(&strings) {
        let _ = std::fs::write(dir.join("shell-start-pins.json"), json);
    }
}

pub fn theme_json(path: &std::path::Path) -> serde_json::Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(serde_json::Value::Null)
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

pub(crate) fn outline(s: &DrawingSession<'_>, r: Rect, radius: f32) -> windows_core::Result<()> {
    // The panel edge: the system accent bleeding in from the top, fading to a
    // neutral grey at the bottom — the themed shell's signature border.
    let accent = crate::accent::system_accent_alpha(0.9);
    let brush = s.create_linear_gradient(
        Vector2::new(0., r.top),
        Vector2::new(0., r.bottom),
        &[
            GradientStop::new(0., accent),
            GradientStop::new(1., ColorF::new(0.31, 0.31, 0.33, 0.55)),
        ],
    )?;
    s.draw_rounded_rect(&RoundedRect::uniform(r, radius), &brush, 0.8);
    Ok(())
}
