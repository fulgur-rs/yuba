use pdf_writer::{Chunk, Ref};
use std::io::{self, Result, Write};

const BATCH: usize = 128;
const LIMIT: usize = 65536;
const MAX_OFFSET: u64 = 9_999_999_999;
pub(crate) fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Index positions by object number, regardless of definition order.
/// Zero denotes an outstanding reservation (the header occupies byte zero).
pub(crate) struct Writer<W> {
    out: W,
    pos: u64,
    offsets: Vec<u64>,
    chunk: Chunk,
    count: usize,
    failed: bool,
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
            pos: header.len() as u64,
            offsets: vec![0],
            chunk: Chunk::with_capacity(16 * 1024),
            count: 0,
            failed: false,
        })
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
    pub fn drain(&mut self) -> Result<()> {
        if self.failed {
            return Err(invalid("failed PDF writer"));
        }
        if self.count != 0 {
            self.failed = true;
            self.out.write_all(self.chunk.as_bytes())?;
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
        let n = self.offsets.len();
        if self.offsets[1..].contains(&0) || self.pos > MAX_OFFSET {
            return Err(invalid("unresolved PDF object or xref overflow"));
        }
        let mut out = io::BufWriter::with_capacity(LIMIT, &mut self.out);
        write!(out, "xref\n0 {n}\n0000000000 65535 f\r\n")?;
        for offset in &self.offsets[1..] {
            write!(out, "{offset:010} 00000 n\r\n")?;
        }
        let info = info
            .map(|r| format!(" /Info {} 0 R", r.get()))
            .unwrap_or_default();
        write!(
            out,
            "trailer\n<< /Size {n} /Root {} 0 R{info} >>\nstartxref\n{}\n%%EOF\n",
            root.get(),
            self.pos
        )?;
        out.flush()?;
        drop(out);
        Ok(self.out)
    }
}
