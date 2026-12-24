//! Packed one-bit images and explicit masks.
use super::{Document, ImageId, Name, Page, Read, Ref, Result, Write, invalid};

pub(super) fn write<W: Write>(
    writer: &mut crate::writer::Writer<W>,
    width: u32,
    height: u32,
    mut packed: impl Read,
) -> Result<Ref> {
    let ascii = writer.ascii;
    let (id, ()) = writer.stream(
        |dict| {
            dict.pair(Name(b"Type"), Name(b"XObject"))
                .pair(Name(b"Subtype"), Name(b"Image"))
                .pair(Name(b"Width"), width as i32)
                .pair(Name(b"Height"), height as i32)
                .pair(Name(b"BitsPerComponent"), 1)
                .pair(Name(b"ImageMask"), true);
            crate::stream_data::filters(dict, ascii, Some(Name(b"FlateDecode")));
        },
        |out| crate::stream_data::copy(&mut packed, out, ascii, true),
    )?;
    Ok(id)
}

// Invert whole bytes to PDF's zero-paints convention. Clear unused low
// bits so row padding neither leaks into the file nor changes its identity.
#[derive(Clone, Copy)]
struct Packed<'a> {
    input: &'a [u8],
    row: usize,
    keep: u8,
}

impl Read for Packed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let remaining = self.input.len();
        let n = self.input.read(buf)?;
        let out = &mut buf[..n];
        for b in &mut *out {
            *b = !*b;
        }
        if self.keep != 255 && n != 0 {
            // The final input byte ends a row even if this read begins
            // halfway through one and stops before the next row boundary.
            let last = (remaining - 1) % self.row;
            for i in (last..n).step_by(self.row) {
                out[i] &= self.keep;
            }
        }
        Ok(n)
    }
}

impl<W: Write> Document<W> {
    /// Register a one-bit stencil painted in the current nonstroking color.
    ///
    /// Pack pixels left to right, most significant bit first. A set bit
    /// paints, a clear bit leaves the background unchanged. Start each
    /// top-to-bottom row on a byte boundary. Unused low bits are ignored.
    /// Release the buffer after registration and reuse the returned handle
    /// with [Page::draw_image] or [Page::draw_image_oriented].
    ///
    /// ```
    /// use yuba::{Document, PageBox};
    /// let mut doc = Document::new(Vec::new())?;
    /// let mask = doc.register_stencil(3, 3, &[0b0100_0000, 0b1110_0000, 0b0100_0000])?;
    /// let mut page = doc.start_page(60., 30.)?;
    /// page.content().set_fill_rgb(1., 0., 0.);
    /// page.draw_image(mask, PageBox::new(0., 0., 30., 30.))?;
    /// page.content().set_fill_rgb(0., 0., 1.);
    /// page.draw_image(mask, PageBox::new(30., 0., 60., 30.))?;
    /// page.finish()?;
    /// let pdf = doc.finish()?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn register_stencil(&mut self, width: u32, height: u32, data: &[u8]) -> Result<ImageId> {
        let row = (width as usize).div_ceil(8);
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || row.checked_mul(height as usize) != Some(data.len())
        {
            return Err(invalid("invalid stencil dimensions or byte count"));
        }
        let packed = Packed {
            input: data,
            row,
            keep: 0xff << (row * 8 - width as usize),
        };
        let key = if let Some(mut hash) = self.images.hasher() {
            hash.update(b"STENCIL")
                .update(&width.to_le_bytes())
                .update(&height.to_le_bytes());
            if width.is_multiple_of(8) {
                hash.update(data);
            } else {
                let mut samples = packed;
                std::io::copy(&mut samples, &mut hash)?;
            }
            Some(hash.finalize())
        } else {
            None
        };
        if let Some(id) = self.images.lookup(key) {
            return Ok(id);
        }
        let id = write(&mut self.writer, width, height, packed)?;
        Ok(self.images.record(key, id))
    }
}

impl<W: Write> Page<'_, W> {
    /// Register a packed mask during drawing. See [Document::register_stencil].
    pub fn register_stencil(&mut self, width: u32, height: u32, data: &[u8]) -> Result<ImageId> {
        self.doc.register_stencil(width, height, data)
    }
}
