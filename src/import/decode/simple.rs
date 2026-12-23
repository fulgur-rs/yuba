//! Byte filters for segmented content. Decode directly from the borrowed
//! source into the current stage, with a strict bound before every write.
use super::*;

fn whitespace(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn emit(out: &mut Vec<u8>, left: &mut usize, bytes: &[u8]) -> Result<()> {
    *left = left
        .checked_sub(bytes.len())
        .ok_or_else(|| invalid("page contents exceed decode budget"))?;
    out.extend_from_slice(bytes);
    Ok(())
}

pub(super) fn hex(input: &[u8], out: &mut Vec<u8>, mut left: usize) -> Result<()> {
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
    while let Some(high) = next()? {
        let low = next()?;
        emit(out, &mut left, &[(high << 4) | low.unwrap_or(0)])?;
        if low.is_none() {
            break;
        }
    }
    Ok(())
}

pub(super) fn ascii85(input: &[u8], out: &mut Vec<u8>, mut left: usize) -> Result<()> {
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
                return Ok(());
            }
            _ => return Err(invalid("invalid ASCII85 content")),
        }
    }
    Err(invalid("incomplete ASCII85 content"))
}

pub(super) fn run_length(mut input: &[u8], out: &mut Vec<u8>, mut left: usize) -> Result<()> {
    while let Some((&tag, tail)) = input.split_first() {
        match tag {
            128 => return Ok(()),
            0..=127 => {
                let (literal, rest) = tail
                    .split_at_checked(usize::from(tag) + 1)
                    .ok_or_else(|| invalid("incomplete RunLength literal"))?;
                emit(out, &mut left, literal)?;
                input = rest;
            }
            _ => {
                let (&value, rest) = tail
                    .split_first()
                    .ok_or_else(|| invalid("incomplete RunLength repeat"))?;
                let count = 257 - usize::from(tag);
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
    fn hex_accepts_mixed_case_and_rejects_non_pdf_whitespace() {
        let mut out = Vec::new();
        hex(b"0123456789aBcDeFAbCdEf>", &mut out, 11).unwrap();
        assert_eq!(out, [1, 35, 69, 103, 137, 171, 205, 239, 171, 205, 239]);
        for invalid in [b"1\x0b2>".as_slice(), b"G0>", b"0g>", b"0"] {
            assert!(hex(invalid, &mut Vec::new(), 2).is_err());
        }
    }

    #[test]
    fn exact_budget_excludes_prefix_and_includes_tail() {
        type Decoder = fn(&[u8], &mut Vec<u8>, usize) -> Result<()>;
        for (decode, src, expected) in [
            (hex as Decoder, &b"6\x00F 2\r>\n"[..], &b"o "[..]),
            (ascii85, b"z87cUR\nDZ~>", b"\0\0\0\0Hello"),
            (ascii85, b"!!~>", b"\x00"),
            (ascii85, b"!!!~>", b"\x00\x00"),
            (ascii85, b"!!!!~>", b"\x00\x00\x00"),
            (run_length, b"\x01ab\xffc\x00d\x80", b"abccd"),
        ] {
            let mut out = vec![77];
            decode(src, &mut out, expected.len()).unwrap();
            assert_eq!(out[0], 77);
            assert_eq!(&out[1..], expected);
            let mut small = Vec::new();
            assert!(decode(src, &mut small, expected.len() - 1).is_err());
            assert!(small.len() < expected.len());
        }
    }
}
