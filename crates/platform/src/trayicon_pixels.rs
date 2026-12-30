//! Reading the pixels out of a tray icon's `HICON` — the wire gives us a handle owned
//! by another process; the pixels must be copied eagerly because the owner can destroy
//! or rewrite it at any moment.
//!
//! The conversion logic is adapted from rustyfiles' trayhost/pixels.rs (MIT,
//! github.com/gelenmedya/rustyfiles): three kinds of icon exist — alpha color,
//! mask-only color, monochrome — and each reads differently. The GDI plumbing is ours.

use crate::bindings::*;

/// Decoded straight-alpha BGRA pixels, bottom-up rows flipped to top-down.
pub struct IconPixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

// GDI declarations the bindings crate does not carry yet.
#[repr(C)]
#[derive(Default)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
#[derive(Default)]
struct IconInfo {
    icon: windows_core::BOOL,
    x_hotspot: u32,
    y_hotspot: u32,
    mask: HBITMAP,
    color: HBITMAP,
}

windows_core::link!("user32.dll" "system" fn GetIconInfo(hicon: HICON, piconinfo: *mut IconInfo) -> windows_core::BOOL);
windows_core::link!("gdi32.dll" "system" fn GetDIBits(hdc: HDC, hbmp: HBITMAP, start: u32, lines: u32, bits: *mut core::ffi::c_void, info: *mut BitmapInfo, usage: u32) -> i32);
windows_core::link!("gdi32.dll" "system" fn GetObjectW(handle: HBITMAP, size: i32, out: *mut core::ffi::c_void) -> i32);
windows_core::link!("gdi32.dll" "system" fn DeleteObject(obj: HBITMAP) -> windows_core::BOOL);

// GDI's BITMAP exactly — GetObjectW refuses undersized buffers, and bmType
// comes FIRST (dropping it shifts every field and reads width as zero).
#[repr(C)]
#[derive(Default)]
struct BitmapCore {
    bm_type: i32,
    width: i32,
    height: i32,
    width_bytes: i32,
    planes: u16,
    bit_count: u16,
    bits: usize,
}

fn bitmap_size(bmp: HBITMAP) -> Option<(u32, u32)> {
    let mut bm = BitmapCore::default();
    // SAFETY: plain FFI query into a sized struct — reading the first fields only.
    let got = unsafe {
        GetObjectW(
            bmp,
            core::mem::size_of::<BitmapCore>() as i32,
            &mut bm as *mut BitmapCore as *mut core::ffi::c_void,
        )
    };
    if got == 0 || bm.width <= 0 || bm.height == 0 {
        return None;
    }
    Some((bm.width as u32, bm.height.unsigned_abs()))
}

/// Reads a bitmap as 32-bit BGRA rows, top-down. `None` when anything refuses.
fn read_dib32(bmp: HBITMAP, w: u32, h: u32) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 {
        return None;
    }
    // SAFETY: the DC is a memory DC released before returning.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() {
        return None;
    }
    let mut info = BitmapInfo {
        header: BitmapInfoHeader {
            size: core::mem::size_of::<BitmapInfoHeader>() as u32,
            width: w as i32,
            // negative height asks for top-down rows
            height: -(h as i32),
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_pels_per_meter: 0,
            y_pels_per_meter: 0,
            clr_used: 0,
            clr_important: 0,
        },
        colors: [0],
    };
    let mut out = vec![0u8; (w * h * 4) as usize];
    // SAFETY: `out` is exactly w*h*4 bytes, matching the header's description.
    let lines = unsafe {
        GetDIBits(
            dc,
            bmp,
            0,
            h,
            out.as_mut_ptr() as *mut core::ffi::c_void,
            &mut info,
            0,
        )
    };
    let _ = unsafe { DeleteDC(dc) };
    if lines == 0 {
        return None;
    }
    Some(out)
}

/// Straight-alpha BGRA from a colour bitmap and (optionally) its mask — the
/// rustyfiles rule: alpha present wins; an all-zero alpha channel means the
/// icon is mask-shaped and opaque where the mask is black.
fn from_color_and_mask(color: &[u8], mask: Option<&[u8]>, w: u32, h: u32) -> Option<Vec<u8>> {
    let n = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if color.len() != n || mask.is_some_and(|m| m.len() != n) {
        return None;
    }
    let mut out = color.to_vec();
    let has_alpha = color.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    if !has_alpha {
        for (i, p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let opaque = mask.is_none_or(|m| m[i * 4] == 0);
            p[3] = if opaque { 255 } else { 0 };
        }
    }
    Some(out)
}

/// Decodes an `HICON` to pixels. `None` for a null/foreign/odd handle — the
/// caller falls back to a placeholder glyph, never blocks the strip.
pub fn decode_hicon(hicon: isize) -> Option<IconPixels> {
    if hicon == 0 {
        return None;
    }
    let h = HICON(hicon as *mut core::ffi::c_void);
    let mut info = IconInfo::default();
    // SAFETY: plain FFI query on a handle the owner keeps alive; worst case
    // the call fails and we return None.
    if !unsafe { GetIconInfo(h, &mut info) }.as_bool() {
        tracing::warn!(hicon, error = ?std::io::Error::last_os_error(), "trayicon: GetIconInfo refused");
        return None;
    }
    // Both bitmaps (when present) are ours to destroy now — GetIconInfo copies.
    struct Guard(HBITMAP);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                // SAFETY: owned by us per GetIconInfo's contract.
                let _ = unsafe { DeleteObject(self.0) };
            }
        }
    }
    let _color_guard = Guard(info.color);
    let _mask_guard = Guard(info.mask);

    if !info.color.0.is_null() {
        let Some((w, hgt)) = bitmap_size(info.color) else {
            tracing::warn!(hicon, error = ?std::io::Error::last_os_error(), "trayicon: color bitmap size refused");
            return None;
        };
        let Some(color) = read_dib32(info.color, w, hgt) else {
            tracing::warn!(hicon, w, hgt, error = ?std::io::Error::last_os_error(), "trayicon: color bits refused");
            return None;
        };
        let mask = if info.mask.0.is_null() {
            None
        } else {
            read_dib32(info.mask, w, hgt)
        };
        let Some(bgra) = from_color_and_mask(&color, mask.as_deref(), w, hgt) else {
            tracing::warn!(hicon, "trayicon: color/mask combine refused");
            return None;
        };
        return Some(IconPixels {
            width: w,
            height: hgt,
            bgra,
        });
    }
    // Monochrome: the mask is twice as tall, AND plane over XOR plane.
    if !info.mask.0.is_null() {
        let (w, double_h) = bitmap_size(info.mask)?;
        if double_h % 2 != 0 {
            return None;
        }
        let hgt = double_h / 2;
        let raw = read_dib32(info.mask, w, double_h)?;
        // Top-down rows: the AND plane is the first h rows, XOR the rest.
        let stride = (w * 4) as usize;
        let mut bgra = vec![0u8; (w * hgt * 4) as usize];
        for y in 0..hgt as usize {
            for x in 0..w as usize {
                let and_b = raw[y * stride + x * 4];
                let xor_b = raw[(y + hgt as usize) * stride + x * 4];
                let px = &mut bgra[y * stride + x * 4..y * stride + x * 4 + 4];
                if and_b != 0 {
                    // transparent (AND 1) — the invert case reads as white on a dark bar
                    px[0] = 255;
                    px[1] = 255;
                    px[2] = 255;
                    px[3] = if xor_b != 0 { 255 } else { 0 };
                } else {
                    let v = if xor_b != 0 { 255 } else { 0 };
                    px[0] = v;
                    px[1] = v;
                    px[2] = v;
                    px[3] = 255;
                }
            }
        }
        return Some(IconPixels {
            width: w,
            height: hgt,
            bgra,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_color_wins_over_mask() {
        // color bitmap WITH alpha: the mask is ignored entirely
        let color = vec![10, 20, 30, 200, 1, 2, 3, 128];
        let mask = vec![255u8; 8];
        let out = from_color_and_mask(&color, Some(&mask), 2, 1).unwrap();
        assert_eq!(out[3], 200);
        assert_eq!(out[7], 128);
    }

    #[test]
    fn zero_alpha_falls_back_to_mask() {
        // no alpha channel: black mask pixel = opaque, white = transparent
        let color = vec![10, 20, 30, 0, 1, 2, 3, 0];
        let mask = vec![0, 0, 0, 0, 255, 255, 255, 255];
        let out = from_color_and_mask(&color, Some(&mask), 2, 1).unwrap();
        assert_eq!(out[3], 255, "black mask pixel is opaque");
        assert_eq!(out[7], 0, "white mask pixel is transparent");
    }

    #[test]
    fn size_mismatch_refuses() {
        let color = vec![0u8; 8];
        assert!(from_color_and_mask(&color, None, 3, 1).is_none());
    }

    #[test]
    fn null_handle_refuses() {
        assert!(decode_hicon(0).is_none());
    }
}
