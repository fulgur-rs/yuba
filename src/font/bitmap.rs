//! Color bitmap strikes. Emit image and CharProc at first use and keep only
//! the metrics and references needed to finish each single-byte font.
use super::*;
mod index;
use index::{location, sizes};
use read_fonts::{
    FontRead, FontRef, TableProvider,
    tables::{
        bitmap::{BitmapContent, BitmapDataFormat, BitmapMetrics},
        cbdt::Cbdt,
        eblc::Eblc,
    },
};

// CBLC and EBLC may describe rectangular pixels. Keep both resolutions
// until the caller chooses Type 3 units or the outline font's units.
pub(super) struct StrikeImage<'a> {
    x: i8,
    y: i16,
    width: u8,
    height: u8,
    ppem_x: u8,
    ppem_y: u8,
    format: BitmapDataFormat,
    data: &'a [u8],
}

fn embedded_sizes<'a>(face: &Face<'a>) -> Option<Eblc<'a>> {
    face.tables().ebdt?;
    sizes(face.raw_face().table(Tag::from_bytes(b"EBLC"))?)
}

pub(super) fn has_strikes(face: &Face<'_>) -> bool {
    // Keep batched text for CJK fonts with only monochrome hinting strikes.
    face.tables().cbdt.is_some()
        || embedded_sizes(face)
            .is_some_and(|table| table.bitmap_sizes().iter().any(|s| s.bit_depth() == 32))
}

pub(super) fn color_strike<'a>(face: &Face<'a>, glyph: GlyphId) -> Option<StrikeImage<'a>> {
    let raw = face.raw_face();
    if face.tables().cbdt.is_some()
        && let Some(index) = raw.table(Tag::from_bytes(b"CBLC")).and_then(sizes)
        && let Some(data) = raw.table(Tag::from_bytes(b"CBDT"))
        && let Some(image) = best_strike(index, data, glyph, true)
    {
        return Some(image);
    }
    best_strike(
        embedded_sizes(face)?,
        raw.table(Tag::from_bytes(b"EBDT"))?,
        glyph,
        false,
    )
}

fn best_strike<'a>(
    index: Eblc<'_>,
    bytes: &'a [u8],
    glyph: GlyphId,
    allow_bgra: bool,
) -> Option<StrikeImage<'a>> {
    let data = Cbdt::read(bytes.into()).ok()?;
    // Bound repeated scans of aliased subtable lists by the source size.
    // Each index subtable record occupies eight bytes.
    let mut records = index.offset_data().len() / 8;
    let mut best = None;
    let mut ppem = 0;
    for size in index.bitmap_sizes() {
        if size.bit_depth() != 32
            || size.ppem_x() <= ppem
            || size.ppem_y() == 0
            || !(size.start_glyph_index().to_u16()..=size.end_glyph_index().to_u16())
                .contains(&glyph.0)
        {
            continue;
        }
        let Some(remaining) = records.checked_sub(size.number_of_index_subtables() as usize) else {
            continue;
        };
        records = remaining;
        let Some(location) = location(size, &index, glyph) else {
            continue;
        };
        if location.is_empty()
            || !(matches!(location.format, 17..=19)
                || allow_bgra && matches!(location.format, 1 | 2 | 5..=7))
        {
            continue;
        }
        let Ok(image) = data.data(&location) else {
            continue;
        };
        let BitmapContent::Data(format, bytes) = image.content else {
            continue;
        };
        if !matches!(format, BitmapDataFormat::Png) && !allow_bgra {
            continue;
        }
        let (x, y, width, height) = match image.metrics {
            BitmapMetrics::Small(m) => (m.bearing_x.get(), m.bearing_y.get(), m.width, m.height),
            BitmapMetrics::Big(m) => (
                m.hori_bearing_x.get(),
                m.hori_bearing_y.get(),
                m.width,
                m.height,
            ),
        };
        ppem = size.ppem_x();
        best = Some(StrikeImage {
            x,
            y: i16::from(y) - i16::from(height),
            width,
            height,
            ppem_x: ppem,
            ppem_y: size.ppem_y(),
            format,
            data: bytes,
        });
    }
    best
}

pub(super) fn has_outlines(face: &Face<'_>) -> bool {
    face.tables().glyf.is_some() || face.tables().cff.is_some() || face.tables().cff2.is_some()
}

pub(super) struct Bank {
    // Type 3 glyph programs can paint even under Tr 3. The invisible
    // font shares codes and ToUnicode but has width-only programs.
    visible: Option<Ref>,
    invisible: Option<Ref>,
    bounds: [f32; 4],
    entries: Vec<Entry>,
}

struct Entry {
    width: f32,
    proc: Ref,
    // A width-only program must not prevent a later visible placement
    // from loading the image, even on a different page.
    loaded: bool,
    image: Option<Ref>,
    bounds: [f32; 4],
}

const CAPACITY: usize = 255;

pub(super) fn extent(banks: &[Bank], cid: u16) -> [f32; 4] {
    let i = usize::from(cid);
    banks[i / CAPACITY].entries[i % CAPACITY].bounds
}

pub(super) fn bank_ref(banks: &[Bank], cid: u16) -> Option<Ref> {
    banks
        .get(usize::from(cid) / CAPACITY)
        .and_then(|bank| bank.visible.or(bank.invisible))
}

// CBDT stores premultiplied sRGB. PDF soft masks require straight RGB.
// Round to nearest and reject impossible channels before converting to u8.
fn straight_rgba(bgra: &[u8]) -> Result<Vec<u8>> {
    let mut rgba = Vec::with_capacity(bgra.len());
    let (pixels, tail) = bgra.as_chunks::<4>();
    if !tail.is_empty() {
        return Err(invalid("incomplete BGRA pixel"));
    }
    for &[b, g, r, a] in pixels {
        if r.max(g).max(b) > a {
            return Err(invalid("invalid premultiplied bitmap glyph"));
        }
        let alpha = u16::from(a.max(1));
        let straight = |c: u8| ((u16::from(c) * 255 + alpha / 2) / alpha) as u8;
        rgba.extend([straight(r), straight(g), straight(b), a]);
    }
    Ok(rgba)
}

impl<W: Write> Document<W> {
    /// Configure decoder limits for subsequent bitmap glyphs (CBDT, EBDT and sbix).
    /// Cached glyphs are not decoded again. Image dimensions are strict,
    /// while decoder allocation limits are best effort.
    pub fn set_glyph_image_limits(&mut self, limits: crate::ImageLimits) {
        self.glyph_image_limits = limits;
    }

    pub(super) fn bitmap_strike_image(
        &mut self,
        raster: StrikeImage<'_>,
        units: f32,
    ) -> Result<(crate::ImageId, [f32; 4])> {
        if raster.width == 0 || raster.height == 0 {
            return Err(invalid("invalid bitmap glyph dimensions"));
        }
        let (w, h) = (u32::from(raster.width), u32::from(raster.height));
        let key = match raster.format {
            BitmapDataFormat::Png
                if raster.data.starts_with(b"\x89PNG\r\n\x1a\n")
                    && raster.data.get(16..20) == Some(&w.to_be_bytes())
                    && raster.data.get(20..24) == Some(&h.to_be_bytes()) =>
            {
                self.register_image(raster.data, self.glyph_image_limits.clone())?
            }
            BitmapDataFormat::ByteAligned | BitmapDataFormat::BitAligned => {
                let mut limits = self.glyph_image_limits.clone();
                limits
                    .check_dimensions(w, h)
                    .and_then(|_| limits.reserve_usize(raster.data.len()))
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                let rgba = straight_rgba(raster.data)?;
                self.register_pixels(w, h, crate::PixelFormat::Rgba, &rgba)?
            }
            _ => return Err(invalid("invalid or unsupported bitmap glyph")),
        };
        let sx = units / f32::from(raster.ppem_x);
        let sy = units / f32::from(raster.ppem_y);
        let x = f32::from(raster.x) * sx;
        let y = f32::from(raster.y) * sy;
        let w = f32::from(raster.width) * sx;
        let h = f32::from(raster.height) * sy;
        Ok((key, [x, y, w, h]))
    }

    pub(super) fn bitmap_glyph(
        &mut self,
        id: FontId,
        gid: u16,
        cid: u16,
        invisible: bool,
    ) -> Result<(Ref, u8)> {
        // Type 3 uses codes 1..=255 within each bank. The source glyph
        // ID, including zero, has no bearing on the assigned code.
        let index = usize::from(cid);
        let slot = index / CAPACITY;
        let code = (index % CAPACITY + 1) as u8;
        let font = &mut self.fonts[id.slot];
        let Encoding::Bitmap { banks, blanks, .. } = &mut font.encoding else {
            return Err(invalid("expected bitmap font"));
        };
        if slot == banks.len() {
            banks.push(Bank {
                visible: None,
                invisible: None,
                bounds: [0.; 4],
                entries: Vec::new(),
            });
        }
        let bank = &mut banks[slot];
        let root = if invisible {
            &mut bank.invisible
        } else {
            &mut bank.visible
        };
        let root = match *root {
            Some(r) => r,
            None => *root.insert(self.writer.reserve()?),
        };
        let pos = usize::from(code) - 1;
        if let Some(entry) = bank.entries.get(pos)
            && (invisible || entry.loaded)
        {
            return Ok((root, code));
        }
        let data = font.data.clone();
        let face = Face::parse(data.as_ref().as_ref(), font.index)
            .map_err(|_| invalid("invalid bitmap face"))?;
        let glyph = GlyphId(gid);
        let width = f32::from(face.glyph_hor_advance(glyph).unwrap_or_default()) * 1000.
            / f32::from(face.units_per_em());
        if invisible {
            bank.entries.push(Entry {
                width,
                proc: blank(blanks, width, &mut self.writer)?,
                loaded: false,
                image: None,
                bounds: [0.; 4],
            });
            return Ok((root, code));
        }
        let mut content = pdf_writer::Content::new();
        content.start_color_glyph(width);
        let mut bounds = [0.; 4];
        let mut placement = None;
        if face.tables().sbix.is_some() {
            let raw = FontRef::from_index(data.as_ref().as_ref(), font.index)
                .map_err(|_| invalid("invalid bitmap face"))?;
            let table = raw.sbix().map_err(|_| invalid("invalid sbix table"))?;
            placement = self.sbix_image(id, &table, gid, 1000.)?;
        }
        if placement.is_none()
            && let Some(raster) = color_strike(&face, glyph)
        {
            placement = Some(self.bitmap_strike_image(raster, 1000.)?);
        }
        let image = if let Some((key, [x, y, w, h])) = placement {
            bounds = [x, y, x + w, y + h];
            content
                .transform([w, 0., 0., h, x, y])
                .x_object(Name(format!("G{code}").as_bytes()));
            Some(key.reference)
        } else if gid == 0 || face.glyph_index(' ') == Some(glyph) || width == 0. {
            None
        } else {
            return Err(invalid("missing bitmap strike"));
        };
        let bytes = self.writer.finish_content(content)?;
        let proc = self.reserve()?;
        self.object(proc, |chunk| {
            chunk.stream(proc, &bytes);
        })?;
        let Encoding::Bitmap { banks, .. } = &mut self.fonts[id.slot].encoding else {
            return Err(invalid("expected bitmap font"));
        };
        let bank = &mut banks[slot];
        bank.bounds[0] = bank.bounds[0].min(bounds[0]);
        bank.bounds[1] = bank.bounds[1].min(bounds[1]);
        bank.bounds[2] = bank.bounds[2].max(bounds[2]);
        bank.bounds[3] = bank.bounds[3].max(bounds[3]);
        let entry = Entry {
            width,
            proc,
            loaded: true,
            image,
            bounds,
        };
        if pos == bank.entries.len() {
            bank.entries.push(entry);
        } else {
            // First visible use after a previous invisible placement.
            bank.entries[pos] = entry;
        }
        Ok((root, code))
    }
}

// Every assigned Type 3 code has a usable program as soon as it is
// referenced. Share width-only programs across all banks of this font.
fn blank(blanks: &mut BTreeMap<u32, Ref>, width: f32, w: &mut Writer<impl Write>) -> Result<Ref> {
    if let Some(id) = blanks.get(&width.to_bits()) {
        return Ok(*id);
    }
    let mut program = pdf_writer::Content::new();
    program.start_color_glyph(width);
    let bytes = w.finish_content(program)?;
    let id = w.reserve()?;
    w.object(id, |c| {
        c.stream(id, &bytes);
    })?;
    blanks.insert(width.to_bits(), id);
    Ok(id)
}

pub(super) fn embed(
    banks: Vec<Bank>,
    mut blanks: BTreeMap<u32, Ref>,
    text: Mappings,
    w: &mut Writer<impl Write>,
) -> Result<()> {
    for (
        slot,
        Bank {
            visible,
            invisible,
            bounds,
            entries,
        },
    ) in banks.into_iter().enumerate()
    {
        let unicode = w.reserve()?;
        let mut cmap = UnicodeCmap::<u8>::new(
            Name(b"Yuba-Bitmap"),
            SystemInfo {
                registry: Str(b"Adobe"),
                ordering: Str(b"UCS"),
                supplement: 0,
            },
        );
        let mut names = Vec::with_capacity(entries.len());
        for i in 1..=entries.len() {
            names.push(format!("G{i}"));
            if let Some(value) = text
                .get((slot * CAPACITY + i - 1) as u16)
                .map(|t| t.value())
                && !value.is_empty()
            {
                cmap.pair_with_multiple(i as u8, value.chars());
            }
        }
        w.object(unicode, |c| {
            c.stream(unicode, &cmap.finish());
        })?;
        if invisible.is_some() {
            for entry in &entries {
                blank(&mut blanks, entry.width, w)?;
            }
        }
        for root in [visible, invisible].into_iter().flatten() {
            let hidden = Some(root) == invisible;
            w.object(root, |c| {
                let mut f = c.type3_font(root);
                let [x, y, r, t] = bounds;
                f.bbox(Rect::new(x, y, r, t))
                    .matrix([0.001, 0., 0., 0.001, 0., 0.])
                    .first_char(1)
                    .last_char(entries.len() as u8)
                    .widths(entries.iter().map(|e| e.width))
                    .to_unicode(unicode);
                f.encoding_custom()
                    .differences()
                    .consecutive(1, names.iter().map(|n| Name(n.as_bytes())));
                {
                    let mut procs = f.char_procs();
                    for (name, e) in names.iter().zip(&entries) {
                        let proc = if hidden {
                            blanks[&e.width.to_bits()]
                        } else {
                            e.proc
                        };
                        procs.pair(Name(name.as_bytes()), proc);
                    }
                }
                let mut resources = f.resources();
                if hidden {
                    return;
                }
                let mut images = resources.x_objects();
                for (name, e) in names.iter().zip(&entries) {
                    if let Some(image) = e.image {
                        images.pair(Name(name.as_bytes()), image);
                    }
                }
            })?;
        }
    }
    Ok(())
}

impl<W: Write> Page<'_, W> {
    pub(super) fn bitmap_copy<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
    ) -> Result<()> {
        let count = self.doc.fonts[id.slot].count;
        let scale = size / 1000.;
        for glyph in glyphs {
            self.before_glyph(&glyph, count)?;
            let cid = self.doc.fonts[id.slot].encoding.remap(glyph.id);
            let (_, code) = self
                .doc
                .bitmap_glyph(id, glyph.id, cid, false)
                .inspect_err(|_| self.doc.writer.invalidate())?;
            let Encoding::Bitmap { banks, .. } = &self.doc.fonts[id.slot].encoding else {
                return Err(invalid("expected bitmap font"));
            };
            let bank = &banks[usize::from(cid) / CAPACITY];
            let entry = &bank.entries[usize::from(code) - 1];
            let Some(image) = entry.image else { continue };
            let [x, y, r, t] = entry.bounds;
            let matrix = [
                (r - x) * scale,
                0.,
                0.,
                (t - y) * scale,
                glyph.x + x * scale,
                glyph.y + y * scale,
            ];
            if !matrix.iter().all(|v| v.is_finite()) {
                self.doc.writer.invalidate();
                return Err(invalid("invalid bitmap position"));
            }
            let name = self.bind_image(image)?;
            self.drawing
                .content
                .save_state()
                .transform(matrix)
                .x_object(Name(name.as_bytes()))
                .restore_state();
        }
        Ok(())
    }
}

// Visible aliases share the image and CharProc. Its resource name must match the one
// referenced by the original CharProc, even in this single-code font.
pub(super) fn alias(
    banks: &[Bank],
    cid: u16,
    w: &mut Writer<impl Write>,
    id: Ref,
    unicode: Ref,
    hidden: bool,
) -> Result<u8> {
    let index = usize::from(cid);
    let code = (index % CAPACITY + 1) as u8;
    let entry = &banks[index / CAPACITY].entries[index % CAPACITY];
    let (proc, image) = if hidden {
        let mut program = pdf_writer::Content::new();
        program.start_color_glyph(entry.width);
        let bytes = w.finish_content(program)?;
        let proc = w.reserve()?;
        w.object(proc, |c| {
            c.stream(proc, &bytes);
        })?;
        (proc, None)
    } else {
        (entry.proc, entry.image)
    };
    let key = format!("G{code}");
    let name = Name(key.as_bytes());
    w.object(id, |c| {
        let mut f = c.type3_font(id);
        let [x, y, r, t] = entry.bounds;
        f.bbox(Rect::new(x, y, r, t))
            .matrix([0.001, 0., 0., 0.001, 0., 0.])
            .first_char(code)
            .last_char(code)
            .widths([entry.width])
            .to_unicode(unicode);
        f.encoding_custom().differences().consecutive(code, [name]);
        f.char_procs().pair(name, proc);
        let mut resources = f.resources();
        if let Some(image) = image {
            resources.x_objects().pair(name, image);
        }
    })?;
    Ok(code)
}
