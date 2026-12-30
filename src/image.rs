mod canvas;
mod gif_source;
mod instance;
mod png_source;
mod webp_source;

mod stencil;
mod streams;
use crate::{Document, Page, PageBox, color::Space, writer::invalid};
pub use instance::Image;
use pdf_writer::{Name, Ref};
use std::io::{Read, Result, Write};
pub use streams::{AlphaStream, PixelStreams};

/// Interleaved color channels in top-to-bottom row order. Alpha is unassociated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
}

struct PixelLayout {
    colors: usize,
    alpha: bool,
    stride: usize,
}

impl PixelFormat {
    fn channels(self) -> (usize, bool) {
        use PixelFormat::*;
        match self {
            Gray => (1, false),
            GrayAlpha => (1, true),
            Rgb => (3, false),
            Rgba => (3, true),
            Cmyk => (4, false),
        }
    }

    fn layout(self, width: u32, height: u32, depth: Depth, len: usize) -> Result<PixelLayout> {
        let (colors, alpha) = self.channels();
        let stride = (colors + usize::from(alpha)) * depth.bytes();
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(stride))
                != Some(len)
        {
            return Err(invalid("invalid image dimensions or sample count"));
        }
        Ok(PixelLayout {
            colors,
            alpha,
            stride,
        })
    }
}

/// Per-image interpretation of samples, without changing document defaults.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImageOptions {
    /// Smooth the image and its soft mask when scaling. Ignored for PDF/A.
    pub interpolate: bool,
    /// Override the embedded image profile and document defaults. Match the
    /// color channels excluding alpha. This applies no ICC transform.
    /// An RGB override selects RGB decoding for CMYK and YCCK JPEGs.
    pub profile: Option<crate::IccProfileId>,
}

/// Document-local image reference. Remains valid after cache eviction.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ImageId {
    owner: u64,
    pub(crate) reference: Ref,
}

// Keep the most recent validated inputs first, without the original bytes
// or pixels. A change of decoder limits must re-run all admission checks.
struct EncodedImage {
    digest: blake3::Hash,
    direct_jpeg: bool,
    len: usize,
    options: ImageOptions,
    limits: crate::ImageLimits,
    result: (ImageId, u32, u32),
}

// Both APIs share one eviction budget. A source never aliases a digest.
#[derive(Clone, Copy)]
enum Identity {
    Content(blake3::Hash),
    Instance(instance::ImageKey, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reuse {
    Content,
    Instance,
}

fn encoded_format(data: &[u8]) -> Result<::image::ImageFormat> {
    use ::image::{ImageFormat::*, ImageReader};
    let reader = ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
    match reader.format() {
        Some(format @ (Jpeg | Png | Gif | WebP)) => Ok(format),
        _ => Err(invalid("unsupported image format")),
    }
}

// Only the content path needs a digest. Share one lazy computation between
// the recent-input shortcut and direct JPEG registration.
struct Encoded<'a> {
    data: &'a [u8],
    format: ::image::ImageFormat,
    reuse: Reuse,
    // Keep the override borrowed until the decoder validates the image and
    // determines the channel count. Output cannot be rolled back.
    assigned_profile: Option<&'a [u8]>,
    digest: Option<blake3::Hash>,
}

impl<'a> Encoded<'a> {
    fn by_content(data: &'a [u8]) -> Result<Self> {
        Ok(Self {
            data,
            format: encoded_format(data)?,
            reuse: Reuse::Content,
            assigned_profile: None,
            digest: None,
        })
    }

    fn digest(&mut self) -> blake3::Hash {
        debug_assert!(self.reuse == Reuse::Content);
        *self.digest.get_or_insert_with(|| blake3::hash(self.data))
    }
}

// Keep the two key sizes in separate allocations. A single enum-keyed map
// would pad even the small instance keys to the size of a full digest.
type ImageMap<K> = hashbrown::HashMap<K, Ref, std::hash::RandomState>;

pub(crate) struct Images {
    owner: u64,
    pub count: usize,
    pub decode_cache_hits: u64,
    content: ImageMap<blake3::Hash>,
    instances: ImageMap<(instance::ImageKey, bool)>,
    limit: Option<usize>,
    recent: [Option<EncodedImage>; 2],
}
impl Images {
    pub fn new(owner: u64) -> Self {
        Self {
            owner,
            count: 0,
            decode_cache_hits: 0,
            content: Default::default(),
            instances: Default::default(),
            limit: None,
            recent: [None, None],
        }
    }
    pub fn cached(&self) -> usize {
        self.content.len() + self.instances.len()
    }
    pub fn index_bytes(&self) -> usize {
        self.content.allocation_size() + self.instances.allocation_size()
    }
    fn enabled(&self) -> bool {
        self.limit != Some(0)
    }
    fn hasher(&self) -> Option<blake3::Hasher> {
        self.content_hasher(Reuse::Content)
    }
    fn content_hasher(&self, reuse: Reuse) -> Option<blake3::Hasher> {
        (reuse == Reuse::Content && self.enabled()).then(blake3::Hasher::new)
    }
    fn lookup(&self, key: Option<blake3::Hash>) -> Option<ImageId> {
        self.find(Identity::Content(key?))
    }
    fn find(&self, key: Identity) -> Option<ImageId> {
        let reference = match key {
            Identity::Content(hash) => self.content.get(&hash),
            Identity::Instance(id, smooth) => self.instances.get(&(id, smooth)),
        }?;
        Some(ImageId {
            owner: self.owner,
            reference: *reference,
        })
    }
    fn remember(&mut self, key: Identity, reference: Ref) {
        if !self.enabled() {
            return;
        }
        // Registration reaches this point only on a miss. Expire the entire
        // batch together, including both validated-input shortcuts.
        if self.limit == Some(self.cached()) {
            self.content.clear();
            self.instances.clear();
            self.recent = [None, None];
        }
        match key {
            Identity::Content(hash) => self.content.insert(hash, reference),
            Identity::Instance(id, smooth) => self.instances.insert((id, smooth), reference),
        };
    }
    fn record(&mut self, key: Option<blake3::Hash>, reference: Ref) -> ImageId {
        if let Some(key) = key {
            self.remember(Identity::Content(key), reference);
        }
        self.count += 1;
        ImageId {
            owner: self.owner,
            reference,
        }
    }
}

// Match the byte order used by the raw and PNG cache keys. Only the
// hash sees interleaved samples. The writer still borrows both planes.
fn hash_planes<const COLOR: usize, const ALPHA: usize, const PIXEL: usize>(
    colors: &[u8],
    alpha: &[u8],
) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    const {
        assert!(COLOR + ALPHA == PIXEL);
    }
    let mut scratch = [0u8; 8192];
    let batch = scratch.len() / PIXEL;
    let opacity = alpha.as_chunks::<ALPHA>().0.chunks(batch);
    for (block, alpha) in colors.as_chunks::<COLOR>().0.chunks(batch).zip(opacity) {
        let bytes = &mut scratch[..block.len() * PIXEL];
        for ((out, color), a) in bytes
            .as_chunks_mut::<PIXEL>()
            .0
            .iter_mut()
            .zip(block)
            .zip(alpha)
        {
            out[..COLOR].copy_from_slice(color);
            out[COLOR..].copy_from_slice(a);
        }
        hash.update(bytes);
    }
    hash.finalize()
}

/// Pull one color or opacity plane into the compressor's input buffer.
struct Samples<I>(I);
impl<I: Iterator<Item = u8>> Read for Samples<I> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        for (n, dst) in out.iter_mut().enumerate() {
            let Some(v) = self.0.next() else { return Ok(n) };
            *dst = v;
        }
        Ok(out.len())
    }
}

/// Size of the ICC application data preceding the first GIF frame, or zero
/// if absent. Does not decode pixels or validate the profile itself.
pub fn gif_icc_bytes(data: &[u8]) -> Result<usize> {
    Ok(gif_profile_blocks(data)?.map_or(0, |(_, size)| size))
}

// Skip the global palette and whole extension sub-blocks. ICC identifiers
// inside comments, palettes or compressed image data are not metadata.
fn gif_profile_blocks(data: &[u8]) -> Result<Option<(&[u8], usize)>> {
    let truncated = || invalid("truncated GIF header or extension");
    if !data.starts_with(b"GIF89a") && !data.starts_with(b"GIF87a") {
        return Err(invalid("invalid GIF signature"));
    }
    let flags = *data.get(10).ok_or_else(truncated)?;
    let palette = if flags & 0x80 == 0 {
        0
    } else {
        6 << (flags & 7)
    };
    let mut rest = data.get(13 + palette..).ok_or_else(truncated)?;
    let mut profile = None;
    while rest.starts_with(b"!") {
        const ICC: &[u8] = b"!\xff\x0bICCRGBG1012";
        let tagged = rest.starts_with(ICC);
        rest = rest
            .get(if tagged { ICC.len() } else { 2 }..)
            .ok_or_else(truncated)?;
        let start = rest;
        let mut size = 0;
        loop {
            let (&n, tail) = rest.split_first().ok_or_else(truncated)?;
            if n == 0 {
                if tagged {
                    if profile.is_some() || size == 0 {
                        return Err(invalid("duplicate or empty GIF ICC profile"));
                    }
                    profile = Some((&start[..start.len() - rest.len()], size));
                }
                rest = tail;
                break;
            }
            size += usize::from(n);
            rest = tail.get(usize::from(n)..).ok_or_else(truncated)?;
        }
    }
    Ok(profile)
}

// Inspect actual marker bodies, never marker-like bytes within another
// segment. Bound APP2 data before the decoder copies and joins fragments.
/// Metadata found before a JPEG's first scan. No samples are decoded.
#[derive(Debug, Default, Clone, Copy)]
#[non_exhaustive]
pub struct JpegMetadata {
    adobe: Option<u8>,
    has_app14: bool,
    /// Total bytes of ICC payloads, before validating the profile and fragment order.
    pub icc_bytes: usize,
    /// An APP1 marker is present, possibly carrying Exif orientation.
    pub has_app1: bool,
    /// Orientation from a single recognized Exif APP1 segment. Missing,
    /// ambiguous and unreadable orientation metadata yield `None`.
    pub orientation: Option<crate::ImageOrientation>,
    /// An APP2 marker contains metadata other than an ICC profile.
    pub has_other_app2: bool,
}

// Only the primary TIFF directory describes the stored image. Never
// follow pointers to thumbnails, nested directories or out-of-line values.
fn exif_orientation(tiff: &[u8]) -> Option<crate::ImageOrientation> {
    let little = match tiff.get(..4)? {
        b"II\x2a\0" => true,
        b"MM\0\x2a" => false,
        _ => return None,
    };
    let short = if little {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let long = if little {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let offset = long(*tiff[4..].first_chunk()?) as usize;
    if offset < 8 {
        return None;
    }
    let directory = tiff.get(offset..)?;
    let count = usize::from(short(*directory.first_chunk()?));
    let entries = directory[2..].as_chunks::<12>().0.get(..count)?;
    for entry in entries {
        if short([entry[0], entry[1]]) == 0x112
            && short([entry[2], entry[3]]) == 3
            && long(entry[4..8].try_into().ok()?) == 1
        {
            return crate::ImageOrientation::from_exif(
                short([entry[8], entry[9]]).try_into().ok()?,
            );
        }
    }
    None
}

/// Inspect JPEG marker headers without allocating or reading entropy data.
/// This does not establish that the JPEG can be decoded or embedded directly.
pub fn jpeg_metadata(data: &[u8]) -> Result<JpegMetadata> {
    Ok(jpeg_header(data)?.metadata)
}

struct JpegHeader<'a> {
    metadata: JpegMetadata,
    height_offset: Option<usize>,
    // Starts at the length field of the first SOS marker.
    sos: &'a [u8],
}

fn jpeg_header(data: &[u8]) -> Result<JpegHeader<'_>> {
    scan_jpeg(data, |_, _| {})
}

fn scan_jpeg<'a>(
    data: &'a [u8],
    mut icc: impl FnMut(std::ops::Range<usize>, &'a [u8]),
) -> Result<JpegHeader<'a>> {
    let mut height_offset = None;
    let bad = || invalid("invalid JPEG marker");
    let mut remaining = data.strip_prefix(&[0xff, 0xd8]).ok_or_else(bad)?;
    let mut meta = JpegMetadata::default();
    loop {
        let start = data.len() - remaining.len();
        remaining = remaining.strip_prefix(&[0xff]).ok_or_else(bad)?;
        while let Some(rest) = remaining.strip_prefix(&[0xff]) {
            remaining = rest;
        }
        let (&marker, tail) = remaining.split_first().ok_or_else(bad)?;
        if marker == 0xda {
            return Ok(JpegHeader {
                metadata: meta,
                height_offset,
                sos: tail,
            });
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            remaining = tail;
            continue;
        }
        let length = u16::from_be_bytes(*tail.first_chunk().ok_or_else(bad)?) as usize;
        let body = tail.get(2..length).ok_or_else(bad)?;
        if matches!(marker, 0xc0..=0xc3) && body.get(1..3) == Some(&[0, 0]) {
            // Skip the segment length and sample precision.
            height_offset = Some(data.len() - tail.len() + 3);
        }
        if marker == 0xee {
            // Four channels alone do not establish sample polarity.
            meta.adobe = if !meta.has_app14 && body.len() == 12 && body.starts_with(b"Adobe") {
                Some(body[11])
            } else {
                None
            };
            meta.has_app14 = true;
        } else if marker == 0xe2 && body.starts_with(b"ICC_PROFILE\0") {
            if body.len() <= 14 {
                return Err(invalid("empty JPEG ICC segment"));
            }
            meta.icc_bytes += body.len() - 14;
            icc(start..data.len() - tail.len() + length, &body[12..]);
        } else if marker == 0xe1 {
            meta.orientation = if meta.has_app1 {
                None
            } else {
                body.strip_prefix(b"Exif\0\0").and_then(exif_orientation)
            };
            meta.has_app1 = true;
        } else if marker == 0xe2 {
            meta.has_other_app2 = true;
        }
        remaining = &tail[length..];
    }
}

// zune copies each ICC fragment even when only decoding headers. Give it
// a bounded copy through SOS without those markers. PDF output and image
// identity always use the original input.
struct JpegIcc<'a> {
    header: Vec<u8>,
    parts: Vec<&'a [u8]>,
}

impl<'a> JpegIcc<'a> {
    fn read(data: &'a [u8], header: &JpegHeader<'_>) -> Option<Self> {
        let size = header.metadata.icc_bytes;
        if size == 0 {
            return None;
        }
        let length = usize::from(u16::from_be_bytes(*header.sos.first_chunk()?));
        let end = (data.len() - header.sos.len()).checked_add(length)?;
        if length < 2 || end > data.len() || end - size > crate::writer::BATCH_BYTES {
            return None;
        }
        let mut compact = Vec::with_capacity(end - size);
        let mut parts = Vec::new();
        let mut offset = 0;
        scan_jpeg(data, |range, part| {
            compact.extend_from_slice(&data[offset..range.start]);
            offset = range.end;
            // One-byte segment count. Keep one extra to detect overflow.
            if parts.len() <= usize::from(u8::MAX) {
                parts.push(part);
            }
        })
        .ok()?;
        compact.extend_from_slice(&data[offset..end]);
        Some(Self {
            header: compact,
            parts,
        })
    }

    fn order(parts: &mut [&'a [u8]]) -> Result<()> {
        parts.sort_unstable_by_key(|part| part[0]);
        let count = parts.len();
        for (index, part) in parts.iter_mut().enumerate() {
            if usize::from(part[0]) != index + 1 || usize::from(part[1]) != count {
                return Err(invalid("incomplete or inconsistent JPEG ICC profile"));
            }
            *part = &part[2..];
        }
        Ok(())
    }
}

// A JPEG may leave the SOF line count zero and define it immediately
// after the first scan. PDF readers need that height up front. Move the
// two line-count bytes into the frame header without copying the scan.
struct DelayedHeight<'a> {
    prefix: &'a [u8],
    lines: [u8; 2],
    scan: &'a [u8],
    suffix: &'a [u8],
}

impl<'a> DelayedHeight<'a> {
    fn read(data: &'a [u8], header: &JpegHeader<'a>) -> Result<Self> {
        let bad = || invalid("missing or malformed JPEG line count");
        let offset = header.height_offset.ok_or_else(bad)?;
        let length = usize::from(u16::from_be_bytes(
            *header.sos.first_chunk().ok_or_else(bad)?,
        ));
        let mut rest = header.sos.get(length..).ok_or_else(bad)?;
        loop {
            let marker = rest.iter().position(|&b| b == 0xff).ok_or_else(bad)?;
            rest = &rest[marker + 1..];
            let end = data.len() - rest.len() - 1;
            while let Some(next) = rest.strip_prefix(&[0xff]) {
                rest = next;
            }
            match rest.split_first() {
                // Byte stuffing and restart markers remain in the scan.
                Some((0 | 0xd0..=0xd7, tail)) => rest = tail,
                Some((0xdc, [0, 4, hi, lo, suffix @ ..]))
                    if (*hi, *lo) != (0, 0) && suffix.starts_with(&[0xff]) =>
                {
                    return Ok(Self {
                        prefix: &data[..offset],
                        lines: [*hi, *lo],
                        scan: data.get(offset + 2..end).ok_or_else(bad)?,
                        suffix,
                    });
                }
                _ => return Err(bad()),
            }
        }
    }
}

const INVERT_INKS: [f32; 8] = [1., 0., 1., 0., 1., 0., 1., 0.];

// SOI and Adobe APP14 (version 100, zero flags, no color transform).
// Some readers infer YCbCr even with /ColorTransform 0 unless APP14 is present.
const RGB_HEADER: &[u8] = b"\xff\xd8\xff\xee\x00\x0eAdobe\x00\x64\0\0\0\0\0";

enum PlaneData<'a> {
    JpegStream {
        samples: &'a mut dyn Read,
        rgb: bool,
    },
    Jpeg {
        bytes: &'a [u8],
        rgb: bool,
    },
    Indexed {
        bits: u8,
        samples: &'a mut dyn Read,
        palette: &'a [u8],
        transparent: Option<u8>,
    },
    Png {
        samples: &'a mut dyn Read,
        bits: u8,
        palette: Option<&'a [u8]>,
    },
    Deflated(&'a [u8]),
    Samples(&'a mut dyn Read),
}

#[derive(Clone, Copy)]
enum Mask {
    Soft(Ref),
    Stencil(Ref),
}

/// Precision of both the color components and the optional alpha samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleDepth {
    /// One byte per component.
    Eight = 8,
    /// Two bytes per component, high byte first. Requires PDF 1.5 or later.
    Sixteen = 16,
}
use SampleDepth as Depth;

/// Tightly packed samples, ordered left to right and top to bottom.
/// All buffers can be released as soon as registration returns.
#[derive(Clone, Copy)]
pub struct PixelPlanes<'a> {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Channel order in the color buffer.
    pub format: PixelFormat,
    /// Sample format shared by both buffers.
    pub depth: SampleDepth,
    /// Interleaved color components, without premultiplication.
    pub colors: &'a [u8],
    /// One opacity sample per pixel. Use with Gray, Rgb or Cmyk only.
    /// For GrayAlpha and Rgba the opacity is already in the color buffer.
    pub alpha: Option<&'a [u8]>,
}

impl Depth {
    fn bytes(self) -> usize {
        self as usize / 8
    }
    fn check(self, version: (u8, u8)) -> Result<()> {
        if self == Self::Sixteen && version < (1, 5) {
            return Err(invalid("16-bit image samples require PDF 1.5"));
        }
        Ok(())
    }
}

struct ImagePlane {
    depth: Depth,
    width: u32,
    height: u32,
    interpolate: bool,
}

// DecodeParms must be aligned with the filter array. Only the inner
// DCT or Flate filter needs parameters.
fn decode_params(
    dict: &mut pdf_writer::Dict<'_>,
    ascii: bool,
    params: impl FnOnce(pdf_writer::Dict<'_>),
) {
    let entry = dict.insert(Name(b"DecodeParms"));
    if ascii {
        let mut a = entry.array();
        a.item(pdf_writer::Null);
        params(a.push().dict());
    } else {
        params(entry.dict());
    }
}

impl ImagePlane {
    fn mask<W: Write>(
        &self,
        writer: &mut crate::writer::Writer<W>,
        data: &[u8],
        stride: usize,
        pdfa1: bool,
    ) -> Result<Option<Mask>> {
        let pixels = data.chunks_exact(stride);
        let large = data.len() >= crate::writer::BATCH_BYTES;
        if stride == self.depth.bytes() {
            if data.iter().all(|&b| b == 255) {
                return Ok(None);
            }
            if pdfa1 && self.depth == Depth::Eight && data.iter().all(|&a| matches!(a, 0 | 255)) {
                return self.stencil(writer, data, 1).map(Some);
            }
            return self.soft_mask(writer, data, large);
        }
        if self.depth == Depth::Sixteen {
            let alpha = pixels.flat_map(|p| [p[stride - 2], p[stride - 1]]);
            if alpha.clone().all(|byte| byte == 255) {
                return Ok(None);
            }
            return self.soft_mask(writer, Samples(alpha), large);
        }
        let alpha = pixels.map(|p| p[stride - 1]);
        let mut remaining = alpha.clone();
        match remaining.find(|&a| a != 255) {
            None => return Ok(None),
            // PDF/A-1 can represent binary coverage exactly with a stencil.
            // Never quantize partial coverage to obtain a conformance claim.
            Some(0) if pdfa1 && remaining.all(|a| matches!(a, 0 | 255)) => {
                return self.stencil(writer, data, stride).map(Some);
            }
            _ => {}
        }
        self.soft_mask(writer, Samples(alpha), large)
    }

    fn soft_mask<W: Write>(
        &self,
        writer: &mut crate::writer::Writer<W>,
        mut samples: impl Read,
        large: bool,
    ) -> Result<Option<Mask>> {
        let gray = Space {
            channels: 1,
            profile: None,
        };
        let id = if large {
            self.write(writer, gray, None, PlaneData::Samples(&mut samples))?
        } else {
            let compressed = writer
                .compress_small_image_with(|out| std::io::copy(&mut samples, out).map(|_| ()))?;
            self.write(writer, gray, None, PlaneData::Deflated(&compressed))?
        };
        Ok(Some(Mask::Soft(id)))
    }

    /// Explicit masks have one bit per sample, MSB first, with each row
    /// padded separately. Zero paints through the stencil.
    fn stencil<W: Write>(
        &self,
        writer: &mut crate::writer::Writer<W>,
        data: &[u8],
        stride: usize,
    ) -> Result<Mask> {
        let packed = Samples(
            data.chunks_exact(self.width as usize * stride)
                .flat_map(|row| {
                    row.chunks(8 * stride).map(|block| {
                        block
                            .chunks_exact(stride)
                            .enumerate()
                            .fold(0u8, |byte, (i, pixel)| {
                                byte | (u8::from(pixel[stride - 1] == 0) << (7 - i))
                            })
                    })
                }),
        );
        self.write_stencil(writer, packed)
    }

    fn write_stencil<W: Write>(
        &self,
        writer: &mut crate::writer::Writer<W>,
        packed: impl Read,
    ) -> Result<Mask> {
        stencil::write(writer, self.width, self.height, packed).map(Mask::Stencil)
    }

    fn write<W: Write>(
        &self,
        writer: &mut crate::writer::Writer<W>,
        space: Space,
        mask: Option<Mask>,
        data: PlaneData<'_>,
    ) -> Result<Ref> {
        let ascii = writer.ascii;
        let rgb = matches!(
            data,
            PlaneData::Jpeg { rgb: true, .. } | PlaneData::JpegStream { rgb: true, .. }
        );
        let no_conversion = |mut d: pdf_writer::Dict<'_>| {
            d.pair(Name(b"ColorTransform"), 0);
        };
        let inverted = matches!(data, PlaneData::Jpeg { .. } | PlaneData::JpegStream { .. })
            && space.channels == 4;
        let filter = match data {
            PlaneData::Jpeg { .. } | PlaneData::JpegStream { .. } => Name(b"DCTDecode"),
            _ => Name(b"FlateDecode"),
        };
        // Preserve batching for small images and icon grids.
        let buffered = match data {
            PlaneData::Deflated(bytes) => Some(bytes),
            PlaneData::Jpeg { bytes, .. } if bytes.len() < crate::writer::BATCH_BYTES => {
                Some(bytes)
            }
            _ => None,
        };
        if let Some(bytes) = buffered {
            let encoded = writer.stream_data(bytes)?;
            let id = writer.reserve()?;
            writer.object(id, |chunk| {
                let mut image = chunk.image_xobject(id, encoded.bytes());
                image
                    .width(self.width as i32)
                    .height(self.height as i32)
                    .bits_per_component(self.depth as i32);
                space.write(image.color_space());
                encoded.filters(&mut image, Some(filter));
                if rgb {
                    decode_params(&mut image, encoded.ascii_encoded(), no_conversion);
                }
                if inverted {
                    image.decode(INVERT_INKS);
                }
                if self.interpolate {
                    image.interpolate(true);
                }
                match mask {
                    Some(Mask::Soft(id)) => {
                        image.s_mask(id);
                    }
                    Some(Mask::Stencil(id)) => {
                        image.stencil_mask(id);
                    }
                    None => {}
                }
            })?;
            return Ok(id);
        }
        let level = writer.image_compression;
        let (bits, predictor, palette, transparent) = match data {
            PlaneData::Png { bits, palette, .. } => {
                let channels = if palette.is_some() { 1 } else { space.channels };
                (i32::from(bits), Some(channels), palette, None)
            }
            PlaneData::Indexed {
                bits,
                palette,
                transparent,
                ..
            } => (i32::from(bits), None, Some(palette), transparent),
            _ => (self.depth as i32, None, None, None),
        };
        let (id, ()) = writer.stream(
            |dict| {
                dict.pair(Name(b"Type"), Name(b"XObject"))
                    .pair(Name(b"Subtype"), Name(b"Image"))
                    .pair(Name(b"Width"), self.width as i32)
                    .pair(Name(b"Height"), self.height as i32)
                    .pair(Name(b"BitsPerComponent"), bits);
                let color = dict.insert(Name(b"ColorSpace"));
                if let Some(entries) = palette {
                    let mut indexed = color.array();
                    indexed.item(Name(b"Indexed"));
                    space.write(indexed.push().start());
                    indexed
                        .item((entries.len() / 3 - 1) as i32)
                        .item(pdf_writer::Str(entries));
                } else {
                    space.write(color.start());
                }
                if self.interpolate {
                    dict.pair(Name(b"Interpolate"), true);
                }
                match mask {
                    Some(Mask::Soft(id)) => {
                        dict.pair(Name(b"SMask"), id);
                    }
                    Some(Mask::Stencil(id)) => {
                        dict.pair(Name(b"Mask"), id);
                    }
                    None => {}
                }
                if let Some(index) = transparent {
                    dict.insert(Name(b"Mask"))
                        .array()
                        .items([i32::from(index); 2]);
                }
                crate::stream_data::filters(dict, ascii, Some(filter));
                if inverted {
                    dict.insert(Name(b"Decode")).array().items(INVERT_INKS);
                }
                if rgb {
                    decode_params(dict, ascii, no_conversion);
                } else if let Some(channels) = predictor {
                    let params = |mut d: pdf_writer::Dict<'_>| {
                        d.pair(Name(b"Predictor"), 15)
                            .pair(Name(b"Columns"), self.width as i32)
                            .pair(Name(b"Colors"), channels as i32);
                        if bits != 8 {
                            d.pair(Name(b"BitsPerComponent"), bits);
                        }
                    };
                    decode_params(dict, ascii, params);
                }
            },
            |out| match data {
                PlaneData::JpegStream { samples, .. } => {
                    crate::stream_data::copy(samples, out, ascii, false)
                }
                PlaneData::Jpeg { bytes, .. } if !ascii => {
                    for block in bytes.chunks(crate::writer::BATCH_BYTES) {
                        out.write_all(block)?;
                    }
                    Ok(())
                }
                PlaneData::Jpeg { mut bytes, .. } => {
                    crate::stream_data::copy(&mut bytes, out, true, false)
                }
                PlaneData::Png { samples, .. } => {
                    crate::stream_data::copy(samples, out, ascii, false)
                }
                PlaneData::Indexed { samples, .. } | PlaneData::Samples(samples) => {
                    crate::stream_data::copy_with_level(samples, out, ascii, Some(level))
                }
                PlaneData::Deflated(_) => unreachable!(),
            },
        )?;
        Ok(id)
    }
}

impl<W: Write> Document<W> {
    /// Set the Flate compression level for newly encoded image samples,
    /// including palette indices, opacity masks and stencils. The default is 1.
    /// Level 0 stores the samples in a zlib stream without compressing them.
    /// Higher levels can trade encoding time for smaller files.
    ///
    /// Returns an error for levels outside `0..=9` or after the first image
    /// registration, even if the image cache has been cleared. This setting
    /// leaves directly embedded JPEG and PNG data and page content unchanged.
    ///
    /// ```
    /// let mut doc = yuba::Document::new(Vec::new())?;
    /// doc.set_image_compression_level(2)?;
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn set_image_compression_level(&mut self, level: u32) -> Result<()> {
        if level > 9 {
            return Err(invalid("image compression level must be between 0 and 9"));
        }
        if self.images.count != 0 {
            return Err(invalid("set image compression before registering images"));
        }
        self.writer.image_compression = flate2::Compression::new(level);
        Ok(())
    }

    /// Release the image deduplication index. Existing [ImageId]s still
    /// draw their original objects, but re-registering data creates a new one.
    pub fn clear_image_cache(&mut self) {
        self.images.content = Default::default();
        self.images.instances = Default::default();
        self.images.recent = [None, None];
    }

    /// Bound the total number of content and instance identities kept for deduplication.
    /// The default `None` shares images throughout the document. When full,
    /// the next distinct image starts a fresh batch. `Some(0)` skips content
    /// hashing and indexing. Existing handles remain usable in all modes.
    /// Lowering the limit below the current entry count releases the table.
    pub fn set_image_cache_limit(&mut self, limit: Option<usize>) {
        self.images.limit = limit;
        if let Some(n) = limit {
            if n < self.images.cached() {
                self.clear_image_cache();
            } else {
                self.images.content.shrink_to(n);
                self.images.instances.shrink_to(n);
            }
        }
    }

    fn image_space(
        &self,
        channels: usize,
        options: ImageOptions,
        hash: Option<&mut blake3::Hasher>,
    ) -> Result<Space> {
        let mut profile = self.colors.profile(channels);
        if let Some(id) = options.profile {
            if usize::from(id.channels()) != channels {
                return Err(invalid("ICC profile does not match image channels"));
            }
            let reference = self.icc_profile_ref(id)?;
            if profile != Some(reference) {
                if let Some(hash) = hash {
                    hash.update(b"ICC").update(&id.digest);
                }
                profile = Some(reference);
            }
        }
        Ok(Space { profile, channels })
    }

    /// Embed borrowed eight-bit pixels once. The input may be released immediately after this call.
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
    /// Embed interleaved eight-bit samples with explicit color and interpolation settings.
    pub fn register_pixels_with_options(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.register_pixel_planes(
            PixelPlanes {
                width,
                height,
                format,
                colors: data,
                alpha: None,
                depth: Depth::Eight,
            },
            options,
        )
    }

    /// Embed borrowed 16-bit samples in big-endian order (high byte first).
    /// Requires PDF 1.5 or later. Alpha is unassociated and also 16-bit.
    pub fn register_pixels16_be(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.register_pixel_planes(
            PixelPlanes {
                width,
                height,
                format,
                colors: data,
                alpha: None,
                depth: Depth::Sixteen,
            },
            options,
        )
    }

    fn record_image_mask(&mut self, mask: Option<Mask>) {
        if let Some(Mask::Soft(id)) = mask {
            self.transparency_checks
                .image_mask
                .get_or_insert(crate::validation::Site {
                    id,
                    source: self.source,
                });
        }
    }

    /// Register borrowed color and optional alpha planes without combining them.
    /// A separate plane adds straight alpha to grayscale, RGB or CMYK pixels.
    /// Interleaved and separate alpha are mutually exclusive.
    ///
    /// ```
    /// use yuba::{Document, PixelFormat, PixelPlanes, SampleDepth};
    /// # fn main() -> std::io::Result<()> {
    /// let mut doc = Document::new(Vec::new())?;
    /// let inks = [255, 0, 0, 0, 0, 255, 0, 0];
    /// let opacity = [255, 128];
    /// let id = doc.register_pixel_planes(PixelPlanes {
    ///     width: 2, height: 1,
    ///     format: PixelFormat::Cmyk,
    ///     depth: SampleDepth::Eight,
    ///     colors: &inks,
    ///     alpha: Some(&opacity),
    /// }, Default::default())?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn register_pixel_planes(
        &mut self,
        planes: PixelPlanes<'_>,
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.register_planes(planes, options, Reuse::Content)
    }

    fn register_planes(
        &mut self,
        planes: PixelPlanes<'_>,
        options: ImageOptions,
        reuse: Reuse,
    ) -> Result<ImageId> {
        let PixelPlanes {
            width,
            height,
            format,
            depth,
            colors: data,
            alpha: separate,
        } = planes;
        depth.check(self.version())?;
        let interpolate = options.interpolate && !self.archival;
        use PixelFormat::*;
        let PixelLayout {
            colors,
            alpha,
            stride,
        } = format.layout(width, height, depth, data.len())?;
        if let Some(opacity) = separate
            && (alpha || opacity.len() != data.len() / colors)
        {
            return Err(invalid("invalid separate alpha plane"));
        }
        let mut hash = self.images.content_hasher(reuse);
        let space = self.image_space(colors, options, hash.as_mut())?;
        let key = hash.as_mut().map(|hash| {
            let layout = match (format, separate) {
                (Gray, Some(_)) => GrayAlpha,
                (Rgb, Some(_)) => Rgba,
                (Cmyk, Some(_)) => {
                    hash.update(b"PLANES");
                    Cmyk
                }
                _ => format,
            };
            hash.update(&[layout as u8, interpolate as u8, depth as u8])
                .update(&width.to_le_bytes())
                .update(&height.to_le_bytes());
            // Hash the samples independently so full blocks stay aligned
            // regardless of dimensions, interpolation and ICC metadata.
            let samples = match (format, depth, separate) {
                (Gray, Depth::Eight, Some(a)) => Some(hash_planes::<1, 1, 2>(data, a)),
                (Gray, Depth::Sixteen, Some(a)) => Some(hash_planes::<2, 2, 4>(data, a)),
                (Rgb, Depth::Eight, Some(a)) => Some(hash_planes::<3, 1, 4>(data, a)),
                (Rgb, Depth::Sixteen, Some(a)) => Some(hash_planes::<6, 2, 8>(data, a)),
                (GrayAlpha | Rgba, _, _) => Some(blake3::hash(data)),
                _ => None,
            };
            if let Some(digest) = samples {
                hash.update(digest.as_bytes());
            } else {
                hash.update(data);
                if let Some(a) = separate {
                    hash.update(a);
                }
            }
            hash.finalize()
        });
        if let Some(image) = self.images.lookup(key) {
            return Ok(image);
        }
        let plane = ImagePlane {
            depth,
            width,
            height,
            interpolate,
        };
        let pdfa1 = !self.allows_transparency();
        let mask = if let Some(opacity) = separate {
            plane.mask(&mut self.writer, opacity, depth.bytes(), pdfa1)?
        } else if alpha {
            plane.mask(&mut self.writer, data, stride, pdfa1)?
        } else {
            None
        };
        self.record_image_mask(mask);
        if data.len() >= crate::writer::BATCH_BYTES {
            let emit = |samples: &mut dyn Read| {
                plane.write(&mut self.writer, space, mask, PlaneData::Samples(samples))
            };
            let id = match (format, depth) {
                (Rgba, Depth::Sixteen) => emit(&mut Samples(
                    data.as_chunks::<8>()
                        .0
                        .iter()
                        .flat_map(|p| p[..6].iter().copied()),
                ))?,
                (GrayAlpha, Depth::Sixteen) => emit(&mut Samples(
                    data.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1]]),
                ))?,
                (Rgba, Depth::Eight) => emit(&mut Samples(
                    data.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|[r, g, b, _]| [*r, *g, *b]),
                ))?,
                (GrayAlpha, Depth::Eight) => {
                    emit(&mut Samples(data.as_chunks::<2>().0.iter().map(|p| p[0])))?
                }
                _ => emit(&mut &data[..])?,
            };
            return Ok(self.images.record(key, id));
        }
        // Separate the planes in fixed blocks, without allocating a second raster.
        let pixels = self.writer.compress_small_image_with(|pixels| {
            if alpha {
                let mut rgb = [0; 4096 * 3];
                let color_bytes = colors * depth.bytes();
                for block in data.chunks(4096 / depth.bytes() * stride) {
                    let n = block.len() / stride;
                    for (dst, pixel) in rgb
                        .chunks_exact_mut(color_bytes)
                        .zip(block.chunks_exact(stride))
                    {
                        dst.copy_from_slice(&pixel[..color_bytes]);
                    }
                    pixels.write_all(&rgb[..n * color_bytes])?;
                }
            } else {
                pixels.write_all(data)?;
            }
            Ok(())
        })?;
        let id = plane.write(&mut self.writer, space, mask, PlaneData::Deflated(&pixels))?;
        Ok(self.images.record(key, id))
    }
}
impl<W: Write> Page<'_, W> {
    /// Register during drawing, sharing the document cache even across page flushes.
    /// See [Document::register_pixels_with_options].
    pub fn register_pixels_with_options(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.doc
            .register_pixels_with_options(width, height, format, data, options)
    }

    /// Register borrowed planes during drawing. See [Document::register_pixel_planes].
    pub fn register_pixel_planes(
        &mut self,
        planes: PixelPlanes<'_>,
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.doc.register_pixel_planes(planes, options)
    }

    /// Register 16-bit pixels during drawing. See [Document::register_pixels16_be].
    pub fn register_pixels16_be(
        &mut self,
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &[u8],
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.doc
            .register_pixels16_be(width, height, format, data, options)
    }

    /// Register an encoded image while drawing and obtain its pixel dimensions
    /// without a separate decoding pass. See [Document::register_sized_image].
    pub fn register_sized_image(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<(ImageId, u32, u32)> {
        self.doc.register_sized_image(data, limits, options)
    }

    /// Try direct JPEG registration while painting. See [Document::register_direct_jpeg].
    pub fn register_direct_jpeg(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        self.doc.register_direct_jpeg(data, limits, options)
    }

    /// Draw a registered image in a rectangle in the current PDF coordinate system.
    pub fn draw_image(&mut self, image: ImageId, bounds: PageBox) -> Result<()> {
        self.draw_image_oriented(image, bounds, crate::ImageOrientation::NoTransforms)
    }

    /// Draw an image with an Exif rotation or reflection using only the
    /// placement matrix. The bounds describe the final oriented rectangle.
    /// Reuse the same image ID for placements with different orientations.
    pub fn draw_image_oriented(
        &mut self,
        image: ImageId,
        bounds: PageBox,
        orientation: crate::ImageOrientation,
    ) -> Result<()> {
        if self.doc.images.owner != image.owner {
            return Err(invalid("unregistered image"));
        }
        let matrix = Self::image_matrix(bounds, orientation)?;
        self.paint_image(image.reference, matrix)
    }

    fn image_matrix(bounds: PageBox, orientation: crate::ImageOrientation) -> Result<[f32; 6]> {
        use crate::ImageOrientation::*;
        let w = bounds.x2 - bounds.x1;
        let h = bounds.y2 - bounds.y1;
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
            return Err(invalid("invalid image bounds"));
        }
        // The image occupies the unit square in PDF's bottom-up coordinates.
        let PageBox { x1, y1, x2, y2 } = bounds;
        let matrix = match orientation {
            NoTransforms => [w, 0., 0., h, x1, y1],
            FlipHorizontal => [-w, 0., 0., h, x2, y1],
            FlipVertical => [w, 0., 0., -h, x1, y2],
            Rotate180 => [-w, 0., 0., -h, x2, y2],
            Rotate90 => [0., -h, w, 0., x1, y2],
            Rotate270 => [0., h, -w, 0., x2, y1],
            Rotate90FlipH => [0., -h, -w, 0., x2, y2],
            Rotate270FlipH => [0., h, w, 0., x1, y1],
        };
        if !matrix.into_iter().all(crate::writer::encodable_coordinate) {
            return Err(invalid("invalid image transform"));
        }
        Ok(matrix)
    }

    fn paint_image(&mut self, id: Ref, matrix: [f32; 6]) -> Result<()> {
        let name = self.bind_image(id)?;
        self.drawing
            .content
            .save_state()
            .transform(matrix)
            .x_object(Name(name.as_bytes()))
            .restore_state();
        Ok(())
    }
}

impl<W: Write> Document<W> {
    /// Embed a JPEG, PNG, GIF or WebP. Animated images use the first frame.
    /// Sixteen-bit PNGs retain their precision and require PDF 1.5 or later.
    /// Embedded ICC profiles before the first frame override document
    /// defaults. An incompatible profile returns an error. To override the
    /// embedded interpretation use [Self::register_image_with_options].
    /// Width and height limits are strict. Decoder allocation limits are best effort.
    /// Direct JPEG embedding checks headers and the end marker, not the entropy data.
    pub fn register_image(&mut self, data: &[u8], limits: crate::ImageLimits) -> Result<ImageId> {
        self.register_image_with_options(data, limits, ImageOptions::default())
    }
    /// Register an encoded image with an explicit profile for the decoded
    /// channels. Supported JPEGs retain their compressed payloads. Static,
    /// non-interlaced PNGs without transparency retain their compression for
    /// RGB and grayscale at all supported depths, including packed grayscale.
    /// With interpolation off, static palette PNGs keep their packed indices.
    /// Adam7 images require a packed canvas and recompression. The decoded
    /// budget counts three bytes per indexed pixel or four with transparency.
    /// Adobe CMYK and YCCK JPEGs retain four channels with an embedded CMYK
    /// profile, even with RGB-only document defaults. A caller-supplied RGB
    /// profile selects RGB decoding. Decoding is not an ICC transform.
    /// Unmarked four-component JPEGs use the RGB decoder.
    /// Large static non-interlaced RGBA and grayscale-alpha PNGs are validated
    /// and hashed by row, then decoded again for each required PDF plane.
    /// The allocation limit still applies to the full decoded sample count.
    pub fn register_image_with_options(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<ImageId> {
        self.register_sized_image(data, limits, options)
            .map(|(id, _, _)| id)
    }
    /// Register JPEG bytes only when PDF can use their compressed samples.
    /// Returns the image ID and dimensions, or `None` without writing anything
    /// when decoding is needed. This lets callers reuse existing decoded pixels.
    /// Checks the header, dimension limits and end marker, not entropy data.
    /// A zero frame height requires a DNL marker after the first scan.
    /// Yuba moves the line count into the frame header during output.
    /// RGB JPEGs identified by component IDs alone receive an Adobe APP14
    /// marker in the PDF stream. Compressed samples are unchanged.
    /// A JPEG ICC profile takes precedence over document defaults unless
    /// overridden by [ImageOptions::profile]. The caller handles orientation.
    pub fn register_direct_jpeg(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        self.register_encoded(Encoded::by_content(data)?, limits, options, true)
    }

    fn direct_jpeg(
        &mut self,
        source: &mut Encoded<'_>,
        header: JpegHeader<'_>,
        delayed: Option<&DelayedHeight<'_>>,
        limits: &crate::ImageLimits,
        mut options: ImageOptions,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        use zune_jpeg::{
            JpegDecoder,
            zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
        };
        let data = source.data;
        let metadata = header.metadata;
        if !data.ends_with(&[0xff, 0xd9]) {
            return Err(invalid("missing JPEG end marker"));
        }
        if limits
            .max_alloc
            .is_some_and(|max| metadata.icc_bytes as u64 > max)
        {
            return Err(invalid("JPEG ICC profile exceeds image allocation budget"));
        }
        let mut icc = JpegIcc::read(data, &header);
        let (input, parts) = match &mut icc {
            Some(icc) => (icc.header.as_slice(), Some(&mut icc.parts)),
            None => (data, None),
        };
        let mut jpeg = JpegDecoder::new(ZCursor::new(input));
        jpeg.decode_headers()
            .map_err(|_| invalid("invalid JPEG header"))?;
        let info = jpeg.info().ok_or_else(|| invalid("missing JPEG header"))?;
        let height = match (info.height, delayed) {
            (0, Some(d)) => u16::from_be_bytes(d.lines),
            (0, None) | (_, Some(_)) => return Err(invalid("inconsistent JPEG frame height")),
            (h, None) => h,
        };
        let (w, h) = (u32::from(info.width), u32::from(height));
        limits
            .check_dimensions(w, h)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let direct = match (info.components, jpeg.input_colorspace()) {
            (1, Some(ColorSpace::Luma)) => true,
            // The decoder gives JFIF precedence over Adobe. PDF readers can
            // prioritize APP14 instead, so decline conflicting markers.
            (3, Some(ColorSpace::YCbCr)) => !metadata.has_app14 || metadata.adobe == Some(1),
            (3, Some(ColorSpace::RGB)) => !metadata.has_app14 || metadata.adobe == Some(0),
            (4, Some(color @ (ColorSpace::CMYK | ColorSpace::YCCK))) => {
                let keep_inks = match (source.assigned_profile, options.profile) {
                    (Some(icc), _) => crate::color::inspect(icc, self.version())?.0 == 4,
                    (_, Some(profile)) => profile.channels() == 4,
                    (None, None) => {
                        metadata.icc_bytes != 0
                            || self.colors.profile(4).is_some()
                            || self.colors.profile(3).is_none()
                    }
                };
                keep_inks
                    && matches!(
                        (color, metadata.adobe),
                        (ColorSpace::CMYK, Some(0)) | (ColorSpace::YCCK, Some(2))
                    )
            }
            _ => false,
        };
        if info.pixel_density == 8 && direct {
            let channels = info.components;
            let rgb = jpeg.input_colorspace() == Some(ColorSpace::RGB);
            let add_marker = rgb && !metadata.has_app14;
            let extra = if add_marker { RGB_HEADER.len() - 2 } else { 0 };
            if data.len() > i32::MAX as usize - extra {
                return Err(invalid("stream too long"));
            }
            if let Some(icc) = source.assigned_profile {
                options.profile = Some(self.register_profile(icc, Some(channels))?);
            } else if options.profile.is_none() && metadata.icc_bytes != 0 {
                options.profile = Some(if let Some(parts) = parts {
                    JpegIcc::order(parts)?;
                    self.register_profile_parts(parts, channels)?
                } else {
                    let bytes = jpeg
                        .icc_profile()
                        .filter(|bytes| bytes.len() == metadata.icc_bytes)
                        .ok_or_else(|| invalid("incomplete or inconsistent JPEG ICC profile"))?;
                    self.register_profile(&bytes, Some(channels))?
                });
            }
            drop(jpeg);
            let mut hash = self.images.content_hasher(source.reuse);
            let space = self.image_space(channels as usize, options, hash.as_mut())?;
            let key = hash.as_mut().map(|hash| {
                hash.update(b"JPEG")
                    .update(&[options.interpolate as u8])
                    .update(source.digest().as_bytes())
                    .finalize()
            });
            let image = if let Some(id) = self.images.lookup(key) {
                id
            } else {
                let plane = ImagePlane {
                    depth: Depth::Eight,
                    width: w,
                    height: h,
                    interpolate: options.interpolate,
                };
                let write = |input| plane.write(&mut self.writer, space, None, input);
                let id = if let Some(d) = delayed {
                    let soi = if add_marker { RGB_HEADER } else { &data[..2] };
                    let mut input = soi
                        .chain(&d.prefix[2..])
                        .chain(d.lines.as_slice())
                        .chain(d.scan)
                        .chain(d.suffix);
                    write(PlaneData::JpegStream {
                        samples: &mut input,
                        rgb,
                    })?
                } else if add_marker {
                    let mut input = RGB_HEADER.chain(&data[2..]);
                    write(PlaneData::JpegStream {
                        samples: &mut input,
                        rgb,
                    })?
                } else {
                    write(PlaneData::Jpeg { bytes: data, rgb })?
                };
                self.images.record(key, id)
            };
            return Ok(Some((image, w, h)));
        }
        Ok(None)
    }

    /// Register encoded data and return the image ID, width and height in pixels.
    /// This uses the same decoder and limits as [Document::register_image_with_options].
    pub fn register_sized_image(
        &mut self,
        data: &[u8],
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<(ImageId, u32, u32)> {
        self.embed_encoded(Encoded::by_content(data)?, limits, options)
    }

    fn embed_encoded(
        &mut self,
        source: Encoded<'_>,
        limits: crate::ImageLimits,
        options: ImageOptions,
    ) -> Result<(ImageId, u32, u32)> {
        self.register_encoded(source, limits, options, false)?
            .ok_or_else(|| invalid("unsupported image format"))
    }

    fn register_encoded(
        &mut self,
        mut source: Encoded<'_>,
        limits: crate::ImageLimits,
        mut options: ImageOptions,
        direct_only: bool,
    ) -> Result<Option<(ImageId, u32, u32)>> {
        use ::image::{ImageFormat, ImageReader};
        options.interpolate &= !self.archival;
        let data = source.data;
        let reuse = source.reuse;
        let jpeg = source.format == ImageFormat::Jpeg;
        if direct_only && !jpeg {
            return Err(invalid("unsupported image format"));
        }
        if reuse == Reuse::Content {
            for (slot, entry) in self.images.recent.iter().enumerate() {
                let Some(last) = entry else { continue };
                if last.len != data.len()
                    || last.limits != limits
                    || last.options != options
                    || source.digest() != last.digest
                {
                    continue;
                }
                // A decoded JPEG must still decline direct embedding.
                if direct_only && !last.direct_jpeg {
                    return Ok(None);
                }
                self.images.decode_cache_hits = self.images.decode_cache_hits.saturating_add(1);
                let result = last.result;
                if slot != 0 {
                    self.images.recent.swap(0, slot);
                }
                return Ok(Some(result));
            }
        }
        let mut delayed = None;
        let direct = if jpeg {
            let header = jpeg_header(data)?;
            if header.height_offset.is_some() {
                delayed = Some(DelayedHeight::read(data, &header)?);
            }
            self.direct_jpeg(&mut source, header, delayed.as_ref(), &limits, options)?
        } else {
            None
        };
        let result = if let Some(image) = direct {
            image
        } else if direct_only {
            return Ok(None);
        } else if let Some(d) = delayed {
            // The fallback decoder needs contiguous input with known dimensions.
            // Charge its normalized source to the same budget as decoded pixels.
            let mut budget = limits.clone();
            let size = d.prefix.len() + d.lines.len() + d.scan.len() + d.suffix.len();
            budget
                .reserve_usize(size)
                .map_err(|_| invalid("JPEG exceeds image allocation budget"))?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(size)
                .map_err(std::io::Error::other)?;
            bytes.extend_from_slice(d.prefix);
            bytes.extend_from_slice(&d.lines);
            bytes.extend_from_slice(d.scan);
            bytes.extend_from_slice(d.suffix);
            let reader =
                ImageReader::with_format(std::io::Cursor::new(bytes.as_slice()), ImageFormat::Jpeg);
            self.decode_image(&bytes, reader, budget, options, &source)?
        } else if source.format == ImageFormat::Gif
            && let Some(image) = self.stream_gif(&source, &limits, options)?
        {
            image
        } else if source.format == ImageFormat::Png
            && let Some(image) = self.direct_png(&source, &limits, options)?
        {
            image
        } else {
            let reader = ImageReader::with_format(std::io::Cursor::new(data), source.format);
            self.decode_image(data, reader, limits.clone(), options, &source)?
        };
        if reuse == Reuse::Content && self.images.enabled() {
            if self.images.cached() > 1 {
                self.images.recent[1] = self.images.recent[0].take();
            }
            self.images.recent[0] = Some(EncodedImage {
                digest: source.digest(),
                direct_jpeg: direct.is_some(),
                len: data.len(),
                options,
                limits,
                result,
            });
        }
        Ok(Some(result))
    }

    fn decode_image(
        &mut self,
        data: &[u8],
        mut reader: ::image::ImageReader<std::io::Cursor<&[u8]>>,
        limits: crate::ImageLimits,
        mut options: ImageOptions,
        source: &Encoded<'_>,
    ) -> Result<(ImageId, u32, u32)> {
        use ::image::{DynamicImage, ImageDecoder, ImageFormat};
        use std::borrow::Cow;
        let reuse = source.reuse;
        let error = |e| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
        let encoded = reader.format();
        reader.limits(limits.clone());
        let mut decoder = reader.into_decoder().map_err(error)?;
        let mut budget = limits;
        budget.reserve(decoder.total_bytes()).map_err(error)?;
        let icc = if let Some(icc) = source.assigned_profile {
            Some(Cow::Borrowed(icc))
        } else if options.profile.is_some() {
            None
        } else {
            match encoded {
                Some(ImageFormat::Gif) => {
                    if let Some((mut blocks, size)) = gif_profile_blocks(data)? {
                        if budget.max_alloc.is_some_and(|max| size as u64 > max) {
                            return Err(invalid("GIF ICC profile exceeds image allocation budget"));
                        }
                        let mut bytes = Vec::with_capacity(size);
                        while let Some((&n, rest)) = blocks.split_first() {
                            let (part, next) = rest.split_at(usize::from(n));
                            bytes.extend_from_slice(part);
                            blocks = next;
                        }
                        Some(Cow::Owned(bytes))
                    } else {
                        None
                    }
                }
                Some(ImageFormat::WebP) => webp_chunk(data, b"ICCP")?.map(Cow::Borrowed),
                Some(ImageFormat::Png) if png_source::declares_profile(data) => Some(Cow::Owned(
                    decoder
                        .icc_profile()
                        .map_err(error)?
                        .ok_or_else(|| invalid("invalid or oversized PNG ICC profile"))?,
                )),
                Some(ImageFormat::Jpeg) if jpeg_metadata(data)?.icc_bytes != 0 => Some(Cow::Owned(
                    decoder
                        .icc_profile()
                        .map_err(error)?
                        .ok_or_else(|| invalid("inconsistent JPEG ICC profile"))?,
                )),
                _ => None,
            }
        };
        if let Some(Cow::Owned(bytes)) = &icc {
            budget.reserve_usize(bytes.len()).map_err(error)?;
        }
        decoder.set_limits(budget).map_err(error)?;
        if encoded == Some(ImageFormat::WebP)
            && data.get(12..16) == Some(b"VP8X")
            && data.get(20).is_some_and(|flags| flags & 2 != 0)
        {
            return self.webp_frame(data, decoder.dimensions(), icc.as_deref(), options, reuse);
        }
        // DynamicImage stores 16-bit channels in native order. Normalize
        // in the decoder's buffer so alpha and color share one allocation.
        let mut image = DynamicImage::from_decoder(decoder).map_err(error)?;
        let wide = |samples: &mut [u16], format| {
            for sample in samples {
                *sample = sample.to_be();
            }
            (format, Depth::Sixteen)
        };
        let (format, depth) = match &mut image {
            DynamicImage::ImageLuma8(_) => (PixelFormat::Gray, Depth::Eight),
            DynamicImage::ImageLumaA8(_) => (PixelFormat::GrayAlpha, Depth::Eight),
            DynamicImage::ImageRgb8(_) => (PixelFormat::Rgb, Depth::Eight),
            DynamicImage::ImageRgba8(_) => (PixelFormat::Rgba, Depth::Eight),
            DynamicImage::ImageLuma16(buf) => wide(buf, PixelFormat::Gray),
            DynamicImage::ImageLumaA16(buf) => wide(buf, PixelFormat::GrayAlpha),
            DynamicImage::ImageRgb16(buf) => wide(buf, PixelFormat::Rgb),
            DynamicImage::ImageRgba16(buf) => wide(buf, PixelFormat::Rgba),
            _ => return Err(invalid("expected 8-bit or 16-bit image samples")),
        };
        if let Some(icc) = icc {
            depth.check(self.version())?;
            options.profile = Some(self.register_profile(&icc, Some(format.channels().0 as u8))?);
        }
        let id = self.register_planes(
            PixelPlanes {
                width: image.width(),
                height: image.height(),
                format,
                depth,
                colors: image.as_bytes(),
                alpha: None,
            },
            options,
            reuse,
        )?;
        Ok((id, image.width(), image.height()))
    }
}

// Borrow WebP metadata from the input. Do not allocate a second buffer
// based on a RIFF chunk length before checking that it fits the file.
fn webp_chunk<'a>(data: &'a [u8], name: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    let mut rest = webp_payload(data)?;
    let mut found = None;
    while !rest.is_empty() {
        let (tag, payload) = webp_part(&mut rest)?;
        if tag == name && found.replace(payload).is_some() {
            return Err(invalid("duplicate WebP metadata chunk"));
        }
    }
    Ok(found)
}

fn webp_payload(data: &[u8]) -> Result<&[u8]> {
    let bad = || invalid("invalid WebP chunk");
    let size = u32::from_le_bytes(
        *data
            .get(4..)
            .and_then(|b| b.first_chunk())
            .ok_or_else(bad)?,
    ) as usize;
    let riff = data[8..].get(..size).ok_or_else(bad)?;
    riff.get(4..).ok_or_else(bad)
}

fn webp_part<'a>(rest: &mut &'a [u8]) -> Result<(&'a [u8], &'a [u8])> {
    let bad = || invalid("invalid WebP chunk");
    let header = rest.first_chunk::<8>().ok_or_else(bad)?;
    let n = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    let payload = &rest[8..];
    *rest = payload
        .get(n.checked_add(n % 2).ok_or_else(bad)?..)
        .ok_or_else(bad)?;
    Ok((&header[..4], payload.get(..n).ok_or_else(bad)?))
}

/// Read Exif orientation from a JPEG, PNG or WebP without decoding pixels.
/// Returns `None` for absent or unreadable orientation, and an error for
/// unsupported formats or malformed chunk framing. This does not validate
/// the image data. Pass the result to [Page::draw_image_oriented] and swap
/// width and height for quarter turns.
pub fn image_orientation(data: &[u8]) -> Result<Option<crate::ImageOrientation>> {
    if data.starts_with(&[0xff, 0xd8]) {
        Ok(jpeg_metadata(data)?.orientation)
    } else if let Some(chunks) = data.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        png_source::orientation(chunks)
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Ok(webp_chunk(data, b"EXIF")?.and_then(exif_orientation))
    } else {
        Err(invalid("expected JPEG, PNG or WebP"))
    }
}
