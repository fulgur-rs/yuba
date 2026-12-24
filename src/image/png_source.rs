//! Forward opaque PNG streams and split alpha PNGs by row.
mod alpha;
use super::{Depth, ImageId, ImageOptions, ImagePlane, PixelFormat, PlaneData};
use crate::{Document, ImageLimits, writer::invalid};
use flate2::{Decompress, FlushDecompress, Status};
use std::io::{self, Cursor, Read, Result, Write};

// eXIf can follow IDAT. Skip pixel data without inflating it.
pub(super) fn orientation(mut rest: &[u8]) -> Result<Option<crate::ImageOrientation>> {
    let bad = || invalid("invalid PNG metadata chunk");
    let mut exif = None;
    loop {
        let header = rest.first_chunk::<8>().ok_or_else(bad)?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let (body, tail) = rest[8..].split_at_checked(size).ok_or_else(bad)?;
        let (checksum, next) = tail.split_at_checked(4).ok_or_else(bad)?;
        match &header[4..] {
            b"eXIf" => {
                let mut crc = flate2::Crc::new();
                crc.update(b"eXIf");
                crc.update(body);
                if exif.is_some() || crc.sum().to_be_bytes() != checksum {
                    return Err(bad());
                }
                exif = Some(body);
            }
            b"IEND" if body.is_empty() => return Ok(exif.and_then(super::exif_orientation)),
            _ => {}
        }
        rest = next;
    }
}

// The decoder treats undecodable and over-budget iCCP chunks as absent.
// Detect the declaration separately so we never silently change color space.
pub(super) fn declares_profile(data: &[u8]) -> bool {
    let Some(mut rest) = data.get(8..) else {
        return false;
    };
    while let Some(header) = rest.first_chunk::<8>() {
        match &header[4..] {
            b"iCCP" => return true,
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let Some(next) = rest.get(n.saturating_add(12)..) else {
            break;
        };
        rest = next;
    }
    false
}

impl<W: Write> Document<W> {
    pub(super) fn direct_png(
        &mut self,
        data: &[u8],
        limits: &ImageLimits,
        mut options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        let err = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        let budget = limits.max_alloc.unwrap_or(u64::MAX);
        let decoder_for = |ignore_icc| {
            let mut decoder = png::Decoder::new_with_limits(
                Cursor::new(data),
                png::Limits {
                    bytes: usize::try_from(budget).unwrap_or(usize::MAX),
                },
            );
            decoder.set_ignore_text_chunk(true);
            decoder.set_ignore_iccp_chunk(ignore_icc);
            decoder.ignore_checksums(false);
            decoder
        };
        let mut decoder = decoder_for(options.profile.is_some());
        let header = decoder.read_header_info().map_err(err)?;
        let (width, height) = header.size();
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(invalid("invalid PNG dimensions"));
        }
        limits
            .check_dimensions(width, height)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let depth = match header.bit_depth {
            png::BitDepth::Eight => Depth::Eight,
            png::BitDepth::Sixteen => Depth::Sixteen,
            _ => return Ok(None),
        };
        depth.check(self.version())?;
        if header.interlaced {
            return Ok(None);
        }
        let (format, channels) = match header.color_type {
            png::ColorType::Grayscale => (PixelFormat::Gray, 1usize),
            png::ColorType::Rgba => (PixelFormat::Rgba, 3),
            png::ColorType::GrayscaleAlpha => (PixelFormat::GrayAlpha, 1),
            png::ColorType::Rgb => (PixelFormat::Rgb, 3),
            _ => return Ok(None),
        };
        let alpha = matches!(format, PixelFormat::Rgba | PixelFormat::GrayAlpha);
        let stride = (channels + usize::from(alpha)) * depth.bytes();
        let row = u64::from(width) * stride as u64;
        let expected = (row + 1)
            .checked_mul(u64::from(height))
            .ok_or_else(|| invalid("PNG scanline length overflow"))?;
        let decoded = expected - u64::from(height);
        if alpha && decoded < crate::writer::BATCH_BYTES as u64 {
            return Ok(None);
        }
        if decoded > budget {
            return Err(invalid("PNG exceeds image allocation budget"));
        }
        let mut reader = decoder.read_info().map_err(err)?;
        let info = reader.info();
        if info.trns.is_some() || info.animation_control.is_some() || info.frame_control.is_some() {
            return Ok(None);
        }
        if options.profile.is_none() {
            if let Some(icc) = info.icc_profile.as_deref() {
                if alpha && icc.len() as u64 > budget - decoded {
                    return Err(invalid("PNG ICC profile exceeds image allocation budget"));
                }
                options.profile = Some(self.register_profile(icc, Some(channels as u8))?);
            } else if declares_profile(data) {
                return Err(invalid("invalid or oversized PNG ICC profile"));
            }
        }
        let mut hash = self.images.hasher();
        let space = self.image_space(channels, options, hash.as_mut())?;
        // Keep only the last encoded identity to avoid re-decoding consecutive duplicates.
        let encoded = hash.as_mut().map(|h| {
            h.update(&[format as u8, options.interpolate as u8, depth as u8])
                .update(&width.to_le_bytes())
                .update(&height.to_le_bytes());
            h.clone()
                .update(&budget.to_le_bytes())
                .update(data)
                .finalize()
        });
        if let Some((known, id)) = self.images.last_png
            && Some(known) == encoded
        {
            return Ok(Some((id, width, height)));
        }
        // A tolerant image decoder may accept a missing checksum or excess
        // scanlines. Only forward a complete stream of exactly the expected size.
        let source = Idat {
            rest: &data[8..],
            current: &[],
        };
        let length = if alpha {
            None
        } else {
            Some(source.checked_length(expected)?)
        };
        let mut samples = (alpha && hash.is_some()).then(blake3::Hasher::new);
        let mut opaque = true;
        let mut binary = !self.allows_transparency() && depth == Depth::Eight;
        // Hash decoded rows for identity with register_pixels. The PNG reader
        // also validates row filters, framing and chunk CRCs.
        for _ in 0..height {
            let line = reader
                .next_row()
                .map_err(err)?
                .ok_or_else(|| invalid("missing PNG row"))?;
            if alpha && (opaque || binary) {
                for pixel in line.data().chunks_exact(stride) {
                    let a = &pixel[stride - depth.bytes()..];
                    opaque &= a.iter().all(|&b| b == 255);
                    binary &= matches!(a[0], 0 | 255);
                    if !opaque && !binary {
                        break;
                    }
                }
            }
            if let Some(h) = samples.as_mut().or(hash.as_mut()) {
                h.update(line.data());
            }
        }
        // Complete frame decoding before starting either output stream.
        if reader.next_row().map_err(err)?.is_some() {
            return Err(invalid("unexpected PNG row"));
        }
        reader.finish().map_err(err)?;
        drop(reader);
        if let (Some(samples), Some(h)) = (samples, &mut hash) {
            h.update(samples.finalize().as_bytes());
        }
        let key = hash.as_ref().map(blake3::Hasher::finalize);
        let image = if let Some(id) = self.images.lookup(key) {
            id
        } else {
            let plane = ImagePlane {
                depth,
                width,
                height,
                interpolate: options.interpolate,
            };
            let id = if let Some(length) = length {
                plane.write(
                    &mut self.writer,
                    space,
                    None,
                    PlaneData::Png(&mut source.take(length)),
                )?
            } else {
                use alpha::{Plane, Rows};
                let rows = |kind| -> Result<_> {
                    Ok(Rows::new(
                        decoder_for(true).read_info().map_err(err)?,
                        format,
                        depth,
                        kind,
                    ))
                };
                let mask = if opaque {
                    None
                } else if binary {
                    Some(plane.write_stencil(&mut self.writer, rows(Plane::Stencil)?)?)
                } else {
                    plane.soft_mask(&mut self.writer, rows(Plane::Alpha)?, true)?
                };
                self.record_image_mask(mask);
                plane.write(
                    &mut self.writer,
                    space,
                    mask,
                    PlaneData::Samples(&mut rows(Plane::Color)?),
                )?
            };
            self.images.record(key, id)
        };
        self.images.last_png = encoded.map(|digest| (digest, image));
        Ok(Some((image, width, height)))
    }
}

/// Walk the borrowed chunks twice without retaining a per-chunk index.
#[derive(Clone, Copy)]
struct Idat<'a> {
    rest: &'a [u8],
    current: &'a [u8],
}
impl Idat<'_> {
    fn advance(&mut self) -> Result<bool> {
        while self.current.is_empty() {
            let header = self
                .rest
                .first_chunk::<8>()
                .ok_or_else(|| invalid("truncated PNG header"))?;
            let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            let (body, rest) = self.rest[8..]
                .split_at_checked(len)
                .ok_or_else(|| invalid("truncated PNG chunk"))?;
            self.rest = rest.get(4..).ok_or_else(|| invalid("missing PNG CRC"))?;
            match &header[4..] {
                b"IEND" => return Ok(false),
                b"IDAT" => self.current = body,
                _ => {}
            }
        }
        Ok(true)
    }
    fn checked_length(mut self, expected: u64) -> Result<u64> {
        let mut z = Decompress::new(true);
        let mut block = [0; 16384];
        loop {
            let more = self.advance()?;
            let before = (z.total_in(), z.total_out());
            let flush = if more {
                FlushDecompress::None
            } else {
                FlushDecompress::Finish
            };
            let status = z
                .decompress(self.current, &mut block, flush)
                .map_err(|_| invalid("invalid PNG compression"))?;
            self.current = &self.current[(z.total_in() - before.0) as usize..];
            if z.total_out() > expected {
                return Err(invalid("excess PNG scanlines"));
            }
            if status == Status::StreamEnd {
                if z.total_out() != expected || z.total_in() > i32::MAX as u64 {
                    return Err(invalid("invalid PNG data length"));
                }
                return Ok(z.total_in());
            }
            if before == (z.total_in(), z.total_out()) {
                return Err(invalid("incomplete PNG stream"));
            }
        }
    }
}
impl Read for Idat<'_> {
    fn read(&mut self, mut out: &mut [u8]) -> Result<usize> {
        let capacity = out.len();
        while !out.is_empty() && self.advance()? {
            let n = self.current.read(out)?;
            out = &mut out[n..];
        }
        Ok(capacity - out.len())
    }
}
