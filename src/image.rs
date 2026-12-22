use crate::{Document, Page, PageBox, writer::invalid};
use flate2::{Compression, write::ZlibEncoder};
use pdf_writer::{Filter, Name, Ref};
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

/// Content identifier. Register the same image separately in each document.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ImageId([u8; 32]);

impl<W: Write> Document<W> {
    /// Embed borrowed pixels once. The input may be released immediately after this call.
    pub fn register_pixels(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
    ) -> Result<ImageId> {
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
        hash.update(&[format as u8])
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
                mask = Some(self.image_plane(width, height, 1, &gray.finish()?, None)?);
            }
        } else {
            pixels.write_all(data)?;
        }
        let id = self.image_plane(width, height, colors, &pixels.finish()?, mask)?;
        self.images.insert(key, id);
        Ok(key)
    }
    fn image_plane(
        &mut self,
        w: u32,
        h: u32,
        colors: usize,
        bytes: &[u8],
        mask: Option<Ref>,
    ) -> Result<Ref> {
        let id = self.reserve()?;
        self.object(id, |chunk| {
            let mut image = chunk.image_xobject(id, bytes);
            image.width(w as i32).height(h as i32).bits_per_component(8);
            match colors {
                1 => image.color_space().device_gray(),
                3 => image.color_space().device_rgb(),
                _ => image.color_space().device_cmyk(),
            }
            image.filter(Filter::FlateDecode);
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
        self.content
            .save_state()
            .transform([w, 0., 0., h, bounds.x1, bounds.y1])
            .x_object(Name(name.as_bytes()))
            .restore_state();
        Ok(())
    }
}
