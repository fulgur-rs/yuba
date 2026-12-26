//! Forward opaque PNG streams and split alpha PNGs by row.
mod adam7;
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

// Match 8-bit raw pixel identities without hashing padding at the end
// of each scanline. Each table maps one byte to N gray intensities.
fn hash_gray<const N: usize>(hash: &mut blake3::Hasher, row: &[u8], mut width: usize) {
    let table = &const {
        let bits = 8 / N;
        let mask = (1u8 << bits) - 1;
        let mut table = [[0u8; N]; 256];
        let mut i = 0;
        while i < 256 {
            let mut j = 0;
            while j < N {
                let sample = (i as u8 >> ((N - 1 - j) * bits)) & mask;
                table[i][j] = sample * (255 / mask);
                j += 1;
            }
            i += 1;
        }
        table
    };
    let mut buffer = [0; 8192];
    for chunk in row.chunks(buffer.len() / N) {
        for (&byte, out) in chunk.iter().zip(buffer.as_chunks_mut::<N>().0) {
            *out = table[byte as usize];
        }
        let n = width.min(buffer.len());
        hash.update(&buffer[..n]);
        width -= n;
    }
}

const INDEX_BLOCK: usize = 8192;

// Check every index, even when no identity is needed. End-of-row padding
// has no palette entry and must never participate in validation or hashing.
fn indexed_row<const C: usize>(
    bits: u8,
    row: &[u8],
    palette: &[[u8; C]],
    pixels: &mut Vec<[u8; C]>,
    width: usize,
    mut visit: impl FnMut(&[[u8; C]]),
) -> Result<()> {
    let unpack = match bits {
        1 => unpack_indices::<8, C>,
        2 => unpack_indices::<4, C>,
        4 => unpack_indices::<2, C>,
        _ => unpack_indices::<1, C>,
    };
    unpack(row, palette, pixels, width, &mut visit)
}

// N is the number of high-bit-first palette indices per PNG byte.
fn palette_index<const N: usize>(byte: u8, i: usize) -> usize {
    let bits = 8 / N;
    let mask = 255 >> (8 - bits);
    ((byte >> ((N - 1 - i) * bits)) & mask) as usize
}

fn unpack_indices<const N: usize, const C: usize>(
    row: &[u8],
    palette: &[[u8; C]],
    pixels: &mut Vec<[u8; C]>,
    mut width: usize,
    visit: &mut dyn FnMut(&[[u8; C]]),
) -> Result<()> {
    // Reuse one block of RGB or RGBA pixels across scanlines.
    pixels.resize(width.min(INDEX_BLOCK).next_multiple_of(N), [0; C]);
    for chunk in row.chunks(pixels.len() / N) {
        let count = width.min(pixels.len());
        let (full, tail) = pixels[..count].as_chunks_mut::<N>();
        let lookup = |byte: u8, i: usize| {
            palette
                .get(palette_index::<N>(byte, i))
                .copied()
                .ok_or_else(|| invalid("invalid PNG palette index"))
        };
        for (&byte, pixels) in chunk.iter().zip(full.iter_mut()) {
            for (i, pixel) in pixels.iter_mut().enumerate() {
                *pixel = lookup(byte, i)?;
            }
        }
        for (i, pixel) in tail.iter_mut().enumerate() {
            *pixel = lookup(chunk[full.len()], i)?;
        }
        visit(&pixels[..count]);
        width -= count;
    }
    Ok(())
}

// Interleave opacity for the cache in bounded blocks. With no cache,
// stop comparing samples as soon as any transparent pixel is found.
fn keyed_row<const N: usize, const M: usize>(
    row: &[u8],
    key: [u8; N],
    hash: Option<&mut blake3::Hasher>,
    opaque: &mut bool,
) {
    let pixels = row.as_chunks::<N>().0;
    let Some(hash) = hash else {
        if *opaque && pixels.contains(&key) {
            *opaque = false;
        }
        return;
    };
    let mut scratch = [[0u8; M]; 2048];
    for block in pixels.chunks(scratch.len()) {
        for (pixel, output) in block.iter().zip(&mut scratch) {
            output[..N].copy_from_slice(pixel);
            let visible = *pixel != key;
            output[N] = if visible { 255 } else { 0 };
            *opaque &= visible;
        }
        hash.update(scratch[..block.len()].as_flattened());
    }
}

impl<W: Write> Document<W> {
    pub(super) fn direct_png(
        &mut self,
        encoded: &super::Encoded<'_>,
        limits: &ImageLimits,
        mut options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        let data = encoded.data;
        let read_embedded = options.profile.is_none() && encoded.assigned_profile.is_none();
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
        let mut decoder = decoder_for(!read_embedded);
        let header = decoder.read_header_info().map_err(err)?;
        let (width, height) = header.size();
        if width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(invalid("invalid PNG dimensions"));
        }
        limits
            .check_dimensions(width, height)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let bits = header.bit_depth as u8;
        let indexed = header.color_type == png::ColorType::Indexed;
        let depth = match header.bit_depth {
            _ if bits < 8 && (indexed || header.color_type == png::ColorType::Grayscale) => {
                Depth::Eight
            }
            png::BitDepth::Eight => Depth::Eight,
            png::BitDepth::Sixteen => Depth::Sixteen,
            _ => return Ok(None),
        };
        depth.check(self.version())?;
        let adam7 = header.interlaced;
        if adam7 && !indexed {
            return Ok(None);
        }
        let (format, channels) = match header.color_type {
            png::ColorType::Grayscale => (PixelFormat::Gray, 1usize),
            png::ColorType::Rgba => (PixelFormat::Rgba, 3),
            png::ColorType::GrayscaleAlpha => (PixelFormat::GrayAlpha, 1),
            png::ColorType::Rgb | png::ColorType::Indexed => (PixelFormat::Rgb, 3),
        };
        let alpha = matches!(format, PixelFormat::Rgba | PixelFormat::GrayAlpha);
        let components = channels + usize::from(alpha);
        let stride = components * depth.bytes();
        // PNG scanlines include byte padding. Charge the allocation budget
        // for expanded samples, matching the fallback decoder.
        let stored = if indexed { 1 } else { components };
        let row = (u64::from(width) * u64::from(bits) * stored as u64).div_ceil(8);
        let expected = (row + 1)
            .checked_mul(u64::from(height))
            .ok_or_else(|| invalid("PNG scanline length overflow"))?;
        let decoded = if indexed || bits < 8 {
            u64::from(width) * u64::from(height) * channels as u64
        } else {
            expected - u64::from(height)
        };
        if alpha && decoded < crate::writer::BATCH_BYTES as u64 {
            return Ok(None);
        }
        if decoded > budget {
            return Err(invalid("PNG exceeds image allocation budget"));
        }
        let mut hash = self.images.content_hasher(encoded.reuse);
        let mut reader = decoder.read_info().map_err(err)?;
        let info = reader.info();
        if info.animation_control.is_some() || info.frame_control.is_some() {
            return Ok(None);
        }
        // For sequential rows keep the compressed color stream. Expand tRNS one row at
        // a time for pixel identity and, when needed, a separate mask.
        let keyed = info.trns.is_some();
        let mut key8 = None;
        let (format, decoded) = if let Some(key) = info.trns.as_deref() {
            if !indexed && (key.len() != stride || (bits < 8 && key[0] >= 1 << bits)) {
                return Err(invalid("invalid PNG transparent color"));
            }
            if !indexed && bits == 8 {
                let mut value = [0; 3];
                value[..channels].copy_from_slice(key);
                key8 = Some(value);
            }
            let size = decoded
                .checked_add(u64::from(width) * u64::from(height) * depth.bytes() as u64)
                .filter(|size| *size <= budget)
                .ok_or_else(|| invalid("PNG exceeds image allocation budget"))?;
            let layout = if channels == 1 {
                PixelFormat::GrayAlpha
            } else {
                PixelFormat::Rgba
            };
            (layout, size)
        } else {
            (format, decoded)
        };
        let has_alpha = alpha || keyed;
        let stride = (channels + usize::from(has_alpha)) * depth.bytes();
        let mut rgba_palette = None;
        let palette = if indexed {
            let entries = info
                .palette
                .as_deref()
                .ok_or_else(|| invalid("missing PNG palette"))?;
            let (colors, tail) = entries.as_chunks::<3>();
            if !tail.is_empty() || colors.is_empty() || colors.len() > 1 << bits {
                return Err(invalid("invalid PNG palette length"));
            }
            if let Some(alpha) = info.trns.as_deref() {
                if alpha.len() > colors.len() {
                    return Err(invalid("PNG transparency exceeds palette length"));
                }
                // Missing tRNS entries are fully opaque.
                rgba_palette = Some(
                    colors
                        .iter()
                        .enumerate()
                        .map(|(i, &[r, g, b])| [r, g, b, alpha.get(i).copied().unwrap_or(255)])
                        .collect::<Vec<_>>(),
                );
            }
            // Release the decoder before writing. At most 256 RGB triples.
            Some(colors.to_vec())
        } else {
            None
        };
        // Only content registration needs the ICC identity before hashing rows.
        // For instances, borrow the profile from the validated decoder later.
        let defer_embedded =
            read_embedded && encoded.reuse == super::Reuse::Instance && info.icc_profile.is_some();
        if read_embedded {
            if let Some(icc) = info.icc_profile.as_deref() {
                if (has_alpha || indexed || bits < 8) && icc.len() as u64 > budget - decoded {
                    return Err(invalid("PNG ICC profile exceeds image allocation budget"));
                }
                if !defer_embedded {
                    options.profile = Some(self.register_profile(icc, Some(channels as u8))?);
                }
            } else if declares_profile(data) {
                return Err(invalid("invalid or oversized PNG ICC profile"));
            }
        }
        let mut space = self.image_space(channels, options, hash.as_mut())?;
        if let Some(h) = &mut hash {
            h.update(&[format as u8, options.interpolate as u8, depth as u8])
                .update(&width.to_le_bytes())
                .update(&height.to_le_bytes());
        }
        // A tolerant image decoder may accept a missing checksum or excess
        // scanlines. Only forward a complete stream of exactly the expected size.
        let source = Idat {
            rest: &data[8..],
            current: &[],
        };
        let length = if alpha || adam7 {
            None
        } else {
            Some(source.checked_length(expected)?)
        };
        let replay = |ignore_icc| {
            let mut decoder = decoder_for(ignore_icc);
            if keyed || indexed {
                decoder.set_transformations(png::Transformations::EXPAND);
            }
            decoder.read_info().map_err(err)
        };
        if keyed && !indexed && key8.is_none() {
            drop(reader);
            reader = replay(!defer_embedded)?;
        }
        // Adam7 scatters each pass across the canvas. Retain only the packed
        // indices, with zeroed row padding, and visit them in display order.
        let mut packed = Vec::new();
        if adam7 {
            let size = reader
                .output_buffer_size()
                .ok_or_else(|| invalid("PNG canvas overflow"))?;
            packed.try_reserve_exact(size).map_err(io::Error::other)?;
            packed.resize(size, 0);
            reader.next_frame(&mut packed).map_err(err)?;
        }
        let mut samples = (has_alpha && hash.is_some()).then(blake3::Hasher::new);
        let mut rgb = Vec::new();
        let mut rgba = Vec::new();
        let mut opaque = true;
        let mut binary = !self.allows_transparency() && depth == Depth::Eight;
        // Hash decoded rows for identity with register_pixels. The PNG reader
        // also validates row filters, framing and chunk CRCs.
        for y in 0..height as usize {
            let line;
            let bytes = if adam7 {
                &packed[y * row as usize..][..row as usize]
            } else {
                line = reader
                    .next_row()
                    .map_err(err)?
                    .ok_or_else(|| invalid("missing PNG row"))?;
                line.data()
            };
            if let Some(colors) = &rgba_palette {
                indexed_row(bits, bytes, colors, &mut rgba, width as usize, |block| {
                    if let Some(h) = &mut samples {
                        h.update(block.as_flattened());
                    }
                    if opaque || binary {
                        for &[_, _, _, a] in block {
                            opaque &= a == 255;
                            binary &= matches!(a, 0 | 255);
                            if !opaque && !binary {
                                break;
                            }
                        }
                    }
                })?;
                continue;
            }
            if let Some(key) = key8 {
                if channels == 1 {
                    keyed_row::<1, 2>(bytes, [key[0]], samples.as_mut(), &mut opaque);
                } else {
                    keyed_row::<3, 4>(bytes, key, samples.as_mut(), &mut opaque);
                }
                continue;
            }
            if has_alpha && (opaque || binary) {
                for pixel in bytes.chunks_exact(stride) {
                    let a = &pixel[stride - depth.bytes()..];
                    opaque &= a.iter().all(|&b| b == 255);
                    binary &= matches!(a[0], 0 | 255);
                    if !opaque && !binary {
                        break;
                    }
                }
            }
            if let Some(colors) = &palette {
                if hash.is_some() || colors.len() != 1 << bits {
                    indexed_row(bits, bytes, colors, &mut rgb, width as usize, |block| {
                        if let Some(h) = &mut hash {
                            h.update(block.as_flattened());
                        }
                    })?;
                }
            } else if let Some(h) = &mut samples {
                h.update(bytes);
            } else if let Some(h) = &mut hash {
                match bits {
                    1 => hash_gray::<8>(h, bytes, width as usize),
                    2 => hash_gray::<4>(h, bytes, width as usize),
                    4 => hash_gray::<2>(h, bytes, width as usize),
                    _ => {
                        h.update(bytes);
                    }
                }
            }
        }
        // Complete frame decoding before starting either output stream.
        if !adam7 && reader.next_row().map_err(err)?.is_some() {
            return Err(invalid("unexpected PNG row"));
        }
        reader.finish().map_err(err)?;
        let profile = if defer_embedded {
            Some(
                reader
                    .info()
                    .icc_profile
                    .as_deref()
                    .ok_or_else(|| invalid("missing PNG ICC profile"))?,
            )
        } else {
            encoded.assigned_profile
        };
        if let Some(icc) = profile {
            let profile = self.register_profile(icc, Some(channels as u8))?;
            space.profile = Some(self.icc_profile_ref(profile)?);
        }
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
            use alpha::{Plane, Rows};
            let rows = |kind| -> Result<_> { Ok(Rows::new(replay(true)?, format, depth, kind)) };
            let canvas = adam7.then_some(adam7::Canvas {
                data: &packed,
                width: width as usize,
                bits,
            });
            let mask = if opaque {
                None
            } else if let (Some(canvas), Some(rgba)) = (canvas, &rgba_palette) {
                if binary {
                    Some(plane.write_stencil(&mut self.writer, canvas.stencil(rgba))?)
                } else {
                    let opacity: Vec<_> = rgba.iter().map(|p| [p[3]]).collect();
                    plane.soft_mask(&mut self.writer, canvas.expand(&opacity), true)?
                }
            } else if binary {
                Some(plane.write_stencil(&mut self.writer, rows(Plane::Stencil)?)?)
            } else if indexed {
                let packed = decoder_for(true).read_info().map_err(err)?;
                plane.soft_mask(&mut self.writer, Rows::indexed_opacity(packed), true)?
            } else {
                plane.soft_mask(&mut self.writer, rows(Plane::Alpha)?, true)?
            };
            self.record_image_mask(mask);
            // Interpolate RGB components, never palette indices.
            let id = if let (Some(canvas), Some(colors)) = (canvas, &palette) {
                if options.interpolate {
                    plane.write(
                        &mut self.writer,
                        space,
                        mask,
                        PlaneData::Samples(&mut canvas.expand(colors)),
                    )?
                } else {
                    plane.write(
                        &mut self.writer,
                        space,
                        mask,
                        PlaneData::Indexed {
                            bits,
                            samples: &mut packed.as_slice(),
                            palette: colors.as_flattened(),
                            transparent: None,
                        },
                    )?
                }
            } else if let Some(length) = length.filter(|_| !(indexed && options.interpolate)) {
                plane.write(
                    &mut self.writer,
                    space,
                    mask,
                    PlaneData::Png {
                        samples: &mut source.take(length),
                        bits,
                        palette: palette.as_deref().map(<[_]>::as_flattened),
                    },
                )?
            } else {
                plane.write(
                    &mut self.writer,
                    space,
                    mask,
                    PlaneData::Samples(&mut rows(Plane::Color)?),
                )?
            };
            self.images.record(key, id)
        };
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
