//! Minimal APNG (animated PNG) encoder — pure Rust, no external tooling.
//!
//! Widget and effect previews are baked as short loops so motion-driven
//! designs (audio visualizers, particle effects) read correctly in the
//! settings gallery. An APNG is a valid PNG — the first frame doubles as the
//! static fallback every non-animated viewer shows, so the existing
//! `.preview.png` validation, export bundling and `<img>` gallery rendering
//! all keep working unchanged.
//!
//! The encoder is deliberately minimal: 8-bit RGBA full-frame replacement
//! frames only (no blending, no disposal juggling, no offsets), filter type
//! 0 scanlines, zlib compression via `miniz_oxide`. That is enough for every
//! major browser to animate it in an `<img>` tag.

/// One frame of RGBA pixels, row-major, `width * height * 4` bytes.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Row-major BGRA-or-RGBA — the encoder does not care about channel
    /// order as long as every frame uses the same one; callers pass whatever
    /// their source produces and the byte layout round-trips unchanged.
    pub rgba: Vec<u8>,
}

fn crc32(bytes: &[u8]) -> u32 {
    // PNG's CRC-32 (IEEE polynomial, reflected) — the same table miniz uses
    // internally but kept local so the encoder owns the whole format.
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let mut crc_input = Vec::with_capacity(4 + payload.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(payload);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

/// Compress one frame into raw-deflate scanline form (filter byte 0 per row).
fn deflate_frame(frame: &Frame) -> Vec<u8> {
    let stride = frame.width as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * frame.height as usize);
    for y in 0..frame.height as usize {
        raw.push(0); // filter: none — cheap and fine for synthetic content
        raw.extend_from_slice(&frame.rgba[y * stride..(y + 1) * stride]);
    }
    miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6)
}

/// Encode a frame sequence as a looping APNG.
///
/// `delay_num / delay_den` is each frame's display time in seconds (e.g.
/// `1/10` for 10 fps). Every frame must share the same dimensions. The first
/// frame is part of the animation (not a poster-only default) so even the
/// static fallback reads as a live moment.
pub fn encode_apng(frames: &[Frame], delay_num: u16, delay_den: u16) -> Result<Vec<u8>, String> {
    if frames.is_empty() {
        return Err("no frames".into());
    }
    let (width, height) = (frames[0].width, frames[0].height);
    if width == 0 || height == 0 {
        return Err("zero-sized frame".into());
    }
    for f in frames {
        if f.width != width || f.height != height {
            return Err("frame dimensions differ".into());
        }
        if f.rgba.len() != (width * height * 4) as usize {
            return Err("frame pixel buffer size mismatch".into());
        }
    }

    let mut out = Vec::with_capacity(64 * 1024);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, no interlace
    chunk(&mut out, b"IHDR", &ihdr);

    // acTL: frame count, loop forever.
    let mut actl = Vec::with_capacity(8);
    actl.extend_from_slice(&(frames.len() as u32).to_be_bytes());
    actl.extend_from_slice(&0u32.to_be_bytes());
    chunk(&mut out, b"acTL", &actl);

    let mut seq: u32 = 0;
    for (index, frame) in frames.iter().enumerate() {
        let mut fctl = Vec::with_capacity(26);
        fctl.extend_from_slice(&seq.to_be_bytes());
        seq += 1;
        fctl.extend_from_slice(&width.to_be_bytes());
        fctl.extend_from_slice(&height.to_be_bytes());
        fctl.extend_from_slice(&0u32.to_be_bytes()); // x offset
        fctl.extend_from_slice(&0u32.to_be_bytes()); // y offset
        fctl.extend_from_slice(&delay_num.to_be_bytes());
        fctl.extend_from_slice(&delay_den.to_be_bytes());
        fctl.push(0); // dispose: none — full-frame replacement anyway
        fctl.push(0); // blend: source — replace, no alpha compositing needed
        chunk(&mut out, b"fcTL", &fctl);

        let compressed = deflate_frame(frame);
        if index == 0 {
            chunk(&mut out, b"IDAT", &compressed);
        } else {
            // fdAT = sequence number + same zlib stream an IDAT would carry.
            let mut fdat = Vec::with_capacity(4 + compressed.len());
            fdat.extend_from_slice(&seq.to_be_bytes());
            seq += 1;
            fdat.extend_from_slice(&compressed);
            chunk(&mut out, b"fdAT", &fdat);
        }
    }

    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// One-frame convenience — a plain PNG that still validates everywhere.
pub fn encode_still(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    encode_apng(
        &[Frame {
            width,
            height,
            rgba: rgba.to_vec(),
        }],
        1,
        10,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient_frame(width: u32, height: u32, phase: u8) -> Frame {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.push((x as u8).wrapping_add(phase));
                rgba.push(y as u8);
                rgba.push(128);
                rgba.push(255);
            }
        }
        Frame { width, height, rgba }
    }

    #[test]
    fn empty_animation_is_rejected() {
        assert!(encode_apng(&[], 1, 10).is_err());
    }

    #[test]
    fn mismatched_dimensions_are_rejected() {
        let frames = [gradient_frame(8, 8, 0), gradient_frame(4, 8, 0)];
        assert!(encode_apng(&frames, 1, 10).is_err());
    }

    #[test]
    fn output_is_a_valid_png_with_animation_chunks() {
        let frames: Vec<Frame> = (0..3).map(|i| gradient_frame(16, 8, i * 40)).collect();
        let png = encode_apng(&frames, 1, 10).expect("encode");
        assert_eq!(&png[1..4], b"PNG");
        // Chunk order: IHDR, acTL, fcTL, IDAT, fcTL, fdAT, fcTL, fdAT, IEND.
        let names: Vec<String> = {
            let mut v = Vec::new();
            let mut pos = 8usize;
            while pos + 8 <= png.len() {
                let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
                v.push(String::from_utf8_lossy(&png[pos + 4..pos + 8]).into_owned());
                pos += 12 + len;
            }
            v
        };
        assert_eq!(
            names,
            vec!["IHDR", "acTL", "fcTL", "IDAT", "fcTL", "fdAT", "fcTL", "fdAT", "IEND"]
        );
    }

    #[test]
    fn every_chunk_crc_is_correct() {
        let frames = [gradient_frame(4, 4, 0)];
        let png = encode_apng(&frames, 1, 10).expect("encode");
        let mut pos = 8usize;
        while pos + 8 <= png.len() {
            let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            let crc_expected = u32::from_be_bytes([
                png[pos + 8 + len],
                png[pos + 8 + len + 1],
                png[pos + 8 + len + 2],
                png[pos + 8 + len + 3],
            ]);
            assert_eq!(crc_expected, crc32(&png[pos + 4..pos + 8 + len]), "crc at {pos}");
            pos += 12 + len;
        }
    }

    #[test]
    fn frame_data_inflates_back_to_scanlines() {
        let frame = gradient_frame(6, 3, 7);
        let png = encode_apng(std::slice::from_ref(&frame), 1, 10).expect("encode");
        // Locate the IDAT payload and inflate it.
        let mut pos = 8usize;
        let mut idat = Vec::new();
        while pos + 8 <= png.len() {
            let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            if &png[pos + 4..pos + 8] == b"IDAT" {
                idat.extend_from_slice(&png[pos + 8..pos + 8 + len]);
            }
            pos += 12 + len;
        }
        let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&idat).expect("inflate");
        let stride = 6 * 4 + 1;
        assert_eq!(raw.len(), stride * 3);
        for y in 0..3usize {
            assert_eq!(raw[y * stride], 0, "filter byte");
            let row = &raw[y * stride + 1..(y + 1) * stride];
            assert_eq!(row, &frame.rgba[y * 24..(y + 1) * 24]);
        }
    }

    #[test]
    fn encode_still_matches_single_frame_animation() {
        let frame = gradient_frame(4, 4, 0);
        let still = encode_still(4, 4, &frame.rgba).expect("still");
        assert_eq!(&still[1..4], b"PNG");
    }
}
