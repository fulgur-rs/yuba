//! Apply ASCII85 as the outermost filter only when required.
use crate::writer::{Writer, invalid};
use pdf_writer::{Name, Stream};
use std::{
    borrow::Cow,
    io::{self, Read, Result, Write},
};

pub(crate) struct StreamData<'a>(Cow<'a, [u8]>);

impl<W: Write> Writer<W> {
    /// Keep small streams in the object batch. For larger payloads, write
    /// the filters directly to the sink and resolve Length afterwards.
    pub(crate) fn write_payload(
        &mut self,
        id: pdf_writer::Ref,
        mut bytes: &[u8],
        compress: bool,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>, bool),
    ) -> Result<()> {
        if bytes.len() >= crate::writer::BATCH_BYTES {
            let ascii = self.ascii && (compress || !bytes.is_ascii());
            return self.stream_at(
                id,
                |d| dict(d, ascii),
                |out| copy(&mut bytes, out, ascii, compress),
            );
        }
        let compressed;
        let payload = if compress {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(bytes)?;
            compressed = z.finish()?;
            &compressed[..]
        } else {
            bytes
        };
        let encoded = self.stream_data(payload)?;
        self.object(id, |chunk| {
            dict(
                &mut chunk.stream(id, encoded.bytes()),
                encoded.ascii_encoded(),
            );
        })
    }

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
    pub fn ascii_encoded(&self) -> bool {
        matches!(self.0, Cow::Owned(_))
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn filters(&self, stream: &mut Stream<'_>, inner: Option<Name<'_>>) {
        filters(stream, matches!(self.0, Cow::Owned(_)), inner);
    }
}

pub(crate) fn filters(dict: &mut pdf_writer::Dict<'_>, ascii: bool, inner: Option<Name<'_>>) {
    let key = Name(b"Filter");
    let outer = Name(b"ASCII85Decode");
    match (ascii, inner) {
        (true, Some(filter)) => {
            dict.insert(key).array().items([outer, filter]);
        }
        (true, None) => {
            dict.pair(key, outer);
        }
        (false, Some(filter)) => {
            dict.pair(key, filter);
        }
        (false, None) => {}
    }
}

pub(crate) fn copy(
    input: &mut dyn Read,
    out: &mut dyn Write,
    ascii: bool,
    compress: bool,
) -> Result<()> {
    let encode = |src: &mut dyn Read, out: &mut dyn Write| {
        if ascii {
            copy_ascii85(src, out)
        } else {
            io::copy(src, out).map(|_| ())
        }
    };
    if compress {
        let mut z = flate2::read::ZlibEncoder::new(input, flate2::Compression::fast());
        encode(&mut z, out)
    } else {
        encode(input, out)
    }
}

fn ascii85(bytes: &[u8]) -> Result<Vec<u8>> {
    // The tail needs one extra digit, followed by the PDF end marker.
    // The input already fits in i32, so this sum fits even on 32-bit hosts.
    let size = bytes.len() + bytes.len().div_ceil(4) + 2;
    i32::try_from(size).map_err(|_| invalid("ASCII85 stream too long"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(std::io::Error::other)?;
    encode_groups(bytes, &mut out);
    out.extend_from_slice(b"~>");
    Ok(out)
}

fn encode_groups(bytes: &[u8], out: &mut Vec<u8>) {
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
}

fn copy_ascii85(mut input: impl std::io::Read, out: &mut dyn Write) -> Result<()> {
    // Only pad the final partial group, irrespective of read boundaries.
    const N: usize = 32 * 1024;
    let mut bytes = vec![0; N];
    let mut encoded = Vec::with_capacity(N / 4 * 5);
    let mut pending = 0;
    loop {
        let n = match input.read(&mut bytes[pending..]) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        let total = pending + n;
        let complete = total / 4 * 4;
        if complete > 0 {
            encoded.clear();
            encode_groups(&bytes[..complete], &mut encoded);
            out.write_all(&encoded)?;
            bytes.copy_within(complete..total, 0);
        }
        pending = total - complete;
        if n == 0 {
            encoded.clear();
            encode_groups(&bytes[..pending], &mut encoded);
            encoded.extend_from_slice(b"~>");
            return out.write_all(&encoded);
        }
    }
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
