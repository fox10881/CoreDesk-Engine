//! System accent colour — the shell's panels and the band must follow the
//! user's Windows personalization, not a hardcoded brand hue. Read through
//! WinRT `UISettings` (documented, stable) with the classic blue as fallback
//! when the API is unavailable.

use coredesk_render::ColorF;

/// The user's accent colour at full opacity — callers choose their own alpha.
pub fn system_accent() -> ColorF {
    let color = windows::UI::ViewManagement::UISettings::new()
        .and_then(|ui| ui.GetColorValue(windows::UI::ViewManagement::UIColorType::Accent))
        .ok();
    color
        .map(|c| ColorF::new(c.R as f32 / 255., c.G as f32 / 255., c.B as f32 / 255., 1.))
        .unwrap_or(ColorF::new(0.04, 0.43, 0.76, 1.))
}

/// The accent at a specific alpha — the common use-site shape.
pub fn system_accent_alpha(alpha: f32) -> ColorF {
    let mut color = system_accent();
    color.a = alpha;
    color
}
