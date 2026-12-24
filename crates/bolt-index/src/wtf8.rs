//! WTF-8 helpers.
//!
//! Index names are stored as WTF-8: UTF-8 extended so that an unpaired UTF-16 surrogate (legal in NTFS names) is
//! encoded as the three-byte sequence of its code point. Every function here accepts arbitrary bytes and never
//! panics; malformed input is passed through or replaced, never trusted.

/// Appends UTF-16 code units to `out` as WTF-8.
pub fn push_utf16(out: &mut Vec<u8>, units: impl IntoIterator<Item = u16>) {
    for item in char::decode_utf16(units) {
        match item {
            Ok(c) => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            Err(e) => {
                let c = u32::from(e.unpaired_surrogate());
                out.extend_from_slice(&[
                    0xE0 | (c >> 12) as u8,
                    0x80 | ((c >> 6) & 0x3F) as u8,
                    0x80 | (c & 0x3F) as u8,
                ]);
            }
        }
    }
}

/// Appends UTF-16LE bytes (as found in MFT and USN records) to `out` as WTF-8. A trailing odd byte is ignored.
pub fn push_utf16le_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_utf16(out, bytes.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)));
}

/// Converts a UTF-8 string to WTF-8 (identical bytes).
pub fn from_str(s: &str) -> Vec<u8> {
    s.as_bytes().to_vec()
}

/// Decodes one code point from the start of `b` (which must be non-empty).
/// Returns the code point (surrogates allowed) and its byte length, or `None` if the sequence is malformed.
fn decode_one(b: &[u8]) -> Option<(u32, usize)> {
    let b0 = b[0];
    let cont = |i: usize| -> Option<u32> {
        let x = *b.get(i)?;
        (x & 0xC0 == 0x80).then_some(u32::from(x & 0x3F))
    };
    match b0 {
        0x00..=0x7F => Some((u32::from(b0), 1)),
        0xC2..=0xDF => Some(((u32::from(b0 & 0x1F) << 6) | cont(1)?, 2)),
        0xE0..=0xEF => {
            let cp = (u32::from(b0 & 0x0F) << 12) | (cont(1)? << 6) | cont(2)?;
            (cp >= 0x800).then_some((cp, 3))
        }
        0xF0..=0xF4 => {
            let cp = (u32::from(b0 & 0x07) << 18) | (cont(1)? << 12) | (cont(2)? << 6) | cont(3)?;
            (0x1_0000..=0x10_FFFF).contains(&cp).then_some((cp, 4))
        }
        _ => None,
    }
}

/// Converts WTF-8 to UTF-16. Malformed bytes become U+FFFD.
pub fn to_utf16(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    push_as_utf16(&mut out, bytes);
    out
}

/// Appends WTF-8 `bytes` to `out` as UTF-16. Malformed bytes become U+FFFD.
pub fn push_as_utf16(out: &mut Vec<u16>, bytes: &[u8]) {
    let mut i = 0;
    while i < bytes.len() {
        match decode_one(&bytes[i..]) {
            Some((cp, n)) => {
                if cp < 0x1_0000 {
                    out.push(cp as u16);
                } else {
                    let v = cp - 0x1_0000;
                    out.push(0xD800 | (v >> 10) as u16);
                    out.push(0xDC00 | (v & 0x3FF) as u16);
                }
                i += n;
            }
            None => {
                out.push(0xFFFD);
                i += 1;
            }
        }
    }
}

/// Lossy conversion for display.
pub fn to_string_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Appends a case-folded copy of `bytes` to `out`. The folded copy always has **exactly the same byte length**, so a
/// folded pool can share offsets with the original pool.
///
/// Folding is simple lowercase per code point; a code point whose lowercase form has a different encoded length
/// (or is more than one code point) is kept unchanged. Malformed bytes are copied as they are.
pub fn fold_into(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            out.push(b.to_ascii_lowercase());
            i += 1;
            continue;
        }
        match decode_one(&bytes[i..]) {
            Some((cp, n)) => {
                let mut done = false;
                if let Some(c) = char::from_u32(cp) {
                    let mut lower = c.to_lowercase();
                    if let (Some(l), None) = (lower.next(), lower.next())
                        && l.len_utf8() == n
                    {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
                        done = true;
                    }
                }
                if !done {
                    out.extend_from_slice(&bytes[i..i + n]);
                }
                i += n;
            }
            None => {
                out.push(b);
                i += 1;
            }
        }
    }
}

/// Case-folds `bytes` into a new vector (same length as the input).
pub fn fold(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    fold_into(&mut out, bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_round_trip_including_lone_surrogates() {
        let units: Vec<u16> = vec![0x41, 0xD83D, 0xDE00, 0xD800, 0x42, 0xDC00, 0x00E9, 0x4E2D];
        let mut w = Vec::new();
        push_utf16(&mut w, units.iter().copied());
        assert_eq!(to_utf16(&w), units);
    }

    #[test]
    fn fold_preserves_length_and_lowercases() {
        for s in ["Hello.TXT", "ÉCOLE Ünï", "İstanbul", "ΑΒΓ.doc", "中文ABC", "ẞ"] {
            let f = fold(s.as_bytes());
            assert_eq!(f.len(), s.len(), "{s}");
        }
        assert_eq!(fold(b"Hello.TXT"), b"hello.txt");
        assert_eq!(fold("ÉCOLE".as_bytes()), "école".as_bytes());
    }

    #[test]
    fn garbage_never_panics() {
        let mut x = 0x1234_5678_9ABC_DEF0u64;
        for _ in 0..20_000 {
            let mut buf = [0u8; 24];
            for b in &mut buf {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let len = (x >> 32) as usize % 25;
            let f = fold(&buf[..len]);
            assert_eq!(f.len(), len);
            let _ = to_utf16(&buf[..len]);
            let _ = to_string_lossy(&buf[..len]);
        }
    }
}
