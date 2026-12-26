//! Decode the first non-interlaced GIF frame in bounded blocks. Validate once
//! before output, then replay the borrowed input for each required plane.
use super::canvas::Canvas;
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
        encoded: &super::Encoded<'_>,
        limits: &crate::ImageLimits,
        mut options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        let data = encoded.data;
        let read_embedded = options.profile.is_none() && encoded.assigned_profile.is_none();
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
        let profile_size = if read_embedded {
            gif_icc_bytes(data)?
        } else {
            0
        };
        budget
            .reserve_usize(profile_size)
            .map_err(|_| invalid("GIF ICC profile exceeds image allocation budget"))?;

        let open = || -> Result<_> {
            let mut decoder = gif::DecodeOptions::new().read_info(data).map_err(bad)?;
            let frame = decoder
                .next_frame_info()
                .map_err(bad)?
                .ok_or_else(|| invalid("missing GIF frame"))?;
            let remaining = usize::from(frame.width) * usize::from(frame.height);
            Ok(Indices { decoder, remaining })
        };
        let mut input = open()?;
        let frame = input
            .decoder
            .current_frame_info()
            .ok_or_else(|| invalid("missing GIF frame"))?;
        let canvas = Canvas {
            width,
            height,
            left: frame.left.into(),
            top: frame.top.into(),
            frame_width: frame.width.into(),
            frame_height: frame.height.into(),
        };
        if canvas.frame_width == 0 || canvas.frame_height == 0 {
            return Err(invalid("empty GIF frame"));
        }
        // Keep the existing decoder's clipping and interlace behavior.
        if frame.interlaced
            || canvas.left + canvas.frame_width > width
            || canvas.top + canvas.frame_height > height
        {
            return Ok(None);
        }
        let transparent = frame.transparent;
        let mut palette = input.decoder.palette().map_err(bad)?.to_vec();
        let colors = palette.as_chunks::<3>().0;
        let mut hash = self.images.content_hasher(encoded.reuse);
        let mut samples = hash.as_ref().map(|_| blake3::Hasher::new());
        let mut used_key = None;
        let mut block = [0; BLOCK];
        let mut rgba = Vec::new();
        for (inside, mut remaining) in canvas.spans() {
            if !inside {
                if let Some(h) = &mut samples {
                    // Uncovered pixels are transparent black, irrespective
                    // of the palette RGB at the transparent index.
                    static EMPTY: [u8; BLOCK * 4] = [0; BLOCK * 4];
                    while remaining != 0 {
                        let count = remaining.min(BLOCK);
                        h.update(&EMPTY[..count * 4]);
                        remaining -= count;
                    }
                }
                continue;
            }
            while remaining != 0 {
                let n = remaining.min(BLOCK);
                input.read_exact(&mut block[..n])?;
                remaining -= n;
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
        }
        if input.decoder.fill_buffer(&mut [0]).map_err(bad)? {
            return Err(invalid("excess GIF pixels"));
        }
        if let Some(icc) = encoded.assigned_profile {
            options.profile = Some(self.register_profile(icc, Some(3))?);
        } else if profile_size > 0 {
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
        // Some renderers average RGB even for fully transparent pixels
        // when shrinking an image. Match the raw canvas's black padding.
        let padding = if canvas.full() {
            Some(0)
        } else if let Some(i) = colors.iter().position(|c| *c == [0; 3]) {
            Some(i as u8)
        } else if let Ok(i) = u8::try_from(colors.len()) {
            palette.extend_from_slice(&[0; 3]);
            Some(i)
        } else {
            None
        };
        let separate = !canvas.full() || options.interpolate;
        let mut write_mask = |alpha: &mut dyn Read| {
            let padded = canvas.pad(alpha, 1, 0);
            if self.allows_transparency() {
                plane.soft_mask(&mut self.writer, padded, true)
            } else {
                plane
                    .write_stencil(&mut self.writer, canvas.stencil(padded))
                    .map(Some)
            }
        };
        let mask = match used_key {
            Some(t) if separate => {
                let mut alpha = open()?.expand(|indices, out| {
                    out.extend(indices.iter().map(|&i| if i == t { 0 } else { 255 }))
                });
                write_mask(&mut alpha)?
            }
            None if !canvas.full() => write_mask(&mut io::repeat(255))?,
            _ => None,
        };
        self.record_image_mask(mask);
        let id = if let Some(blank) = padding.filter(|_| !options.interpolate) {
            plane.write(
                &mut self.writer,
                space,
                mask,
                PlaneData::Indexed {
                    bits: 8,
                    samples: &mut canvas.pad(open()?, 1, blank),
                    palette: &palette,
                    transparent: if separate { None } else { used_key },
                },
            )?
        } else {
            let colors = palette.as_chunks::<3>().0;
            let rgb = open()?.expand(|indices, out| {
                out.reserve(indices.len() * 3);
                for &i in indices {
                    out.extend_from_slice(&colors[usize::from(i)]);
                }
            });
            plane.write(
                &mut self.writer,
                space,
                mask,
                PlaneData::Samples(&mut canvas.pad(rgb, 3, 0)),
            )?
        };
        Ok(Some((self.images.record(key, id), width, height)))
    }
}
