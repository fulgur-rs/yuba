use pdf_writer::{Chunk, Ref};
use std::io::{self, Result, Write};

const BATCH: usize = 128;
const LIMIT: usize = 65536;
const MAX_OFFSET: u64 = 9_999_999_999;
// Classic xref offsets use at most 34 bits. Keeping the page marker here
// avoids allocating a second index for navigation.
const PAGE: u64 = 1 << 63;
const _: () = assert!(MAX_OFFSET < PAGE);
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
    let violation = if limits.real() > 32767. {
        LimitError::Real
    } else if limits.array_len() > 8191 {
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
    pos: u64,
    offsets: Vec<u64>,
    chunk: Chunk,
    count: usize,
    failed: bool,
    content_hash: Option<Box<blake3::Hasher>>,
}
impl<W: Write> Writer<W> {
    pub fn new(mut out: W, version: (u8, u8), ascii_marker: bool) -> Result<Self> {
        if !matches!(version, (1, 4..=7) | (2, 0)) {
            return Err(invalid("unsupported PDF version"));
        }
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
            pos: header.len() as u64,
            offsets: vec![0],
            chunk: Chunk::with_capacity(16 * 1024),
            count: 0,
            failed: false,
            content_hash: None,
        })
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
        self.offsets.capacity() * 8
    }
    pub fn reserve(&mut self) -> Result<Ref> {
        let id = i32::try_from(self.offsets.len()).map_err(|_| invalid("too many objects"))?;
        self.offsets.push(0);
        Ok(Ref::new(id))
    }
    pub fn page_object(&mut self, id: Ref, write: impl FnOnce(&mut Chunk)) -> Result<()> {
        self.object(id, write)?;
        self.offsets[id.get() as usize] |= PAGE;
        Ok(())
    }
    pub fn is_page(&self, id: Ref) -> bool {
        self.offsets
            .get(id.get() as usize)
            .is_some_and(|v| v & PAGE != 0)
    }
    pub fn object(&mut self, id: Ref, write: impl FnOnce(&mut Chunk)) -> Result<()> {
        if self.failed {
            return Err(invalid("failed PDF writer"));
        }
        self.failed = true;
        let slot = self
            .offsets
            .get_mut(id.get() as usize)
            .filter(|v| **v == 0)
            .ok_or_else(|| invalid("invalid or duplicate object"))?;
        *slot = self
            .pos
            .checked_add(self.chunk.len() as u64)
            .filter(|v| *v <= MAX_OFFSET)
            .ok_or_else(|| invalid("classic xref overflow"))?;
        write(&mut self.chunk);
        check_limits(self.version, self.chunk.limits())?;
        self.count += 1;
        if self.chunk.refs().len() != self.count
            || self.chunk.refs().nth(self.count - 1) != Some(id)
        {
            return Err(invalid("object ID mismatch"));
        }
        self.failed = false;
        if self.count >= BATCH || self.chunk.len() >= LIMIT {
            self.drain()?;
        }
        Ok(())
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
            self.out.write_all(self.chunk.as_bytes())?;
            if let Some(hash) = &mut self.content_hash {
                hash.update(self.chunk.as_bytes());
            }
            self.pos += self.chunk.len() as u64;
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
        write_index(&mut self.out, &self.offsets, root, info, self.pos, None)?;
        Ok(self.out)
    }

    // Only the reserved final metadata object is missing from the index.
    pub(crate) fn split_tail(mut self, id: Ref, root: Ref, info: Option<Ref>) -> Result<(W, Tail)> {
        self.drain()?;
        let slot = self
            .offsets
            .get_mut(id.get() as usize)
            .filter(|v| **v == 0)
            .ok_or_else(|| invalid("invalid metadata reservation"))?;
        *slot = self.pos;
        Ok((
            self.out,
            Tail {
                offsets: self.offsets,
                root,
                info,
                pos: self.pos,
                id,
            },
        ))
    }
}
pub(crate) struct Tail {
    offsets: Vec<u64>,
    root: Ref,
    info: Option<Ref>,
    pos: u64,
    id: Ref,
}
impl Tail {
    pub fn write(&self, out: &mut impl Write, xml: &str, id: &str) -> Result<()> {
        i32::try_from(xml.len()).map_err(|_| invalid("metadata too long"))?;
        let mut chunk = Chunk::new();
        chunk.metadata(self.id, xml.as_bytes());
        let pos = self
            .pos
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| invalid("xref overflow"))?;
        out.write_all(chunk.as_bytes())?;
        write_index(out, &self.offsets, self.root, self.info, pos, Some(id))
    }
}
fn write_index(
    out: &mut impl Write,
    offsets: &[u64],
    root: Ref,
    info: Option<Ref>,
    pos: u64,
    id: Option<&str>,
) -> Result<()> {
    let n = offsets.len();
    if offsets[1..].contains(&0) || pos > MAX_OFFSET {
        return Err(invalid("unresolved PDF object or xref overflow"));
    }
    let mut out = io::BufWriter::with_capacity(LIMIT, out);
    write!(out, "xref\n0 {n}\n0000000000 65535 f\r\n")?;
    for offset in &offsets[1..] {
        let offset = offset & !PAGE;
        write!(out, "{offset:010} 00000 n\r\n")?;
    }
    let info = info
        .map(|r| format!(" /Info {} 0 R", r.get()))
        .unwrap_or_default();
    let ids = id.map(|v| format!(" /ID [<{v}><{v}>]")).unwrap_or_default();
    write!(
        out,
        "trailer\n<< /Size {n} /Root {} 0 R{info}{ids} >>\nstartxref\n{}\n%%EOF\n",
        root.get(),
        pos
    )?;
    out.flush()
}
