//! Windows night light, through the state record it keeps in the registry.
//!
//! There is no public API for night light. What Windows itself does is keep the
//! state as a binary record in the CloudStore registry hive and react the moment
//! the value changes — writing a correctly-shaped, strictly-newer record IS the
//! switch. The record is a Bond Compact Binary payload, and the discipline here
//! is conservative: anything not fully understood parses to `None`, and `None`
//! is never written back — an unrecognized record is left exactly as it was.
//!
//! Format facts (empirical, Windows 11 22H2–25H2):
//! - fixed ten-byte prologue, then a varint unix-timestamp (seconds)
//! - fixed three-byte separator, a body-length byte, the body, three zero bytes
//! - the body opens with a fixed four-byte tag; the ON state is the presence of
//!   a two-byte marker field, whatever its value carries
//! - a manual switch is recorded with a three-byte marker plus a time field
//!   holding a Windows filetime (100ns steps since 1601) as a varint
//! - Windows ignores any record whose timestamp is not newer than the last one.

use crate::bindings::*;
use crate::wide::to_wide;
use windows_core::PCWSTR;

/// `HKCU` CloudStore path of the night-light state record.
const STORE_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.bluelightreductionstate\windows.data.bluelightreduction.bluelightreductionstate";
const VALUE: &str = "Data";

const RRF_RT_REG_BINARY: u32 = 0x0000_0008;
const REG_BINARY_TYPE: u32 = 3;

// The record layout, as byte constants. These are facts of the format Windows
// writes, not design choices of ours.
const PROLOGUE: [u8; 10] = [0x43, 0x42, 0x01, 0x00, 0x0A, 0x02, 0x01, 0x00, 0x2A, 0x06];
const SEPARATOR: [u8; 3] = [0x2A, 0x2B, 0x0E];
const BODY_TAG: [u8; 4] = [0x43, 0x42, 0x01, 0x00];
const FIELD_ON: [u8; 2] = [0x10, 0x00];
const FIELD_MANUAL: [u8; 3] = [0xD0, 0x0A, 0x02];
const FIELD_TIME: u8 = 0xC6;
const FIELD_TIME_TYPE: u8 = 0x14;

/// One parsed record: when it was written (unix seconds) and whether light is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub written: u64,
    pub on: bool,
}

/// A byte cursor over the blob. Every step is fallible; the cursor never
/// over-reads, and `finish` insists the blob is consumed exactly — trailing
/// garbage means the format drifted, and drift means hands off.
struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn expect(&mut self, bytes: &[u8]) -> Option<()> {
        self.rest = self.rest.strip_prefix(bytes)?;
        Some(())
    }
    fn byte(&mut self) -> Option<u8> {
        let (&first, tail) = self.rest.split_first()?;
        self.rest = tail;
        Some(first)
    }
    /// Base-128 varint: seven bits per byte, high bit set means more follow.
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..10).map(|i| i * 7) {
            let b = self.byte()?;
            value |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    fn finish(self) -> Option<()> {
        self.rest.is_empty().then_some(())
    }
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut b = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            b |= 0x80;
        }
        out.push(b);
        if value == 0 {
            break;
        }
    }
}

/// Parses one state record. `None` for anything even slightly off — the write
/// side depends on understanding every byte.
pub fn parse(blob: &[u8]) -> Option<Record> {
    let mut cur = Cursor { rest: blob };
    cur.expect(&PROLOGUE)?;
    let written = cur.varint()?;
    cur.expect(&SEPARATOR)?;
    let body_len = cur.byte()?;
    if body_len as usize > cur.rest.len() {
        return None;
    }
    // The blob ends with the body plus three zero bytes.
    let (body, trailer) = cur.rest.split_at(body_len as usize);
    if trailer != [0, 0, 0] {
        return None;
    }
    let mut inner = Cursor { rest: body };
    inner.expect(&BODY_TAG)?;
    let on = inner.expect(&FIELD_ON).is_some();
    // A manual switch leaves its own marker; a scheduled one does not. Either
    // way the time field follows — but only the shapes we know exactly.
    let _ = inner.expect(&FIELD_MANUAL).is_some();
    if inner.rest.is_empty() {
        // A schedule-driven record ends right here.
        inner.finish()?;
        return Some(Record { written, on });
    }
    inner.expect(&[FIELD_TIME, FIELD_TIME_TYPE])?;
    inner.varint()?;
    // One final zero closes the time field's container.
    if inner.rest == [0] {
        Some(Record { written, on })
    } else {
        None
    }
}

/// Builds the record that switches night light by hand. `now` is unix seconds;
/// the result is `None` when the existing record is not understood. Windows
/// only honors a record strictly newer than the one before — the timestamp is
/// nudged past `before` when the clock alone would not do it.
pub fn build_switch(existing: &[u8], on: bool, now: u64) -> Option<Vec<u8>> {
    let before = parse(existing)?.written;
    let stamp = now.max(before.checked_add(1)?);
    // The body: tag, the on-marker if switching on, the manual marker, the time
    // field with the filetime of the switch, and its closing zero.
    let mut body = BODY_TAG.to_vec();
    if on {
        body.extend(FIELD_ON);
    }
    body.extend(FIELD_MANUAL);
    body.extend([FIELD_TIME, FIELD_TIME_TYPE]);
    const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;
    push_varint(&mut body, (stamp + UNIX_TO_FILETIME_SECS) * 10_000_000);
    body.push(0);
    if body.len() >= 128 {
        return None;
    }
    let mut out = PROLOGUE.to_vec();
    push_varint(&mut out, stamp);
    out.extend(SEPARATOR);
    out.push(body.len() as u8);
    out.extend(body);
    out.extend([0, 0, 0]);
    Some(out)
}

fn read_store() -> Option<Vec<u8>> {
    let key = to_wide(STORE_PATH);
    let value = to_wide(VALUE);
    let mut size = 0u32;
    // SAFETY: out-pointers reference locals with the declared sizes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.0 != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (status.0 == 0).then_some(buf)
}

/// Whether night light is on. `None` when the record is missing or written in
/// a shape we do not understand — the honest answer, never a guess.
pub fn is_on() -> Option<bool> {
    Some(parse(&read_store()?)?.on)
}

/// Switches night light by writing the newer record Windows itself watches for.
/// Returns `false` when the record is missing, unrecognized, already in the
/// wanted state, or the write itself failed — callers degrade to the settings
/// page on `false`, exactly the honest fallback.
pub fn set(on: bool) -> bool {
    let Some(existing) = read_store() else {
        return false;
    };
    if parse(&existing).map(|r| r.on) != Some(!on) {
        // Already there, or a shape we refuse to touch.
        return parse(&existing).map(|r| r.on) == Some(on);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Some(blob) = build_switch(&existing, on, now) else {
        return false;
    };
    let key = to_wide(STORE_PATH);
    let mut hkey = HKEY::default();
    // SAFETY: out-pointer to a local; the key is closed below.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            None,
            PCWSTR::null(),
            0,
            ACCESS_MASK((KEY_SET_VALUE | KEY_QUERY_VALUE) as u32),
            None,
            &mut hkey,
            None,
        )
    };
    if status.0 != 0 {
        return false;
    }
    let value = to_wide(VALUE);
    // SAFETY: the buffer outlives the call; the key is closed afterwards.
    let written = unsafe {
        let s = RegSetValueExW(
            hkey,
            PCWSTR(value.as_ptr()),
            None,
            REG_BINARY_TYPE,
            Some(&blob),
        );
        let _ = RegCloseKey(hkey);
        s
    };
    if written.0 != 0 {
        return false;
    }
    // The write is only half the contract: the record must read back as what
    // was asked — proof Windows accepted the shape.
    read_store()
        .and_then(|blob| parse(&blob))
        .is_some_and(|r| r.on == on)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A real OFF record written by Windows 11 25H2 — empirical fixture.
    const OFF_BLOB: &[u8] = b"\x43\x42\x01\x00\x0a\x02\x01\x00\x2a\x06\x83\xbd\xbc\xd9\x06\x2a\x2b\x0e\x13\x43\x42\x01\x00\xd0\x0a\x02\xc6\x14\xdc\xaa\xe3\xb4\xc2\x9b\xe5\xee\x01\x00\x00\x00\x00";
    const OFF_WRITTEN: u64 = 1_798_250_115;

    #[test]
    fn parses_a_real_off_record() {
        let r = parse(OFF_BLOB).expect("a real record must parse");
        assert_eq!(
            r,
            Record {
                written: OFF_WRITTEN,
                on: false
            }
        );
    }

    #[test]
    fn a_switch_roundtrips_and_newer_wins() {
        let lit = build_switch(OFF_BLOB, true, OFF_WRITTEN + 60).unwrap();
        assert_eq!(
            parse(&lit),
            Some(Record {
                written: OFF_WRITTEN + 60,
                on: true
            })
        );
        // Same second twice — the stamp must still move forward.
        let off = build_switch(&lit, false, OFF_WRITTEN + 60).unwrap();
        assert_eq!(
            parse(&off),
            Some(Record {
                written: OFF_WRITTEN + 61,
                on: false
            })
        );
    }

    #[test]
    fn a_built_record_matches_the_real_layout() {
        // Apart from timestamps, a hand-switch record is byte-identical in
        // shape to what Windows itself writes.
        let built = build_switch(OFF_BLOB, false, OFF_WRITTEN).unwrap();
        assert_eq!(built.len(), OFF_BLOB.len());
        assert_eq!(&built[..10], &OFF_BLOB[..10], "prologue");
        assert_eq!(&built[15..28], &OFF_BLOB[15..28], "fixed middle");
        assert_eq!(&built[32..], &OFF_BLOB[32..], "trailer");
    }

    #[test]
    fn truncated_never_parses() {
        for n in 0..OFF_BLOB.len() {
            assert_eq!(parse(&OFF_BLOB[..n]), None, "prefix of {n} must not parse");
        }
    }

    #[test]
    fn corrupted_never_parses() {
        for i in 0..OFF_BLOB.len() {
            let mut bad = OFF_BLOB.to_vec();
            // Flipping bits in fixed positions must be caught. The timestamp
            // varint positions are exempt — any value there is legitimate.
            if (10..15).contains(&i) || i == 29 || i == 30 {
                continue;
            }
            bad[i] ^= 0xFF;
            assert_eq!(parse(&bad), None, "corruption at {i} must not parse");
        }
    }

    #[test]
    fn unknown_fields_refuse_the_write() {
        // A record carrying one extra unknown field must parse to nothing —
        // and nothing parseable means never written.
        let mut extra = OFF_BLOB.to_vec();
        // Inject an unknown two-byte field into the body after the manual marker.
        extra.splice(26..26, [0x30, 0x05]);
        extra[18] += 2; // grow the body-length byte to match
        assert_eq!(parse(&extra), None);
        assert_eq!(build_switch(&extra, true, 0), None);
    }
}
