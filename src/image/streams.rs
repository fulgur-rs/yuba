use super::{
    Document, ImageId, ImageOptions, ImagePlane, Page, PixelFormat, PlaneData, SampleDepth, invalid,
};
use std::io::{self, Read, Result, Write};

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
    /// Shared sample depth. Supply 16-bit samples high byte first.
    pub depth: SampleDepth,
    /// Interleaved color components, without premultiplication.
    pub colors: &'a mut dyn Read,
    /// One opacity sample per pixel. Supplying a reader always emits a soft mask.
    pub alpha: Option<&'a mut dyn Read>,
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

impl<W: Write> Document<W> {
    /// Compress color and optional alpha samples directly from readers.
    ///
    /// Reuse the returned handle for repeated placements. Single-pass inputs
    /// bypass the image cache. Omit alpha for opaque images and PDF/A-1.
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
        let mask = if let Some(alpha) = alpha {
            plane.soft_mask(&mut self.writer, ExactPlane(alpha.take(bytes)), true)?
        } else {
            None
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
