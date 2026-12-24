//! Locate inline image boundaries without retaining samples or scanning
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
            b"/F" | b"/Filter" if filter.is_none() => {
                filter = Some(if value == b"[" {
                    let name = token(&mut bytes)?;
                    if token(&mut bytes)? != b"]" {
                        return None;
                    }
                    name
                } else {
                    value
                });
            }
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
        Some(b"/RL" | b"/RunLengthDecode") => run_length_end(bytes, len)?,
        Some(b"/Fl" | b"/FlateDecode") => flate_end(bytes, len)?,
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

// Literal packets can contain both EI and the end-of-data byte.
fn run_length_end(bytes: &[u8], mut remaining: usize) -> Option<usize> {
    let mut pos = 0;
    loop {
        let control = usize::from(*bytes.get(pos)?);
        pos += 1;
        let (encoded, decoded) = match control {
            128 => return (remaining == 0).then_some(pos),
            0..=127 => (control + 1, control + 1),
            _ => (1, 257 - control),
        };
        remaining = remaining.checked_sub(decoded)?;
        pos = pos.checked_add(encoded)?;
    }
}

// Require the zlib trailer and stop precisely there. A buffered Read can
// return EOF on truncated input or consume the operators after the image.
fn flate_end(bytes: &[u8], mut remaining: usize) -> Option<usize> {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut decoder = Decompress::new(true);
    let mut scratch = [0; 8192];
    loop {
        let input = decoder.total_in() as usize;
        let before = decoder.total_out();
        // Probe at most one byte beyond the expected size, including when
        // the final output filled the scratch buffer exactly.
        let n = scratch.len().min(remaining.saturating_add(1));
        let status = decoder
            .decompress(&bytes[input..], &mut scratch[..n], FlushDecompress::None)
            .ok()?;
        let produced = (decoder.total_out() - before) as usize;
        remaining = remaining.checked_sub(produced)?;
        let end = decoder.total_in() as usize;
        if status == Status::StreamEnd {
            return (remaining == 0).then_some(end);
        }
        if end == input && produced == 0 {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn run_length_packets_require_exact_samples_and_terminator() {
        // 128 repeated bytes, a literal 128 and two more repeated bytes.
        let bytes = [129, 42, 0, 128, 255, 255, 128, 32, 69, 73];
        assert_eq!(run_length_end(&bytes, 131), Some(7));
        for len in [130, 132] {
            assert_eq!(run_length_end(&bytes, len), None);
        }
        for end in 0..7 {
            assert_eq!(run_length_end(&bytes[..end], 131), None);
        }
        assert_eq!(
            after(b"/W 9 /H 1 /IM true /F [/RL] ID \xffX\x80 EI Q"),
            Some(b" Q".as_slice())
        );
    }

    #[test]
    fn flate_checks_the_entire_trailer_and_sample_count() {
        for len in [1, 8192, 8193, 32768] {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(&vec![0; len]).unwrap();
            let mut bytes = z.finish().unwrap();
            let end = bytes.len();
            bytes.extend(b" EI Q");
            assert_eq!(flate_end(&bytes, len), Some(end));
            for wrong in [len - 1, len + 1, usize::MAX] {
                assert_eq!(flate_end(&bytes, wrong), None);
            }
            assert_eq!(flate_end(&bytes[..end - 1], len), None);
            bytes[end - 1] ^= 1;
            assert_eq!(flate_end(&bytes, len), None);
        }
    }
}
