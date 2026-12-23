//! Reusable color artwork for scalable fonts. Keep one group per
//! painted glyph and palette, without retaining its paths or page commands.
use super::*;
use crate::{
    Group, Transparency,
    paint::{Color, fill_path},
};
use read_fonts::{FontRef, TableProvider};
use std::collections::HashMap;

pub(super) struct Glyphs {
    pub palette: u16,
    sbix: bool,
    groups: HashMap<u16, Option<Group>>,
    upem: f32,
}

impl Glyphs {
    pub fn new(face: &Face<'_>, palette: u16) -> Result<Option<Box<Self>>> {
        let v0 = face
            .raw_face()
            .table(Tag::from_bytes(b"COLR"))
            .is_some_and(|v| v.starts_with(&[0, 0]));
        let sbix = !v0 && face.tables().sbix.is_some();
        if !v0 && !sbix && palette == 0 {
            return Ok(None);
        }
        if (v0 && face.color_palettes().is_none_or(|n| palette >= n.get())) || (!v0 && palette != 0)
        {
            return Err(invalid("unavailable COLR palette"));
        }
        Ok(Some(Box::new(Self {
            palette,
            sbix,
            groups: HashMap::new(),
            upem: f32::from(face.units_per_em()),
        })))
    }
}

impl<W: Write> Page<'_, W> {
    pub(super) fn color_glyph(&mut self, id: FontId, gid: u16) -> Result<Option<Group>> {
        let font = &self.doc.fonts[id.slot];
        let color = font.color.as_ref().unwrap();
        if let Some(entry) = color.groups.get(&gid) {
            return Ok(entry.clone());
        }
        let palette = color.palette;
        let data = font.data.clone();
        let bytes = data.as_ref().as_ref();
        let raw =
            FontRef::from_index(bytes, font.index).map_err(|_| invalid("invalid color font"))?;
        let mut face = Face::parse(bytes, font.index).map_err(|_| invalid("invalid color face"))?;
        if face.is_variable() {
            for (tag, v) in &font.axes {
                face.set_variation(Tag::from_bytes(tag), *v)
                    .ok_or_else(|| invalid("unsupported variation coordinates"))?;
            }
        }
        let group = if color.sbix {
            self.sbix_glyph(&raw, &face, gid)?
        } else {
            self.colr_glyph(&raw, &face, gid, palette)?
        };
        self.doc.fonts[id.slot]
            .color
            .as_mut()
            .unwrap()
            .groups
            .insert(gid, group.clone());
        Ok(group)
    }

    fn colr_glyph(
        &mut self,
        raw: &FontRef<'_>,
        face: &Face<'_>,
        gid: u16,
        palette: u16,
    ) -> Result<Option<Group>> {
        let colr = raw.colr().map_err(|_| invalid("invalid COLR table"))?;
        let Some(layers) = colr
            .v0_base_glyph(read_fonts::types::GlyphId::new(u32::from(gid)))
            .map_err(|_| invalid("invalid COLR base glyphs"))?
        else {
            return Ok(None);
        };
        let cpal = raw.cpal().map_err(|_| invalid("invalid CPAL table"))?;
        let first = cpal
            .color_record_indices()
            .get(usize::from(palette))
            .ok_or_else(|| invalid("invalid palette"))?
            .get();
        let colors = cpal
            .color_records_array()
            .and_then(|v| v.ok())
            .ok_or_else(|| invalid("missing color records"))?;
        let b = face.global_bounding_box();
        self.begin_group(Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        ))?;
        let mut outline = outline::Outline::default();
        for i in layers {
            let (layer, index) = colr
                .v0_layer(i)
                .map_err(|_| invalid("missing COLR layer"))?;
            let glyph = GlyphId(layer.to_u16());
            if glyph.0 >= face.number_of_glyphs() {
                return Err(invalid("invalid layer glyph"));
            }
            if face.outline_glyph(glyph, &mut outline).is_none() {
                outline.0.clear();
                continue;
            }
            let path = outline
                .0
                .finish()
                .ok_or_else(|| invalid("invalid COLR path"))?;
            if index == u16::MAX {
                // The OpenType foreground is the caller's current fill.
                crate::paint::append(self.content(), &path);
                self.content().fill_nonzero();
            } else {
                if index >= cpal.num_palette_entries() {
                    return Err(invalid("invalid palette entry"));
                }
                let c = colors
                    .get(usize::from(first) + usize::from(index))
                    .ok_or_else(|| invalid("missing palette entry"))?;
                let fill = Color::Rgb(c.red(), c.green(), c.blue()).into();
                match c.alpha() {
                    0 => {}
                    255 => fill_path(self.content(), &path, fill),
                    a => {
                        self.with_transparency(Transparency::opacity(f32::from(a) / 255.), |p| {
                            fill_path(p.content(), &path, fill);
                            Ok(())
                        })?
                    }
                }
            }
            outline.0 = path.clear();
        }
        self.end_group(Default::default()).map(Some)
    }

    pub(super) fn paint_color_glyph(
        &mut self,
        id: FontId,
        group: &Group,
        size: f32,
        g: Glyph<'_>,
    ) -> Result<()> {
        let scale = size / self.doc.fonts[id.slot].color.as_ref().unwrap().upem;
        self.content()
            .save_state()
            .transform([scale, 0., 0., scale, g.x, g.y]);
        self.draw_group(group)?;
        self.content().restore_state();
        Ok(())
    }
}
