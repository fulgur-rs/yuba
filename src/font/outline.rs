//! Vector glyph copies for clipped fragments that should not duplicate text.
use super::*;
use crate::geom::{PathBuilder, Transform};
use ttf_parser::OutlineBuilder;

#[derive(Default)]
pub(super) struct Outline(pub(super) PathBuilder);
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

impl<W: Write> Page<'_, W> {
    /// Fill scalable outlines with the current nonstroking color. No text
    /// operators, font resources or Unicode mappings are added. Useful for a
    /// second clipped view of the same line on another page. Glyphs without
    /// an outline (including spaces) leave no mark in scalable fonts.
    /// For bitmap-only CBDT fonts this paints the image directly.
    pub fn draw_glyph_outlines<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
    ) -> Result<()> {
        self.outlines(id, size, glyphs, None)
    }

    /// Stroke only the outlines, leaving extraction to a subsequent text pass.
    pub fn stroke_glyph_outlines<'t, 's>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        stroke: impl Into<GlyphStroke<'s>>,
    ) -> Result<()> {
        let stroke = stroke.into();
        stroke.prepare(self)?;
        self.outlines(id, size, glyphs, Some(stroke))
    }

    fn outlines<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        stroke: Option<GlyphStroke<'_>>,
    ) -> Result<()> {
        let font = self
            .doc
            .fonts
            .get(id.slot)
            .filter(|f| f.id == id)
            .ok_or_else(|| invalid("unknown font"))?;
        if size <= 0. || !size.is_finite() {
            return Err(invalid("invalid font size"));
        }
        if font.bitmap.is_some() {
            if stroke.is_some() {
                return Err(invalid("cannot stroke bitmap glyphs"));
            }
            return self.bitmap_copy(id, size, glyphs);
        }
        let layered = font.color.is_some() && stroke.is_none();
        // Borrow the original bytes independently of page flushing.
        let data = font.data.clone();
        let mut face = Face::parse(data.as_ref().as_ref(), font.index)
            .map_err(|_| invalid("invalid font face"))?;
        if face.is_variable() {
            for (tag, v) in &font.axes {
                face.set_variation(Tag::from_bytes(tag), *v)
                    .ok_or_else(|| invalid("unsupported variation coordinates"))?;
            }
        }
        let scale = size / f32::from(face.units_per_em());
        let mut outline = Outline::default();
        if let Some(style) = stroke {
            style.apply(self.drawing.content.save_state());
        }
        for g in glyphs {
            self.before_glyph(&g, face.number_of_glyphs())?;
            if layered
                && let Some(artwork) = self
                    .color_glyph(id, g.id)
                    .inspect_err(|_| self.doc.writer.invalidate())?
            {
                self.paint_color_glyph(id, &artwork, size, g)
                    .inspect_err(|_| self.doc.writer.invalidate())?;
                continue;
            }
            if face.outline_glyph(GlyphId(g.id), &mut outline).is_none() {
                outline.0.clear();
                continue;
            }
            let matrix = Transform::from_row(scale, 0., 0., scale, g.x, g.y);
            let Some(path) = outline.0.finish().and_then(|p| p.transform(matrix)) else {
                self.doc.writer.invalidate();
                return Err(invalid("invalid transformed glyph outline"));
            };
            crate::paint::append(&mut self.drawing.content, &path);
            if stroke.is_some() {
                self.drawing.content.stroke();
            } else {
                self.drawing.content.fill_nonzero();
            }
            outline.0 = path.clear();
        }
        if stroke.is_some() {
            self.drawing.content.restore_state();
        }
        Ok(())
    }
}
