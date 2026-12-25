use super::{
    Document, ImageId, ImageOptions, ImagePlane, Page, PixelFormat, PlaneData, SampleDepth, invalid,
};
use std::io::{self, Read, Result, Write};

/// Opacity samples supplied separately from the color stream.
/// Use binary or packed coverage to emit an explicit mask without transparency.
pub enum AlphaStream<'a> {
    /// One opacity sample per pixel, at the color depth. Always emits a soft mask.
    Soft(&'a mut dyn Read),
    /// One byte per pixel at either color depth. Only 0 (transparent) and
    /// 255 (opaque) are accepted. Other values abort registration.
    Binary(&'a mut dyn Read),
    /// One bit per pixel, most significant bit first. Set bits are opaque.
    /// Start each row on a byte boundary. Unused low bits are ignored.
    Packed(&'a mut dyn Read),
}

/// Raw image readers in top-to-bottom row order, without row padding.
/// The optional alpha stream is read first. Each reader advances by exactly
/// the declared number of samples. Neither reader needs to signal EOF.
pub struct PixelStreams<'a> {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Gray, RGB or CMYK. Interleaved alpha requires [super::PixelPlanes].
    pub format: PixelFormat,
    /// Color and soft mask sample depth. Supply 16-bit samples high byte first.
    pub depth: SampleDepth,
    /// Interleaved color components, without premultiplication.
    pub colors: &'a mut dyn Read,
    /// Omit for fully opaque images.
    pub alpha: Option<AlphaStream<'a>>,
}

// Detect truncation inside Writer::stream so an incomplete object poisons
// the writer. Take alone would silently encode a shorter image.
struct ExactPlane<'a>(io::Take<&'a mut dyn Read>);

impl Read for ExactPlane<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.0.read(buf)?;
        if n == 0 && !buf.is_empty() && self.0.limit() != 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated image plane",
            ));
        }
        Ok(n)
    }
}

// Pack binary opacity directly into the compressor's input buffer.
// Limit the source before buffering so a pipe may carry the next plane.
struct Binary<R> {
    samples: io::BufReader<R>,
    width: u32,
    row_left: u32,
    rows: u32,
}

// Each inverted sample must equal its low bit replicated eight times.
// The multiplier then places the eight bits in the high byte, MSB first.
fn pack_binary(block: [u8; 8]) -> Result<u8> {
    let inverted = !u64::from_le_bytes(block);
    let low = inverted & 0x0101_0101_0101_0101;
    if low * 255 != inverted {
        return Err(invalid("non-binary opacity sample"));
    }
    Ok((low.wrapping_mul(0x8040_2010_0804_0201) >> 56) as u8)
}

impl<R: Read> Read for Binary<R> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut block = [0; 8];
        for (i, byte) in out.iter_mut().enumerate() {
            if self.rows == 0 {
                return Ok(i);
            }
            let count = self.row_left.min(8);
            if count < 8 {
                block.fill(255);
            }
            self.samples.read_exact(&mut block[..count as usize])?;
            *byte = pack_binary(block)?;
            self.row_left -= count;
            if self.row_left == 0 {
                self.row_left = self.width;
                self.rows -= 1;
            }
        }
        Ok(out.len())
    }
}

impl<W: Write> Document<W> {
    /// Compress color and optional alpha samples directly from readers.
    ///
    /// Reuse the returned handle for repeated placements. Single-pass inputs
    /// bypass the image cache. For PDF/A-1 omit alpha or use
    /// [AlphaStream::Binary] or [AlphaStream::Packed].
    /// Discard partial output on any read or write error.
    ///
    /// ```
    /// use yuba::{Document, PixelFormat, PixelStreams, SampleDepth, PageBox};
    /// let mut doc = Document::new(Vec::new())?;
    /// let mut gray = std::io::repeat(128);
    /// let image = doc.register_pixel_streams(PixelStreams {
    ///     width: 1024, height: 1024,
    ///     format: PixelFormat::Gray, depth: SampleDepth::Eight,
    ///     colors: &mut gray, alpha: None,
    /// }, Default::default())?;
    /// let mut page = doc.start_page(100., 100.)?;
    /// page.draw_image(image, PageBox::new(0., 0., 100., 100.))?;
    /// page.finish()?;
    /// doc.finish()?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn register_pixel_streams(
        &mut self,
        streams: PixelStreams<'_>,
        options: ImageOptions,
    ) -> Result<ImageId> {
        let PixelStreams {
            width,
            height,
            format,
            depth,
            colors,
            alpha,
        } = streams;
        depth.check(self.version())?;
        let channels = match format {
            PixelFormat::Gray => 1,
            PixelFormat::Rgb => 3,
            PixelFormat::Cmyk => 4,
            _ => return Err(invalid("streaming requires a separate alpha plane")),
        };
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(invalid("invalid image dimensions"));
        }
        // Two positive signed 32-bit dimensions times at most two bytes fit u64.
        let bytes = u64::from(width) * u64::from(height) * depth.bytes() as u64;
        let color_bytes = bytes
            .checked_mul(channels as u64)
            .ok_or_else(|| invalid("image sample count overflow"))?;
        let space = self.image_space(channels, options, None)?;
        let plane = ImagePlane {
            depth,
            width,
            height,
            interpolate: options.interpolate && !self.archival,
        };
        let mask = match alpha {
            None => None,
            Some(AlphaStream::Soft(input)) => {
                plane.soft_mask(&mut self.writer, ExactPlane(input.take(bytes)), true)?
            }
            Some(AlphaStream::Binary(input)) => {
                let samples = input.take(u64::from(width) * u64::from(height));
                let packed = Binary {
                    samples: io::BufReader::new(samples),
                    width,
                    row_left: width,
                    rows: height,
                };
                Some(plane.write_stencil(&mut self.writer, packed)?)
            }
            Some(AlphaStream::Packed(input)) => {
                let packed = super::stencil::Packed::new(input, width, height);
                Some(plane.write_stencil(&mut self.writer, packed)?)
            }
        };
        self.record_image_mask(mask);
        let mut colors = ExactPlane(colors.take(color_bytes));
        let id = plane.write(
            &mut self.writer,
            space,
            mask,
            PlaneData::Samples(&mut colors),
        )?;
        Ok(self.images.record(None, id))
    }
}

impl<W: Write> Page<'_, W> {
    /// Stream separate planes while drawing. See [Document::register_pixel_streams].
    pub fn register_pixel_streams(
        &mut self,
        streams: PixelStreams<'_>,
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.doc.register_pixel_streams(streams, options)
    }
}

#[test]
fn binary_blocks_validate_every_sample_and_preserve_bit_order() {
    for pattern in 0..=u8::MAX {
        let samples = std::array::from_fn(|i| if pattern & (128 >> i) == 0 { 255 } else { 0 });
        assert_eq!(pack_binary(samples).unwrap(), pattern);
    }
    for i in 0..8 {
        for invalid in 1..255 {
            let mut samples = [0, 255, 0, 255, 0, 255, 0, 255];
            samples[i] = invalid;
            assert!(pack_binary(samples).is_err());
        }
    }
}
