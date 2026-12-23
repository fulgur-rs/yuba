//! Apply ASCII85 as the outermost filter only when required.
use crate::writer::{Writer, invalid};
use pdf_writer::{Name, Stream};
use std::{
    borrow::Cow,
    io::{Result, Write},
};

pub(crate) struct StreamData<'a>(Cow<'a, [u8]>);

impl<W: Write> Writer<W> {
    pub(crate) fn stream_data<'a>(&self, bytes: &'a [u8]) -> Result<StreamData<'a>> {
        i32::try_from(bytes.len()).map_err(|_| invalid("stream too long"))?;
        if self.ascii && !bytes.is_ascii() {
            Ok(StreamData(Cow::Owned(ascii85(bytes)?)))
        } else {
            Ok(StreamData(Cow::Borrowed(bytes)))
        }
    }
}

impl StreamData<'_> {
    #[cfg(feature = "pdf")]
    pub fn ascii_encoded(&self) -> bool {
        matches!(self.0, Cow::Owned(_))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn filters(&self, stream: &mut Stream<'_>, inner: Option<Name<'_>>) {
        let key = Name(b"Filter");
        let ascii = Name(b"ASCII85Decode");
        match (&self.0, inner) {
            (Cow::Owned(_), Some(filter)) => {
                stream.insert(key).array().items([ascii, filter]);
            }
            (Cow::Owned(_), None) => {
                stream.pair(key, ascii);
            }
            (_, Some(filter)) => {
                stream.pair(key, filter);
            }
            (_, None) => {}
        }
    }
}

fn ascii85(bytes: &[u8]) -> Result<Vec<u8>> {
    // The tail needs one extra digit, followed by the PDF end marker.
    // The input already fits in i32, so this sum fits even on 32-bit hosts.
    let size = bytes.len() + bytes.len().div_ceil(4) + 2;
    i32::try_from(size).map_err(|_| invalid("ASCII85 stream too long"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(std::io::Error::other)?;
    let (groups, tail) = bytes.as_chunks::<4>();
    for group in groups {
        if *group == [0; 4] {
            out.push(b'z');
        } else {
            out.extend_from_slice(&digits(*group));
        }
    }
    if !tail.is_empty() {
        let mut group = [0; 4];
        group[..tail.len()].copy_from_slice(tail);
        out.extend_from_slice(&digits(group)[..tail.len() + 1]);
    }
    out.extend_from_slice(b"~>");
    Ok(out)
}

fn digits(group: [u8; 4]) -> [u8; 5] {
    let mut n = u32::from_be_bytes(group);
    let mut bytes = [0; 5];
    for digit in bytes.iter_mut().rev() {
        *digit = b'!' + (n % 85) as u8;
        n /= 85;
    }
    bytes
}

#[test]
fn full_and_partial_groups() {
    for (input, expected) in [
        (&[0; 4][..], "z~>"),
        (&[0; 1], "!!~>"),
        (&[0; 2], "!!!~>"),
        (&[0; 3], "!!!!~>"),
        (&[255; 4], "s8W-!~>"),
        (b"Hello, world!", "87cURD_*#TDfTZ)+T~>"),
    ] {
        assert_eq!(ascii85(input).unwrap(), expected.as_bytes());
    }
}
