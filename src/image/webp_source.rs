//! Read the first frame as a still WebP. The animation decoder would
//! allocate a second canvas even for a tiny frame on a large background.
use super::{canvas::Canvas, *};
use ::image::{ImageDecoder, codecs::webp::WebPDecoder};
use std::io::{self, BufReader, Cursor, Seek, SeekFrom};

// Overlay a still-image RIFF/VP8X header on the bytes immediately before
// the frame's compressed data. Keep the payload borrowed across seeks.
struct Still<'a> {
    header: [u8; 30],
    bytes: Cursor<&'a [u8]>,
}

impl Seek for Still<'_> {
    fn seek(&mut self, from: SeekFrom) -> Result<u64> {
        self.bytes.seek(from)
    }
}

impl Read for Still<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let pos = self.bytes.position();
        if pos < self.header.len() as u64 {
            let n = (&self.header[pos as usize..]).read(out)?;
            self.bytes.set_position(pos + n as u64);
            return Ok(n);
        }
        self.bytes.read(out)
    }
}

fn u24(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], 0])
}

fn check_size(tag: &[u8], payload: &[u8], canvas: Canvas) -> Result<()> {
    let size = match tag {
        b"VP8L" if payload.len() >= 5 && payload[0] == 0x2f => {
            let bits = u32::from_le_bytes(payload[1..5].try_into().unwrap());
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8 " if payload.len() >= 10 => {
            let w = u16::from_le_bytes([payload[6], payload[7]]);
            let h = u16::from_le_bytes([payload[8], payload[9]]);
            ((w & 0x3fff).into(), (h & 0x3fff).into())
        }
        _ => return Err(invalid("invalid WebP frame data")),
    };
    if size != (canvas.frame_width, canvas.frame_height) {
        return Err(invalid("inconsistent WebP frame dimensions"));
    }
    Ok(())
}

fn first_frame(data: &[u8], width: u32, height: u32) -> Result<(Canvas, Vec<u8>)> {
    let bad = || invalid("invalid WebP animation");
    let body = webp_payload(data)?;
    let mut rest = body;
    let (tag, extended) = webp_part(&mut rest)?;
    if tag != b"VP8X" || extended.len() != 10 {
        return Err(bad());
    }
    let (frame, offset) = loop {
        let position = body.len() - rest.len();
        let (tag, chunk) = webp_part(&mut rest)?;
        if tag == b"ANMF" {
            // Offset in the file, including RIFF and the ANMF chunk header.
            break (chunk, 12 + position + 8);
        }
    };
    let info = frame.first_chunk::<16>().ok_or_else(bad)?;
    let canvas = Canvas {
        width,
        height,
        left: 2 * u24(info),
        top: 2 * u24(&info[3..]),
        frame_width: 1 + u24(&info[6..]),
        frame_height: 1 + u24(&info[9..]),
    };
    if width.checked_mul(height).is_none()
        || canvas.left + canvas.frame_width > width
        || canvas.top + canvas.frame_height > height
    {
        return Err(invalid("invalid WebP frame dimensions"));
    }
    let mut chunks = &frame[16..];
    let (mut tag, mut payload) = webp_part(&mut chunks)?;
    let alpha_chunk = tag == b"ALPH";
    if alpha_chunk {
        (tag, payload) = webp_part(&mut chunks)?;
        if tag != b"VP8 " {
            return Err(bad());
        }
    }
    check_size(tag, payload, canvas)?;
    let has_alpha = alpha_chunk || tag == b"VP8L";
    let end = offset + frame.len() - chunks.len();
    let start = offset + 16 - 30;
    let mut header = [0; 30];
    header[..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(
        &u32::try_from(end - start - 8)
            .map_err(|_| bad())?
            .to_le_bytes(),
    );
    header[8..20].copy_from_slice(b"WEBPVP8X\x0a\0\0\0");
    header[20] = if has_alpha { 16 } else { 0 };
    header[24..30].copy_from_slice(&info[6..12]);
    let still = Still {
        header,
        bytes: Cursor::new(&data[start..end]),
    };
    let error = |e| io::Error::new(io::ErrorKind::InvalidData, e);
    let decoder = WebPDecoder::new(BufReader::new(still)).map_err(error)?;
    let mut pixels = Vec::new();
    let alpha = extended[0] & 16 != 0;
    let count = usize::try_from(decoder.total_bytes()).map_err(|_| bad())?;
    let capacity = if alpha && !has_alpha {
        count / 3 * 4
    } else {
        count
    };
    pixels
        .try_reserve_exact(capacity)
        .map_err(io::Error::other)?;
    pixels.resize(count, 0);
    decoder.read_image(&mut pixels).map_err(error)?;
    // The initial canvas is transparent black. A completely transparent
    // source pixel leaves it untouched in blend mode.
    if has_alpha && info[15] & 2 == 0 {
        for p in pixels.as_chunks_mut::<4>().0 {
            if p[3] == 0 {
                p.fill(0);
            }
        }
    }
    if alpha && !has_alpha {
        pixels.resize(capacity, 255);
        for i in (0..count / 3).rev() {
            pixels.copy_within(i * 3..i * 3 + 3, i * 4);
            pixels[i * 4 + 3] = 255;
        }
    } else if !alpha && has_alpha {
        for i in 0..count / 4 {
            pixels.copy_within(i * 4..i * 4 + 3, i * 3);
        }
        pixels.truncate(count / 4 * 3);
    }
    Ok((canvas, pixels))
}

impl<W: Write> Document<W> {
    pub(super) fn webp_frame(
        &mut self,
        data: &[u8],
        (width, height): (u32, u32),
        icc: Option<&[u8]>,
        mut options: ImageOptions,
        reuse: super::Reuse,
    ) -> Result<(ImageId, u32, u32)> {
        let (canvas, pixels) = first_frame(data, width, height)?;
        if let Some(profile) = icc {
            options.profile = Some(self.register_profile(profile, Some(3))?);
        }
        let alpha = data[20] & 16 != 0;
        let format = if alpha {
            PixelFormat::Rgba
        } else {
            PixelFormat::Rgb
        };
        if canvas.full() {
            let id = self.register_planes(
                PixelPlanes {
                    width,
                    height,
                    format,
                    depth: Depth::Eight,
                    colors: &pixels,
                    alpha: None,
                },
                options,
                reuse,
            )?;
            return Ok((id, width, height));
        }
        let mut hash = self.images.content_hasher(reuse);
        let space = self.image_space(3, options, hash.as_mut())?;
        let key = if let Some(mut hash) = hash {
            hash.update(&[format as u8, options.interpolate as u8, Depth::Eight as u8])
                .update(&width.to_le_bytes())
                .update(&height.to_le_bytes());
            let mut samples = blake3::Hasher::new();
            let digest = if alpha { &mut samples } else { &mut hash };
            let mut source = canvas.pad(&pixels[..], if alpha { 4 } else { 3 }, 0);
            io::copy(&mut source, digest)?;
            if alpha {
                hash.update(samples.finalize().as_bytes());
            }
            Some(hash.finalize())
        } else {
            None
        };
        if let Some(id) = self.images.lookup(key) {
            return Ok((id, width, height));
        }
        let plane = ImagePlane {
            width,
            height,
            depth: Depth::Eight,
            interpolate: options.interpolate,
        };
        let mask = if alpha {
            let mut a = pixels.as_chunks::<4>().0.iter().map(|p| p[3]);
            let padded = canvas.pad(Samples(a.clone()), 1, 0);
            if !self.allows_transparency() && a.all(|x| matches!(x, 0 | 255)) {
                Some(plane.write_stencil(&mut self.writer, canvas.stencil(padded))?)
            } else {
                plane.soft_mask(&mut self.writer, padded, true)?
            }
        } else {
            None
        };
        self.record_image_mask(mask);
        let mut rgb = Samples(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]]),
        );
        let mut raw = &pixels[..];
        let source: &mut dyn Read = if alpha { &mut rgb } else { &mut raw };
        let id = plane.write(
            &mut self.writer,
            space,
            mask,
            PlaneData::Samples(&mut canvas.pad(source, 3, 0)),
        )?;
        Ok((self.images.record(key, id), width, height))
    }
}
