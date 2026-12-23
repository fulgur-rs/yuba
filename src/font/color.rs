//! Reusable color artwork for scalable fonts. Keep one group per
//! painted glyph and palette, without retaining its paths or page commands.
use super::*;
use crate::{Group, Transparency};
use read_fonts::{FontRef, TableProvider};
use std::collections::HashMap;

pub(super) struct Glyphs {
    pub palette: u16,
    colr_v0: bool,
    pub(super) sbix: Option<sbix::Cache>,
    groups: HashMap<u16, Option<Group>>,
    #[cfg(feature = "svg")]
    svg_groups: HashMap<(u16, [u8; 3]), Group>,
    outlines: HashMap<u16, Option<Group>>,
    upem: f32,
}

impl Glyphs {
    pub fn new(face: &Face<'_>, palette: u16) -> Result<Option<Box<Self>>> {
        let v0 = face
            .raw_face()
            .table(Tag::from_bytes(b"COLR"))
            .is_some_and(|v| v.starts_with(&[0, 0]));
        let sbix = face.tables().sbix.is_some();
        let mixed = face.tables().cbdt.is_some() && !bitmap::supported(face);
        let svg = cfg!(feature = "svg") && face.tables().svg.is_some();
        if !v0 && !sbix && !mixed && !svg && palette == 0 {
            return Ok(None);
        }
        if (v0 && face.color_palettes().is_none_or(|n| palette >= n.get())) || (!v0 && palette != 0)
        {
            return Err(invalid("unavailable COLR palette"));
        }
        Ok(Some(Box::new(Self {
            palette,
            colr_v0: v0,
            sbix: sbix.then(Default::default),
            groups: HashMap::new(),
            #[cfg(feature = "svg")]
            svg_groups: HashMap::new(),
            outlines: HashMap::new(),
            upem: f32::from(face.units_per_em()),
        })))
    }
}

impl<W: Write> Document<W> {
    /// Limit the number of layers in a newly painted COLR v0 glyph.
    /// By default only the font format's own limit applies.
    pub fn set_color_glyph_layer_limit(&mut self, limit: Option<usize>) {
        self.color_glyph_layer_limit = limit;
    }
}

impl<W: Write> Page<'_, W> {
    pub(super) fn color_glyph(&mut self, id: FontId, gid: u16) -> Result<Option<Group>> {
        let font = &self.doc.fonts[id.slot];
        let color = font.color.as_ref().unwrap();
        if let Some(entry) = color.groups.get(&gid) {
            return Ok(entry.clone());
        }
        #[cfg(feature = "svg")]
        let svg_key = (gid, self.drawing.svg_glyph_color);
        #[cfg(feature = "svg")]
        if let Some(group) = color.svg_groups.get(&svg_key) {
            return Ok(Some(group.clone()));
        }
        let palette = color.palette;
        let has_sbix = color.sbix.is_some();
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
        let mut group = if color.colr_v0 {
            self.colr_glyph(id, &raw, &face, gid, palette)?
        } else {
            None
        };
        #[cfg(feature = "svg")]
        if group.is_none()
            && let Some(svg) = face.raw_face().table(Tag::from_bytes(b"SVG "))
            && let Some(data) = super::svg::lookup(&raw, svg, gid)?
        {
            let (art, contextual) = self.svg_glyph(data, gid, face.units_per_em())?;
            if contextual {
                self.doc.fonts[id.slot]
                    .color
                    .as_mut()
                    .unwrap()
                    .svg_groups
                    .insert(svg_key, art.clone());
                return Ok(Some(art));
            }
            group = Some(art);
        }
        if group.is_none() && has_sbix {
            group = self.sbix_glyph(id, &raw, &face, gid)?;
        }
        // Mixed outline fonts retain normal subset text for all glyphs.
        // Use the same PNG validation and metrics as bitmap-only banks.
        if group.is_none()
            && let Some(raster) = face
                .tables()
                .cbdt
                .and_then(|table| table.get(GlyphId(gid), u16::MAX))
        {
            let (key, [x, y, w, h]) = self
                .doc
                .cbdt_image(raster, f32::from(face.units_per_em()))?;
            let bounds = Rect::new(x, y, x + w, y + h);
            self.begin_group(bounds)?;
            self.draw_image(key, bounds)?;
            group = Some(self.end_group(Default::default())?);
        }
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
        id: FontId,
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
        if self
            .doc
            .color_glyph_layer_limit
            .is_some_and(|limit| layers.len() > limit)
        {
            return Err(invalid("COLR glyph exceeds layer budget"));
        }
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
        let bounds = Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        );
        self.begin_group(bounds)?;
        for i in layers {
            let (layer, index) = colr
                .v0_layer(i)
                .map_err(|_| invalid("missing COLR layer"))?;
            let gid = layer.to_u16();
            if gid >= face.number_of_glyphs() {
                return Err(invalid("invalid layer glyph"));
            }
            let color = if index == u16::MAX {
                None
            } else {
                if index >= cpal.num_palette_entries() {
                    return Err(invalid("invalid palette entry"));
                }
                let c = colors
                    .get(usize::from(first) + usize::from(index))
                    .ok_or_else(|| invalid("missing palette entry"))?;
                if c.alpha() == 0 {
                    continue;
                }
                Some(c)
            };
            let Some(group) = self.layer_outline(id, face, gid, bounds)? else {
                continue;
            };
            let Some(c) = color else {
                // Foreground layers inherit the fill at the point of use.
                self.draw_group(&group)?;
                continue;
            };
            let paint = |p: &mut Self| {
                let [r, g, b] = [c.red(), c.green(), c.blue()].map(|v| f32::from(v) / 255.);
                p.content().save_state().set_fill_rgb(r, g, b);
                p.draw_group(&group)?;
                p.content().restore_state();
                Ok(())
            };
            if c.alpha() == 255 {
                paint(self)?;
            } else {
                self.with_transparency(Transparency::opacity(f32::from(c.alpha()) / 255.), paint)?;
            }
        }
        self.end_group(Default::default()).map(Some)
    }

    // A small layer list can reference the same complex outline thousands
    // of times. Emit each outline once and retain only its form handle.
    fn layer_outline(
        &mut self,
        id: FontId,
        face: &Face<'_>,
        gid: u16,
        bounds: Rect,
    ) -> Result<Option<Group>> {
        if let Some(cached) = self.doc.fonts[id.slot]
            .color
            .as_ref()
            .unwrap()
            .outlines
            .get(&gid)
        {
            return Ok(cached.clone());
        }
        let mut outline = outline::Outline::default();
        let group = if face.outline_glyph(GlyphId(gid), &mut outline).is_some() {
            let path = outline
                .0
                .finish()
                .ok_or_else(|| invalid("invalid COLR path"))?;
            self.begin_group(bounds)?;
            crate::paint::append(self.content(), &path);
            self.content().fill_nonzero();
            Some(self.end_group(Default::default())?)
        } else {
            None
        };
        self.doc.fonts[id.slot]
            .color
            .as_mut()
            .unwrap()
            .outlines
            .insert(gid, group.clone());
        Ok(group)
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
