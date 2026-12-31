//! Live-Effects preview baking: renders a `Live Effects\<id>.json` preset
//! through the real particle engine into an offscreen Direct2D target and
//! writes an animated `<id>.preview.png` beside the preset, so the settings
//! gallery can show what an effect actually looks like — raining, snowing,
//! glowing — instead of a bare name.
//!
//! A still of a particle effect is nearly meaningless, so like the
//! visualizer bake the output is a short APNG loop: six frames across a
//! beat, composited over a deterministic dusk backdrop (the live overlay
//! draws transparent over the wallpaper; without a backdrop most particles
//! would read as noise on the gallery tile's flat fill).
//!
//! The renderer is the vendored `windows-canvas` headless render target —
//! no window, no compositor, no message loop — so the whole bake is one
//! synchronous pass that finishes in tens of milliseconds per effect. Audio
//! reactive `le_*` presets are fed the same synthetic musical spectrum the
//! visualizer bake uses; cursor-driven effects get a scripted pointer sweep.

use crate::effects_engine::{Effect, Engine, FxCache, LiveParams};
use crate::visualizer_engine::SpectrumSnapshot;
use coredesk_core::png_anim::Frame;
use coredesk_core::styles_fs as sfs;
use coredesk_render::GpuDevice;
use std::sync::{Arc, RwLock};

/// Bake viewport — matches the visualizer's wide letterbox so the gallery
/// tiles read consistently across families.
pub const BAKE_W: u32 = 480;
pub const BAKE_H: u32 = 270;
/// Six frames at 130 ms, same cadence as the visualizer bake.
const FRAMES: usize = 6;
const FRAME_DT: f32 = 0.13;
const FRAME_DELAY_NUM: u16 = 1;
const FRAME_DELAY_DEN: u16 = 10;
/// Particle systems start empty — rain needs fall time, fireflies drift-in
/// time — so the simulation pre-rolls this long before the first captured
/// frame; frame one of a fresh system would be a nearly empty tile.
/// 2.0 s lands frame one exactly on a kick peak (`beat_phase` 0) — the
/// loudest instant of the synthetic bar — instead of a random off-beat.
const PREROLL_SECONDS: f32 = 2.0;
/// Bake intensity: the user's own intensity setting is irrelevant for a
/// catalog photo — strong enough that the effect is unmistakable, short of
/// filling the tile edge to edge.
const BAKE_INTENSITY: f32 = 0.8;

/// One renderer reused across a sweep — device creation dominates the cost
/// otherwise. Everything is synchronous; construction is cheap enough that a
/// failure simply skips the bake.
pub struct EffectBaker {
    device: GpuDevice,
}

impl EffectBaker {
    pub fn new() -> windows_core::Result<Self> {
        Ok(Self {
            device: GpuDevice::new_or_warp()?,
        })
    }

    /// Render the preset's loop and write it beside the user-layer preset
    /// file. Returns the written byte count for the log line.
    pub fn bake(&mut self, id: &str) -> windows_core::Result<usize> {
        let base = coredesk_core::resolve_effect_base(id);
        let Some(effect) = Effect::from_id(&base) else {
            return Err(windows_core::Error::from_hresult(
                windows_core::HRESULT(-2147024809), /* E_INVALIDARG */
            ));
        };
        let params = coredesk_core::effect_preset_params(id).unwrap_or_default();
        let lp = LiveParams::from_params(&params);
        let target = self.device.create_render_target(BAKE_W, BAKE_H)?;
        let (w, h) = (BAKE_W as f32, BAKE_H as f32);
        let mut engine = Engine::new(effect, BAKE_INTENSITY, w, h, lp);

        // Audio-reactive presets get the synthetic performance; cursor-driven
        // ones get the scripted sweep inside the frame loop.
        let spectrum = if effect.is_live_audio() {
            let shared = Arc::new(RwLock::new(SpectrumSnapshot::default()));
            engine.set_spectrum(Some(shared.clone()));
            Some(shared)
        } else {
            None
        };

        // Pre-roll: the system settles into its steady state before frame one.
        let preroll_steps = (PREROLL_SECONDS / FRAME_DT) as usize;
        for step in 0..preroll_steps {
            self.drive_inputs(&mut engine, &spectrum, step as f32 * FRAME_DT, w, h);
            engine.tick(FRAME_DT);
        }

        let backdrop = dusk_backdrop(BAKE_W, BAKE_H);
        let mut cache = FxCache::default();
        let mut frames: Vec<Frame> = Vec::with_capacity(FRAMES);
        for frame in 0..FRAMES {
            let t = PREROLL_SECONDS + frame as f32 * FRAME_DT;
            self.drive_inputs(&mut engine, &spectrum, t, w, h);
            engine.tick(FRAME_DT);
            target.draw(|session| engine.draw(session, &mut cache))?;
            let bgra = target.read_pixels()?;
            frames.push(Frame {
                width: BAKE_W,
                height: BAKE_H,
                rgba: composite_over_backdrop(&bgra, &backdrop),
            });
        }
        let png = coredesk_core::png_anim::encode_apng(&frames, FRAME_DELAY_NUM, FRAME_DELAY_DEN)
            .map_err(|e| {
            tracing::warn!(error = %e, "effects bake: APNG encode failed");
            windows_core::Error::from_hresult(
                windows_core::HRESULT(-2147024809), /* E_INVALIDARG */
            )
        })?;

        let Some(root) = sfs::user_styles_root() else {
            return Err(windows_core::Error::from_hresult(
                windows_core::HRESULT(-2147024809), /* E_INVALIDARG */
            ));
        };
        let dest = root
            .join(sfs::LIVE_EFFECTS_DIR)
            .join(format!("{id}.json"))
            .with_extension("preview.png");
        std::fs::write(&dest, &png).map_err(|e| {
            tracing::warn!(error = %e, "effects bake: write failed");
            windows_core::Error::from_hresult(
                windows_core::HRESULT(-2147024891), /* E_ACCESSDENIED */
            )
        })?;
        Ok(png.len())
    }

    /// Scripted inputs per frame: the synthetic spectrum for audio-reactive
    /// effects, a slow figure-of-eight cursor sweep for the pointer-driven
    /// ones (a magic trail with no motion is an empty tile).
    fn drive_inputs(
        &self,
        engine: &mut Engine,
        spectrum: &Option<Arc<RwLock<SpectrumSnapshot>>>,
        t: f32,
        w: f32,
        h: f32,
    ) {
        if let Some(shared) = spectrum {
            if let Ok(mut guard) = shared.write() {
                *guard = synth_spectrum(t);
            }
        }
        if engine.effect().wants_cursor() {
            // Figure-of-eight across the tile: x on a slow sine, y on the
            // double frequency — covers most of the frame in six frames.
            let x = w * 0.5 + (t * 2.4).sin() * w * 0.38;
            let y = h * 0.5 + (t * 4.8).sin() * h * 0.3;
            engine.set_cursor(x, y);
            // Click bursts: one-tick presses every half second or so, so
            // click-reactive systems (shatter) have shards mid-flight in
            // every frame instead of an empty tile. Frame-sized pulses read
            // as distinct clicks, not a held button.
            let click_phase = (t * 2.0).fract();
            engine.set_button_down(click_phase < 0.12);
        }
    }
}

/// The synthetic musical moment the visualizer bake uses, reduced to the
/// engine's snapshot shape — strong bass pulse, breathing mids, jittering
/// treble. Deterministic per timestamp so frames differ smoothly.
fn synth_spectrum(t: f32) -> SpectrumSnapshot {
    const BANDS: usize = crate::visualizer_engine::BANDS;
    let beat_phase = (t * 2.0).fract();
    let kick = (1.0 - beat_phase).max(0.0).powf(3.0);
    let sway = (t * 0.9).sin() * 0.5 + 0.5;
    let mut snap = SpectrumSnapshot::default();
    for (i, band) in snap.bands.iter_mut().enumerate() {
        let pos = i as f32 / (BANDS - 1) as f32;
        let envelope = (1.0 - pos).powf(1.6);
        let wobble = ((i as f32 * 12.9898 + (t * 60.0).floor() * 78.233).sin() * 43758.5453)
            .fract()
            .abs();
        let drive = if pos < 0.25 {
            kick
        } else if pos < 0.6 {
            sway * 0.7 + wobble * 0.3
        } else {
            wobble * (0.4 + 0.6 * kick)
        };
        *band = (envelope * (0.25 + 0.75 * drive)).clamp(0.02, 1.0);
    }
    snap.level = (0.35 + 0.5 * kick).min(1.0);
    snap.peak = (0.55 + 0.45 * kick).min(1.0);
    snap.paused = false;
    snap
}

/// The deterministic scene the loops composite over: a dusk gradient — deep
/// indigo zenith through violet to a warm horizon band — plus a scattering
/// of dim stars up top and a dark ground strip below. Bright enough that
/// dark particles read, dark enough that glows bloom; identical for every
/// bake so the catalog looks like one family.
fn dusk_backdrop(w: u32, h: u32) -> Vec<[u8; 4]> {
    let mut px = vec![[0u8; 4]; (w * h) as usize];
    for y in 0..h {
        let fy = y as f32 / h as f32;
        // Three-stop vertical gradient: zenith → violet → ember horizon.
        let (r, g, b) = if fy < 0.55 {
            let k = fy / 0.55;
            lerp3((16, 22, 52), (58, 34, 88), k)
        } else if fy < 0.8 {
            let k = (fy - 0.55) / 0.25;
            lerp3((58, 34, 88), (126, 62, 84), k)
        } else {
            let k = ((fy - 0.8) / 0.2).min(1.0);
            lerp3((126, 62, 84), (24, 20, 34), k)
        };
        for x in 0..w {
            let mut rgb = (r, g, b);
            // Stars: deterministic sparse specks in the upper half.
            if fy < 0.5 {
                let hash = ((x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) % 1000) as u32;
                if hash < 2 {
                    let twinkle = 120 + (hash * 60) as u8;
                    rgb = (twinkle, twinkle, 255u8.min(twinkle + 30));
                }
            }
            // Ground silhouette: the bottom 12 % falls to near-black.
            if fy > 0.88 {
                rgb = (10, 10, 16);
            }
            px[(y * w + x) as usize] = [rgb.0 as u8, rgb.1 as u8, rgb.2 as u8, 255];
        }
    }
    px
}

fn lerp3(a: (u8, u8, u8), b: (u8, u8, u8), k: f32) -> (u8, u8, u8) {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k.clamp(0.0, 1.0)) as u8;
    (l(a.0, b.0), l(a.1, b.1), l(a.2, b.2))
}

/// Premultiplied-BGRA effect pixels over the opaque backdrop, emitted as
/// straight-alpha RGBA bytes (PNG channel order). The backdrop is opaque so
/// the output alpha is always 255; the particle layer composites with the
/// standard premultiplied-over operation, channels un-swizzled per pixel.
fn composite_over_backdrop(fx_bgra: &[u8], backdrop: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(fx_bgra.len());
    for (i, chunk) in fx_bgra.chunks_exact(4).enumerate() {
        let (fb, fg, fr, fa) = (
            chunk[0] as u32,
            chunk[1] as u32,
            chunk[2] as u32,
            chunk[3] as u32,
        );
        let bg = backdrop.get(i).copied().unwrap_or([0, 0, 0, 255]);
        let inv = 255 - fa;
        // premul-over: out = fx + bg * (1 - fxA), all in premultiplied space;
        // with a fully opaque backdrop the result needs no un-premultiplying.
        let r = (fr + (bg[0] as u32 * inv + 127) / 255).min(255) as u8;
        let g = (fg + (bg[1] as u32 * inv + 127) / 255).min(255) as u8;
        let b = (fb + (bg[2] as u32 * inv + 127) / 255).min(255) as u8;
        out.extend_from_slice(&[r, g, b, 255]);
    }
    out
}

/// User-layer `Live Effects` presets missing their photo — the scan the
/// housekeeping and import hooks share. Factory presets bake at ship time.
pub fn scan_missing() -> Vec<String> {
    let Some(root) = sfs::user_styles_root() else {
        return Vec::new();
    };
    let dir = root.join(sfs::LIVE_EFFECTS_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !sfs::is_valid_style_id(stem) {
            continue;
        }
        if path.with_extension("preview.png").is_file() {
            continue;
        }
        out.push(stem.to_string());
    }
    out
}

thread_local! {
    /// Ids already attempted this run, success or failure — a broken preset
    /// must not re-enter the bake on every housekeeping scan forever.
    static ATTEMPTED: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Bake every missing user-layer effect preview in one pass. Isolated per
/// effect — a broken preset logs and the sweep moves on. Returns the ids
/// written, for the log line at the call site.
pub fn bake_missing() -> Vec<String> {
    let missing: Vec<String> = scan_missing()
        .into_iter()
        .filter(|id| !ATTEMPTED.with(|a| a.borrow().contains(id)))
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }
    ATTEMPTED.with(|a| {
        let mut guard = a.borrow_mut();
        for id in &missing {
            guard.insert(id.clone());
        }
    });
    let mut baker = match EffectBaker::new() {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "effects bake: GPU device creation failed — sweep skipped");
            return Vec::new();
        }
    };
    let mut done = Vec::new();
    for id in missing {
        match baker.bake(&id) {
            Ok(bytes) => {
                tracing::info!(id = %id, bytes, "effects bake: preview written");
                done.push(id);
            }
            Err(e) => tracing::warn!(id = %id, error = %e, "effects bake: failed — skipped"),
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_is_opaque_and_deterministic() {
        let a = dusk_backdrop(32, 18);
        let b = dusk_backdrop(32, 18);
        assert_eq!(a, b);
        assert!(a.iter().all(|px| px[3] == 255));
        assert_eq!(a.len(), 32 * 18);
    }

    #[test]
    fn composite_transparent_particle_shows_backdrop() {
        let bg = vec![[100u8, 50, 200, 255]];
        // Fully transparent particle — backdrop survives untouched.
        let fx = [0u8, 0, 0, 0];
        let out = composite_over_backdrop(&fx, &bg);
        assert_eq!(out, vec![100u8, 50, 200, 255]);
    }

    #[test]
    fn composite_opaque_particle_replaces_backdrop() {
        let bg = vec![[100u8, 50, 200, 255]];
        // Opaque white particle (premul BGRA) — output is white in RGBA order.
        let fx = [255u8, 255, 255, 255];
        let out = composite_over_backdrop(&fx, &bg);
        assert_eq!(out, vec![255u8, 255, 255, 255]);
    }

    #[test]
    fn composite_half_alpha_blends_and_swizzles() {
        let bg = vec![[0u8, 0, 0, 255]];
        // Half-alpha pure red: premul BGRA carries r=128 (0.5*255 ≈ 128).
        let fx = [0u8, 0, 128, 128];
        let out = composite_over_backdrop(&fx, &bg);
        // Red channel (RGBA order!) ≈ 128, green/blue ≈ 0, alpha 255.
        assert!(out[0] >= 127 && out[0] <= 129, "r={}", out[0]);
        assert_eq!(out[1], 0);
        assert_eq!(out[2], 0);
        assert_eq!(out[3], 255);
    }

    #[test]
    fn synth_spectrum_is_musically_shaped() {
        let snap = synth_spectrum(0.4);
        assert!(!snap.paused);
        // Bass envelope dominates treble at any moment.
        assert!(snap.bands[0] > snap.bands[crate::visualizer_engine::BANDS - 1]);
        // Two different timestamps never collapse to the same frame.
        let other = synth_spectrum(0.53);
        assert_ne!(snap.bands, other.bands);
    }
}
