//! Decode the first full-screen GIF frame in bounded blocks. Validate once
//! before output, then replay the borrowed input for each required plane.
use super::{
    Depth, Document, ImageId, ImageOptions, ImagePlane, PixelFormat, PlaneData, gif_icc_bytes,
    invalid,
};
use std::io::{self, Read, Result, Write};

const BLOCK: usize = 8192;

fn bad(e: gif::DecodingError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

struct Indices<'a> {
    decoder: gif::Decoder<&'a [u8]>,
    remaining: usize,
}

impl Read for Indices<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let count = self.remaining.min(out.len());
        if count != 0 && !self.decoder.fill_buffer(&mut out[..count]).map_err(bad)? {
            return Err(invalid("incomplete GIF frame"));
        }
        self.remaining -= count;
        Ok(count)
    }
}

// Expand colors before interpolation so PDF viewers blend RGB samples.
struct Expanded<'a, F> {
    indices: Indices<'a>,
    expand: F,
    bytes: Vec<u8>,
    offset: usize,
}

impl<F: Fn(&[u8], &mut Vec<u8>)> Read for Expanded<'_, F> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.bytes.len() == self.offset && !out.is_empty() {
            let mut block = [0; BLOCK];
            let n = self.indices.read(&mut block)?;
            self.bytes.clear();
            (self.expand)(&block[..n], &mut self.bytes);
            self.offset = 0;
        }
        let n = (&self.bytes[self.offset..]).read(out)?;
        self.offset += n;
        Ok(n)
    }
}

impl<'a> Indices<'a> {
    fn expand<F: Fn(&[u8], &mut Vec<u8>)>(self, expand: F) -> Expanded<'a, F> {
        Expanded {
            indices: self,
            expand,
            bytes: Vec::new(),
            offset: 0,
        }
    }
}

impl<W: Write> Document<W> {
    pub(super) fn stream_gif(
        &mut self,
        data: &[u8],
        limits: &crate::ImageLimits,
        mut options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        let Some(header) = data.get(..10) else {
            return Err(invalid("truncated GIF header"));
        };
        let width = u32::from(u16::from_le_bytes([header[6], header[7]]));
        let height = u32::from(u16::from_le_bytes([header[8], header[9]]));
        let pixels = width as usize * height as usize;
        let decoded = pixels as u64 * 4;
        if decoded < crate::writer::BATCH_BYTES as u64 {
            return Ok(None);
        }
        limits
            .check_dimensions(width, height)
            .map_err(|_| invalid("GIF exceeds image dimensions"))?;
        let mut budget = limits.clone();
        budget
            .reserve(decoded)
            .map_err(|_| invalid("GIF exceeds image allocation budget"))?;
        let profile_size = if options.profile.is_none() {
            gif_icc_bytes(data)?
        } else {
            0
        };
        budget
            .reserve_usize(profile_size)
            .map_err(|_| invalid("GIF ICC profile exceeds image allocation budget"))?;

        let open = || -> Result<_> {
            let mut decoder = gif::DecodeOptions::new().read_info(data).map_err(bad)?;
            decoder
                .next_frame_info()
                .map_err(bad)?
                .ok_or_else(|| invalid("missing GIF frame"))?;
            Ok(Indices {
                decoder,
                remaining: pixels,
            })
        };
        let mut input = open()?;
        let frame = input
            .decoder
            .current_frame_info()
            .ok_or_else(|| invalid("missing GIF frame"))?;
        if frame.interlaced
            || frame.left != 0
            || frame.top != 0
            || u32::from(frame.width) != width
            || u32::from(frame.height) != height
        {
            return Ok(None);
        }
        let transparent = frame.transparent;
        let palette = input.decoder.palette().map_err(bad)?.to_vec();
        let colors = palette.as_chunks::<3>().0;
        let mut hash = self.images.hasher();
        let mut samples = hash.as_ref().map(|_| blake3::Hasher::new());
        let mut used_key = None;
        let mut block = [0; BLOCK];
        let mut rgba = Vec::new();
        while input.remaining != 0 {
            let n = input.read(&mut block)?;
            let indices = &block[..n];
            if indices.iter().any(|&i| usize::from(i) >= colors.len()) {
                return Err(invalid("invalid GIF palette index"));
            }
            if let Some(t) = transparent
                && indices.contains(&t)
            {
                used_key = Some(t);
            }
            if let Some(h) = &mut samples {
                rgba.clear();
                rgba.extend(indices.iter().map(|&i| {
                    let [r, g, b] = colors[usize::from(i)];
                    [r, g, b, if Some(i) == transparent { 0 } else { 255 }]
                }));
                h.update(rgba.as_flattened());
            }
        }
        if input.decoder.fill_buffer(&mut [0]).map_err(bad)? {
            return Err(invalid("excess GIF pixels"));
        }
        if profile_size > 0 {
            let icc = input
                .decoder
                .icc_profile()
                .filter(|p| p.len() == profile_size)
                .ok_or_else(|| invalid("invalid GIF ICC profile"))?;
            options.profile = Some(self.register_profile(icc, Some(3))?);
        }
        drop(input);
        drop(rgba);
        let space = self.image_space(3, options, hash.as_mut())?;
        let key = hash.zip(samples).map(|(mut h, s)| {
            h.update(&[
                PixelFormat::Rgba as u8,
                options.interpolate as u8,
                Depth::Eight as u8,
            ])
            .update(&width.to_le_bytes())
            .update(&height.to_le_bytes())
            .update(s.finalize().as_bytes())
            .finalize()
        });
        if let Some(id) = self.images.lookup(key) {
            return Ok(Some((id, width, height)));
        }
        let plane = ImagePlane {
            width,
            height,
            depth: Depth::Eight,
            interpolate: options.interpolate,
        };
        let id = if options.interpolate {
            let mask = if let Some(t) = used_key {
                let alpha = open()?.expand(|indices, out| {
                    out.extend(indices.iter().map(|&i| if i == t { 0 } else { 255 }))
                });
                plane.soft_mask(&mut self.writer, alpha, true)?
            } else {
                None
            };
            self.record_image_mask(mask);
            let mut rgb = open()?.expand(|indices, out| {
                out.reserve(indices.len() * 3);
                for &i in indices {
                    out.extend_from_slice(&colors[usize::from(i)]);
                }
            });
            plane.write(&mut self.writer, space, mask, PlaneData::Samples(&mut rgb))?
        } else {
            plane.write(
                &mut self.writer,
                space,
                None,
                PlaneData::Indexed {
                    samples: &mut open()?,
                    palette: &palette,
                    transparent: used_key,
                },
            )?
        };
        Ok(Some((self.images.record(key, id), width, height)))
    }
}
