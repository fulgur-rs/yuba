//! Reusable color artwork for scalable fonts. Keep one group per
//! painted glyph and palette, without retaining its paths or page commands.
use super::*;
use crate::{Group, Transparency};
use read_fonts::{FontRef, TableProvider};
use std::collections::HashMap;

pub(super) struct Glyphs {
    pub palette: u16,
    colr: bool,
    #[cfg(feature = "svg")]
    svg: bool,
    pub(super) sbix: Option<sbix::Cache>,
    groups: HashMap<u16, Option<Group>>,
    contextual_groups: HashMap<(u16, [u8; 3]), Group>,
    outlines: HashMap<u16, Option<Group>>,
    foreground_outlines: HashMap<u16, u16>,
    upem: f32,
}

impl Glyphs {
    #[cfg(feature = "svg")]
    pub(super) fn reset_svg_cache(&mut self) {
        if self.svg {
            self.groups.clear();
            self.contextual_groups.clear();
        }
    }

    pub fn new(face: &Face<'_>, palette: u16) -> Result<Option<Box<Self>>> {
        let colr = face
            .raw_face()
            .table(Tag::from_bytes(b"COLR"))
            .is_some_and(|v| matches!(v, [0, 0 | 1, ..]));
        let sbix = face.tables().sbix.is_some();
        let mixed = bitmap::has_outlines(face) && bitmap::has_strikes(face);
        let svg = cfg!(feature = "svg") && face.tables().svg.is_some();
        if !colr && !sbix && !mixed && !svg && palette == 0 {
            return Ok(None);
        }
        if colr && face.color_palettes().is_none_or(|n| palette >= n.get()) {
            return Err(invalid("unavailable COLR palette"));
        }
        if !colr && palette != 0 {
            if !svg {
                return Err(invalid("unavailable color palette"));
            }
            // ttf-parser exposes CPAL only through COLR. SVG fonts can
            // supply CPAL independently.
            let bytes = face
                .raw_face()
                .table(Tag::from_bytes(b"CPAL"))
                .ok_or_else(|| invalid("missing SVG palette"))?;
            use read_fonts::FontRead;
            let table = read_fonts::tables::cpal::Cpal::read(bytes.into())
                .map_err(|_| invalid("invalid CPAL table"))?;
            palette_colors(table, palette)?;
        }
        Ok(Some(Box::new(Self {
            palette,
            colr,
            #[cfg(feature = "svg")]
            svg,
            sbix: sbix.then(Default::default),
            groups: HashMap::new(),
            contextual_groups: HashMap::new(),
            outlines: HashMap::new(),
            foreground_outlines: HashMap::new(),
            upem: f32::from(face.units_per_em()),
        })))
    }
}

/// Resource limits for a newly encountered color glyph. Apply the same
/// limits to [Self::check_v1] and [Document::set_colr_limits].
#[derive(Clone, Copy, Debug)]
pub struct ColrLimits {
    /// Expanded nodes and stops per v1 glyph, or layers for v0.
    /// Includes repeated PDF form visits for Xor, Plus and mixed Atop bases.
    /// None uses 65,536 for v1 and the format limit for v0.
    pub layers: Option<usize>,
    /// Nested masks or blends, excluding simple ordered layers.
    /// Deeply nested PDF forms can lose content in some viewers.
    pub max_composite_depth: usize,
    /// Sum of region counts times axis counts for variable paints per glyph.
    pub max_variation_work: usize,
}
impl Default for ColrLimits {
    fn default() -> Self {
        Self {
            layers: None,
            max_composite_depth: 32,
            max_variation_work: 1 << 22,
        }
    }
}

impl<W: Write> Document<W> {
    /// Set budgets before drawing color glyphs. Cached glyphs are reused.
    pub fn set_colr_limits(&mut self, limits: ColrLimits) {
        self.colr_limits = limits;
    }

    /// Limit the number of layers in a newly painted COLR glyph.
    /// For version 1 count expanded paint nodes and gradient stops (default 65,536). For v0
    /// count layers (default limited only by the font format). None resets both.
    pub fn set_color_glyph_layer_limit(&mut self, limit: Option<usize>) {
        self.colr_limits.layers = limit;
    }
}

impl<W: Write> Page<'_, W> {
    /// Current SVG and COLR glyph foreground in this drawing. PDF graphics
    /// state operators do not save this separate renderer setting.
    pub fn glyph_foreground(&self) -> [u8; 3] {
        self.drawing.glyph_foreground
    }

    /// Set the RGB foreground for SVG currentColor and COLR gradient stops.
    /// Defaults to black for each drawing. Solid foreground layers still
    /// inherit the current PDF fill at placement time.
    pub fn set_glyph_foreground(&mut self, rgb: [u8; 3]) {
        self.drawing.glyph_foreground = rgb;
    }

    pub(super) fn color_glyph(&mut self, id: FontId, gid: u16) -> Result<Option<Group>> {
        let font = &self.doc.fonts[id.slot];
        let color = font.color.as_ref().unwrap();
        if let Some(entry) = color.groups.get(&gid) {
            return Ok(entry.clone());
        }
        let key = (gid, self.drawing.glyph_foreground);
        if let Some(group) = color.contextual_groups.get(&key) {
            return Ok(Some(group.clone()));
        }
        let palette = color.palette;
        let has_sbix = color.sbix.is_some();
        let data = font.data.clone();
        let bytes = data.as_ref().as_ref();
        let raw =
            FontRef::from_index(bytes, font.index).map_err(|_| invalid("invalid color font"))?;
        let face = face_instance(bytes, font.index, &font.axes)?;
        let art = if color.colr {
            self.colr_glyph(id, &raw, &face, gid, palette)?
        } else {
            None
        };
        #[cfg(feature = "svg")]
        let art = if art.is_none()
            && let Some(svg) = face.raw_face().table(Tag::from_bytes(b"SVG "))
            && let Some(data) = super::svg::lookup(&raw, svg, gid)?
        {
            let colors = if face.raw_face().table(Tag::from_bytes(b"CPAL")).is_some() {
                palette_colors(
                    raw.cpal().map_err(|_| invalid("invalid CPAL table"))?,
                    palette,
                )?
            } else {
                &[]
            };
            Some(self.svg_glyph(data, gid, face.units_per_em(), colors)?)
        } else {
            art
        };
        let mut group = match art {
            Some((form, true)) => {
                self.doc.fonts[id.slot]
                    .color
                    .as_mut()
                    .unwrap()
                    .contextual_groups
                    .insert(key, form.clone());
                return Ok(Some(form));
            }
            Some((form, false)) => Some(form),
            None => None,
        };
        if group.is_none() && has_sbix {
            group = self.sbix_glyph(id, &raw, &face, gid)?;
        }
        // Mixed outline fonts retain normal subset text for all glyphs.
        // Use the same image validation and metrics as bitmap-only banks.
        if group.is_none()
            && let Some(raster) = bitmap::color_strike(&face, GlyphId(gid))
        {
            let (key, [x, y, w, h]) = self
                .doc
                .bitmap_strike_image(raster, f32::from(face.units_per_em()))?;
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
    ) -> Result<Option<(Group, bool)>> {
        let colr = raw.colr().map_err(|_| invalid("invalid COLR table"))?;
        if colr.version() == 1 {
            if colr.base_glyph_list().is_some()
                && let Some((paint, _)) = colr
                    .v1_base_glyph(gid.into())
                    .map_err(|_| invalid("invalid COLR v1 base glyph"))?
            {
                return self
                    .paint_v1(
                        id,
                        face,
                        &colr,
                        Palette::new(raw, palette, self.drawing.glyph_foreground)?,
                        gid,
                        paint,
                    )
                    .map(Some);
            }
            if colr.num_base_glyph_records() == 0 {
                return Ok(None);
            }
        }
        let Some(layers) = colr
            .v0_base_glyph(read_fonts::types::GlyphId::new(u32::from(gid)))
            .map_err(|_| invalid("invalid COLR base glyphs"))?
        else {
            return Ok(None);
        };
        if self
            .doc
            .colr_limits
            .layers
            .is_some_and(|limit| layers.len() > limit)
        {
            return Err(invalid("COLR glyph exceeds layer budget"));
        }
        let palette = Palette::new(raw, palette, self.drawing.glyph_foreground)?;
        let b = face.global_bounding_box();
        let bounds = Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        );
        let base = gid;
        let single = layers.len() == 1;
        self.begin_group(bounds)?;
        for i in layers {
            let (layer, index) = colr
                .v0_layer(i)
                .map_err(|_| invalid("missing COLR layer"))?;
            let gid = layer.to_u16();
            if gid >= face.number_of_glyphs() {
                return Err(invalid("invalid layer glyph"));
            }
            let color = palette.color(index)?;
            if color.is_some_and(|c| c.alpha() == 0) {
                continue;
            }
            if let Some(group) = self.layer_outline(id, face, gid, bounds)? {
                if single && color.is_none() {
                    self.doc.fonts[id.slot]
                        .color
                        .as_mut()
                        .unwrap()
                        .foreground_outlines
                        .insert(base, gid);
                }
                self.paint_layer(&group, color, 1.)?;
            }
        }
        self.end_group(Default::default()).map(|g| Some((g, false)))
    }

    fn paint_layer(
        &mut self,
        group: &Group,
        color: Option<&ColorRecord>,
        opacity: f32,
    ) -> Result<()> {
        let alpha = opacity * color.map_or(1., |c| f32::from(c.alpha()) / 255.);
        if alpha == 0. {
            return Ok(());
        }
        let paint = |p: &mut Self| {
            let Some(c) = color else {
                return p.draw_group(group);
            };
            let [r, g, b] = [c.red(), c.green(), c.blue()].map(|v| f32::from(v) / 255.);
            p.content().save_state().set_fill_rgb(r, g, b);
            p.draw_group(group)?;
            p.content().restore_state();
            Ok(())
        };
        if alpha == 1. {
            paint(self)
        } else {
            self.with_transparency(Transparency::opacity(alpha), paint)
        }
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
            crate::paint::CheckedPath::new(&path)?.append(self.content());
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
        let font = &self.doc.fonts[id.slot];
        let color = font.color.as_ref().unwrap();
        let scale = size / color.upem;
        // A pattern inherited by a Form can be evaluated in the Form's
        // default coordinates. Keep a simple foreground outline in page
        // space when patterns are in use, including under an opacity mask.
        if !self.drawing.patterns.is_empty()
            && let Some(&layer) = color.foreground_outlines.get(&g.id)
        {
            let face = face_instance(font.data.as_ref().as_ref(), font.index, &font.axes)?;
            let mut outline = outline::Outline::default();
            face.outline_glyph(GlyphId(layer), &mut outline)
                .ok_or_else(|| invalid("missing COLR foreground outline"))?;
            let path = outline
                .0
                .finish()
                .ok_or_else(|| invalid("invalid COLR foreground path"))?;
            let b = face.global_bounding_box();
            let content = self
                .content()
                .save_state()
                .transform([scale, 0., 0., scale, g.x, g.y])
                .rect(
                    b.x_min.into(),
                    b.y_min.into(),
                    f32::from(b.x_max) - f32::from(b.x_min),
                    f32::from(b.y_max) - f32::from(b.y_min),
                )
                .clip_nonzero()
                .end_path();
            crate::paint::CheckedPath::new(&path)?.append(content);
            content.fill_nonzero().restore_state();
            return Ok(());
        }
        self.content()
            .save_state()
            .transform([scale, 0., 0., scale, g.x, g.y]);
        self.draw_group(group)?;
        self.content().restore_state();
        Ok(())
    }
}

use read_fonts::tables::cpal::ColorRecord;
struct Palette<'a> {
    colors: &'a [ColorRecord],
    foreground: [u8; 3],
    used_foreground: bool,
}
fn palette_colors(
    cpal: read_fonts::tables::cpal::Cpal<'_>,
    palette: u16,
) -> Result<&[ColorRecord]> {
    let first = cpal
        .color_record_indices()
        .get(usize::from(palette))
        .ok_or_else(|| invalid("invalid palette"))?
        .get();
    let colors = cpal
        .color_records_array()
        .and_then(|v| v.ok())
        .ok_or_else(|| invalid("missing color records"))?;
    let start = usize::from(first);
    let end = start + usize::from(cpal.num_palette_entries());
    colors
        .get(start..end)
        .ok_or_else(|| invalid("invalid palette range"))
}
impl<'a> Palette<'a> {
    fn new(raw: &FontRef<'a>, palette: u16, foreground: [u8; 3]) -> Result<Self> {
        let cpal = raw.cpal().map_err(|_| invalid("invalid CPAL table"))?;
        Ok(Self {
            foreground,
            used_foreground: false,
            colors: palette_colors(cpal, palette)?,
        })
    }
    fn color(&self, index: u16) -> Result<Option<&'a ColorRecord>> {
        if index == u16::MAX {
            return Ok(None);
        }
        self.colors
            .get(usize::from(index))
            .map(Some)
            .ok_or_else(|| invalid("invalid palette entry"))
    }
}
mod v1;

pub use v1::{check_colr_v1, check_colr_v1_with_foreground};
