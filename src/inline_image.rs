//! Locate inline image boundaries without expanding samples or scanning
//! arbitrary binary data for a plausible EI operator.
use crate::validation::untrimmed;

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn token<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    while !bytes.is_empty() {
        let t = untrimmed(bytes);
        if !matches!(t, [b'%', ..] | [0 | b' ' | b'\t' | b'\n' | b'\r' | 12]) {
            return Some(t);
        }
    }
    None
}

fn positive(t: &[u8]) -> Option<usize> {
    std::str::from_utf8(t).ok()?.parse().ok().filter(|&n| n > 0)
}

/// Return the remaining content after EI. An inline image must be complete
/// in this chunk. Unknown encodings need an independent PDF reader.
pub(crate) fn after(mut bytes: &[u8]) -> Option<&[u8]> {
    let (mut width, mut height, mut channels, mut bits) = (None, None, None, None);
    let mut mask = false;
    let mut filter = None;
    loop {
        let key = token(&mut bytes)?;
        if key == b"ID" {
            // Do not trim: the first pixel itself can be white space.
            bytes = match bytes {
                [b'\r', b'\n', rest @ ..] | [0 | 9 | 10 | 12 | 13 | 32, rest @ ..] => rest,
                _ => return None,
            };
            break;
        }
        let value = token(&mut bytes)?;
        match key {
            b"/W" | b"/Width" => width = Some(positive(value)?),
            b"/H" | b"/Height" => height = Some(positive(value)?),
            b"/BPC" | b"/BitsPerComponent" => bits = Some(positive(value)?),
            b"/CS" | b"/ColorSpace" => {
                channels = match value {
                    b"/G" | b"/DeviceGray" => Some(1),
                    b"/RGB" | b"/DeviceRGB" => Some(3),
                    b"/CMYK" | b"/DeviceCMYK" => Some(4),
                    _ => return None,
                }
            }
            b"/IM" | b"/ImageMask" => {
                mask = match value {
                    b"true" => true,
                    b"false" => false,
                    _ => return None,
                }
            }
            b"/I" | b"/Interpolate" if matches!(value, b"true" | b"false") => {}
            b"/Intent" if value.starts_with(b"/") => {}
            b"/D" | b"/Decode" if value == b"[" => loop {
                let entry = token(&mut bytes)?;
                if entry == b"]" {
                    break;
                }
                if !std::str::from_utf8(entry)
                    .ok()?
                    .parse::<f32>()
                    .ok()?
                    .is_finite()
                {
                    return None;
                }
            },
            b"/F" | b"/Filter" => filter = Some(value),
            _ => return None,
        }
    }
    let (bits, channels) = if mask { (1, 1) } else { (bits?, channels?) };
    if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return None;
    }
    let row = width?.checked_mul(channels)?.checked_mul(bits)?.div_ceil(8);
    let len = row.checked_mul(height?)?;
    let end = match filter {
        None => len,
        Some(b"/AHx" | b"/ASCIIHexDecode") => hex_end(bytes, len)?,
        Some(b"/A85" | b"/ASCII85Decode") => base85_end(bytes, len)?,
        _ => return None,
    };
    bytes = bytes.get(end..)?;
    if !matches!(bytes.first(), Some(0 | 9 | 10 | 12 | 13 | 32)) {
        return None;
    }
    (token(&mut bytes)? == b"EI").then_some(bytes)
}

// Count samples while locating the ASCII end marker. A missing marker
// must not swallow subsequent operators up to an unrelated '>'.
fn hex_end(bytes: &[u8], len: usize) -> Option<usize> {
    let mut digits = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'>' {
            return (digits.div_ceil(2) == len).then_some(i + 1);
        }
        if b.is_ascii_hexdigit() {
            digits += 1;
        } else if !space(b) {
            return None;
        }
    }
    None
}

fn base85_end(bytes: &[u8], mut remaining: usize) -> Option<usize> {
    let mut digits = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'~' if bytes.get(i + 1) == Some(&b'>') => {
                return (digits != 1 && remaining == digits.saturating_sub(1)).then_some(i + 2);
            }
            b'z' if digits == 0 => remaining = remaining.checked_sub(4)?,
            b'!'..=b'u' => {
                digits += 1;
                if digits == 5 {
                    digits = 0;
                    remaining = remaining.checked_sub(4)?;
                }
            }
            _ if space(b) => {}
            _ => return None,
        }
    }
    None
}
