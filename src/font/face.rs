//! Borrowed source tables and normalized coordinates for one font instance.
use read_fonts::{
    FontRef, TableProvider,
    model::pen::ControlBoundsPen,
    types::{GlyphId, Tag, Version16Dot16},
};
use skrifa::{
    MetadataProvider,
    instance::{Location, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::cell::OnceCell;

pub(crate) struct Face<'a> {
    pub font: FontRef<'a>,
    pub(super) location: Location,
    head: read_fonts::tables::head::Head<'a>,
    count: u16,
    hmtx: Option<read_fonts::tables::hmtx::Hmtx<'a>>,
    outlines: OnceCell<skrifa::outline::OutlineGlyphCollection<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub x_min: i16,
    pub y_min: i16,
    pub x_max: i16,
    pub y_max: i16,
}

impl<'a> Face<'a> {
    pub(crate) fn parse(data: &'a [u8], index: u32) -> Result<Self, read_fonts::ReadError> {
        let font = FontRef::from_index(data, index)?;
        let head = font.head()?;
        let maxp = font.maxp()?;
        let count = maxp.num_glyphs();
        font.hhea()?;
        if !(16..=16384).contains(&head.units_per_em())
            || count == 0
            || !matches!(head.index_to_loc_format(), 0 | 1)
            || !matches!(
                maxp.version(),
                Version16Dot16::VERSION_0_5 | Version16Dot16::VERSION_1_0
            )
        {
            return Err(read_fonts::ReadError::MalformedData("invalid font metrics"));
        }
        let hmtx = font.hmtx().ok();
        Ok(Self {
            font,
            head,
            count,
            hmtx,
            location: Location::default(),
            outlines: OnceCell::new(),
        })
    }

    pub(crate) fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        Some(self.font.table_data(Tag::new(tag))?.as_bytes())
    }

    pub(super) fn allows_subset(&self) -> bool {
        let Ok(table) = self.font.os2() else {
            return false;
        };
        // read-fonts only requires the common prefix. Reject incomplete
        // version-specific records before accepting embedding permissions.
        let min_len = match table.version() {
            0 => 78,
            1 => 86,
            2..=4 => 96,
            5 => 100,
            _ => return false,
        };
        if table.offset_data().len() < min_len {
            return false;
        }
        let flags = table.fs_type();
        // OS/2 v0 and v1 predate the no-subsetting and bitmap-only flags.
        if table.version() >= 2 && flags & 0x300 != 0 {
            return false;
        }
        // Through version 2, the most permissive indicated right wins.
        if table.version() <= 2 {
            flags & 15 == 0 || flags & 12 != 0
        } else {
            matches!(flags & 15, 0 | 4 | 8)
        }
    }

    pub(crate) fn units_per_em(&self) -> u16 {
        self.head.units_per_em()
    }

    pub(super) fn number_of_glyphs(&self) -> u16 {
        self.count
    }

    pub(super) fn global_bounding_box(&self) -> Bounds {
        Bounds {
            x_min: self.head.x_min(),
            y_min: self.head.y_min(),
            x_max: self.head.x_max(),
            y_max: self.head.y_max(),
        }
    }

    pub(super) fn glyph_hor_advance(&self, id: u16) -> Option<u16> {
        self.hmtx.as_ref()?.advance(GlyphId::new(id.into()))
    }

    pub(super) fn glyph_index(&self, ch: char) -> Option<u16> {
        self.nominal(&self.font.charmap(), ch)?
            .to_u32()
            .try_into()
            .ok()
    }

    // Skrifa selects format 4 or 12. Older fonts may have only a
    // trimmed format 6 or another Unicode subtable.
    pub(super) fn nominal(&self, cmap: &skrifa::charmap::Charmap<'_>, ch: char) -> Option<GlyphId> {
        cmap.map(ch).filter(|g| *g != GlyphId::NOTDEF).or_else(|| {
            use read_fonts::{TableProvider, tables::cmap::PlatformId};
            let table = self.font.cmap().ok()?;
            table
                .encoding_records()
                .iter()
                .filter(|r| match r.platform_id() {
                    PlatformId::Unicode => true,
                    PlatformId::Windows => matches!(r.encoding_id(), 1 | 10),
                    _ => false,
                })
                .find_map(|r| {
                    r.subtable(table.offset_data())
                        .ok()?
                        .map_codepoint(ch)
                        .filter(|g| *g != GlyphId::NOTDEF)
                })
        })
    }

    fn draw(&self, id: u16, pen: &mut impl OutlinePen) -> Option<f32> {
        let outlines = self.outlines.get_or_init(|| self.font.outline_glyphs());
        let glyph = outlines.get(GlyphId::new(id.into()))?;
        let metrics = glyph
            .draw(
                DrawSettings::unhinted(Size::unscaled(), &self.location),
                pen,
            )
            .ok()?;
        // Skrifa subtracts the first phantom point from TrueType outlines.
        // COLR layers and sbix origins use the original design coordinates.
        Some(metrics.lsb.unwrap_or_default())
    }

    pub(super) fn outline_glyph(&self, id: u16, pen: &mut super::outline::Outline) -> Option<()> {
        pen.x_shift = self.draw(id, pen)?;
        (!pen.is_empty()).then_some(())
    }

    pub(super) fn glyph_bounding_box(&self, id: u16) -> Option<Bounds> {
        let mut pen = ControlBoundsPen::new();
        let shift = self.draw(id, &mut pen)?;
        let b = pen.bounding_box()?;
        Some(Bounds {
            x_min: (b.x_min + shift).floor() as i16,
            y_min: b.y_min.floor() as i16,
            x_max: (b.x_max + shift).ceil() as i16,
            y_max: b.y_max.ceil() as i16,
        })
    }
}
