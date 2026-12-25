//! Place each strike relative to the glyph origin. A duplicate shares
//! image bytes with its target but keeps its own origin offsets.
use super::*;
use crate::Group;
use read_fonts::{
    FontRef, TableProvider,
    tables::sbix::{GlyphData, HeaderFlags, Sbix, Strike},
    types::GlyphId as Id,
};
use std::collections::{HashMap, HashSet};

type Image = (crate::ImageId, u32, u32);
pub(super) type Cache = HashMap<(usize, u16), Image>;

impl<W: Write> Document<W> {
    fn strike_cache(&mut self, font: FontId) -> &mut Cache {
        self.fonts[font.slot]
            .color
            .as_mut()
            .unwrap()
            .sbix
            .as_mut()
            .unwrap()
    }
    // Cache all links to the final image. Aliases retain their own origin
    // and may point at different image data in each strike.
    fn strike_image<'a>(
        &mut self,
        font: FontId,
        slot: usize,
        strike: &Strike<'a>,
        mut gid: u16,
        mut data: GlyphData<'a>,
    ) -> Result<Image> {
        let mut seen = HashSet::new();
        let image = loop {
            if let Some(image) = self.strike_cache(font).get(&(slot, gid)) {
                break *image;
            }
            if data.graphic_type().to_be_bytes() != *b"dupe" {
                let format = match &data.graphic_type().to_be_bytes() {
                    b"png " => image::ImageFormat::Png,
                    b"jpg " => image::ImageFormat::Jpeg,
                    _ => return Err(invalid("unsupported sbix image format")),
                };
                let bytes = data.data();
                if image::guess_format(bytes).ok() != Some(format) {
                    return Err(invalid("invalid sbix image header"));
                }
                let image = self.register_sized_image(
                    bytes,
                    self.glyph_image_limits.clone(),
                    Default::default(),
                )?;
                self.strike_cache(font).insert((slot, gid), image);
                break image;
            }
            if !seen.insert(gid) {
                return Err(invalid("cyclic sbix duplicate"));
            }
            gid = u16::from_be_bytes(
                data.data()
                    .try_into()
                    .map_err(|_| invalid("invalid sbix duplicate"))?,
            );
            data = strike
                .glyph_data(Id::new(u32::from(gid)))
                .ok()
                .flatten()
                .ok_or_else(|| invalid("missing sbix duplicate target"))?;
        };
        let cache = self.strike_cache(font);
        for alias in seen {
            cache.insert((slot, alias), image);
        }
        Ok(image)
    }

    // Offsets are relative to the outline's lower left corner, or to
    // the glyph origin in a font with no outlines.
    pub(super) fn sbix_image(
        &mut self,
        font: FontId,
        table: &Sbix<'_>,
        gid: u16,
        units: f32,
    ) -> Result<Option<(crate::ImageId, [f32; 4])>> {
        let mut best = None;
        // A font may omit the requested glyph in its largest strike.
        for (slot, strike) in table.strikes().iter().enumerate() {
            let strike = strike.map_err(|_| invalid("invalid sbix strike"))?;
            if strike.ppem() == 0 {
                return Err(invalid("zero sbix ppem"));
            }
            if let Some(data) = strike
                .glyph_data(Id::new(u32::from(gid)))
                .map_err(|_| invalid("invalid sbix offsets"))?
                && best
                    .as_ref()
                    .is_none_or(|(_, s, _): &(_, Strike<'_>, _)| s.ppem() < strike.ppem())
            {
                best = Some((slot, strike, data));
            }
        }
        let Some((slot, strike, glyph)) = best else {
            return Ok(None);
        };
        let scale = units / f32::from(strike.ppem());
        let x = f32::from(glyph.origin_offset_x()) * scale;
        let y = f32::from(glyph.origin_offset_y()) * scale;
        let (id, w, h) = self.strike_image(font, slot, &strike, gid, glyph)?;
        Ok(Some((id, [x, y, w as f32 * scale, h as f32 * scale])))
    }
}

impl<W: Write> Page<'_, W> {
    pub(super) fn sbix_glyph(
        &mut self,
        font: FontId,
        raw: &FontRef<'_>,
        face: &Face<'_>,
        gid: u16,
    ) -> Result<Option<Group>> {
        let table = raw.sbix().map_err(|_| invalid("invalid sbix table"))?;
        let Some((id, [dx, dy, w, h])) =
            self.doc
                .sbix_image(font, &table, gid, f32::from(face.units_per_em()))?
        else {
            return Ok(None);
        };
        let overlay = table.flags().contains(HeaderFlags::DRAW_OUTLINES);
        let mut outline = outline::Outline::default();
        let bbox = if overlay {
            face.outline_glyph(GlyphId(gid), &mut outline)
        } else {
            face.glyph_bounding_box(GlyphId(gid))
        };
        let x = bbox.map_or(0., |b| f32::from(b.x_min)) + dx;
        let y = bbox.map_or(0., |b| f32::from(b.y_min)) + dy;
        let rect = Rect::new(x, y, x + w, y + h);
        let mut bounds = rect;
        if overlay && let Some(b) = bbox {
            bounds.x1 = bounds.x1.min(b.x_min.into());
            bounds.y1 = bounds.y1.min(b.y_min.into());
            bounds.x2 = bounds.x2.max(b.x_max.into());
            bounds.y2 = bounds.y2.max(b.y_max.into());
        }
        self.begin_group(bounds)?;
        self.draw_image(id, rect)?;
        if overlay && let Some(path) = outline.0.finish() {
            crate::paint::CheckedPath::new(&path)?.append(self.content());
            self.content().fill_nonzero();
        }
        self.end_group(Default::default()).map(Some)
    }
}
