//! Apply ASCII85 as the outermost filter only when required.
use crate::writer::{Writer, invalid};
use pdf_writer::{Name, Stream};
use std::{
    borrow::Cow,
    io::{self, Read, Result, Write},
};

pub(crate) struct StreamData<'a>(Cow<'a, [u8]>);

impl<W: Write> crate::Document<W> {
    /// Define a [reserved object](Self::reserve) from a reader of unknown length.
    /// Reads to EOF without seeking or buffering the whole payload. Set
    /// `compress` for Flate compression. ASCII documents also apply ASCII85.
    ///
    /// Supply only the additional dictionary entries. Yuba owns `Length`,
    /// `Filter` and `DecodeParms`. As with [Self::object], the caller is
    /// responsible for the validity of the payload and any references.
    /// Discard the partial document on error.
    ///
    /// ```
    /// # fn main() -> std::io::Result<()> {
    /// let mut doc = yuba::Document::new(Vec::new())?;
    /// let body = doc.reserve()?;
    /// doc.write_page(|page| {
    ///     page.media_box(yuba::PageBox::new(0., 0., 100., 100.))
    ///         .contents(body).resources();
    /// })?;
    /// doc.write_stream(body, true, |_| {}, &b"10 10 80 80 re f\n"[..])?;
    /// let pdf = doc.finish()?;
    /// # Ok(()) }
    /// ```
    pub fn write_stream(
        &mut self,
        id: pdf_writer::Ref,
        compress: bool,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>),
        mut input: impl Read,
    ) -> Result<()> {
        let ascii = self.writer.ascii;
        self.writer.stream_at(
            id,
            |d| {
                filters(d, ascii, compress.then_some(Name(b"FlateDecode")));
                dict(d);
            },
            |out| copy(&mut input, out, ascii, compress),
        )?;
        self.form_dependencies.resolved(id);
        Ok(())
    }
}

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
                |out| {
                    copy_with_level(
                        &mut bytes,
                        out,
                        ascii,
                        compress.then(flate2::Compression::default),
                    )
                },
            );
        }
        let compressed;
        let payload = if compress {
            compressed = self.compress_small(bytes)?;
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

    /// Generate successive blocks in one reusable buffer. The producer
    /// returns true if more input remains, even when this block is empty.
    pub(crate) fn write_blocks(
        &mut self,
        id: pdf_writer::Ref,
        compress: bool,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>, bool),
        mut next: impl FnMut(&mut Vec<u8>) -> bool,
    ) -> Result<()> {
        let mut block = Vec::new();
        let mut more = next(&mut block);
        if !more {
            return self.write_payload(id, &block, compress, dict);
        }
        let ascii = self.ascii;
        self.stream_at(
            id,
            |d| dict(d, ascii),
            |out| {
                encode(out, ascii, compress, |sink| {
                    loop {
                        sink.write_all(&block)?;
                        if !more {
                            return Ok(());
                        }
                        block.clear();
                        more = next(&mut block);
                    }
                })
            },
        )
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

/// Push generated data through the same filter order as reader-based copies.
pub(crate) fn encode(
    out: &mut dyn Write,
    ascii: bool,
    compress: bool,
    generate: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    if !ascii && !compress {
        return generate(out);
    }
    let mut sink = EncodedSink {
        out: Some(out),
        ascii: ascii.then(Ascii85::new),
    };
    if compress {
        let mut z = flate2::write::ZlibEncoder::new(&mut sink, flate2::Compression::fast());
        if let Err(error) = generate(&mut z) {
            // Drop may finish the zlib stream. Disconnect the pipe first,
            // even if the error came from the input rather than the sink.
            z.get_mut().out = None;
            return Err(error);
        }
        z.finish()?;
    } else {
        generate(&mut sink)?;
    }
    if let Some(encoder) = sink.ascii {
        encoder.finish(out)?;
    }
    Ok(())
}

struct EncodedSink<'a> {
    out: Option<&'a mut dyn Write>,
    ascii: Option<Ascii85>,
}

impl Write for EncodedSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        // ZlibEncoder may try to finish during drop. A failed write
        // must never be retried on a partially written PDF stream.
        let out = self.out.take().ok_or_else(|| invalid("failed stream"))?;
        if let Some(encoder) = &mut self.ascii {
            encoder.push(out, bytes)?;
        } else {
            out.write_all(bytes)?;
        }
        self.out = Some(out);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

pub(crate) fn copy(
    input: &mut dyn Read,
    out: &mut dyn Write,
    ascii: bool,
    compress: bool,
) -> Result<()> {
    copy_with_level(input, out, ascii, compress.then(flate2::Compression::fast))
}

pub(crate) fn copy_with_level(
    input: &mut dyn Read,
    out: &mut dyn Write,
    ascii: bool,
    compression: Option<flate2::Compression>,
) -> Result<()> {
    let encode = |src: &mut dyn Read, out: &mut dyn Write| {
        if ascii {
            copy_ascii85(src, out)
        } else {
            io::copy(src, out).map(|_| ())
        }
    };
    if let Some(level) = compression {
        let mut z = flate2::read::ZlibEncoder::new(input, level);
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

// Both pull readers and push pipelines can split a four-byte tuple.
// Buffer only one encoding block and pad once at end of stream.
const BLOCK: usize = 32 * 1024;
pub(crate) struct Ascii85 {
    bytes: Vec<u8>,
    used: usize,
    encoded: Vec<u8>,
}

impl Ascii85 {
    pub(crate) fn new() -> Self {
        Self {
            bytes: vec![0; BLOCK],
            used: 0,
            encoded: Vec::with_capacity(BLOCK / 4 * 5 + 2),
        }
    }

    pub(crate) fn push(&mut self, out: &mut dyn Write, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            let n = bytes.len().min(BLOCK - self.used);
            self.bytes[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.advance(out, n)?;
            bytes = &bytes[n..];
        }
        Ok(())
    }

    fn advance(&mut self, out: &mut dyn Write, n: usize) -> Result<()> {
        self.used += n;
        let complete = self.used / 4 * 4;
        if complete != 0 {
            self.encoded.clear();
            encode_groups(&self.bytes[..complete], &mut self.encoded);
            out.write_all(&self.encoded)?;
            self.bytes.copy_within(complete..self.used, 0);
            self.used -= complete;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self, out: &mut dyn Write) -> Result<()> {
        self.encoded.clear();
        encode_groups(&self.bytes[..self.used], &mut self.encoded);
        self.encoded.extend_from_slice(b"~>");
        out.write_all(&self.encoded)
    }
}

fn copy_ascii85(mut input: impl std::io::Read, out: &mut dyn Write) -> Result<()> {
    let mut encoder = Ascii85::new();
    loop {
        match input.read(&mut encoder.bytes[encoder.used..]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) => return encoder.finish(out),
            result => encoder.advance(out, result?)?,
        }
    }
}

#[test]
fn push_ascii85_handles_partial_groups_across_callbacks() -> Result<()> {
    let mut bytes = vec![0; BLOCK + 3];
    bytes[2..].fill(255);
    for n in [1, 3, 7, BLOCK - 1, BLOCK + 1] {
        let mut encoder = Ascii85::new();
        let mut out = Vec::new();
        for chunk in bytes.chunks(n) {
            encoder.push(&mut out, chunk)?;
        }
        encoder.finish(&mut out)?;
        assert_eq!(out, ascii85(&bytes)?);
    }
    Ok(())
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

#[test]
fn compressed_output_never_retries_a_partial_write() {
    struct ShortPipe(usize);
    impl Write for ShortPipe {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            self.0 += 1;
            match self.0 {
                1 => Ok(bytes.len().min(1)),
                2 => Err(io::ErrorKind::BrokenPipe.into()),
                _ => panic!("retried after a sink error"),
            }
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let mut noise = vec![0; 128 * 1024];
    blake3::Hasher::new().finalize_xof().fill(&mut noise);
    for ascii in [false, true] {
        for bytes in [&noise[..], &noise[..80]] {
            let err = encode(&mut ShortPipe(0), ascii, true, |w| w.write_all(bytes)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        }
    }
}
