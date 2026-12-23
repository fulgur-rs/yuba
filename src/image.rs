use crate::{Document, Page, PageBox, color::Space, writer::invalid};
use flate2::{Compression, write::ZlibEncoder};
use pdf_writer::{Name, Ref};
use std::io::{Result, Write};

/// Eight-bit interleaved samples in top-to-bottom order. Alpha is unassociated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
}

/// Per-image interpretation of samples, without changing document defaults.
#[derive(Debug, Default, Clone, Copy)]
pub struct ImageOptions {
    /// Smooth the image and its soft mask when scaling.
    pub interpolate: bool,
    /// Match the color channels excluding alpha. Samples are not converted.
    pub profile: Option<crate::IccProfileId>,
}

/// Content identifier. Register the same image separately in each document.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ImageId([u8; 32]);

impl<W: Write> Document<W> {
    fn image_space(
        &self,
        channels: usize,
        options: ImageOptions,
        hash: &mut blake3::Hasher,
    ) -> Result<Space> {
        let mut profile = self.colors.profile(channels);
        if let Some(id) = options.profile {
            if usize::from(id.channels()) != channels {
                return Err(invalid("ICC profile does not match image channels"));
            }
            let reference = self.icc_profile_ref(id)?;
            if profile != Some(reference) {
                hash.update(b"ICC").update(&id.digest);
                profile = Some(reference);
            }
        }
        Ok(Space { profile, channels })
    }

    /// Embed borrowed pixels once. The input may be released immediately after this call.
    pub fn register_pixels(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
    ) -> Result<ImageId> {
        self.register_pixels_with_interpolation(width, height, format, data, false)
    }
    /// As register_pixels, with a smoothing hint applied to both color and mask.
    pub fn register_pixels_with_interpolation(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        interpolate: bool,
    ) -> Result<ImageId> {
        self.register_pixels_with_options(
            width,
            height,
            format,
            data,
            ImageOptions {
                interpolate,
                ..Default::default()
            },
        )
    }
    /// Embed interleaved samples with explicit color and interpolation settings.
    pub fn register_pixels_with_options(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        options: ImageOptions,
    ) -> Result<ImageId> {
        let interpolate = options.interpolate;
        use PixelFormat::*;
        let (colors, alpha) = match format {
            Gray => (1, false),
            GrayAlpha => (1, true),
            Rgb => (3, false),
            Rgba => (3, true),
            Cmyk => (4, false),
        };
        let stride = colors + usize::from(alpha);
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(stride))
                != Some(data.len())
        {
            return Err(invalid("invalid image dimensions or sample count"));
        }
        let mut hash = blake3::Hasher::new();
        let space = self.image_space(colors, options, &mut hash)?;
        hash.update(&[format as u8, interpolate as u8])
            .update(&width.to_le_bytes())
            .update(&height.to_le_bytes())
            .update(data);
        let key = ImageId(hash.finalize().into());
        if self.images.contains_key(&key) {
            return Ok(key);
        }
        // Separate the planes in fixed blocks, without allocating a second raster.
        let mut pixels = ZlibEncoder::new(Vec::new(), Compression::fast());
        let mut mask = None;
        if alpha {
            let mut rgb = [0; 4096 * 3];
            let mut opacity = [0; 4096];
            let mut gray = ZlibEncoder::new(Vec::new(), Compression::fast());
            let mut opaque = true;
            for block in data.chunks(4096 * stride) {
                let n = block.len() / stride;
                for (i, p) in block.chunks_exact(stride).enumerate() {
                    rgb[i * colors..(i + 1) * colors].copy_from_slice(&p[..colors]);
                    opacity[i] = p[colors];
                    opaque &= p[colors] == 255;
                }
                pixels.write_all(&rgb[..n * colors])?;
                gray.write_all(&opacity[..n])?;
            }
            if !opaque {
                mask = Some(self.image_plane(
                    width,
                    height,
                    Space {
                        channels: 1,
                        profile: None,
                    },
                    &gray.finish()?,
                    None,
                    interpolate,
                )?);
            }
        } else {
            pixels.write_all(data)?;
        }
        let id = self.image_plane(width, height, space, &pixels.finish()?, mask, interpolate)?;
        self.images.insert(key, id);
        Ok(key)
    }
    fn image_plane(
        &mut self,
        w: u32,
        h: u32,
        space: Space,
        bytes: &[u8],
        mask: Option<Ref>,
        interpolate: bool,
    ) -> Result<Ref> {
        let data = self.writer.stream_data(bytes)?;
        let id = self.reserve()?;
        self.object(id, |chunk| {
            let mut image = chunk.image_xobject(id, data.bytes());
            image.width(w as i32).height(h as i32).bits_per_component(8);
            space.write(image.color_space());
            data.filters(&mut image, Some(Name(b"FlateDecode")));
            if interpolate {
                image.interpolate(true);
            }
            if let Some(mask) = mask {
                image.s_mask(mask);
            }
        })?;
        Ok(id)
    }
}
impl<W: Write> Page<'_, W> {
    /// Draw a registered image in a rectangle in the current PDF coordinate system.
    pub fn draw_image(&mut self, image: ImageId, bounds: PageBox) -> Result<()> {
        let id = *self
            .doc
            .images
            .get(&image)
            .ok_or_else(|| invalid("unregistered image"))?;
        let w = bounds.x2 - bounds.x1;
        let h = bounds.y2 - bounds.y1;
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
            return Err(invalid("invalid image bounds"));
        }
        let name = format!("Im{}", id.get());
        self.bind_xobject(&name, id)?;
        self.drawing
            .content
            .save_state()
            .transform([w, 0., 0., h, bounds.x1, bounds.y1])
            .x_object(Name(name.as_bytes()))
            .restore_state();
        Ok(())
    }
}

impl<W: Write> Document<W> {
    /// Embed a JPEG, PNG, GIF or WebP. Animated images use the first frame.
    /// Width and height limits are strict. Decoder allocation limits are best effort.
    /// Direct JPEG embedding checks headers and the end marker, not the entropy data.
    pub fn register_image(&mut self, data: &[u8], limits: crate::ImageLimits) -> Result<ImageId> {
        self.register_image_with_options(data, limits, ImageOptions::default())
    }
    /// Register an encoded image with an explicit profile for the decoded
    /// channels. Supported JPEGs retain their original compressed bytes.
    pub fn register_image_with_options(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.register_sized_image(data, limits, options)
            .map(|(id, _, _)| id)
    }
    pub(crate) fn register_sized_image(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<(ImageId, u32, u32)> {
        use ::image::{DynamicImage, ImageFormat, ImageReader};
        use zune_jpeg::{
            JpegDecoder,
            zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
        };
        let error = |e| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
        let mut reader = ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
        match reader.format() {
            Some(ImageFormat::Jpeg) => {
                if !data.ends_with(&[0xff, 0xd9]) {
                    return Err(invalid("missing JPEG end marker"));
                }
                let mut jpeg = JpegDecoder::new(ZCursor::new(data));
                jpeg.decode_headers()
                    .map_err(|_| invalid("invalid JPEG header"))?;
                let info = jpeg.info().ok_or_else(|| invalid("missing JPEG header"))?;
                let (w, h) = (u32::from(info.width), u32::from(info.height));
                limits.check_dimensions(w, h).map_err(error)?;
                if matches!(
                    jpeg.input_colorspace(),
                    Some(ColorSpace::Luma | ColorSpace::YCbCr)
                ) && info.pixel_density == 8
                    && matches!(info.components, 1 | 3)
                {
                    let mut hash = blake3::Hasher::new();
                    let space = self.image_space(info.components as usize, options, &mut hash)?;
                    hash.update(b"JPEG")
                        .update(&[options.interpolate as u8])
                        .update(data);
                    let key = ImageId(hash.finalize().into());
                    if !self.images.contains_key(&key) {
                        let data = self.writer.stream_data(data)?;
                        let id = self.reserve()?;
                        self.object(id, |chunk| {
                            let mut image = chunk.image_xobject(id, data.bytes());
                            image.width(w as i32).height(h as i32).bits_per_component(8);
                            space.write(image.color_space());
                            if options.interpolate {
                                image.interpolate(true);
                            }
                            data.filters(&mut image, Some(Name(b"DCTDecode")));
                        })?;
                        self.images.insert(key, id);
                    }
                    return Ok((key, w, h));
                }
            }
            Some(ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP) => {}
            _ => return Err(invalid("unsupported image format")),
        }
        reader.limits(limits);
        let image = reader.decode().map_err(error)?;
        let format = match &image {
            DynamicImage::ImageLuma8(_) => PixelFormat::Gray,
            DynamicImage::ImageLumaA8(_) => PixelFormat::GrayAlpha,
            DynamicImage::ImageRgb8(_) => PixelFormat::Rgb,
            DynamicImage::ImageRgba8(_) => PixelFormat::Rgba,
            _ => return Err(invalid("expected 8-bit image samples")),
        };
        let id = self.register_pixels_with_options(
            image.width(),
            image.height(),
            format,
            image.as_bytes(),
            options,
        )?;
        Ok((id, image.width(), image.height()))
    }
}
