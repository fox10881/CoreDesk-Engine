//! Native-band theme conversion: reads a taskbar style's `styleConstants` +
//! `targetStyles` (the Windhawk-derived catalog format, see [`crate::taskbar_themes`])
//! and distils them into the handful of semantic roles the native band renders
//! (design: `docs/NATIVE_TASKBAR.md` §4). Conversion is role-level, never
//! pixel-perfect-XAML: materials become a tint/opacity/blur triple, the border
//! brush becomes a gradient edge line, and the start button keeps its themed
//! image when the style supplies one.
//!
//! Everything here is pure parsing — no filesystem, no Win32 — so the whole
//! conversion table is unit-tested. Resolving image names to paths is the
//! caller's job (the style's folder decides), keeping this module portable.

use std::collections::HashMap;

/// A resolved style constant. `Acrylic` unifies the catalog's two blur
/// notations (`<WindhawkBlur BlurAmount TintColor TintOpacity>` and
/// `<AcrylicBrush TintColor TintOpacity>`) — the band cares about tint,
/// opacity and blur strength, not about which brush class authored them.
#[derive(Clone, Debug, PartialEq)]
pub enum Material {
    Transparent,
    /// A plain `#RRGGBB` / `#AARRGGBB` color (rgba bytes).
    Solid([u8; 4]),
    Acrylic {
        tint: [u8; 3],
        opacity: f32,
        blur: u32,
    },
    /// Vertical gradient as (offset 0..1, rgba) stops, sorted by offset.
    Gradient(Vec<(f32, [u8; 4])>),
    /// `<ImageBrush ImageSource="…">` — the file name as written, unresolved.
    Image(String),
    /// Anything we do not model (vector paths, glyph brushes, …).
    Unknown,
}

/// The band's semantic palette, distilled from one taskbar style.
#[derive(Clone, Debug, PartialEq)]
pub struct BandStyle {
    /// Bar background material (`$Background` resolved). `Transparent` when
    /// the style never themes the bar itself.
    pub bar: Material,
    /// `$AccentColor` tint — running indicators, active states.
    pub accent: [u8; 3],
    /// `$ActiveColor` tint — the pressed/active button fill.
    pub active: [u8; 3],
    /// `$OverlayColor` tint — hover fill.
    pub overlay: [u8; 3],
    /// Opacity the style gives its accent acrylic (1.0 when not an acrylic).
    pub accent_opacity: f32,
    /// Edge gradient stops of `$BorderBrush` (empty when the style has no
    /// border brush) — the band draws them as its top hairline.
    pub border: Vec<(f32, [u8; 4])>,
    /// `$R1` corner radius in DIPs.
    pub radius: f32,
    /// Themed start-button image file name (as written in the style) when the
    /// style skins the start button with an `ImageBrush`.
    pub start_image: Option<String>,
    /// Start button width in DIPs (`Width=` on the start target, else 48).
    pub start_width: f32,
    /// Clock/tray ink. Light when the bar material is dark, dark when light —
    /// same rule Windows itself applies to taskbar text.
    pub ink_light: bool,
}

impl Default for BandStyle {
    /// The un-themed band: dark translucent bar, Windows-blue accent — what a
    /// style-less configuration should look like (close to stock Windows 11).
    fn default() -> Self {
        Self {
            bar: Material::Acrylic {
                tint: [0x10, 0x10, 0x12],
                opacity: 0.72,
                blur: 20,
            },
            accent: [0x4C, 0x8C, 0xF5],
            active: [0x2F, 0x5F, 0xC8],
            overlay: [0x2A, 0x2A, 0x2E],
            accent_opacity: 0.9,
            border: vec![],
            radius: 6.0,
            start_image: None,
            start_width: 48.0,
            ink_light: true,
        }
    }
}

/// Parses `#RRGGBB` / `#AARRGGBB` (with or without the `#`) into rgba bytes.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let hex = s.trim().trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    match hex.len() {
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 0xFF]),
        8 => Some([byte(2)?, byte(4)?, byte(6)?, byte(0)?]),
        _ => None,
    }
}

/// Reads one XML-ish attribute (`Key="value"`) out of a brush element.
fn attr<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=\"");
    let start = text.find(&pat)? + pat.len();
    let end = text[start..].find('"')? + start;
    Some(&text[start..end])
}

/// Parses one constant *value* (the right side of `Key=…`) into a material.
/// `$ref` resolution happens in [`resolve`], not here.
pub fn parse_material(value: &str) -> Material {
    let v = value.trim();
    if v.eq_ignore_ascii_case("transparent") || v.is_empty() {
        return Material::Transparent;
    }
    if let Some(rgba) = parse_color(v) {
        return Material::Solid(rgba);
    }
    if v.starts_with("<WindhawkBlur") || v.starts_with("<AcrylicBrush") {
        let tint = attr(v, "TintColor")
            .and_then(|c| {
                let rgba = parse_color(c)?;
                // #AARRGGBB: the alpha byte is the authored opacity when the
                // brush omits TintOpacity (WindhawkBlur's `#14xxxxxx` idiom).
                Some((rgba, c.trim_start_matches('#').len() == 8))
            })
            .map(|(rgba, had_alpha)| {
                let explicit = attr(v, "TintOpacity").and_then(|o| o.parse::<f32>().ok());
                let opacity = explicit.unwrap_or(if had_alpha {
                    rgba[3] as f32 / 255.0
                } else {
                    1.0
                });
                (rgba, opacity)
            });
        let blur = attr(v, "BlurAmount")
            .and_then(|b| b.parse::<u32>().ok())
            .unwrap_or(if v.starts_with("<AcrylicBrush") {
                30
            } else {
                15
            });
        if let Some((rgba, opacity)) = tint {
            return Material::Acrylic {
                tint: [rgba[0], rgba[1], rgba[2]],
                opacity,
                blur,
            };
        }
        return Material::Unknown;
    }
    if v.starts_with("<LinearGradientBrush") {
        let mut stops: Vec<(f32, [u8; 4])> = Vec::new();
        let mut rest = v;
        while let Some(pos) = rest.find("<GradientStop") {
            rest = &rest[pos..];
            let end = rest.find("/>").map(|e| e + 2).unwrap_or(rest.len());
            let tag = &rest[..end];
            if let (Some(c), Some(o)) = (attr(tag, "Color"), attr(tag, "Offset")) {
                if let (Some(rgba), Ok(off)) = (parse_color(c), o.parse::<f32>()) {
                    stops.push((off, rgba));
                }
            }
            rest = &rest[end.min(rest.len())..];
        }
        stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        return if stops.is_empty() {
            Material::Unknown
        } else {
            Material::Gradient(stops)
        };
    }
    if v.starts_with("<ImageBrush") {
        if let Some(src) = attr(v, "ImageSource") {
            return Material::Image(src.to_string());
        }
        return Material::Unknown;
    }
    Material::Unknown
}

/// Splits the catalog's `styleConstants` lines into a key→raw-value map.
pub fn constant_map(lines: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

/// Resolves a possibly-`$ref` constant name through the map (cycle-guarded),
/// returning the final raw value.
pub fn resolve<'a>(name: &str, map: &'a HashMap<String, String>) -> Option<&'a str> {
    let mut key = name.trim_start_matches('$');
    for _ in 0..8 {
        let value = map.get(key)?;
        if let Some(next) = value.trim().strip_prefix('$') {
            // `$Other` — follow the chain.
            key = next.trim();
        } else {
            return Some(value.as_str());
        }
    }
    None
}

/// Resolves a constant to its material through the `$ref` chain.
pub fn resolve_material(name: &str, map: &HashMap<String, String>) -> Material {
    resolve(name, map)
        .map(parse_material)
        .unwrap_or(Material::Unknown)
}

fn tint_of(m: &Material) -> Option<([u8; 3], f32)> {
    match m {
        Material::Acrylic { tint, opacity, .. } => Some((*tint, *opacity)),
        Material::Solid([r, g, b, a]) => Some(([*r, *g, *b], *a as f32 / 255.0)),
        _ => None,
    }
}

fn luminance(rgb: [u8; 3]) -> f32 {
    0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32
}

/// The start-button extraction rule: a target mentioning `StartButton` whose
/// `Background…` style references an `$image` constant gives the band its
/// themed start glyph; `Width=` on the start target sizes the button.
fn start_button(
    targets: &[serde_json::Value],
    map: &HashMap<String, String>,
) -> (Option<String>, f32) {
    let mut image = None;
    let mut width = 48.0f32;
    for ts in targets {
        let target = ts["target"].as_str().unwrap_or("");
        if !target.contains("StartButton") {
            continue;
        }
        for style in ts["styles"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let Some(line) = style.as_str() else { continue };
            if let Some(w) = line.strip_prefix("Width=") {
                if let Ok(w) = w.trim().parse::<f32>() {
                    width = w;
                }
            }
            if line.starts_with("Background") {
                if let Some((_, reference)) = line.split_once(":=") {
                    if let Some(name) = reference.trim().strip_prefix('$') {
                        if let Material::Image(src) = resolve_material(name, map) {
                            image = Some(src);
                        }
                    }
                }
            }
        }
    }
    (image, width)
}

/// Distils a taskbar-style payload (`theme(id)` JSON) into the band palette.
/// Missing pieces fall back per-role from [`BandStyle::default`], so a sparse
/// style still yields a coherent bar.
pub fn distill(theme: &serde_json::Value) -> BandStyle {
    let mut out = BandStyle::default();
    let lines: Vec<String> = theme["styleConstants"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if lines.is_empty() {
        return out;
    }
    let map = constant_map(&lines);

    if let Some(raw) = resolve("Background", &map) {
        out.bar = parse_material(raw);
    }
    for (key, slot) in [
        ("AccentColor", &mut out.accent),
        ("ActiveColor", &mut out.active),
        ("OverlayColor", &mut out.overlay),
    ] {
        if let Some((tint, _)) = tint_of(&resolve_material(key, &map)) {
            *slot = tint;
        }
    }
    if let Some((_, opacity)) = tint_of(&resolve_material("AccentColor", &map)) {
        out.accent_opacity = opacity.clamp(0.0, 1.0);
    }
    if let Material::Gradient(stops) = resolve_material("BorderBrush", &map) {
        out.border = stops;
    }
    if let Some(raw) = map.get("R1") {
        if let Ok(r) = raw.trim().parse::<f32>() {
            out.radius = r;
        }
    }
    if let Some(targets) = theme["targetStyles"].as_array() {
        let (image, width) = start_button(targets, &map);
        out.start_image = image;
        out.start_width = width;
    }
    // Ink: the bar's dominant darkness decides, exactly like Windows' own logic.
    out.ink_light = match &out.bar {
        Material::Acrylic { tint, opacity, .. } => {
            // A translucent bar lets the (usually dark) wallpaper through only
            // as much as its opacity allows — judge the *effective* darkness
            // conservatively: low-opacity tints read darker over any backdrop.
            luminance(*tint) * opacity.max(0.35) < 120.0
        }
        Material::Solid([r, g, b, a]) => {
            luminance([*r, *g, *b]) * (*a as f32 / 255.0).max(0.35) < 120.0
        }
        _ => true,
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pbz_like() -> serde_json::Value {
        serde_json::json!({
            "styleConstants": [
                "Translucent=<WindhawkBlur BlurAmount=\"15\" TintColor=\"#140A0C10\"/>",
                "Glass=<WindhawkBlur BlurAmount=\"5\" TintColor=\"#0A0C10\" TintOpacity=\"0.72\" />",
                "Frosted=<WindhawkBlur BlurAmount=\"20\" TintColor=\"#0A0C10\" TintOpacity=\"0.78\" />",
                "Background=$Frosted",
                "OverlayColor=<AcrylicBrush TintColor=\"#0A0C10\" TintOpacity=\"0.95\" TintLuminosityOpacity=\"0.6\"/>",
                "AccentColor=<AcrylicBrush TintColor=\"#C1272D\" TintOpacity=\"0.9\" TintLuminosityOpacity=\"0.8\"/>",
                "ActiveColor=<AcrylicBrush TintColor=\"#8C1B20\" TintOpacity=\"1\" TintLuminosityOpacity=\"0.7\"/>",
                "BorderBrush=<LinearGradientBrush StartPoint=\"0,0\" EndPoint=\"0,1\"><GradientStop Color=\"#66C1272D\" Offset=\"0.0\" /><GradientStop Color=\"#33505055\" Offset=\"1.0\" /></LinearGradientBrush>",
                "R1=6",
                "pbzButton=<ImageBrush Stretch=\"Uniform\" ImageSource=\"icone-windows-rouge.png\" />"
            ],
            "targetStyles": [
                {
                    "target": "Taskbar.ExperienceToggleButton#LaunchListButton[AutomationProperties.AutomationId=StartButton] > Taskbar.TaskListButtonPanel",
                    "styles": ["Width=48", "Background:=$Background"]
                },
                {
                    "target": "Taskbar.ExperienceToggleButton#LaunchListButton[AutomationProperties.AutomationId=StartButton] > Grid > Border#BackgroundElement",
                    "styles": ["Background:=$pbzButton", "Background@ActiveNormal:=$pbzButton"]
                }
            ]
        })
    }

    #[test]
    fn six_digit_and_eight_digit_colors() {
        assert_eq!(parse_color("#C1272D"), Some([0xC1, 0x27, 0x2D, 0xFF]));
        assert_eq!(parse_color("#66C1272D"), Some([0xC1, 0x27, 0x2D, 0x66]));
        assert_eq!(parse_color("0A0C10"), Some([0x0A, 0x0C, 0x10, 0xFF]));
        assert_eq!(parse_color("#XYZ"), None);
        assert_eq!(parse_color("#12345"), None);
    }

    #[test]
    fn windhawk_blur_alpha_in_tint_color() {
        // `#140A0C10` without TintOpacity: the alpha nibble IS the opacity.
        let m = parse_material("<WindhawkBlur BlurAmount=\"15\" TintColor=\"#140A0C10\"/>");
        assert_eq!(
            m,
            Material::Acrylic {
                tint: [0x0A, 0x0C, 0x10],
                opacity: 0x14 as f32 / 255.0,
                blur: 15
            }
        );
    }

    #[test]
    fn explicit_tint_opacity_wins() {
        let m = parse_material(
            "<WindhawkBlur BlurAmount=\"20\" TintColor=\"#0A0C10\" TintOpacity=\"0.78\" />",
        );
        assert_eq!(
            m,
            Material::Acrylic {
                tint: [0x0A, 0x0C, 0x10],
                opacity: 0.78,
                blur: 20
            }
        );
    }

    #[test]
    fn gradient_stops_parse_in_order() {
        let m = parse_material(
            "<LinearGradientBrush StartPoint=\"0,0\" EndPoint=\"0,1\"><GradientStop Color=\"#66C1272D\" Offset=\"0.0\" /><GradientStop Color=\"#33505055\" Offset=\"1.0\" /></LinearGradientBrush>",
        );
        match m {
            Material::Gradient(stops) => {
                assert_eq!(stops.len(), 2);
                assert_eq!(stops[0], (0.0, [0xC1, 0x27, 0x2D, 0x66]));
                assert_eq!(stops[1], (1.0, [0x50, 0x50, 0x55, 0x33]));
            }
            other => panic!("expected gradient, got {other:?}"),
        }
    }

    #[test]
    fn dollar_refs_resolve_through_chains() {
        let map = constant_map(&[
            "Frosted=<WindhawkBlur BlurAmount=\"20\" TintColor=\"#0A0C10\" TintOpacity=\"0.78\" />"
                .to_string(),
            "Background=$Frosted".to_string(),
        ]);
        match resolve_material("Background", &map) {
            Material::Acrylic { blur, opacity, .. } => {
                assert_eq!(blur, 20);
                assert!((opacity - 0.78).abs() < 1e-5);
            }
            other => panic!("expected acrylic, got {other:?}"),
        }
    }

    #[test]
    fn cyclic_refs_do_not_hang() {
        let map = constant_map(&["A=$B".to_string(), "B=$A".to_string()]);
        assert_eq!(resolve("A", &map), None);
    }

    #[test]
    fn distilling_pbz_yields_its_semantic_palette() {
        let style = distill(&pbz_like());
        assert_eq!(style.accent, [0xC1, 0x27, 0x2D]);
        assert_eq!(style.active, [0x8C, 0x1B, 0x20]);
        assert_eq!(style.radius, 6.0);
        assert_eq!(
            style.start_image.as_deref(),
            Some("icone-windows-rouge.png")
        );
        assert_eq!(style.start_width, 48.0);
        assert!(style.ink_light);
        assert_eq!(style.border.len(), 2);
        match style.bar {
            Material::Acrylic { tint, blur, .. } => {
                assert_eq!(tint, [0x0A, 0x0C, 0x10]);
                assert_eq!(blur, 20);
            }
            other => panic!("expected acrylic bar, got {other:?}"),
        }
    }

    #[test]
    fn a_style_without_constants_falls_back_cleanly() {
        let style = distill(&serde_json::json!({"targetStyles": []}));
        assert_eq!(style, BandStyle::default());
    }

    #[test]
    fn a_light_bar_gets_dark_ink() {
        let theme = serde_json::json!({
            "styleConstants": [
                "Background=<AcrylicBrush TintColor=\"#F0F0F0\" TintOpacity=\"0.95\"/>"
            ],
            "targetStyles": []
        });
        assert!(!distill(&theme).ink_light);
    }

    #[test]
    fn image_brush_extracts_its_source() {
        let m = parse_material(
            "<ImageBrush Stretch=\"Uniform\" ImageSource=\"zelda-kokiri-start.png\" />",
        );
        assert_eq!(m, Material::Image("zelda-kokiri-start.png".into()));
    }
}
