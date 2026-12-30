mod arrays;
mod offsets;
use offsets::Offsets;
use pdf_writer::{Chunk, Ref};
use std::io::{self, Result, Write};

pub(crate) const MAX_REAL_14: f32 = 32767.;
pub(crate) const MAX_ARRAY_14: usize = 8191;

// pdf-writer 0.14 converts both signs of 2^31 to i32 before writing.
// The positive value saturates and the negative value overflows abs().
pub(crate) const I32_BOUNDARY: f32 = 2_147_483_648.;

pub(crate) fn encodable_coordinate(value: f32) -> bool {
    value.is_finite() && value.abs() != I32_BOUNDARY
}

pub(crate) fn encodable_rect(r: pdf_writer::Rect) -> bool {
    [r.x1, r.y1, r.x2, r.y2]
        .into_iter()
        .all(encodable_coordinate)
}

const BATCH: usize = 128;
pub(crate) const BATCH_BYTES: usize = 64 * 1024;
const CLASSIC_MAX: u64 = 9_999_999_999;
// Reserve 56 bits for file positions. Use the high byte for navigation
// and PDF/UA form coverage without allocating a second per-object index.
const PAGE: u64 = 1 << 63;
const TAGGED_FORM: u64 = 1 << 62;
const TAGGED_FORM_USED: u64 = 1 << 61;
const FORM_SHIFT: u32 = 56;
const OFFSET_MASK: u64 = (1 << FORM_SHIFT) - 1;
const _: () = assert!(CLASSIC_MAX <= OFFSET_MASK);
pub(crate) fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Limits on a single serialized PDF 1.4 value. These are independent of
/// the application's memory budget and do not limit the number of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitError {
    Real,
    Array,
    Dictionary,
}
impl std::fmt::Display for LimitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Real => "PDF 1.4 real magnitude exceeds 32767",
            Self::Array => "PDF 1.4 array exceeds 8191 elements",
            Self::Dictionary => "PDF 1.4 dictionary exceeds 4095 entries",
        })
    }
}
impl std::error::Error for LimitError {}

fn check_limits(version: (u8, u8), limits: &pdf_writer::Limits) -> Result<()> {
    if version != (1, 4) {
        return Ok(());
    }
    let violation = if limits.real() > MAX_REAL_14 {
        LimitError::Real
    } else if limits.array_len() > MAX_ARRAY_14 {
        LimitError::Array
    } else if limits.dict_entries() > 4095 {
        LimitError::Dictionary
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidData, violation))
}

/// Index positions by object number, regardless of definition order.
/// Zero denotes an outstanding reservation (the header occupies byte zero).
pub(crate) struct Writer<W> {
    out: W,
    pub(crate) ascii: bool,
    pub(crate) version: (u8, u8),
    pub(crate) xref_stream: bool,
    pub(crate) image_compression: flate2::Compression,
    pos: u64,
    offsets: Offsets,
    chunk: Chunk,
    count: usize,
    failed: bool,
    content_hash: Option<Box<blake3::Hasher>>,
    encoder: Option<(flate2::Compression, flate2::write::ZlibEncoder<Vec<u8>>)>,
}
impl<W: Write> Writer<W> {
    pub fn new(mut out: W, version: (u8, u8), ascii_marker: bool) -> Result<Self> {
        crate::PdfVersion::try_from(version)?;
        let mut header = *b"%PDF-1.7\n%\x80\x80\x80\x80\n";
        header[5] = b'0' + version.0;
        header[7] = b'0' + version.1;
        if ascii_marker {
            header[10..14].copy_from_slice(b"Yuba");
        }
        out.write_all(&header)?;
        Ok(Self {
            out,
            ascii: false,
            version,
            xref_stream: false,
            image_compression: flate2::Compression::fast(),
            pos: header.len() as u64,
            offsets: Offsets::new(),
            chunk: Chunk::with_capacity(16 * 1024),
            count: 0,
            failed: false,
            content_hash: None,
            encoder: None,
        })
    }
    // Reset the dictionary for every PDF stream. Keep only the compressor
    // workspace, never a completed stream or its output allocation.
    pub(crate) fn compress_small(&mut self, input: &[u8]) -> Result<Vec<u8>> {
        self.compress_with(flate2::Compression::default(), |encoder| {
            encoder.write_all(input)
        })
    }

    pub(crate) fn compress_small_image_with(
        &mut self,
        write: impl FnOnce(&mut flate2::write::ZlibEncoder<Vec<u8>>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        self.compress_with(self.image_compression, write)
    }

    fn compress_with(
        &mut self,
        level: flate2::Compression,
        write: impl FnOnce(&mut flate2::write::ZlibEncoder<Vec<u8>>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        // Only return a clean workspace to the cache, even on a partial write.
        // Keep at most one workspace even in documents mixing text and
        // images. ZlibEncoder::reset preserves its original compression level.
        let mut encoder = self
            .encoder
            .take()
            .filter(|(previous, _)| *previous == level)
            .map(|(_, encoder)| encoder)
            .unwrap_or_else(|| flate2::write::ZlibEncoder::new(Vec::new(), level));
        write(&mut encoder)?;
        let compressed = encoder.reset(Vec::new())?;
        self.encoder = Some((level, encoder));
        Ok(compressed)
    }

    pub(crate) fn release_encoder(&mut self) {
        self.encoder = None;
    }

    // Inspect operators before compression discards their typed limits.
    pub fn finish_content(&mut self, content: pdf_writer::Content) -> Result<Vec<u8>> {
        let buf = content.finish();
        check_limits(self.version, buf.limits()).inspect_err(|_| self.invalidate())?;
        Ok(buf.into_vec())
    }
    pub fn invalidate(&mut self) {
        self.failed = true;
    }
    pub fn position(&self) -> u64 {
        self.pos
    }
    pub fn objects(&self) -> usize {
        self.offsets.len() - 1
    }
    pub fn pending_bytes(&self) -> usize {
        self.chunk.len()
    }
    pub fn index_bytes(&self) -> usize {
        self.offsets.bytes()
    }
    pub fn reserve(&mut self) -> Result<Ref> {
        let id = i32::try_from(self.offsets.len()).map_err(|_| invalid("too many objects"))?;
        self.offsets.reserve();
        Ok(Ref::new(id))
    }
    pub fn page_object(&mut self, id: Ref, write: impl FnOnce(&mut Chunk)) -> Result<()> {
        self.object(id, write)?;
        self.offsets.flag(id, PAGE);
        Ok(())
    }
    pub(crate) fn is_reserved(&self, id: Ref) -> bool {
        self.offsets.get(id) == Some(0)
    }
    pub(crate) fn is_defined(&self, id: Ref) -> bool {
        self.offsets.get(id).is_some_and(|v| v != 0)
    }
    pub fn is_page(&self, id: Ref) -> bool {
        self.offsets.get(id).is_some_and(|v| v & PAGE != 0)
    }
    pub(crate) fn check_plain_form(&self, id: Ref) -> Result<()> {
        match self.offsets.get(id) {
            None => Err(invalid("unreserved form reference")),
            Some(offset) if offset & PAGE != 0 => Err(invalid("page used as a form")),
            Some(offset) if offset & TAGGED_FORM != 0 => {
                Err(invalid("tagged group requires draw_group"))
            }
            _ => Ok(()),
        }
    }
    pub(crate) fn mark_tagged_form(&mut self, id: Ref) {
        self.offsets.flag(id, TAGGED_FORM);
    }
    // Observe actual Do operators, including replays through raw content.
    pub(crate) fn repeated_tagged_form(&mut self, id: Ref) -> bool {
        let Some(slot) = self.offsets.get(id) else {
            return false;
        };
        if slot & TAGGED_FORM == 0 {
            return false;
        }
        let used = slot & TAGGED_FORM_USED != 0;
        self.offsets.flag(id, TAGGED_FORM_USED);
        used
    }
    // Only called after object() has accepted this form's reservation.
    pub(crate) fn set_form_coverage(&mut self, id: Ref, coverage: u8) {
        debug_assert!(coverage < 16);
        self.offsets
            .flag(id, u64::from(coverage & 15) << FORM_SHIFT);
    }
    pub(crate) fn form_coverage(&self, id: Ref) -> Option<u8> {
        let offset = self.offsets.get(id)?;
        (offset != 0).then_some(((offset >> FORM_SHIFT) & 15) as u8)
    }
    fn offset_limit(&self) -> u64 {
        if self.version == (1, 4) {
            CLASSIC_MAX
        } else {
            OFFSET_MASK
        }
    }
    fn index_options(&self) -> IndexOptions {
        IndexOptions {
            limit: self.offset_limit(),
            stream: self.xref_stream,
            ascii: self.ascii,
        }
    }
    pub fn object(&mut self, id: Ref, write: impl FnOnce(&mut Chunk)) -> Result<()> {
        if self.failed {
            return Err(invalid("failed PDF writer"));
        }
        self.failed = true;
        let limit = self.offset_limit();
        let pos = self
            .pos
            .checked_add(self.chunk.len() as u64)
            .filter(|v| *v <= limit)
            .ok_or_else(|| invalid("xref offset overflow"))?;
        if !self.offsets.define(id, pos) {
            return Err(invalid("invalid or duplicate object"));
        }
        write(&mut self.chunk);
        check_limits(self.version, self.chunk.limits())?;
        self.count += 1;
        if self.chunk.refs().len() != self.count
            || self.chunk.refs().nth(self.count - 1) != Some(id)
        {
            return Err(invalid("object ID mismatch"));
        }
        self.failed = false;
        if self.count >= BATCH || self.chunk.len() >= BATCH_BYTES {
            self.drain()?;
        }
        Ok(())
    }
    /// Write a stream of unknown length between complete object batches.
    /// Keep the writer poisoned until the stream and its length are committed.
    pub fn stream<T>(
        &mut self,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>),
        body: impl FnOnce(&mut dyn Write) -> Result<T>,
    ) -> Result<(Ref, T)> {
        let id = self.reserve()?;
        self.stream_at(id, dict, body).map(|result| (id, result))
    }

    /// Write a stream at a previously reserved object number.
    pub(crate) fn stream_at<T>(
        &mut self,
        id: Ref,
        dict: impl FnOnce(&mut pdf_writer::Dict<'_>),
        body: impl FnOnce(&mut dyn Write) -> Result<T>,
    ) -> Result<T> {
        self.drain()?;
        self.failed = true;
        if !self.offsets.define(id, self.pos) {
            return Err(invalid("invalid or duplicate stream object"));
        }
        let length = self.reserve()?;
        let mut header = Chunk::new();
        {
            let mut d = header.indirect(id).dict();
            d.pair(pdf_writer::Name(b"Length"), length);
            dict(&mut d);
        }
        check_limits(self.version, header.limits())?;
        let prefix = stream_prefix(&header)?;
        let limit = self.offset_limit();
        let mut out = StreamOutput {
            writer: self,
            limit,
        };
        out.write_all(prefix)?;
        out.write_all(STREAM_START)?;
        let start = out.writer.pos;
        out.limit = start + i32::MAX as u64;
        let result = body(&mut out)?;
        let len = i32::try_from(out.writer.pos - start).map_err(|_| invalid("stream too long"))?;
        out.limit = limit;
        out.write_all(STREAM_END)?;
        self.failed = false;
        self.object(length, |c| c.indirect(length).primitive(len))?;
        Ok(result)
    }

    pub fn enable_content_ids(&mut self) -> Result<()> {
        if self.objects() != 1 || self.count != 0 {
            return Err(invalid("enable content IDs before writing objects"));
        }
        self.content_hash = Some(Box::default());
        Ok(())
    }

    pub fn hashing(&self) -> bool {
        self.content_hash.is_some()
    }

    pub fn content_id(&mut self, seed: &[u8]) -> Option<String> {
        let mut hash = self.content_hash.take()?;
        // Include buffered objects without forcing another write.
        let digest = hash.update(self.chunk.as_bytes()).update(seed).finalize();
        // UUIDv8 with 122 application-defined bits from the digest.
        let mut bytes = *digest.as_bytes();
        bytes[6] = 0x80 | (bytes[6] & 0x0f);
        bytes[8] = 0x80 | (bytes[8] & 0x3f);
        let hex = blake3::Hash::from(bytes).to_hex();
        Some(format!(
            "urn:uuid:{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        ))
    }

    pub fn drain(&mut self) -> Result<()> {
        if self.failed {
            return Err(invalid("failed PDF writer"));
        }
        if self.count != 0 {
            self.failed = true;
            // Check the complete batch once, including low-level callbacks.
            if self.ascii && !self.chunk.as_bytes().is_ascii() {
                return Err(invalid("binary object in ASCII PDF"));
            }
            let end = self
                .pos
                .checked_add(self.chunk.len() as u64)
                .filter(|&v| v <= self.offset_limit())
                .ok_or_else(|| invalid("xref offset overflow"))?;
            self.out.write_all(self.chunk.as_bytes())?;
            if let Some(hash) = &mut self.content_hash {
                hash.update(self.chunk.as_bytes());
            }
            self.pos = end;
            self.chunk = Chunk::with_capacity(16 * 1024);
            self.count = 0;
            self.failed = false;
        }
        Ok(())
    }
    pub fn flush(&mut self) -> Result<()> {
        self.drain()?;
        self.failed = true;
        self.out.flush()?;
        self.failed = false;
        Ok(())
    }
    pub fn finish(mut self, root: Ref, info: Option<Ref>) -> Result<W> {
        self.drain()?;
        let options = self.index_options();
        write_index(
            &mut self.out,
            &self.offsets,
            root,
            info,
            self.pos,
            None,
            options,
        )?;
        Ok(self.out)
    }

    // Only the reserved final metadata object is missing from the index.
    pub(crate) fn split_tail(mut self, id: Ref, root: Ref, info: Option<Ref>) -> Result<(W, Tail)> {
        self.drain()?;
        if !self.offsets.define(id, self.pos) {
            return Err(invalid("invalid metadata reservation"));
        }
        let options = self.index_options();
        Ok((
            self.out,
            Tail {
                options,
                offsets: self.offsets,
                root,
                info,
                pos: self.pos,
                id,
            },
        ))
    }
}
const STREAM_START: &[u8] = b"\nstream\n";
const STREAM_END: &[u8] = b"\nendstream\nendobj\n\n";

// pdf-writer 0.14 only accepts contiguous payloads for Stream.
// Keep its dictionary serialization and replace the object terminator.
fn stream_prefix(header: &Chunk) -> Result<&[u8]> {
    header
        .as_bytes()
        .strip_suffix(b"\nendobj\n\n")
        .ok_or_else(|| invalid("unexpected stream dictionary framing"))
}

struct StreamOutput<'a, W> {
    writer: &'a mut Writer<W>,
    limit: u64,
}
impl<W: Write> Write for StreamOutput<'_, W> {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        let w = &mut self.writer;
        let pos = w
            .pos
            .checked_add(b.len() as u64)
            .filter(|&n| n <= w.offset_limit())
            .ok_or_else(|| invalid("xref offset overflow"))?;
        if pos > self.limit {
            return Err(invalid("stream too long"));
        }
        if w.ascii && !b.is_ascii() {
            return Err(invalid("binary stream in ASCII PDF"));
        }
        w.out.write_all(b)?;
        if let Some(hash) = &mut w.content_hash {
            hash.update(b);
        }
        w.pos = pos;
        Ok(b.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.writer.out.flush()
    }
}

#[derive(Clone, Copy)]
struct IndexOptions {
    limit: u64,
    stream: bool,
    ascii: bool,
}

pub(crate) struct Tail {
    options: IndexOptions,
    offsets: Offsets,
    root: Ref,
    info: Option<Ref>,
    pos: u64,
    id: Ref,
}
impl Tail {
    pub fn write(&self, out: &mut impl Write, xml: &str, id: &str) -> Result<()> {
        let len = i32::try_from(xml.len()).map_err(|_| invalid("metadata too long"))?;
        let mut chunk = Chunk::new();
        let parts: &[&[u8]] = if xml.len() < BATCH_BYTES {
            chunk.metadata(self.id, xml.as_bytes());
            &[chunk.as_bytes()]
        } else {
            // Both the verifier and final sink use the same fixed object
            // index. The XML is complete, so keep Length direct.
            {
                let mut dict = chunk.indirect(self.id).dict();
                dict.pair(pdf_writer::Name(b"Length"), len);
                crate::metadata::xmp_dictionary(&mut dict);
            }
            &[
                stream_prefix(&chunk)?,
                STREAM_START,
                xml.as_bytes(),
                STREAM_END,
            ]
        };
        let pos = parts
            .iter()
            .try_fold(self.pos, |pos, part| pos.checked_add(part.len() as u64))
            .ok_or_else(|| invalid("xref overflow"))?;
        for part in parts {
            for bytes in part.chunks(BATCH_BYTES) {
                out.write_all(bytes)?;
            }
        }
        write_index(
            out,
            &self.offsets,
            self.root,
            self.info,
            pos,
            Some(id),
            self.options,
        )
    }
}
fn write_index(
    out: &mut impl Write,
    offsets: &Offsets,
    root: Ref,
    info: Option<Ref>,
    pos: u64,
    id: Option<&str>,
    options: IndexOptions,
) -> Result<()> {
    let n = offsets.len();
    if !offsets.complete() || pos > options.limit {
        return Err(invalid("unresolved PDF object or xref overflow"));
    }
    let mut out = io::BufWriter::with_capacity(BATCH_BYTES, out);
    let result = (|| {
        let info = info
            .map(|r| format!(" /Info {} 0 R", r.get()))
            .unwrap_or_default();
        let ids = id.map(|v| format!(" /ID [<{v}><{v}>]")).unwrap_or_default();
        if options.stream || pos > CLASSIC_MAX {
            write_xref_stream(&mut out, offsets, pos, root, &info, &ids, options.ascii)?;
        } else {
            write!(out, "xref\n0 {n}\n0000000000 65535 f\r\n")?;
            for offset in offsets.iter().skip(1) {
                let offset = offset & OFFSET_MASK;
                write!(out, "{offset:010} 00000 n\r\n")?;
            }
            writeln!(
                out,
                "trailer\n<< /Size {n} /Root {} 0 R{info}{ids} >>",
                root.get()
            )?;
        }
        write!(out, "startxref\n{pos}\n%%EOF\n")?;
        out.flush()
    })();
    // Drop would retry any remaining bytes after a partial write failure,
    // potentially publishing a complete trailer despite returning an error.
    let _ = out.into_parts();
    result
}

// The index stream describes itself. Its length must be direct, so choose
// fixed-width rows and an optional fixed-rate ASCII encoding before writing.
fn write_xref_stream(
    out: &mut impl Write,
    offsets: &Offsets,
    pos: u64,
    root: Ref,
    info: &str,
    ids: &str,
    ascii: bool,
) -> Result<()> {
    let object = offsets.len();
    let size = i32::try_from(object)
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| invalid("too many xref entries"))?;
    let width = (u64::BITS - pos.leading_zeros()).div_ceil(8) as usize;
    let row = width + 3;
    let length = i64::from(size) * row as i64;
    let (length, filter) = if ascii {
        (length * 2 + 1, " /Filter /ASCIIHexDecode")
    } else {
        (length, "")
    };
    let length = i32::try_from(length).map_err(|_| invalid("xref stream too long"))?;
    writeln!(
        out,
        "{object} 0 obj\n<< /Type /XRef /Size {size} /W [1 {width} 2] /Root {} 0 R{info}{ids}{filter} /Length {length} >>\nstream",
        root.get()
    )?;
    let mut entry = [0u8; 10];
    let mut hex = [[0u8; 2]; 10];
    for (index, offset) in offsets.iter().chain(std::iter::once(pos)).enumerate() {
        if index == 0 {
            entry[row - 2..row].fill(255);
        } else {
            entry[0] = 1;
            entry[1..1 + width].copy_from_slice(&(offset & OFFSET_MASK).to_be_bytes()[8 - width..]);
            entry[row - 2..row].fill(0);
        }
        if ascii {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            for (pair, byte) in hex.iter_mut().zip(&entry[..row]) {
                pair[0] = HEX[usize::from(byte >> 4)];
                pair[1] = HEX[usize::from(byte & 15)];
            }
            out.write_all(hex[..row].as_flattened())?;
        } else {
            out.write_all(&entry[..row])?;
        }
    }
    if ascii {
        out.write_all(b">")?;
    }
    out.write_all(b"\nendstream\nendobj\n")
}

#[test]
fn stream_limit_rejects_the_first_excess_write() -> Result<()> {
    let mut writer = Writer::new(Vec::new(), (1, 7), false)?;
    let limit = writer.pos + 3;
    let mut output = StreamOutput {
        writer: &mut writer,
        limit,
    };
    output.write_all(b"123")?;
    assert!(output.write_all(b"4").is_err());
    assert_eq!(writer.out.len() as u64, limit);
    Ok(())
}

#[test]
fn index_failure_never_retries_buffered_bytes_on_drop() {
    #[derive(Default)]
    struct FailOnce {
        accepted: Vec<u8>,
        failed: bool,
    }
    impl Write for FailOnce {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            if self.accepted.is_empty() {
                let n = bytes.len().min(5);
                self.accepted.extend_from_slice(&bytes[..n]);
                return Ok(n);
            }
            if !self.failed {
                self.failed = true;
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.accepted.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    // Cover the final flush and a full buffer in the middle of the table.
    for (count, stream, ascii) in [
        (3, false, false),
        (4096, false, false),
        (3, true, false),
        (16384, true, false),
        (8192, true, true),
    ] {
        let mut out = FailOnce::default();
        let mut offsets = Offsets::new();
        for i in 1..count {
            offsets.reserve();
            assert!(offsets.define(Ref::new(i as i32), i * 32));
        }
        let err = write_index(
            &mut out,
            &offsets,
            Ref::new(1),
            None,
            count * 32,
            None,
            IndexOptions {
                limit: CLASSIC_MAX,
                stream,
                ascii,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(out.accepted.len(), 5, "index entries: {count}");
    }
}

#[test]
fn reserved_stream_rejects_duplicate_and_unknown_references() -> Result<()> {
    for duplicate in [false, true] {
        let mut w = Writer::new(Vec::new(), (1, 7), false)?;
        let id = if duplicate {
            w.stream(|_| {}, |_| Ok(()))?.0
        } else {
            Ref::new(w.offsets.len() as i32)
        };
        assert!(w.stream_at(id, |_| panic!(), |_| Ok(())).is_err());
        assert!(w.drain().is_err());
    }
    Ok(())
}

#[test]
fn compression_scratch_is_lazy_and_streams_are_independent() -> Result<()> {
    use std::io::Read;
    let mut w = Writer::new(Vec::new(), (1, 7), false)?;
    assert!(w.encoder.is_none());
    let mut noise = vec![0; BATCH_BYTES - 1];
    blake3::Hasher::new().finalize_xof().fill(&mut noise);
    for data in [
        b"first".as_slice(),
        &[42u8; BATCH_BYTES - 1],
        b"",
        &noise,
        b"last",
    ] {
        let compressed = w.compress_small(data)?;
        let mut fresh = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        fresh.write_all(data)?;
        assert_eq!(compressed, fresh.finish()?);
        let mut decoded = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice()).read_to_end(&mut decoded)?;
        assert_eq!(decoded, data);
        assert_eq!(w.encoder.as_ref().unwrap().1.get_ref().capacity(), 0);
    }
    w.release_encoder();
    assert!(w.encoder.is_none());
    Ok(())
}

#[test]
fn small_image_planes_leave_only_compression_workspace() -> Result<()> {
    let mut doc = crate::Document::new(Vec::new())?;
    for i in 1..4 {
        doc.register_pixels(1, 1, crate::PixelFormat::Rgba, &[i, 3, 4, 128])?;
        let (level, encoder) = doc.writer.encoder.as_ref().unwrap();
        assert_eq!(*level, flate2::Compression::fast());
        assert_eq!(encoder.get_ref().capacity(), 0);
    }
    doc.compress_content(false);
    assert!(doc.writer.encoder.is_none());
    Ok(())
}

#[test]
fn failed_compression_discards_partial_data() -> Result<()> {
    let mut w = Writer::new(Vec::new(), (1, 7), false)?;
    let err = w
        .compress_small_image_with(|out| {
            out.write_all(b"partial")?;
            Err(io::ErrorKind::UnexpectedEof.into())
        })
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    assert!(w.encoder.is_none());
    Ok(())
}

#[test]
fn automatic_xref_stream_preserves_large_offsets() -> Result<()> {
    for version in [(1, 4), (1, 5)] {
        let mut w = Writer::new(Vec::new(), version, false)?;
        let root = w.reserve()?;
        w.pos = CLASSIC_MAX + 1;
        let result = w.page_object(root, |c| c.indirect(root).primitive(42));
        if version == (1, 4) {
            assert!(result.is_err());
            continue;
        }
        result?;
        let pos = w.pos + w.pending_bytes() as u64;
        let bytes = w.finish(root, None)?;
        let body = bytes.windows(7).position(|v| v == b"stream\n").unwrap() + 7;
        assert_eq!(&bytes[body..body + 8], &[0, 0, 0, 0, 0, 0, 255, 255]);
        for (i, offset) in [CLASSIC_MAX + 1, pos].into_iter().enumerate() {
            let start = body + (i + 1) * 8;
            assert_eq!(bytes[start], 1);
            assert_eq!(&bytes[start + 1..start + 6], &offset.to_be_bytes()[3..]);
            assert_eq!(&bytes[start + 6..start + 8], &[0, 0]);
        }
    }
    Ok(())
}

#[test]
fn checked_metadata_matches_pdf_writer_in_bounded_writes() -> Result<()> {
    struct Sink(Vec<u8>);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            assert!(bytes.len() <= BATCH_BYTES);
            self.0.write(bytes)
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let id = Ref::new(2);
    let root = Ref::new(1);
    let xml = "日本語".repeat(BATCH_BYTES / 2);
    let mut expected = Chunk::new();
    expected.metadata(id, xml.as_bytes());
    for stream in [false, true] {
        let tail = Tail {
            options: IndexOptions {
                limit: OFFSET_MASK,
                stream,
                ascii: false,
            },
            offsets: {
                let mut offsets = Offsets::new();
                offsets.reserve();
                offsets.reserve();
                assert!(offsets.define(root, 12));
                assert!(offsets.define(id, 100));
                offsets
            },
            root,
            info: None,
            pos: 100,
            id,
        };
        let mut sink = Sink(Vec::new());
        tail.write(&mut sink, &xml, "0123456789abcdef0123456789abcdef")?;
        let index = sink.0.strip_prefix(expected.as_bytes()).unwrap();
        assert_eq!(index.starts_with(b"3 0 obj\n<< /Type /XRef"), stream);
        assert!(
            index.ends_with(format!("startxref\n{}\n%%EOF\n", 100 + expected.len()).as_bytes())
        );
    }
    Ok(())
}

#[test]
fn compact_positions_keep_late_definitions_and_form_flags() -> Result<()> {
    let mut w = Writer::new(Vec::new(), (1, 7), false)?;
    let root = w.reserve()?;
    let page = w.reserve()?;
    let form = w.reserve()?;
    let page_pos = w.position();
    w.page_object(page, |c| c.indirect(page).primitive(42))?;
    let form_pos = w.position() + w.pending_bytes() as u64;
    w.object(form, |c| c.indirect(form).primitive(43))?;
    w.mark_tagged_form(form);
    w.set_form_coverage(form, 15);
    assert!(!w.repeated_tagged_form(form));
    for _ in 0..8192 {
        let id = w.reserve()?;
        w.object(id, |c| c.indirect(id).primitive(1))?;
    }
    w.drain()?;
    assert!(w.index_bytes() < 5 * w.objects());
    assert!(w.is_reserved(root));
    assert!(w.is_page(page));
    assert_eq!(w.form_coverage(form), Some(15));
    // Simulate a large stream between a reservation and its definition.
    w.pos = CLASSIC_MAX + 1;
    w.object(root, |c| c.indirect(root).primitive(1))?;
    assert!(w.index_bytes() < 5 * w.objects());
    assert!(w.is_page(page));
    assert!(w.check_plain_form(form).is_err());
    assert!(w.repeated_tagged_form(form));
    assert_eq!(w.form_coverage(form), Some(15));
    let bytes = w.finish(root, None)?;
    let body = bytes.windows(7).position(|v| v == b"stream\n").unwrap() + 7;
    for (id, position) in [(root, CLASSIC_MAX + 1), (page, page_pos), (form, form_pos)] {
        let start = body + id.get() as usize * 8;
        assert_eq!(&bytes[start + 1..start + 6], &position.to_be_bytes()[3..]);
    }
    Ok(())
}

#[test]
fn classic_index_after_four_gib_of_streams() -> Result<()> {
    #[derive(Default)]
    struct Sink {
        small: Vec<u8>,
        written: u64,
    }
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            if bytes.len() < 65536 {
                self.small.extend_from_slice(bytes);
            }
            self.written += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let mut w = Writer::new(Sink::default(), (1, 4), false)?;
    let root = w.reserve()?;
    let payload = [0; 65536];
    for _ in 0..4 {
        w.stream(
            |_| {},
            |out| {
                for _ in 0..16384 {
                    out.write_all(&payload)?;
                }
                Ok(())
            },
        )?;
    }
    w.drain()?;
    let pos = w.position();
    assert!(pos > u64::from(u32::MAX));
    w.object(root, |c| c.indirect(root).primitive(1))?;
    let sink = w.finish(root, None)?;
    assert_eq!(sink.written, (1_u64 << 32) + sink.small.len() as u64);
    let entry = format!("xref\n0 10\n0000000000 65535 f\r\n{pos:010} 00000 n\r\n");
    assert!(
        sink.small
            .windows(entry.len())
            .any(|s| s == entry.as_bytes())
    );
    Ok(())
}

#[test]
fn mixed_page_keeps_only_one_compressor() -> Result<()> {
    let mut doc = crate::Document::new(Vec::new())?;
    doc.compress_content(true);
    for i in 1..4 {
        doc.register_pixels(1, 1, crate::PixelFormat::Rgba, &[i, 3, 4, 128])?;
        assert_eq!(
            doc.writer.encoder.as_ref().unwrap().0,
            flate2::Compression::fast()
        );
        let mut page = doc.start_page(100., 100.)?;
        page.content().rect(2., 2., 4., 4.).fill_nonzero();
        page.finish()?;
        let (level, encoder) = doc.writer.encoder.as_ref().unwrap();
        assert_eq!(*level, flate2::Compression::default());
        assert_eq!(encoder.get_ref().capacity(), 0);
    }
    Ok(())
}
