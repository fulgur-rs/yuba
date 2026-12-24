//! Incremental byte filters. Keep at most one incomplete packet across
//! input windows, even when whitespace separates the digits.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Filter {
    Hex(Option<u8>),
    Ascii85 {
        group: u64,
        count: usize,
        tilde: bool,
    },
    RunLength(Option<u8>),
}

fn whitespace(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

impl Filter {
    pub(super) const HEX: Self = Self::Hex(None);
    pub(super) const ASCII85: Self = Self::Ascii85 {
        group: 0,
        count: 0,
        tilde: false,
    };
    pub(super) const RUN_LENGTH: Self = Self::RunLength(None);

    // Return the number of input bytes consumed, or None at the end marker.
    pub(super) fn decode(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        mut left: usize,
        batch: usize,
        last: bool,
    ) -> Result<Option<usize>> {
        let start = out.len();
        let mut bytes = input.iter();
        match self {
            Self::Hex(high) => {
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
                while let Some(&c) = bytes.next() {
                    let digit = DIGIT[usize::from(c)];
                    if digit != u8::MAX {
                        if let Some(h) = high.take() {
                            emit(out, &mut left, &[(h << 4) | digit])?;
                            if out.len() - start == batch {
                                return Ok(Some(input.len() - bytes.len()));
                            }
                        } else {
                            *high = Some(digit);
                        }
                    } else if c == b'>' {
                        if let Some(h) = high.take() {
                            emit(out, &mut left, &[h << 4])?;
                        }
                        return Ok(None);
                    } else if !whitespace(c) {
                        return Err(invalid("invalid ASCIIHex digit"));
                    }
                }
            }
            Self::Ascii85 {
                group,
                count,
                tilde,
            } => {
                let word = |n: u64| {
                    u32::try_from(n)
                        .map(u32::to_be_bytes)
                        .map_err(|_| invalid("ASCII85 group overflow"))
                };
                loop {
                    // Most encoded streams contain long runs of complete
                    // groups. Decode those without updating partial state.
                    if *count == 0 && !*tilde {
                        while let Some((digits, rest)) = bytes.as_slice().split_first_chunk::<5>() {
                            let [a, b, c, d, e] = digits.map(|v| v.wrapping_sub(b'!'));
                            if a.max(b).max(c).max(d).max(e) >= 85 {
                                break;
                            }
                            let value = u64::from(a) * 85u64.pow(4)
                                + u64::from(b) * 85u64.pow(3)
                                + u64::from(c) * 85u64.pow(2)
                                + u64::from(d) * 85
                                + u64::from(e);
                            emit(out, &mut left, &word(value)?)?;
                            bytes = rest.iter();
                            if out.len() - start == batch {
                                return Ok(Some(input.len() - bytes.len()));
                            }
                        }
                    }
                    let Some(&c) = bytes.next() else {
                        break;
                    };
                    match c {
                        b'>' if *tilde => {
                            if *count > 0 {
                                for _ in *count..5 {
                                    *group = *group * 85 + 84;
                                }
                                emit(out, &mut left, &word(*group)?[..*count - 1])?;
                            }
                            return Ok(None);
                        }
                        _ if *tilde => return Err(invalid("invalid ASCII85 terminator")),
                        c if whitespace(c) => continue,
                        b'z' if *count == 0 => emit(out, &mut left, &[0; 4])?,
                        b'!'..=b'u' => {
                            *group = *group * 85 + u64::from(c - b'!');
                            *count += 1;
                            if *count == 5 {
                                emit(out, &mut left, &word(*group)?)?;
                                *count = 0;
                                *group = 0;
                            }
                        }
                        b'~' if *count != 1 => *tilde = true,
                        _ => return Err(invalid("invalid ASCII85 content")),
                    }
                    if out.len() - start == batch {
                        return Ok(Some(input.len() - bytes.len()));
                    }
                }
            }
            Self::RunLength(packet) => {
                let mut rest = input;
                while !rest.is_empty() {
                    let tag = match packet.take() {
                        Some(tag) => tag,
                        None => {
                            let tag = rest[0];
                            if tag == 128 {
                                return Ok(None);
                            }
                            let count = if tag < 128 {
                                usize::from(tag) + 1
                            } else {
                                257 - usize::from(tag)
                            };
                            if count > batch - (out.len() - start) {
                                return Ok(Some(input.len() - rest.len()));
                            }
                            rest = &rest[1..];
                            tag
                        }
                    };
                    if tag < 128 {
                        let count = usize::from(tag) + 1;
                        let n = rest.len().min(count);
                        emit(out, &mut left, &rest[..n])?;
                        rest = &rest[n..];
                        if n < count {
                            *packet = Some(tag - n as u8);
                        }
                    } else if let Some((&value, tail)) = rest.split_first() {
                        let count = 257 - usize::from(tag);
                        left = left
                            .checked_sub(count)
                            .ok_or_else(|| invalid("page contents exceed decode budget"))?;
                        out.resize(out.len() + count, value);
                        rest = tail;
                    } else {
                        *packet = Some(tag);
                    }
                }
            }
        }
        if last {
            Err(invalid("incomplete byte filter content"))
        } else {
            Ok(Some(input.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_checks_tail_and_preserves_whole_packets() {
        for (mut filter, prefix, size, tail, expected) in [
            (
                Filter::HEX,
                b"20".repeat(128),
                128,
                &b" F>"[..],
                &[0xf0][..],
            ),
            (Filter::ASCII85, b"z".repeat(32), 128, b"!!~>", &[0]),
            (
                Filter::RUN_LENGTH,
                vec![130, 32],
                127,
                &[1, 97, 98, 128],
                b"ab",
            ),
        ] {
            let mut truncated = filter;
            let input = [prefix.as_slice(), tail].concat();
            let mut out = Vec::new();
            let next = filter
                .decode(&input, &mut out, 130, 128, true)
                .unwrap()
                .unwrap();
            assert_eq!(next, prefix.len());
            assert_eq!(out.len(), size);
            out.clear();
            assert_eq!(
                filter
                    .decode(&input[next..], &mut out, expected.len(), 128, true)
                    .unwrap(),
                None
            );
            assert_eq!(out, expected);
            out.clear();
            assert!(
                truncated
                    .decode(&input[next..input.len() - 1], &mut out, 128, 128, true)
                    .is_err()
            );
        }
    }

    #[test]
    fn hex_accepts_mixed_case_and_rejects_non_pdf_whitespace() {
        let mut hex = Filter::HEX;
        let mut out = Vec::new();
        hex.decode(b"0123456789aBcDeFAbCdEf>", &mut out, 11, usize::MAX, true)
            .unwrap();
        assert_eq!(out, [1, 35, 69, 103, 137, 171, 205, 239, 171, 205, 239]);
        for invalid in [b"1\x0b2>".as_slice(), b"G0>", b"0g>", b"0"] {
            let mut hex = Filter::HEX;
            assert!(
                hex.decode(invalid, &mut Vec::new(), 2, usize::MAX, true)
                    .is_err()
            );
        }
    }

    #[test]
    fn exact_budget_excludes_prefix_and_includes_tail() {
        for (filter, src, expected) in [
            (Filter::HEX, &b"6\x00F 2\r>\n"[..], &b"o "[..]),
            (Filter::ASCII85, b"z87cUR\nDZ~>", b"\0\0\0\0Hello"),
            (Filter::ASCII85, b"!!~>", b"\x00"),
            (Filter::ASCII85, b"!!!~>", b"\x00\x00"),
            (Filter::ASCII85, b"!!!!~>", b"\x00\x00\x00"),
            (Filter::RUN_LENGTH, b"\x01ab\xffc\x00d\x80", b"abccd"),
        ] {
            for split in 0..src.len() {
                let mut f = filter;
                let mut buf = Vec::new();
                if f.decode(&src[..split], &mut buf, expected.len(), usize::MAX, false)
                    .unwrap()
                    .is_none()
                {
                    assert_eq!(buf, expected);
                    continue;
                }
                assert_eq!(
                    f.decode(&src[split..], &mut buf, expected.len(), usize::MAX, true)
                        .unwrap(),
                    None
                );
                assert_eq!(buf, expected);
            }
            let mut out = vec![77];
            let mut decode = filter;
            decode
                .decode(src, &mut out, expected.len(), usize::MAX, true)
                .unwrap();
            assert_eq!(out[0], 77);
            assert_eq!(&out[1..], expected);
            let mut decode = filter;
            let mut small = Vec::new();
            assert!(
                decode
                    .decode(src, &mut small, expected.len() - 1, usize::MAX, true)
                    .is_err()
            );
            assert!(small.len() < expected.len());
        }
    }
}
