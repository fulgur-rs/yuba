//! Byte filters for segmented content. Decode directly from the borrowed
//! source into the current stage, with a strict bound before every write.
use super::*;

// Stop between complete packets. A returned offset points to the first
// unread source byte. Only an explicit end marker returns None.
pub(super) type Filter = fn(&[u8], &mut Vec<u8>, usize, usize) -> Result<Option<usize>>;

fn whitespace(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(super) fn hex(
    input: &[u8],
    out: &mut Vec<u8>,
    mut left: usize,
    batch: usize,
) -> Result<Option<usize>> {
    let start = out.len();
    const DIGIT: [u8; 256] = {
        let mut table = [u8::MAX; 256];
        let mut i = 0;
        while i < 16 {
            if i < 10 {
                table[b'0' as usize + i] = i as u8;
            } else {
                table[b'a' as usize + i - 10] = i as u8;
                table[b'A' as usize + i - 10] = i as u8;
            }
            i += 1;
        }
        table
    };
    let mut bytes = input.iter().copied();
    let mut next = || loop {
        let Some(c) = bytes.next() else {
            return Err(invalid("incomplete ASCIIHex content"));
        };
        let v = DIGIT[usize::from(c)];
        if v != u8::MAX {
            return Ok(Some(v));
        }
        if c == b'>' {
            return Ok(None);
        }
        if !whitespace(c) {
            return Err(invalid("invalid ASCIIHex digit"));
        }
    };
    while out.len() - start < batch {
        let Some(high) = next()? else {
            return Ok(None);
        };
        let low = next()?;
        emit(out, &mut left, &[(high << 4) | low.unwrap_or(0)])?;
        if low.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(input.len() - bytes.len()))
}

pub(super) fn ascii85(
    input: &[u8],
    out: &mut Vec<u8>,
    mut left: usize,
    batch: usize,
) -> Result<Option<usize>> {
    let start = out.len();
    let mut group = 0u64;
    let mut count = 0;
    let mut bytes = input.iter().copied();
    let word = |n: u64| {
        u32::try_from(n)
            .map(u32::to_be_bytes)
            .map_err(|_| invalid("ASCII85 group overflow"))
    };
    while let Some(c) = bytes.next() {
        match c {
            c if whitespace(c) => continue,
            b'z' if count == 0 => emit(out, &mut left, &[0; 4])?,
            b'!'..=b'u' => {
                group = group * 85 + u64::from(c - b'!');
                count += 1;
                if count == 5 {
                    emit(out, &mut left, &word(group)?)?;
                    count = 0;
                    group = 0;
                }
            }
            b'~' if bytes.next() == Some(b'>') && count != 1 => {
                if count > 0 {
                    for _ in count..5 {
                        group = group * 85 + 84;
                    }
                    emit(out, &mut left, &word(group)?[..count - 1])?;
                }
                return Ok(None);
            }
            _ => return Err(invalid("invalid ASCII85 content")),
        }
        if out.len() - start == batch {
            return Ok(Some(input.len() - bytes.len()));
        }
    }
    Err(invalid("incomplete ASCII85 content"))
}

pub(super) fn run_length(
    mut input: &[u8],
    out: &mut Vec<u8>,
    mut left: usize,
    batch: usize,
) -> Result<Option<usize>> {
    let start = out.len();
    let len = input.len();
    while let Some((&tag, tail)) = input.split_first() {
        let count = match tag {
            128 => return Ok(None),
            0..=127 => usize::from(tag) + 1,
            _ => 257 - usize::from(tag),
        };
        if count > batch - (out.len() - start) {
            return Ok(Some(len - input.len()));
        }
        match tag {
            0..=127 => {
                let (literal, rest) = tail
                    .split_at_checked(count)
                    .ok_or_else(|| invalid("incomplete RunLength literal"))?;
                emit(out, &mut left, literal)?;
                input = rest;
            }
            _ => {
                let (&value, rest) = tail
                    .split_first()
                    .ok_or_else(|| invalid("incomplete RunLength repeat"))?;

                left = left
                    .checked_sub(count)
                    .ok_or_else(|| invalid("page contents exceed decode budget"))?;
                out.resize(out.len() + count, value);
                input = rest;
            }
        }
    }
    Err(invalid("incomplete RunLength content"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_checks_tail_and_preserves_whole_packets() {
        for (filter, prefix, size, tail, expected) in [
            (
                hex as Filter,
                b"20".repeat(128),
                128,
                &b" F>"[..],
                &[0xf0][..],
            ),
            (ascii85, b"z".repeat(32), 128, b"!!~>", &[0]),
            (run_length, vec![130, 32], 127, &[1, 97, 98, 128], b"ab"),
        ] {
            let input = [prefix.as_slice(), tail].concat();
            let mut out = Vec::new();
            let next = filter(&input, &mut out, 130, 128).unwrap().unwrap();
            assert_eq!(next, prefix.len());
            assert_eq!(out.len(), size);
            out.clear();
            assert_eq!(
                filter(&input[next..], &mut out, expected.len(), 128).unwrap(),
                None
            );
            assert_eq!(out, expected);
            out.clear();
            assert!(filter(&input[next..input.len() - 1], &mut out, 128, 128).is_err());
        }
    }

    #[test]
    fn hex_accepts_mixed_case_and_rejects_non_pdf_whitespace() {
        let mut out = Vec::new();
        hex(b"0123456789aBcDeFAbCdEf>", &mut out, 11, usize::MAX).unwrap();
        assert_eq!(out, [1, 35, 69, 103, 137, 171, 205, 239, 171, 205, 239]);
        for invalid in [b"1\x0b2>".as_slice(), b"G0>", b"0g>", b"0"] {
            assert!(hex(invalid, &mut Vec::new(), 2, usize::MAX).is_err());
        }
    }

    #[test]
    fn exact_budget_excludes_prefix_and_includes_tail() {
        for (decode, src, expected) in [
            (hex as Filter, &b"6\x00F 2\r>\n"[..], &b"o "[..]),
            (ascii85, b"z87cUR\nDZ~>", b"\0\0\0\0Hello"),
            (ascii85, b"!!~>", b"\x00"),
            (ascii85, b"!!!~>", b"\x00\x00"),
            (ascii85, b"!!!!~>", b"\x00\x00\x00"),
            (run_length, b"\x01ab\xffc\x00d\x80", b"abccd"),
        ] {
            let mut out = vec![77];
            decode(src, &mut out, expected.len(), usize::MAX).unwrap();
            assert_eq!(out[0], 77);
            assert_eq!(&out[1..], expected);
            let mut small = Vec::new();
            assert!(decode(src, &mut small, expected.len() - 1, usize::MAX).is_err());
            assert!(small.len() < expected.len());
        }
    }
}
