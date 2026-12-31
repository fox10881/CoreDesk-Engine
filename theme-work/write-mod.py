content = """//! Shell-panel replacements — start menu, notification center, quick settings.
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

pub(crate) fn outline(
    s: &DrawingSession<'_>,
    r: Rect,
    radius: f32,
) -> windows_core::Result<()> {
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
"""
open('crates/app/src/panels/mod.rs', 'w', encoding='utf8', newline='').write(content)
print('mod.rs written')
