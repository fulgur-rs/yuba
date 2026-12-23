//! Place each strike relative to the glyph origin. A duplicate shares
//! image bytes with its target but keeps its own origin offsets.
use super::*;
use crate::Group;
use read_fonts::{
    FontRef, TableProvider,
    tables::sbix::{GlyphData, HeaderFlags, Strike},
    types::GlyphId as Id,
};
use std::collections::HashSet;

fn resolve<'a>(strike: &Strike<'a>, mut data: GlyphData<'a>) -> Result<GlyphData<'a>> {
    let mut seen = HashSet::new();
    while data.graphic_type().to_be_bytes() == *b"dupe" {
        let id = u16::from_be_bytes(
            data.data()
                .try_into()
                .map_err(|_| invalid("invalid sbix duplicate"))?,
        );
        if !seen.insert(id) {
            return Err(invalid("cyclic sbix duplicate"));
        }
        data = strike
            .glyph_data(Id::new(u32::from(id)))
            .ok()
            .flatten()
            .ok_or_else(|| invalid("missing sbix duplicate target"))?;
    }
    Ok(data)
}

impl<W: Write> Page<'_, W> {
    pub(super) fn sbix_glyph(
        &mut self,
        raw: &FontRef<'_>,
        face: &Face<'_>,
        gid: u16,
    ) -> Result<Option<Group>> {
        let table = raw.sbix().map_err(|_| invalid("invalid sbix table"))?;
        let mut best = None;
        // A font may omit the requested glyph in its largest strike.
        for strike in table.strikes().iter() {
            let strike = strike.map_err(|_| invalid("invalid sbix strike"))?;
            if strike.ppem() == 0 {
                return Err(invalid("zero sbix ppem"));
            }
            if let Some(data) = strike
                .glyph_data(Id::new(u32::from(gid)))
                .map_err(|_| invalid("invalid sbix offsets"))?
                && best
                    .as_ref()
                    .is_none_or(|(s, _): &(Strike<'_>, _)| s.ppem() < strike.ppem())
            {
                best = Some((strike, data));
            }
        }
        let Some((strike, glyph)) = best else {
            return Ok(None);
        };
        let scale = f32::from(face.units_per_em()) / f32::from(strike.ppem());
        let overlay = table.flags().contains(HeaderFlags::DRAW_OUTLINES);
        let mut outline = outline::Outline::default();
        let bbox = if overlay {
            face.outline_glyph(GlyphId(gid), &mut outline)
        } else {
            face.glyph_bounding_box(GlyphId(gid))
        };
        let x =
            bbox.map_or(0., |b| f32::from(b.x_min)) + f32::from(glyph.origin_offset_x()) * scale;
        let y =
            bbox.map_or(0., |b| f32::from(b.y_min)) + f32::from(glyph.origin_offset_y()) * scale;
        let data = resolve(&strike, glyph)?;
        let format = match &data.graphic_type().to_be_bytes() {
            b"png " => image::ImageFormat::Png,
            b"jpg " => image::ImageFormat::Jpeg,
            _ => return Err(invalid("unsupported sbix image format")),
        };
        let bytes = data.data();
        if image::guess_format(bytes).ok() != Some(format) {
            return Err(invalid("invalid sbix image header"));
        }
        let (id, w, h) = self.doc.register_sized_image(
            bytes,
            self.doc.glyph_image_limits.clone(),
            Default::default(),
        )?;
        let rect = Rect::new(x, y, x + w as f32 * scale, y + h as f32 * scale);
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
            crate::paint::append(self.content(), &path);
            self.content().fill_nonzero();
        }
        self.end_group(Default::default()).map(Some)
    }
}
