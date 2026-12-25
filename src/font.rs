//! The CID for a glyph is frozen at first use, before subsetting the font.
mod bitmap;
mod cache;
pub use cache::FontSubsetCache;
mod cluster;
use cluster::{Cluster, Mapping, Mappings};
mod color;
mod outline;
mod pdf14;
mod sbix;
#[cfg(feature = "svg")]
mod svg;
use crate::{
    Document, Page,
    writer::{I32_BOUNDARY, Writer, encodable_coordinate, invalid},
};
use pdf_writer::{
    Name, Rect, Ref, Str,
    types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap},
};
use std::{
    collections::BTreeMap,
    io::{Result, Write},
    sync::Arc,
};
use subsetter::GlyphRemapper;
mod face;
pub(crate) use face::Face;
use read_fonts::TableProvider;

pub(crate) const SEGMENT_GLYPHS: usize = 1024;

// Keep color preflight, glyph outlines and paint coordinates on the same
// normalized location, including avar remapping.
fn face_instance<'a>(bytes: &'a [u8], index: u32, axes: &[([u8; 4], f32)]) -> Result<Face<'a>> {
    let mut face = Face::parse(bytes, index).map_err(|_| invalid("invalid font face"))?;
    use skrifa::MetadataProvider;
    if axes.iter().any(|(_, v)| !v.is_finite()) {
        return Err(invalid("invalid variation coordinate"));
    }
    // A COLR variation store needs one coordinate per axis even when
    // the caller selects the default instance.
    face.location = face
        .font
        .axes()
        .location(axes.iter().map(|(tag, v)| (skrifa::Tag::new(tag), *v)));
    Ok(face)
}

/// Stroke paint for glyph outlines.
#[derive(Clone, Copy, Debug)]
pub enum GlyphStroke<'a> {
    /// Use the line's solid color. Passing a borrowed stroke selects this variant.
    Solid(&'a crate::paint::Stroke),
    /// Use the line geometry with a tiling or shading pattern instead of a solid color.
    Pattern(&'a crate::paint::Stroke, &'a crate::Pattern),
}
impl<'a> From<&'a crate::paint::Stroke> for GlyphStroke<'a> {
    fn from(style: &'a crate::paint::Stroke) -> Self {
        Self::Solid(style)
    }
}
impl GlyphStroke<'_> {
    fn prepare(self, page: &mut Page<'_, impl Write>) -> Result<()> {
        match self {
            Self::Solid(line) => line.validate(),
            Self::Pattern(line, pattern) => {
                line.validate()?;
                page.use_pattern(pattern)
            }
        }
    }
    fn apply(self, content: &mut pdf_writer::Content) {
        match self {
            Self::Solid(line) => line.apply(content),
            Self::Pattern(line, pattern) => {
                pattern.apply_stroke(content);
                line.apply_style(content);
            }
        }
    }
}

/// PDF writing mode for positioned outline glyphs. Positions are always
/// absolute outline origins, independent of the mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WritingMode {
    /// Horizontal text, including text rotated by a placement transform.
    #[default]
    Horizontal,
    /// Upright vertical text. Bitmap-only Type 3 fonts retain their own encoding.
    Vertical,
}

/// Paint for selectable, positioned text. Bitmap-only fonts support [Self::Fill] and [Self::Invisible].
#[derive(Clone, Copy, Debug, Default)]
pub enum GlyphPaint<'a> {
    /// Use the current nonstroking color.
    #[default]
    Fill,
    /// Stroke the outline with the supplied style.
    Stroke(&'a crate::paint::Stroke),
    /// Fill with the current nonstroking color, then stroke.
    FillStroke(&'a crate::paint::Stroke),
    /// Supply selectable text without painting the glyphs.
    Invisible,
}

/// Shared, immutable OpenType bytes. Cloning the handle does not copy a collection.
pub type FontData = Arc<dyn AsRef<[u8]> + Send + Sync>;
/// A handle local to the document that registered it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FontId {
    pub(crate) slot: usize,
    serial: u64,
}
impl FontId {
    fn new(slot: usize) -> Result<Self> {
        Ok(Self {
            slot,
            serial: crate::handle_serial()?,
        })
    }
}

/// A shaped glyph positioned at an absolute baseline in PDF points.
#[derive(Clone, Copy)]
pub struct Glyph<'a> {
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub text: &'a str,
}
enum Encoding {
    Outline(GlyphRemapper),
    Bitmap {
        codes: std::collections::HashMap<u16, u16>,
        banks: Vec<bitmap::Bank>,
        blanks: BTreeMap<u32, Ref>,
    },
}

impl Encoding {
    #[inline]
    fn remap(&mut self, gid: u16) -> u16 {
        match self {
            // Most glyphs already have a code. Only enter the insertion
            // path on the first use of a glyph in this subset.
            Self::Outline(map) => map.get(gid).unwrap_or_else(|| map.remap(gid)),
            Self::Bitmap { codes, .. } => {
                // Validated glyph IDs are strictly below the u16 glyph
                // count. Use a dense zero-based index even for .notdef.
                let next = codes.len() as u16;
                *codes.entry(gid).or_insert(next)
            }
        }
    }
}

// Match subsetter's choice of raw hmtx or rounded instance advances.
// CID order stays stable even when more glyphs are added on later pages.
struct Advances {
    source: WidthSource,
    scale: f32,
}

enum WidthSource {
    Raw { offset: usize, last: u16 },
    Instance(Box<InstanceWidths>),
}

struct InstanceWidths {
    index: u32,
    location: skrifa::instance::Location,
    widths: Vec<Option<u16>>,
}

impl Advances {
    fn new(face: &Face<'_>, index: u32, axes: &[([u8; 4], f32)]) -> Option<Self> {
        use skrifa::{MetadataProvider, instance::LocationRef};
        let scale = 1000. / f32::from(face.units_per_em());
        let cff2 = face.table(b"CFF2").is_some();
        if cff2 || (face.table(b"fvar").is_some() && !axes.is_empty()) {
            let font = &face.font;
            let location = font
                .axes()
                .location(axes.iter().map(|(tag, v)| (skrifa::Tag::new(tag), *v)));
            if cff2 || !LocationRef::from(&location).is_default() {
                return Some(Self {
                    source: WidthSource::Instance(Box::new(InstanceWidths {
                        index,
                        location,
                        widths: Vec::new(),
                    })),
                    scale,
                });
            }
        }
        let last = u16::try_from(face.font.hmtx().ok()?.h_metrics().len())
            .ok()?
            .checked_sub(1)?;
        let record = face
            .font
            .table_directory()
            .table_records()
            .iter()
            .find(|r| r.tag.get() == skrifa::Tag::new(b"hmtx"))?;
        Some(Self {
            source: WidthSource::Raw {
                offset: usize::try_from(record.offset.get()).ok()?,
                last,
            },
            scale,
        })
    }

    #[inline]
    fn width(&mut self, data: &[u8], gid: u16, cid: u16) -> Option<f32> {
        use skrifa::{MetadataProvider, instance::Size};
        let width = match &mut self.source {
            WidthSource::Raw { offset, last } => {
                // hmtx repeats its final advance for all trailing bearings.
                let at = offset.checked_add(4 * usize::from(gid.min(*last)))?;
                let [a, b, ..] = *data.get(at..)? else {
                    return None;
                };
                u16::from_be_bytes([a, b])
            }
            WidthSource::Instance(instance) => {
                let slot = usize::from(cid);
                if slot >= instance.widths.len() {
                    instance.widths.resize(slot + 1, None);
                }
                if let Some(width) = instance.widths[slot] {
                    width
                } else {
                    let font = skrifa::FontRef::from_index(data, instance.index).ok()?;
                    let metrics = font.glyph_metrics(Size::unscaled(), &instance.location);
                    let width = metrics
                        .advance_width(skrifa::GlyphId::new(u32::from(gid)))?
                        .round() as u16;
                    instance.widths[slot] = Some(width);
                    width
                }
            }
        };
        Some(f32::from(width) * self.scale)
    }
}

const TOLERANCE: f64 = 0.005;

// A relative move or doubled spacing can exceed the PDF 1.4 real limit
// even when both absolute positions fit. pdf-writer emits whole numbers
// as integer operands, which have a separate range.
fn fits_text_operand(value: f32, legacy: bool) -> bool {
    value.abs() < I32_BOUNDARY
        && (!legacy || value.abs() <= crate::writer::MAX_REAL_14 || value.fract() == 0.)
}

// Keep Identity-H and the caller's baseline origins. TD establishes leading,
// then the quote operator combines the next vertical step and glyph show.
// The enclosing graphics state scopes leading to this text run.
#[derive(Default)]
struct Column {
    legacy: bool,
    pen: Option<(f32, f64)>,
    step: f32,
}

impl Column {
    fn aligned(x: f32, next: f32) -> bool {
        (f64::from(x) - f64::from(next)).abs() <= TOLERANCE
    }

    fn push(&mut self, content: &mut pdf_writer::Content, g: Glyph<'_>, code: [u8; 2]) {
        let y = f64::from(g.y);
        if let Some((x, last)) = self.pen
            && Self::aligned(x, g.x)
        {
            let next = last + f64::from(self.step);
            if self.step != 0. && (next - y).abs() <= TOLERANCE {
                content.next_line_show(Str(&code));
                self.pen = Some((x, next));
                return;
            }
            let step = (y - last) as f32;
            let actual = last + f64::from(step);
            if (actual - y).abs() <= TOLERANCE && fits_text_operand(step, self.legacy) {
                content.next_line_and_set_leading(0., step).show(Str(&code));
                self.step = step;
                self.pen = Some((x, actual));
                return;
            }
        }
        content
            .set_text_matrix([1., 0., 0., 1., g.x, g.y])
            .show(Str(&code));
        self.pen = Some((g.x, y));
    }
}

// A bounded string of two-byte CIDs. Never spans a marked-content boundary,
// a font change, or a content stream.
struct GlyphString {
    legacy: bool,
    vertical: bool,
    codes: [u8; 256],
    len: usize,
    adjustments: Vec<(usize, f32)>,
    unit: f64,
    line_origin: f64,
    vertical_travel: f64,
    fractional: u8,
    next_position: f64,
    cross_axis: f32,
}

impl GlyphString {
    fn new(size: f32, vertical: bool, legacy: bool) -> Self {
        Self {
            legacy,
            vertical,
            unit: f64::from(size) / 1000.,
            line_origin: 0.,
            vertical_travel: 0.,
            fractional: 0,
            adjustments: Vec::new(),
            codes: [0; 256],
            len: 0,
            next_position: 0.,
            cross_axis: 0.,
        }
    }
    fn flush(&mut self, content: &mut pdf_writer::Content) {
        if self.len == 0 {
            return;
        }
        // PDFium sorts text objects starting at the same height from left
        // to right. Show the first vertical CID separately so the next
        // object starts lower and the column keeps its place in source
        // order. Both operators use the same text matrix and natural pen.
        let mut start = 0;
        if self.vertical && self.len > 2 {
            content.show(Str(&self.codes[..2]));
            start = 2;
        }
        if self.adjustments.is_empty() {
            content.show(Str(&self.codes[start..self.len]));
        } else {
            let mut op = content.show_positioned();
            let mut items = op.items();
            for (end, amount) in self.adjustments.drain(..) {
                if start < end {
                    items.show(Str(&self.codes[start..end]));
                }
                items.adjust(amount);
                start = end;
            }
            items.show(Str(&self.codes[start..self.len]));
        }
        self.len = 0;
        self.fractional = 0;
    }

    fn adjust(&mut self, content: &mut pdf_writer::Content, position: f64) {
        let amount = ((self.next_position - position) / self.unit) as f32;
        let adjusted = self.next_position - f64::from(amount) * self.unit;
        if amount.abs() <= 32767. && (adjusted - position).abs() <= TOLERANCE {
            self.adjustments.push((self.len, amount));
            self.next_position = adjusted;
        } else {
            self.flush(content);
        }
    }

    fn push_vertical(
        &mut self,
        content: &mut pdf_writer::Content,
        x: f32,
        y: f32,
        code: [u8; 2],
        advance: Option<f64>,
    ) {
        let mut relative = false;
        if self.len != 0 {
            if self.cross_axis != x {
                // Td is relative to the start of the line, independent of
                // any glyph advances or TJ adjustments since the last move.
                let dx = x - self.cross_axis;
                let dy = y - self.line_origin as f32;
                self.flush(content);
                // The shortest PDF decimals round-trip through f32, but
                // double-precision readers may accumulate their differences.
                // Bound the total travel before resetting the line matrix.
                let travel = self.vertical_travel + f64::from(dx.abs().max(dy.abs()));
                if travel * f64::from(f32::EPSILON) <= TOLERANCE
                    && dx.abs() <= 32767.
                    && dy.abs() <= 32767.
                    && f64::from(self.cross_axis) + f64::from(dx) == f64::from(x)
                    && self.line_origin + f64::from(dy) == f64::from(y)
                {
                    content.next_line(dx, dy);
                    self.vertical_travel = travel;
                    relative = true;
                }
            } else if (self.next_position - f64::from(y)).abs() > TOLERANCE {
                self.adjust(content, f64::from(y));
            }
        }
        if self.len == 0 {
            if !relative {
                content.set_text_matrix([1., 0., 0., 1., x, y]);
                self.vertical_travel = f64::from(x.abs().max(y.abs()));
            }
            self.line_origin = f64::from(y);
            self.next_position = self.line_origin;
            self.cross_axis = x;
        }
        self.append(content, code, advance);
    }

    fn push(
        &mut self,
        content: &mut pdf_writer::Content,
        g: Glyph<'_>,
        code: [u8; 2],
        advance: Option<f64>,
    ) {
        let x = f64::from(g.x);
        let mut relative_x = None;
        if self.len != 0 && self.cross_axis != g.y {
            // Identity-H cannot move vertically with TJ. Td moves the line
            // matrix, ignoring the preceding glyph's horizontal advance.
            let dy = g.y - self.cross_axis;
            let vertical = self.len == 2
                && fits_text_operand(dy, self.legacy)
                && self.line_origin == x
                && f64::from(self.cross_axis) + f64::from(dy) == f64::from(g.y);
            self.flush(content);
            if vertical {
                content.next_line(0., dy);
                relative_x = Some(x);
            }
        } else if self.len != 0 && (self.next_position - x).abs() > TOLERANCE {
            self.adjust(content, x);
        } else if self.fractional >= 12 {
            // Some interpreters round each fractional advance internally.
            // Periodically restore the pen from the line matrix, independent
            // of that drift, without repeating the baseline or scale.
            let dx = (x - self.line_origin) as f32;
            let actual = self.line_origin + f64::from(dx);
            self.flush(content);
            if (actual - x).abs() <= TOLERANCE && fits_text_operand(dx, self.legacy) {
                content.next_line(dx, 0.);
                relative_x = Some(actual);
            }
        }
        if self.len == 0 {
            if relative_x.is_none() {
                content.set_text_matrix([1., 0., 0., 1., g.x, g.y]);
            }
            self.line_origin = relative_x.unwrap_or(x);
            self.next_position = self.line_origin;
            self.cross_axis = g.y;
        }
        self.append(content, code, advance);
    }

    fn append(&mut self, content: &mut pdf_writer::Content, code: [u8; 2], advance: Option<f64>) {
        self.codes[self.len..self.len + 2].copy_from_slice(&code);
        self.len += 2;
        if let Some(dx) = advance
            && self.len < self.codes.len()
        {
            // Accumulate from the actual PDF position, including rounded TJ.
            self.next_position += dx;
            self.fractional += u8::from(f64::from(dx as f32) != dx);
        } else {
            self.flush(content);
        }
    }
}

struct VerticalFont {
    reference: Ref,
    key: Box<str>,
}

pub(crate) struct Font {
    subset_cache: Option<FontSubsetCache>,
    #[cfg(feature = "text")]
    parsed: std::sync::OnceLock<Option<harfrust::Font>>,
    pub(crate) id: FontId,
    data: FontData,
    index: u32,
    axes: Vec<([u8; 4], f32)>,
    count: u16,
    units_per_em: u16,
    pub key: String,
    reference: Option<Ref>,
    vertical: Option<VerticalFont>,
    aliases: Option<Box<pdf14::Aliases>>,
    encoding: Encoding,
    advances: Option<Advances>,
    color: Option<Box<color::Glyphs>>,
    pub(crate) notdef: Option<crate::validation::Site>,
    pub(crate) text: Mappings,
}
// The font arena owns the buffers and coordinates. Index only slots so
// neither rehashing nor collisions require duplicating those resources.
pub(crate) struct Index {
    slots: hashbrown::HashTable<usize>,
    state: std::hash::RandomState,
}
impl Index {
    const LINEAR_LIMIT: usize = 128;
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.slots.allocation_size()
    }

    fn hash(
        state: &std::hash::RandomState,
        data: &FontData,
        index: u32,
        axes: &[([u8; 4], f32)],
        palette: u16,
    ) -> u64 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut h = state.build_hasher();
        (Arc::as_ptr(data).cast::<()>(), index, palette).hash(&mut h);
        for (tag, value) in axes {
            // Font matching considers both signed zeros equal.
            (tag, if *value == 0. { 0 } else { value.to_bits() }).hash(&mut h);
        }
        h.finish()
    }

    fn font_hash(state: &std::hash::RandomState, f: &Font) -> u64 {
        Self::hash(
            state,
            &f.data,
            f.index,
            &f.axes,
            f.color.as_ref().map_or(0, |c| c.palette),
        )
    }

    fn insert(&mut self, fonts: &[Font], slot: usize) {
        let hash = |i: &usize| Self::font_hash(&self.state, &fonts[*i]);
        self.slots.insert_unique(hash(&slot), slot, hash);
    }
}

impl<W: Write> Document<W> {
    pub fn register_font(
        &mut self,
        data: FontData,
        index: u32,
        axes: &[([u8; 4], f32)],
    ) -> Result<FontId> {
        self.register_font_with_palette(data, index, axes, 0)
    }
    /// Select a zero-based CPAL palette for COLR and OpenType SVG glyphs.
    /// Palette zero is the default, including for monochrome fonts.
    pub fn register_font_with_palette(
        &mut self,
        data: FontData,
        index: u32,
        axes: &[([u8; 4], f32)],
        palette: u16,
    ) -> Result<FontId> {
        let matches = |f: &Font| {
            Arc::ptr_eq(&f.data, &data)
                && f.index == index
                && f.axes == axes
                && f.color.as_ref().map_or(0, |c| c.palette) == palette
        };
        let existing = if let Some(table) = &self.font_index {
            let hash = Index::hash(&table.state, &data, index, axes, palette);
            table
                .slots
                .find(hash, |&slot| matches(&self.fonts[slot]))
                .map(|&slot| &self.fonts[slot])
        } else {
            self.fonts.iter().find(|f| matches(f))
        };
        if let Some(font) = existing {
            return Ok(font.id);
        }
        let face =
            Face::parse(data.as_ref().as_ref(), index).map_err(|_| invalid("invalid font face"))?;
        if !face.allows_subset() {
            return Err(invalid("font disallows outline subsetting"));
        }
        if axes.iter().any(|(_, v)| !v.is_finite()) {
            return Err(invalid("invalid variation coordinate"));
        }
        let slot = self.fonts.len();
        // AcroForm resources share a document-wide namespace even when
        // earlier subsets have already been written and slots are reused.
        let number = self
            .retired_fonts
            .checked_add(slot)
            .ok_or_else(|| invalid("font name space exhausted"))?;
        let id = FontId::new(slot)?;
        let count = face.number_of_glyphs();
        let units_per_em = face.units_per_em();
        let encoding = if !bitmap::has_outlines(&face)
            && (face.table(b"sbix").is_some() || bitmap::has_strikes(&face))
        {
            Encoding::Bitmap {
                codes: Default::default(),
                banks: Vec::new(),
                blanks: BTreeMap::new(),
            }
        } else {
            Encoding::Outline(GlyphRemapper::new())
        };
        let color = color::Glyphs::new(&face, palette)?;
        self.fonts.push(Font {
            subset_cache: None,
            #[cfg(feature = "text")]
            parsed: Default::default(),
            color,
            advances: Advances::new(&face, index, axes),
            encoding,
            id,
            data,
            index,
            axes: axes.to_vec(),
            count,
            units_per_em,
            key: format!("F{number}"),
            reference: None,
            vertical: None,
            aliases: None,
            notdef: None,
            text: Mappings::default(),
        });
        if let Some(table) = &mut self.font_index {
            table.insert(&self.fonts, slot);
        } else {
            self.rebuild_font_index();
        }
        Ok(id)
    }

    fn rebuild_font_index(&mut self) {
        // Avoid allocating a table for the common small set of faces.
        self.font_index = (self.fonts.len() > Index::LINEAR_LIMIT).then(|| {
            let mut table = Box::new(Index {
                slots: hashbrown::HashTable::with_capacity(self.fonts.len()),
                state: Default::default(),
            });
            for i in 0..self.fonts.len() {
                table.insert(&self.fonts, i);
            }
            table
        });
    }

    /// Embed all active font subsets between pages and release their source
    /// buffers, glyph maps and caches. Standard fonts are unaffected.
    ///
    /// This invalidates every active [FontId], including those used by text
    /// and choice fields. Finish placing their widgets first. Registering the
    /// same face again starts a new subset. Use [Self::flush] to drain output.
    /// Discard the document if embedding fails.
    pub fn finish_fonts(&mut self) -> Result<()> {
        self.finish_font_range(0)
    }

    /// Like [Self::finish_fonts], starting at the first registration of
    /// `first` and including all later faces. Register shared fonts before
    /// section-specific ones. Re-registering an active face returns its
    /// original handle and does not move it to the end.
    pub fn finish_fonts_from(&mut self, first: FontId) -> Result<()> {
        if self.font_glyph_count(first).is_none() {
            return Err(invalid("unknown font"));
        }
        self.finish_font_range(first.slot)
    }

    fn finish_font_range(&mut self, start: usize) -> Result<()> {
        if self.open {
            return Err(invalid("unfinished page"));
        }
        if start == 0 {
            self.glyph_adjustments = Vec::new();
            #[cfg(feature = "text")]
            {
                self.text_buffer = None;
            }
        }
        if start == self.fonts.len() {
            return Ok(());
        }
        self.retired_fonts = self
            .retired_fonts
            .checked_add(self.fonts.len() - start)
            .ok_or_else(|| invalid("font name space exhausted"))?;
        if self.archival || self.ua_checks.is_some() {
            self.font_issues
                .get_or_insert_with(Default::default)
                .inspect(&self.fonts[start..]);
        }
        // Remove slots before draining. A failed write also drops the rest
        // of the drain, so the index must already describe the surviving set.
        let compact = start <= self.fonts.capacity() / 4;
        if start <= Index::LINEAR_LIMIT || compact {
            self.font_index = None;
        } else if let Some(index) = &mut self.font_index {
            for f in &self.fonts[start..] {
                let hash = Index::font_hash(&index.state, f);
                let _ = index
                    .slots
                    .find_entry(hash, |&slot| slot == f.id.slot)
                    .expect("active font is indexed")
                    .remove();
            }
        }
        #[cfg(feature = "text")]
        self.plans.release_from(start);
        for font in self.fonts.drain(start..) {
            font.embed(&mut self.writer, self.compress_fonts)
                .inspect_err(|_| self.writer.invalidate())?;
        }
        if compact {
            self.fonts.shrink_to_fit();
            self.rebuild_font_index();
        }
        Ok(())
    }
    /// Number of glyphs in the original face, before subsetting. A handle
    /// from another document returns `None`. No font data is parsed again.
    pub fn font_glyph_count(&self, font: FontId) -> Option<u16> {
        self.fonts
            .get(font.slot)
            .filter(|f| f.id == font)
            .map(|f| f.count)
    }

    /// Design units per em of the registered face. Returns None for a
    /// foreign or retired handle. A design unit spans size / units_per_em points.
    pub fn font_units_per_em(&self, font: FontId) -> Option<u16> {
        self.fonts
            .get(font.slot)
            .filter(|f| f.id == font)
            .map(|f| f.units_per_em)
    }

    pub fn font_bytes(&self, font: FontId) -> Option<&[u8]> {
        Some(
            self.fonts
                .get(font.slot)
                .filter(|f| f.id == font)?
                .data
                .as_ref()
                .as_ref(),
        )
    }
}
impl<W: Write> Page<'_, W> {
    /// Register a face when a run first needs it, even after earlier page
    /// content has been flushed. Shares the document's font registry and
    /// subsets with [Document::register_font] and all subsequent pages.
    pub fn register_font(
        &mut self,
        data: FontData,
        index: u32,
        axes: &[([u8; 4], f32)],
    ) -> Result<FontId> {
        self.doc.register_font(data, index, axes)
    }

    /// Register a face with a zero-based CPAL palette during page drawing.
    /// See [Document::register_font_with_palette].
    pub fn register_font_with_palette(
        &mut self,
        data: FontData,
        index: u32,
        axes: &[([u8; 4], f32)],
        palette: u16,
    ) -> Result<FontId> {
        self.doc
            .register_font_with_palette(data, index, axes, palette)
    }

    /// See [Document::font_glyph_count].
    pub fn font_glyph_count(&self, font: FontId) -> Option<u16> {
        self.doc.font_glyph_count(font)
    }

    /// See [Document::font_units_per_em].
    pub fn font_units_per_em(&self, font: FontId) -> Option<u16> {
        self.doc.font_units_per_em(font)
    }

    /// Combine adjacent glyphs and use relative positioning (default).
    /// Differences along the writing axis up to 0.005 pt from the PDF pen are ignored.
    /// Disable this when using raw PDF character spacing or horizontal text
    /// scaling so each glyph keeps its absolute baseline position.
    pub fn batch_glyphs(&mut self, enabled: bool) {
        self.drawing.batch_glyphs = enabled;
    }

    /// Split large text pages between complete operators without closing
    /// the current text object. Do not enable for single-stream forms.
    pub fn stream_text(&mut self) {
        self.drawing.segment_glyphs.get_or_insert(0);
    }

    fn before_glyph(&mut self, g: &Glyph<'_>, count: u16) -> Result<()> {
        if self.drawing.segment_glyphs == Some(SEGMENT_GLYPHS) {
            self.flush_content()?;
        }
        if let Some(count) = &mut self.drawing.segment_glyphs {
            *count += 1;
        }
        if g.id >= count || !encodable_coordinate(g.x) || !encodable_coordinate(g.y) {
            self.doc.writer.invalidate();
            return Err(invalid("invalid positioned glyph"));
        }
        Ok(())
    }

    pub fn draw_glyphs(&mut self, id: FontId, size: f32, glyphs: &[Glyph<'_>]) -> Result<()> {
        self.draw_glyphs_iter(id, size, glyphs.iter().copied())
    }

    /// Consume positioned glyphs directly. Invalid glyph data encountered
    /// mid-run invalidates this document, as earlier bytes may already be sent.
    pub fn draw_glyphs_iter<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
    ) -> Result<()> {
        self.draw_run(
            id,
            size,
            glyphs.into_iter().map(|g| (None, g)),
            None,
            GlyphPaint::Fill,
            WritingMode::Horizontal,
        )
    }

    /// Draw positioned glyphs in visual order with one logical replacement
    /// string for the entire run. Use this for reordered or overlapping
    /// clusters. Per-glyph text still supplies ToUnicode entries, so use
    /// an empty glyph string when there is no independent mapping.
    ///
    /// Empty runs emit nothing. The replacement can span content streams.
    ///
    /// PDF 1.4 assigns one scalar and its variation selectors to each glyph
    /// through ToUnicode. The last glyph receives the remaining text. Too
    /// little text returns an Unsupported error and invalidates the document.
    /// Use PDF 1.5 or later for arbitrary replacements.
    pub fn draw_glyphs_with_actual_text<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        actual_text: &str,
    ) -> Result<()> {
        self.draw_run(
            id,
            size,
            glyphs.into_iter().map(|g| (None, g)),
            Some(actual_text),
            GlyphPaint::Fill,
            WritingMode::Horizontal,
        )
    }

    /// Draw a shaped run in visual order. Each pair contains a cluster key
    /// (usually the source byte offset) and an absolute glyph position.
    /// Adjacent glyphs with equal keys share the first glyph's text, emitted
    /// once as ActualText. For individual CIDs, a unique match between the
    /// cluster text and the font's Unicode cmap supplies a fallback mapping.
    /// Explicit single-glyph mappings take precedence, even on later pages.
    /// Unresolved codes remain unmapped and can fail conformance checks.
    /// A single glyph, including a ligature, uses its ordinary ToUnicode map.
    ///
    /// In PDF 1.4, each multi-glyph cluster uses the same ToUnicode rules
    /// and limitations as [Self::draw_glyphs_with_actual_text].
    pub fn draw_clustered_glyphs<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = (usize, Glyph<'t>)>,
    ) -> Result<()> {
        self.draw_clustered_glyphs_with(id, size, glyphs, WritingMode::Horizontal, GlyphPaint::Fill)
    }

    /// Draw upright vertical clusters with the same absolute outline origins
    /// as [Self::draw_clustered_glyphs]. The PDF uses vertical writing mode.
    pub fn draw_vertical_clustered_glyphs<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = (usize, Glyph<'t>)>,
    ) -> Result<()> {
        self.draw_clustered_glyphs_with(id, size, glyphs, WritingMode::Vertical, GlyphPaint::Fill)
    }

    /// Stroke selectable glyphs, optionally filling them first with the
    /// current fill color. The text mode and stroke style are scoped to this run.
    /// In mixed fonts, color glyphs retain their artwork in place of a
    /// stroked base outline. Bitmap-only fonts cannot be stroked.
    pub fn stroke_clustered_glyphs<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = (usize, Glyph<'t>)>,
        stroke: &crate::paint::Stroke,
        fill: bool,
    ) -> Result<()> {
        self.draw_clustered_glyphs_with(
            id,
            size,
            glyphs,
            WritingMode::Horizontal,
            if fill {
                GlyphPaint::FillStroke(stroke)
            } else {
                GlyphPaint::Stroke(stroke)
            },
        )
    }

    /// Add selectable glyphs in invisible text mode over a visual representation
    /// such as patterned outlines. Cluster mappings match draw_clustered_glyphs.
    pub fn draw_invisible_clustered_glyphs<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = (usize, Glyph<'t>)>,
    ) -> Result<()> {
        self.draw_clustered_glyphs_with(
            id,
            size,
            glyphs,
            WritingMode::Horizontal,
            GlyphPaint::Invisible,
        )
    }

    /// Draw clusters with independent writing and paint modes. Cluster keys
    /// follow [Self::draw_clustered_glyphs]. Vertical and horizontal runs share
    /// the embedded subset and Unicode map. Stroke and spacing changes are
    /// scoped to the run. Color glyphs retain their artwork in stroke modes.
    pub fn draw_clustered_glyphs_with<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = (usize, Glyph<'t>)>,
        writing: WritingMode,
        paint: GlyphPaint<'_>,
    ) -> Result<()> {
        if let GlyphPaint::Stroke(style) | GlyphPaint::FillStroke(style) = paint {
            style.validate()?;
        }
        self.draw_run(
            id,
            size,
            glyphs.into_iter().map(|(k, g)| (Some(k), g)),
            None,
            paint,
            writing,
        )
    }

    fn draw_run<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl Iterator<Item = (Option<usize>, Glyph<'t>)>,
        actual_text: Option<&str>,
        mode: GlyphPaint<'_>,
        writing: WritingMode,
    ) -> Result<()> {
        let legacy = self.doc.version() == (1, 4);
        let mut replacement = if legacy { actual_text } else { None };
        let actual_text = if legacy { None } else { actual_text };
        let mut cluster_text = None;
        let mut glyphs = glyphs.peekable();
        let font = self
            .doc
            .fonts
            .get_mut(id.slot)
            .filter(|f| f.id == id)
            .ok_or_else(|| invalid("unknown font"))?;
        if size <= 0. || !encodable_coordinate(size) {
            return Err(invalid("invalid font size"));
        }
        let mut first = glyphs.next();
        let Some((_, start)) = first else {
            return Ok(());
        };
        let source = self.doc.source;
        let checked = self.doc.archival || self.doc.ua_checks.is_some();
        let bitmap = font.bitmap_only();
        let layered = !bitmap && font.color.is_some() && !matches!(mode, GlyphPaint::Invisible);
        let special_paint = !matches!(mode, GlyphPaint::Fill);
        // Parse only on fitted pages. Retain the shared source across mutable
        // font operations, including a flush in the middle of a text object.
        let source_data =
            (self.drawing.fit.is_some() && !bitmap && !matches!(mode, GlyphPaint::Invisible))
                .then(|| font.data.clone());
        let measure = source_data
            .as_ref()
            .map(|data| face_instance(data.as_ref().as_ref(), font.index, &font.axes).map(Box::new))
            .transpose()?;
        if bitmap && matches!(mode, GlyphPaint::Stroke(_) | GlyphPaint::FillStroke(_)) {
            return Err(invalid("bitmap fonts cannot be stroked"));
        }
        let vertical = writing == WritingMode::Vertical && !bitmap;
        if vertical && !(2. * size).is_finite() {
            return Err(invalid("vertical spacing overflow"));
        }
        let outline = if !bitmap {
            let resource = if vertical {
                if let Some(v) = &font.vertical {
                    v.reference
                } else {
                    let reference = self.doc.writer.reserve()?;
                    font.vertical = Some(VerticalFont {
                        reference,
                        key: format!("V{}", reference.get()).into_boxed_str(),
                    });
                    reference
                }
            } else {
                font.resource(&mut self.doc.writer)?
            };
            self.drawing.fonts.insert((id, vertical), resource);
            Some(resource)
        } else {
            None
        };
        // A marked Span can replace several runs at once. Nested replacements
        // would split its extraction range. Keep recording ToUnicode below.
        let outer_text = self.drawing.marks.actual_text;
        let actual_text = actual_text.filter(|_| !outer_text);
        if let Some(text) = actual_text {
            self.drawing
                .content
                .begin_marked_content_with_properties(Name(b"Span"))
                .properties()
                .actual_text(pdf_writer::TextStr(text));
        }
        let batch = font.advances.is_some() && !bitmap && self.drawing.batch_glyphs;
        let mut column = (!layered
            && !vertical
            && batch
            && glyphs
                .peek()
                .is_some_and(|(_, next)| start.y != next.y && Column::aligned(start.x, next.x)))
        .then(|| Column {
            legacy,
            ..Default::default()
        });
        let scoped = vertical || special_paint || layered || column.is_some();
        if scoped {
            self.drawing.content.save_state();
            if let GlyphPaint::Stroke(style) | GlyphPaint::FillStroke(style) = mode {
                style.apply(&mut self.drawing.content);
            }
        }
        let mut in_text = !layered;
        if in_text {
            if let Some(fit) = &mut self.drawing.fit {
                fit.begin_text();
            }
            self.drawing.content.begin_text();
        }
        if !bitmap && !layered {
            self.drawing
                .content
                .set_font(font.resource_name(vertical), size);
        }
        // A positive one-em W2 gives extractors the span from the top of
        // the glyph to its baseline. Tc makes the net movement one em down,
        // allowing batched columns without per-glyph TJ.
        // If Tc cannot be represented, position each glyph explicitly.
        let space_vertical = vertical && fits_text_operand(-2. * size, legacy);
        if space_vertical && in_text {
            self.drawing.content.set_char_spacing(-2. * size);
        }
        let mut active_bank = None;
        use pdf_writer::types::TextRenderingMode;
        let text_mode = match mode {
            GlyphPaint::Fill => TextRenderingMode::Fill,
            GlyphPaint::Invisible => TextRenderingMode::Invisible,
            GlyphPaint::FillStroke(_) => TextRenderingMode::FillStroke,
            GlyphPaint::Stroke(_) => TextRenderingMode::Stroke,
        };
        // Tr must follow BT. Layered runs start their first text object
        // lazily, and the mode persists across subsequent BT/ET pairs.
        let mut set_mode = special_paint;
        if in_text && set_mode {
            self.drawing.content.set_text_rendering_mode(text_mode);
            set_mode = false;
        }
        let count = font.count;
        let mut in_cluster = false;
        let cluster_data = std::cell::OnceCell::new();
        let mut cluster = Cluster::new(&cluster_data, measure.as_deref());
        // Only reuse the CID. Repeated glyphs can carry different Unicode
        // text. The glyph count is outside the range checked by before_glyph.
        let mut last_gid = count;
        let mut cid = 0;
        let mut pending = GlyphString::new(size, vertical, legacy);
        // Keep the scratch local while drawing. On failure, discard it
        // together with any unflushed positioning adjustments.
        pending.adjustments = std::mem::take(&mut self.doc.glyph_adjustments);
        while let Some((key, g)) = first.take().or_else(|| glyphs.next()) {
            let continues = key.is_some() && glyphs.peek().is_some_and(|(next, _)| *next == key);
            let text = if let Some(rest) = &mut replacement {
                pdf14::part(rest, glyphs.peek().is_some())
                    .inspect_err(|_| self.doc.writer.invalidate())?
            } else if legacy && (continues || cluster_text.is_some()) {
                let rest = cluster_text.get_or_insert(g.text);
                let part =
                    pdf14::part(rest, continues).inspect_err(|_| self.doc.writer.invalidate())?;
                if !continues {
                    cluster_text = None;
                }
                part
            } else {
                g.text
            };
            let continues = continues && !legacy;
            if self.drawing.segment_glyphs == Some(SEGMENT_GLYPHS) {
                pending.flush(&mut self.drawing.content);
            }
            self.before_glyph(&g, count)?;
            if g.id != last_gid {
                cid = self.doc.fonts[id.slot].encoding.remap(g.id);
                last_gid = g.id;
            }
            let mut code = cid.to_be_bytes();
            let mut bank_ref = if bitmap {
                let (bank, byte) = self
                    .doc
                    .bitmap_glyph(id, g.id, cid, matches!(mode, GlyphPaint::Invisible))
                    .inspect_err(|_| self.doc.writer.invalidate())?;
                code[1] = byte;
                Some(bank)
            } else {
                None
            };
            let artwork = if layered {
                self.color_glyph(id, g.id)
                    .inspect_err(|_| self.doc.writer.invalidate())?
            } else {
                None
            };
            let font = &mut self.doc.fonts[id.slot];
            let content = &mut self.drawing.content;
            // Type 3 assigns a regular named code even to source ID zero.
            if checked
                && g.id == 0
                && let Some(id) = outline
            {
                font.notdef
                    .get_or_insert(crate::validation::Site { id, source });
            }
            let mut alternate = if in_cluster || continues {
                if !in_cluster {
                    cluster.start(g.text);
                }
                cluster.record(font, cid, g.id, source, vertical);
                false
            } else if !text.is_empty() {
                font.text
                    .entry(cid)
                    .get_or_insert_default()
                    .set_explicit(text, source, vertical)
                    && actual_text.is_none()
            } else {
                if checked {
                    font.text
                        .entry(cid)
                        .get_or_insert_with(|| Mapping::empty(source, vertical));
                }
                false
            };
            if alternate && legacy {
                bank_ref = Some(
                    font.alias(
                        &mut self.doc.writer,
                        cid,
                        text,
                        pdf14::Kind::new(vertical, bitmap && matches!(mode, GlyphPaint::Invisible)),
                        self.doc.compress_fonts,
                    )
                    .inspect_err(|_| self.doc.writer.invalidate())?,
                );
                alternate = false;
            }
            // A cluster may include both text and Form XObjects. Keep
            // its BDC/EMC pair outside all the constituent text objects.
            let open_mark = !outer_text && (alternate || (continues && !in_cluster));
            let close_mark = !outer_text && (alternate || (in_cluster && !continues));
            if open_mark {
                pending.flush(content);
                if layered && in_text {
                    content.end_text();
                    in_text = false;
                }
                content
                    .begin_marked_content_with_properties(Name(b"Span"))
                    .properties()
                    .actual_text(pdf_writer::TextStr(g.text));
            }
            if !in_text || bank_ref != active_bank {
                pending.flush(content);
                if !in_text {
                    if let Some(fit) = &mut self.drawing.fit {
                        fit.begin_text();
                    }
                    content.begin_text();
                }
                if let Some(r) = bank_ref {
                    self.drawing.auxiliary_fonts.insert(r);
                    content.set_font(Name(format!("B{}", r.get()).as_bytes()), size);
                } else {
                    content.set_font(font.resource_name(vertical), size);
                }
                if !in_text && space_vertical {
                    content.set_char_spacing(-2. * size);
                }
                active_bank = bank_ref;
                in_text = true;
            }
            if let Some(fit) = &mut self.drawing.fit
                && artwork.is_none()
                && !matches!(mode, GlyphPaint::Invisible)
            {
                let bounds = if let Some(face) = &measure {
                    face.glyph_bounding_box(g.id).map(|r| {
                        (
                            [
                                r.x_min as f32,
                                r.y_min as f32,
                                r.x_max as f32,
                                r.y_max as f32,
                            ],
                            size / f32::from(face.units_per_em()),
                        )
                    })
                } else if let Encoding::Bitmap { banks, .. } = &font.encoding {
                    Some((bitmap::extent(banks, cid), size / 1000.))
                } else {
                    None
                };
                if let Some(([l, b, r, t], scale)) = bounds
                    && r > l
                    && t > b
                {
                    let pad = match mode {
                        GlyphPaint::Stroke(s) | GlyphPaint::FillStroke(s) => {
                            0.5 * s.width * s.miter_limit.max(std::f32::consts::SQRT_2)
                        }
                        _ => 0.,
                    };
                    let origin = if vertical { 0.5 * size } else { 0. };
                    fit.glyph(
                        Rect::new(
                            g.x + l * scale - pad,
                            g.y + b * scale - pad,
                            g.x + r * scale + pad,
                            g.y + t * scale + pad,
                        ),
                        l * scale - origin,
                        r * scale - origin,
                    )
                    .inspect_err(|_| self.doc.writer.invalidate())?;
                }
            }
            if artwork.is_some() {
                // Finish visible outlines before hiding the extraction glyph.
                pending.flush(content);
                content.set_text_rendering_mode(TextRenderingMode::Invisible);
                set_mode = true;
            } else if set_mode {
                content.set_text_rendering_mode(text_mode);
                set_mode = false;
            }
            if vertical {
                let keep = space_vertical
                    && artwork.is_none()
                    && !close_mark
                    && glyphs.peek().is_some()
                    && self.drawing.batch_glyphs;
                // W2 offsets are relative to the horizontal outline origin.
                let x = g.x + 0.5 * size;
                let y = g.y + 0.88 * size;
                if !encodable_coordinate(x) || !encodable_coordinate(y) {
                    self.doc.writer.invalidate();
                    return Err(invalid("vertical text origin overflow"));
                }
                pending.push_vertical(content, x, y, code, keep.then_some(-f64::from(size)));
            } else if let Some(column) = &mut column {
                column.push(content, g, code);
            } else if batch {
                let advance = if artwork.is_some() || close_mark || glyphs.peek().is_none() {
                    None
                } else {
                    font.advances
                        .as_mut()
                        .and_then(|metrics| metrics.width(font.data.as_ref().as_ref(), g.id, cid))
                        .map(|w| f64::from(w) * f64::from(size) / 1000.)
                };
                pending.push(content, g, code, advance);
            } else {
                content
                    .set_text_matrix([1., 0., 0., 1., g.x, g.y])
                    .show(Str(&code[usize::from(bitmap)..]));
            }
            if artwork.is_some() || (layered && close_mark) {
                content.end_text();
                in_text = false;
            }
            if let Some(artwork) = artwork {
                self.paint_color_glyph(id, &artwork, size, g)
                    .inspect_err(|_| self.doc.writer.invalidate())?;
            }
            if close_mark {
                self.content().end_marked_content();
            }
            in_cluster = continues;
        }
        pending.flush(&mut self.drawing.content);
        debug_assert!(pending.adjustments.is_empty());
        self.doc.glyph_adjustments = pending.adjustments;
        if in_text {
            self.drawing.content.end_text();
        }
        if scoped {
            self.drawing.content.restore_state();
        }
        if actual_text.is_some() {
            self.drawing.content.end_marked_content();
        }
        Ok(())
    }
}
impl Font {
    #[cfg(feature = "svg")]
    pub(crate) fn source_data(&self) -> &FontData {
        &self.data
    }

    pub(crate) fn used_glyphs(&self) -> u64 {
        match &self.encoding {
            Encoding::Outline(map) => u64::from(map.num_gids().saturating_sub(1)),
            Encoding::Bitmap { codes, .. } => codes.len() as u64,
        }
    }
    pub(crate) fn object_for_code(&self, code: u16, vertical: bool) -> Option<Ref> {
        match &self.encoding {
            Encoding::Outline(_) if vertical => self.vertical.as_ref().map(|v| v.reference),
            Encoding::Outline(_) => self.reference,
            Encoding::Bitmap { banks, .. } => bitmap::bank_ref(banks, code),
        }
    }

    pub(crate) fn diagnostic_key(&self, object: Option<Ref>) -> &str {
        match &self.vertical {
            Some(v) if Some(v.reference) == object => &v.key,
            _ => &self.key,
        }
    }

    // Both text operators and page resource dictionaries borrow the
    // same name for the lifetime of this subset.
    pub(crate) fn resource_name(&self, vertical: bool) -> Name<'_> {
        if vertical {
            Name(
                self.vertical
                    .as_ref()
                    .expect("registered vertical font")
                    .key
                    .as_bytes(),
            )
        } else {
            Name(self.key.as_bytes())
        }
    }

    pub(crate) fn resource(&mut self, w: &mut Writer<impl Write>) -> Result<Ref> {
        if let Some(id) = self.reference {
            return Ok(id);
        }
        let id = w.reserve()?;
        self.reference = Some(id);
        Ok(id)
    }

    pub fn embed(self, w: &mut Writer<impl Write>, compress: bool) -> Result<()> {
        let map = match self.encoding {
            Encoding::Bitmap { banks, blanks, .. } => {
                return bitmap::embed(banks, blanks, self.text, w);
            }
            Encoding::Outline(map) => map,
        };
        let vertical = self.vertical.map(|v| v.reference);
        let Some(root) = self.reference.or(vertical) else {
            return Ok(());
        };
        let source = self.data.as_ref().as_ref();
        let build = || {
            let axes: Vec<_> = self
                .axes
                .iter()
                .map(|(tag, v)| (subsetter::Tag::new(tag), *v))
                .collect();
            subsetter::subset_with_variations(source, self.index, &axes, &map)
                .map_err(|_| invalid("font subsetting failed"))
        };
        let (local, shared);
        let subset = if let Some(cache) = self.subset_cache {
            shared = cache.subset(source, self.index, &self.axes, &map, build)?;
            shared.as_slice()
        } else {
            local = build()?;
            local.as_slice()
        };
        let face = Face::parse(subset, 0).map_err(|_| invalid("invalid subset"))?;
        // The page bytes have already been streamed. Fail if a future
        // subsetter changes the widths used for relative positioning.
        let location = if let Some(Advances {
            source: WidthSource::Instance(instance),
            ..
        }) = self.advances
        {
            for (cid, expected) in instance.widths.into_iter().enumerate() {
                if expected.is_some() && face.glyph_hor_advance(cid as u16) != expected {
                    return Err(invalid("subset changed variable glyph advance"));
                }
            }
            Some(instance.location)
        } else {
            None
        };
        let cff = face.table(b"CFF ");
        let bytes = cff.unwrap_or(subset);
        let len = i32::try_from(bytes.len()).map_err(|_| invalid("font too large"))?;
        let scale = 1000. / face.units_per_em() as f32;
        let b = face.global_bounding_box();
        let bbox = Rect::new(
            b.x_min as f32 * scale,
            b.y_min as f32 * scale,
            b.x_max as f32 * scale,
            b.y_max as f32 * scale,
        );
        // The subset can omit the name and OS/2 tables. Recover typographic
        // heights from the source so selection boxes do not include line gaps.
        let original = Face::parse(source, self.index).map_err(|_| invalid("invalid font face"))?;
        let (cid, label) = match self.aliases.and_then(|a| a.descendant) {
            Some(pair) => pair,
            None => (w.reserve()?, subset_name(&original, &self.key, root)),
        };
        let [ascent, descent, cap] = descriptor_heights(&original, &face, location.as_ref());
        let descriptor = w.reserve()?;
        let data = w.reserve()?;
        let unicode = w.reserve()?;
        let name = Name(label.as_bytes());
        let info = SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"Identity"),
            supplement: 0,
        };
        for (resource, encoding) in [(self.reference, b"Identity-H"), (vertical, b"Identity-V")] {
            if let Some(resource) = resource {
                w.object(resource, |c| {
                    c.type0_font(resource)
                        .base_font(name)
                        .encoding_predefined(Name(encoding))
                        .descendant_font(cid)
                        .to_unicode(unicode);
                })?;
            }
        }
        w.object(cid, |c| {
            let mut f = c.cid_font(cid);
            f.subtype(if cff.is_some() {
                CidFontType::Type0
            } else {
                CidFontType::Type2
            })
            .base_font(name)
            .system_info(info)
            .font_descriptor(descriptor);
            if cff.is_none() {
                f.cid_to_gid_map_predefined(Name(b"Identity"));
            }
            if vertical.is_some() {
                f.insert(Name(b"W2")).array().items([
                    0,
                    i32::from(map.num_gids()) - 1,
                    1000,
                    500,
                    880,
                ]);
            }
            f.widths().consecutive(
                0,
                (0..map.num_gids())
                    .map(|id| face.glyph_hor_advance(id).unwrap_or_default() as f32 * scale),
            );
        })?;
        // The subset uses dense CIDs, including .notdef and components
        // introduced by the subsetter. PDF/A-1 needs a high-bit-first map.
        let cid_set = if w.version == (1, 4) {
            let n = usize::from(face.number_of_glyphs());
            let mut bits = vec![255u8; n.div_ceil(8)];
            if let Some(last) = bits.last_mut() {
                *last <<= (8 - n % 8) % 8;
            }
            let id = w.reserve()?;
            let encoded = w.stream_data(&bits)?;
            w.object(id, |c| {
                encoded.filters(&mut c.stream(id, encoded.bytes()), None);
            })?;
            Some(id)
        } else {
            None
        };
        w.object(descriptor, |c| {
            let mut d = c.font_descriptor(descriptor);
            if let Some(id) = cid_set {
                d.cid_set(id);
            }
            d.name(name)
                .flags(FontFlags::SYMBOLIC)
                .bbox(bbox)
                .italic_angle(
                    face.font
                        .post()
                        .map_or(0., |p| p.italic_angle().to_f64() as f32),
                )
                .ascent(ascent * scale)
                .descent(descent * scale)
                .cap_height(cap * scale)
                .stem_v(80.);
            if cff.is_some() {
                d.font_file3(data);
            } else {
                d.font_file2(data);
            }
        })?;
        let mut cmap = UnicodeCmap::<u16>::new(
            Name(b"Yuba-UTF16"),
            SystemInfo {
                ordering: Str(b"UCS"),
                ..info
            },
        );
        for (id, text) in self.text.into_entries() {
            let value = text.value();
            if !value.is_empty() {
                cmap.pair_with_multiple(id, value.chars());
            }
        }
        write_font_stream(w, unicode, &cmap.finish(), compress, |_| {})?;
        write_font_stream(w, data, bytes, compress, |stream| {
            if cff.is_some() {
                stream.pair(Name(b"Subtype"), Name(b"CIDFontType0C"));
            } else {
                stream.pair(Name(b"Length1"), len);
            }
        })
    }
}

fn descriptor_heights(
    original: &Face<'_>,
    subset: &Face<'_>,
    location: Option<&skrifa::instance::Location>,
) -> [f32; 3] {
    use read_fonts::{
        FontRead,
        tables::mvar::{Mvar, tags},
    };
    // Reuse the subsetter's normalized coordinates, including avar v2.
    let variation = location.and_then(|loc| {
        let bytes = original.table(b"MVAR")?;
        Some((Mvar::read(bytes.into()).ok()?, loc.coords()))
    });
    let delta = |tag| {
        variation
            .as_ref()
            .and_then(|(table, coords)| table.metric_delta(tag, coords).ok())
            .map_or(0., |d| d.to_f64() as f32)
    };
    let os2 = original.font.os2().ok();
    let (ascent, descent) = os2
        .as_ref()
        .map(|table| {
            (
                f32::from(table.s_typo_ascender()) + delta(tags::HASC),
                f32::from(table.s_typo_descender()) + delta(tags::HDSC),
            )
        })
        .filter(|&(a, d)| a > 0. && d <= 0.)
        .unwrap_or_else(|| {
            use skrifa::MetadataProvider;
            let m = subset
                .font
                .metrics(skrifa::instance::Size::unscaled(), &subset.location);
            (m.ascent, m.descent)
        });
    let cap = os2
        .and_then(|table| table.s_cap_height())
        .map(|v| f32::from(v) + delta(tags::CPHT))
        .filter(|&v| v > 0.)
        .unwrap_or(ascent);
    [ascent, descent, cap]
}

fn subset_name(original: &Face<'_>, key: &str, root: Ref) -> String {
    let mut tag = [b'A'; 6];
    let mut n = root.get();
    for t in tag.iter_mut().rev() {
        *t += (n % 26) as u8;
        n /= 26;
    }
    // Leave room for the six-letter tag and '+' in a 127-byte PDF name.
    let postscript = original
        .font
        .name()
        .ok()
        .and_then(|table| {
            table
                .name_record()
                .iter()
                .filter(|n| {
                    n.name_id() == read_fonts::types::NameId::POSTSCRIPT_NAME
                        && n.is_unicode()
                        && n.length() <= 240
                        && n.length().is_multiple_of(2)
                })
                .filter_map(|n| n.string(table.string_data()).ok().map(|v| v.to_string()))
                .find(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_graphic() && !b"[](){}<>/%".contains(&b))
                })
        })
        .unwrap_or_else(|| format!("Yuba{key}"));
    format!("{}+{postscript}", std::str::from_utf8(&tag).unwrap())
}

fn write_font_stream(
    w: &mut Writer<impl Write>,
    id: Ref,
    mut bytes: &[u8],
    compress: bool,
    dict: impl FnOnce(&mut pdf_writer::Dict<'_>),
) -> Result<()> {
    if compress {
        let ascii = w.ascii;
        return w.stream_at(
            id,
            |d| {
                dict(d);
                crate::stream_data::filters(d, ascii, Some(Name(b"FlateDecode")));
            },
            |out| crate::stream_data::copy(&mut bytes, out, ascii, true),
        );
    }
    w.write_payload(id, bytes, false, |stream, ascii| {
        crate::stream_data::filters(stream, ascii, None);
        dict(stream);
    })
}

impl Font {
    pub(crate) fn bitmap_only(&self) -> bool {
        matches!(self.encoding, Encoding::Bitmap { .. })
    }
    #[cfg(feature = "text")]
    pub(crate) fn shaping_face(&self) -> Result<&harfrust::Font> {
        self.parsed
            .get_or_init(|| {
                // HarfRust keeps the original shared buffer and caches layout
                // tables for this face and variation instance.
                let font = harfrust::Font::new(self.data.clone(), self.index)?;
                if self.axes.is_empty() {
                    return Some(font);
                }
                let axes = self
                    .axes
                    .iter()
                    .map(|(tag, value)| (harfrust::Tag::new(tag), *value));
                Some(font.instance_builder().variations(axes).build())
            })
            .as_ref()
            .ok_or_else(|| invalid("cannot shape this face"))
    }
}

pub use color::{ColrLimits, check_colr_v1, check_colr_v1_with_foreground};

#[cfg(test)]
mod string_tests {
    use super::*;

    #[test]
    fn vertical_leading_tracks_the_emitted_position_and_resets_at_column_changes() {
        let mut content = pdf_writer::Content::new();
        let mut column = Column::default();
        for (x, y) in [
            (30., 100.),
            (30., 90.),
            (30., 80.004),
            (30., 70.008),
            (20., 100.),
            (20., 90.),
        ] {
            column.push(
                &mut content,
                Glyph {
                    id: 1,
                    x,
                    y,
                    text: "a",
                },
                *b"AB",
            );
        }
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert_eq!(s.matches(" Tm").count(), 2, "{s}");
        assert_eq!(s.matches("0 -10 TD").count(), 2, "{s}");
        assert_eq!(s.matches("(AB) '").count(), 1, "{s}");
        assert_eq!(s.matches(" TD").count(), 3, "{s}");
        assert_eq!(s.matches("(AB)").count(), 6, "{s}");
    }

    #[test]
    fn vertical_cross_axis_moves_use_the_line_origin() {
        let mut content = pdf_writer::Content::new();
        let mut run = GlyphString::new(10., true, false);
        for (x, y) in [(30., 100.), (30., 88.), (32.5, 78.), (30., 68.), (30., 58.)] {
            run.push_vertical(&mut content, x, y, *b"AB", Some(-10.));
        }
        run.flush(&mut content);
        run.push_vertical(&mut content, 32.5, 48., *b"AB", None);
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert!(s.contains("[200 "), "{s}");
        assert!(s.contains("2.5 -22 Td"), "{s}");
        assert!(s.contains("-2.5 -10 Td"), "{s}");
        assert_eq!(s.matches(" Tm").count(), 2, "{s}");
    }

    #[test]
    fn vertical_moves_reset_for_lossy_or_distant_deltas() {
        let mut content = pdf_writer::Content::new();
        let mut run = GlyphString::new(10., true, false);
        for x in [0.001, 12000., -12000., 12000., -24000.] {
            run.push_vertical(&mut content, x, 50., *b"AB", Some(-10.));
        }
        run.flush(&mut content);
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert_eq!(s.matches(" Tm").count(), 4, "{s}");
        assert_eq!(s.matches("-24000 0 Td").count(), 1, "{s}");
    }

    #[test]
    fn spacing_error_is_measured_from_the_emitted_origin() {
        let mut content = pdf_writer::Content::new();
        let mut string = GlyphString::new(10., false, false);
        for (x, y) in [
            (0., 32.),
            (10.003_906, 32.),
            (20.007812, 32.),
            (29.007812, 32.),
            (0., 22.),
            (0., 12.),
            (0., 2.),
        ] {
            string.push(
                &mut content,
                Glyph {
                    id: 1,
                    x,
                    y,
                    text: "a",
                },
                *b"AB",
                Some(10.),
            );
        }
        string.flush(&mut content);
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert!(s.contains("[(ABAB) -0.78125"), "{s}");
        assert!(s.contains(" 100 (AB)] TJ"), "{s}");
        assert_eq!(s.matches(" Tm").count(), 2, "{s}");
        assert_eq!(s.matches("0 -10 Td").count(), 2, "{s}");
    }

    #[test]
    #[ignore = "requires Noto Sans CJK JP"]
    fn tj_scratch_is_empty_between_runs_and_released_with_fonts() -> Result<()> {
        let data = std::fs::read(
            std::env::var_os("YUBA_TEST_FONT")
                .unwrap_or_else(|| "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into()),
        )?;
        let gid = Face::parse(&data, 0).unwrap().glyph_index('日').unwrap();
        let mut doc = Document::new(std::io::sink())?;
        let font = doc.register_font(Arc::new(data), 0, &[])?;
        let mut scratch = None;
        for step in [10., 9., 10., 9.] {
            let mut page = doc.start_page(200., 100.)?;
            page.draw_glyphs_iter(
                font,
                10.,
                (0..16).map(|i| Glyph {
                    id: gid,
                    x: i as f32 * step,
                    y: 60.,
                    text: "日",
                }),
            )?;
            page.finish()?;
            assert!(doc.glyph_adjustments.is_empty());
            if step == 9. {
                assert!(doc.glyph_adjustments.capacity() >= 15);
                let ptr = doc.glyph_adjustments.as_ptr();
                assert_eq!(*scratch.get_or_insert(ptr), ptr);
            } else if scratch.is_none() {
                assert_eq!(doc.glyph_adjustments.capacity(), 0);
            }
        }
        doc.finish_fonts()?;
        assert_eq!(doc.glyph_adjustments.capacity(), 0);
        doc.finish()?;
        Ok(())
    }

    #[test]
    fn positioned_cids_fill_every_gap_then_reset_at_the_string_boundary() {
        for vertical in [false, true] {
            let mut content = pdf_writer::Content::new();
            let mut string = GlyphString::new(10., vertical, false);
            // One adjustment before every CID except the first. The next
            // string uses natural advances and must not inherit any gaps.
            for i in 0..131 {
                let position = i.min(127) as f32 * 9. + (i - 127).max(0) as f32 * 10.;
                if vertical {
                    string.push_vertical(&mut content, 32., -position, *b"AB", Some(-10.));
                } else {
                    let g = Glyph {
                        id: 1,
                        x: position,
                        y: 32.,
                        text: "a",
                    };
                    string.push(&mut content, g, *b"AB", Some(10.));
                }
            }
            string.flush(&mut content);
            let buf = content.finish();
            let text = std::str::from_utf8(&buf).unwrap();
            assert_eq!(text.matches("AB").count(), 131);
            assert_eq!(text.matches(" TJ").count(), 1);
            assert_eq!(
                text.matches(if vertical { "-100 (AB)" } else { "100 (AB)" })
                    .count(),
                127
            );
            assert!(text.ends_with(if vertical {
                "(AB) Tj\n(ABAB) Tj"
            } else {
                "(ABABAB) Tj"
            }));
        }
    }

    #[test]
    fn fractional_refresh_does_not_create_an_oversized_real() {
        let mut content = pdf_writer::Content::new();
        let mut string = GlyphString::new(3000., false, true);
        for i in 0..13 {
            let g = Glyph {
                id: 1,
                x: (-18000. + f64::from(i) * 3000.1) as f32,
                y: 32.,
                text: "a",
            };
            string.push(&mut content, g, *b"AB", Some(3000.1));
        }
        string.flush(&mut content);
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert_eq!(s.matches("AB").count(), 13);
        assert!(buf.limits().real() <= 32767., "{s}");
    }

    #[test]
    fn consecutive_cids_split_without_losing_the_boundary_glyph() {
        let mut content = pdf_writer::Content::new();
        let mut string = GlyphString::new(10., false, false);
        for i in 0..257 {
            let g = Glyph {
                id: 1,
                x: i as f32 * 10.,
                y: 32.,
                text: "a",
            };
            string.push(&mut content, g, *b"AB", Some(10.));
        }
        string.flush(&mut content);
        let buf = content.finish();
        let s = std::str::from_utf8(&buf).unwrap();
        assert_eq!(s.matches("AB").count(), 257);
        assert_eq!(s.matches(" Tj").count(), 3);
        assert!(s.ends_with("1 0 0 1 2560 32 Tm\n(AB) Tj"));
    }
}
