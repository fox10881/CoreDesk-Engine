//! Generated rustyfiles theme colors.
//!
//! This module is pure string/color logic. It deliberately writes a complete but conservative
//! theme: CoreDesk's Explorer glass tint drives the large surfaces, while text, hover and
//! selection contrasts stay close to rustyfiles' Fluent defaults.

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

/// Parses CoreDesk's `#AARRGGBB` (or opaque `#RRGGBB`) color form.
fn parse_argb(text: &str) -> Option<Rgba> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        8 => Some(Rgba {
            a: (value >> 24) as u8,
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }),
        6 => Some(Rgba {
            a: 0xFF,
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }),
        _ => None,
    }
}

fn rrggbbaa(r: u8, g: u8, b: u8, a: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
}

fn rgb_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn mix_channel(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    (
        mix_channel(a.0, b.0, t),
        mix_channel(a.1, b.1, t),
        mix_channel(a.2, b.2, t),
    )
}

fn alpha_scaled(a: u8, scale: f32, minimum: u8, maximum: u8) -> u8 {
    ((a as f32 * scale).round() as u8).clamp(minimum, maximum)
}

fn rgb_to_hsl((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, l)
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 1.0 / 2.0 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    if s <= f32::EPSILON {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |offset| (hue_to_rgb(p, q, h + offset) * 255.0).round() as u8;
    (channel(1.0 / 3.0), channel(0.0), channel(-1.0 / 3.0))
}

fn luminance((r, g, b): (u8, u8, u8)) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

fn accent_pair(base: Rgba, dark: bool) -> Option<((u8, u8, u8), (u8, u8, u8))> {
    let rgb = (base.r, base.g, base.b);
    let (h, s, l) = rgb_to_hsl(rgb);
    if s < 0.14 {
        // A neutral Explorer tint should not invent a colored accent: omitting these keys
        // preserves rustyfiles' own Windows/user accent.
        return None;
    }
    let target_l = if dark {
        l.clamp(0.58, 0.70)
    } else {
        l.clamp(0.36, 0.48)
    };
    let accent = hsl_to_rgb(h, s.clamp(0.45, 0.92), target_l);
    let text = if luminance(accent) > 0.55 {
        (0, 0, 0)
    } else {
        (255, 255, 255)
    };
    Some((accent, text))
}

fn push(entries: &mut Vec<(&'static str, String)>, key: &'static str, value: String) {
    entries.push((key, value));
}

fn palette_entries(base: Rgba, dark: bool) -> Vec<(&'static str, String)> {
    let mut entries = Vec::new();
    let rgb = (base.r, base.g, base.b);
    let window_alpha = base.a;
    let content_alpha = alpha_scaled(base.a, 1.08, 0x20, 0xFF);
    let (
        card,
        bar_alpha,
        tile,
        tile_hover,
        border,
        divider,
        text,
        text2,
        text3,
        hover,
        pressed,
        selection,
        tab,
    ) = if dark {
        (
            mix_rgb(rgb, (255, 255, 255), 0.12),
            0x70,
            "FFFFFF0D",
            "FFFFFF15",
            "FFFFFF14",
            "FFFFFF12",
            "FFFFFFF0",
            "FFFFFFB3",
            "FFFFFF76",
            "FFFFFF0F",
            "FFFFFF1A",
            "FFFFFF16",
            "FFFFFF0F",
        )
    } else {
        (
            mix_rgb(rgb, (255, 255, 255), 0.72),
            0xA0,
            "FFFFFFB3",
            "F9F9F980",
            "00000012",
            "00000012",
            "000000E6",
            "0000009E",
            "00000073",
            "0000000A",
            "00000012",
            "0000000F",
            "FFFFFFB3",
        )
    };
    let content = if dark {
        mix_rgb(rgb, (0, 0, 0), 0.18)
    } else {
        mix_rgb(rgb, (255, 255, 255), 0.32)
    };
    let titlebar = if dark {
        mix_rgb(rgb, (0, 0, 0), 0.16)
    } else {
        mix_rgb(rgb, (255, 255, 255), 0.45)
    };
    let sidebar = if dark {
        mix_rgb(rgb, (255, 255, 255), 0.07)
    } else {
        mix_rgb(rgb, (255, 255, 255), 0.24)
    };
    push(
        &mut entries,
        "window_bg",
        rrggbbaa(rgb.0, rgb.1, rgb.2, window_alpha),
    );
    push(
        &mut entries,
        "titlebar_bg",
        rrggbbaa(
            titlebar.0,
            titlebar.1,
            titlebar.2,
            alpha_scaled(base.a, 0.45, 0, 0xB0),
        ),
    );
    push(
        &mut entries,
        "sidebar_bg",
        rrggbbaa(
            sidebar.0,
            sidebar.1,
            sidebar.2,
            alpha_scaled(base.a, 0.32, 0, 0xA0),
        ),
    );
    push(
        &mut entries,
        "content_bg",
        rrggbbaa(content.0, content.1, content.2, content_alpha),
    );
    push(&mut entries, "card_bg", rgb_hex(card.0, card.1, card.2));
    push(
        &mut entries,
        "bar_bg",
        rrggbbaa(card.0, card.1, card.2, bar_alpha),
    );
    push(&mut entries, "tile_bg", tile.to_string());
    push(&mut entries, "tile_hover", tile_hover.to_string());
    push(&mut entries, "border", border.to_string());
    push(&mut entries, "divider", divider.to_string());
    push(&mut entries, "text", text.to_string());
    push(&mut entries, "text_secondary", text2.to_string());
    push(&mut entries, "text_tertiary", text3.to_string());
    let mut selection_fill = selection.to_string();
    if let Some((accent, accent_text)) = accent_pair(base, dark) {
        push(
            &mut entries,
            "accent",
            rgb_hex(accent.0, accent.1, accent.2),
        );
        push(
            &mut entries,
            "accent_text",
            rgb_hex(accent_text.0, accent_text.1, accent_text.2),
        );
        push(
            &mut entries,
            "selection_border",
            rrggbbaa(accent.0, accent.1, accent.2, 0x8C),
        );
        selection_fill = rrggbbaa(accent.0, accent.1, accent.2, if dark { 0x2E } else { 0x24 });
    }
    push(&mut entries, "hover", hover.to_string());
    push(&mut entries, "pressed", pressed.to_string());
    push(&mut entries, "selection", selection_fill);
    push(&mut entries, "tab_active", tab.to_string());
    entries
}

fn write_table(out: &mut String, name: &str, entries: Vec<(&'static str, String)>) {
    out.push('\n');
    out.push('[');
    out.push_str(name);
    out.push_str("]\n");
    for (key, value) in entries {
        out.push_str(key);
        out.push_str(" = \"");
        if !value.starts_with('#') {
            out.push('#');
        }
        out.push_str(&value);
        out.push_str("\"\n");
    }
}

/// Builds the generated rustyfiles theme from CoreDesk's two Explorer glass blend colors.
///
/// rustyfiles parses `#RRGGBBAA`; CoreDesk stores `#AARRGGBB`. The conversion is deliberately
/// exact for `window_bg`: the alpha the user previews in CoreDesk is the alpha written there.
pub fn theme_toml(light_rgba: &str, dark_rgba: &str) -> String {
    let light = parse_argb(light_rgba).unwrap_or(Rgba {
        r: 0xDC,
        g: 0xDC,
        b: 0xDC,
        a: 0xA0,
    });
    let dark = parse_argb(dark_rgba).unwrap_or(Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 0x78,
    });
    let mut out = String::from(
        "# Generated by CoreDesk Engine. Do not edit; this file is rewritten automatically.\n",
    );
    write_table(&mut out, "dark", palette_entries(dark, true));
    write_table(&mut out, "light", palette_entries(light, false));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_becomes_rrggbbaa_exactly_for_window_backgrounds() {
        let theme = theme_toml("#A0DCDCDC", "#78000000");
        assert!(theme.contains("window_bg = \"#00000078\""), "{theme}");
        assert!(theme.contains("window_bg = \"#DCDCDCA0\""), "{theme}");
        assert!(theme.contains("[dark]"));
        assert!(theme.contains("[light]"));
        assert!(theme.contains("titlebar_bg ="), "{theme}");
        assert!(theme.contains("sidebar_bg ="), "{theme}");
    }

    #[test]
    fn neutral_tints_do_not_invent_an_accent_but_colored_tints_do() {
        let neutral = theme_toml("#A0DCDCDC", "#78000000");
        assert!(!neutral.contains("accent ="), "{neutral}");
        let colored = theme_toml("#A045B8FF", "#78301050");
        assert!(colored.contains("accent ="), "{colored}");
        assert!(colored.contains("selection_border ="), "{colored}");
    }

    #[test]
    fn generated_theme_is_deterministic() {
        assert_eq!(
            theme_toml("#A0DCDCDC", "#78000000"),
            theme_toml("#A0DCDCDC", "#78000000")
        );
    }

    #[test]
    fn every_generated_color_has_a_rustyfiles_hex_shape() {
        let theme = theme_toml("#A045B8FF", "#78301050");
        for line in theme.lines().filter(|line| line.contains(" = \"")) {
            let value = line.split('"').nth(1).unwrap();
            assert!(
                value.len() == 7 || value.len() == 9,
                "{line} has malformed color {value}"
            );
            assert!(value.starts_with('#'), "{line}");
            assert!(value[1..].chars().all(|c| c.is_ascii_hexdigit()), "{line}");
        }
    }
}
