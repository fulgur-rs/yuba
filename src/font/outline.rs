//! Vector glyph copies for clipped fragments that should not duplicate text.
use super::*;
use crate::geom::{PathBuilder, Transform};
use skrifa::outline::OutlinePen;

#[derive(Default)]
pub(super) struct Outline {
    path: PathBuilder,
    pub(super) x_shift: f32,
}
impl Outline {
    pub(super) fn is_empty(&self) -> bool {
        self.path.is_empty()
    }
    pub(super) fn finish(&mut self) -> Option<crate::geom::Path> {
        let path = std::mem::take(&mut self.path).finish()?;
        if self.x_shift == 0. {
            Some(path)
        } else {
            path.transform(Transform::from_translate(self.x_shift, 0.))
        }
    }
}
impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

#[derive(PartialEq)]
enum ColorPass {
    BaseOutline,
    Paint,
    Skip,
}

enum OutlinePaint<'a> {
    Fill(Option<crate::geom::Rect>),
    Stroke(GlyphStroke<'a>),
    Expanded(&'a crate::geom::Stroke, f32),
}

impl<W: Write> Page<'_, W> {
    /// Fill scalable outlines with the current nonstroking color. No text
    /// operators, font resources or Unicode mappings are added. Useful for a
    /// second clipped view of the same line on another page. Glyphs without
    /// an outline (including spaces) leave no mark in scalable fonts.
    /// For bitmap-only sbix, CBDT or EBDT fonts this paints the image directly.
    pub fn draw_glyph_outlines<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
    ) -> Result<()> {
        self.outlines(id, size, glyphs, OutlinePaint::Fill(None), ColorPass::Paint)
    }

    /// Like [Self::draw_glyph_outlines], omitting monochrome outlines wholly
    /// outside an existing clip's bounds in local glyph coordinates. Supply
    /// a conservative enclosure of the clip. This does not install a clip:
    /// intersecting outlines, color layers and bitmaps are emitted in full.
    pub fn draw_glyph_outlines_in<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        bounds: crate::geom::Rect,
    ) -> Result<()> {
        self.outlines(
            id,
            size,
            glyphs,
            OutlinePaint::Fill(Some(bounds)),
            ColorPass::Paint,
        )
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
        self.outlines(
            id,
            size,
            glyphs,
            OutlinePaint::Stroke(stroke),
            ColorPass::BaseOutline,
        )
    }

    /// Stroke selectable horizontal or vertical text, optionally filling it first.
    ///
    /// Solid strokes use PDF text operators. Some viewers render patterned text
    /// strokes in black. For patterns, Yuba paints the stroke as paths and emits
    /// a single text run, invisible for stroke-only text. Color artwork is drawn
    /// once. Bitmap-only fonts cannot be stroked.
    ///
    /// A cloned iterator must yield the same positions and clusters. Use
    /// `glyphs.iter().copied()` to replay borrowed positions without copying
    /// the entire run. The solid path consumes the iterator only once.
    pub fn stroke_clustered_glyphs_with<'t, 's>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl Iterator<Item = (usize, Glyph<'t>)> + Clone,
        writing: WritingMode,
        stroke: impl Into<GlyphStroke<'s>>,
        fill: bool,
    ) -> Result<()> {
        let stroke = stroke.into();
        if let GlyphStroke::Solid(style) = stroke {
            let paint = if fill {
                GlyphPaint::FillStroke(style)
            } else {
                GlyphPaint::Stroke(style)
            };
            return self.draw_clustered_glyphs_with(id, size, glyphs, writing, paint);
        }
        let font = self
            .doc
            .fonts
            .get(id.slot)
            .filter(|f| f.id == id)
            .ok_or_else(|| invalid("unknown font"))?;
        if font.bitmap_only() {
            return Err(invalid("bitmap fonts cannot be stroked"));
        }
        stroke.prepare(self)?;
        let paint = if fill {
            GlyphPaint::Fill
        } else {
            GlyphPaint::Invisible
        };
        self.draw_clustered_glyphs_with(id, size, glyphs.clone(), writing, paint)?;
        self.outlines(
            id,
            size,
            glyphs.map(|(_, g)| g),
            OutlinePaint::Stroke(stroke),
            if fill {
                ColorPass::Skip
            } else {
                ColorPass::Paint
            },
        )
    }

    /// Stroke monochrome outlines without tracing the base outlines of
    /// color glyphs. Set `paint_color` for a stroke-only run. Clear it when
    /// a separate fill pass draws the artwork, to avoid doubling its opacity.
    /// Like [Self::stroke_glyph_outlines], this does not emit selectable text.
    pub fn stroke_mixed_glyph_outlines<'t, 's>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        stroke: impl Into<GlyphStroke<'s>>,
        paint_color: bool,
    ) -> Result<()> {
        let stroke = stroke.into();
        stroke.prepare(self)?;
        self.outlines(
            id,
            size,
            glyphs,
            OutlinePaint::Stroke(stroke),
            if paint_color {
                ColorPass::Paint
            } else {
                ColorPass::Skip
            },
        )
    }

    /// Expand each monochrome glyph stroke in page-local coordinates and
    /// fill it with the current nonstroking paint. This supports clipped
    /// miters and patterned strokes. The transform sets curve precision.
    /// Color glyphs are painted only when `paint_color` is set. Supply a
    /// separate visible or invisible text pass for extraction.
    pub fn fill_expanded_glyph_strokes<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        style: &crate::geom::Stroke,
        transform: Transform,
        paint_color: bool,
    ) -> Result<()> {
        let scale = crate::geom::stroke_scale(style, transform)?;
        self.outlines(
            id,
            size,
            glyphs,
            OutlinePaint::Expanded(style, scale),
            if paint_color {
                ColorPass::Paint
            } else {
                ColorPass::Skip
            },
        )
    }

    fn outlines<'t>(
        &mut self,
        id: FontId,
        size: f32,
        glyphs: impl IntoIterator<Item = Glyph<'t>>,
        paint: OutlinePaint<'_>,
        color: ColorPass,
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
        if font.bitmap_only() {
            if !matches!(paint, OutlinePaint::Fill(_)) {
                return Err(invalid("cannot stroke bitmap glyphs"));
            }
            return self.bitmap_copy(id, size, glyphs);
        }
        let layered = font.color.is_some() && color != ColorPass::BaseOutline;
        // Borrow the original bytes independently of page flushing.
        let data = font.data.clone();
        let face = face_instance(data.as_ref().as_ref(), font.index, &font.axes)?;
        let scale = size / f32::from(face.units_per_em());
        let mut outline = Outline::default();
        if let OutlinePaint::Stroke(style) = paint {
            style.apply(self.drawing.content.save_state());
        }
        for g in glyphs {
            self.before_glyph(&g, face.number_of_glyphs())?;
            if layered
                && let Some(artwork) = self
                    .color_glyph(id, g.id)
                    .inspect_err(|_| self.doc.writer.invalidate())?
            {
                if color == ColorPass::Paint {
                    self.paint_color_glyph(id, &artwork, size, g)
                        .inspect_err(|_| self.doc.writer.invalidate())?;
                }
                continue;
            }
            if face.outline_glyph(g.id, &mut outline).is_none() {
                outline.path.clear();
                continue;
            }
            let matrix = Transform::from_row(scale, 0., 0., scale, g.x, g.y);
            let Some(path) = outline.finish().and_then(|p| p.transform(matrix)) else {
                self.doc.writer.invalidate();
                return Err(invalid("invalid transformed glyph outline"));
            };
            if let OutlinePaint::Fill(Some(clip)) = paint {
                let ink = path.bounds();
                if ink.right() < clip.left()
                    || ink.left() > clip.right()
                    || ink.bottom() < clip.top()
                    || ink.top() > clip.bottom()
                {
                    outline.path = path.clear();
                    continue;
                }
            }
            let expanded;
            let shape = if let OutlinePaint::Expanded(style, scale) = paint {
                expanded = crate::geom::expand_stroke(&path, style, scale)
                    .inspect_err(|_| self.doc.writer.invalidate())?;
                &expanded
            } else {
                &path
            };
            crate::paint::CheckedPath::new(shape)
                .inspect_err(|_| self.doc.writer.invalidate())?
                .append(&mut self.drawing.content);
            if matches!(paint, OutlinePaint::Stroke(_)) {
                self.drawing.content.stroke();
            } else {
                self.drawing.content.fill_nonzero();
            }
            outline.path = path.clear();
        }
        if matches!(paint, OutlinePaint::Stroke(_)) {
            self.drawing.content.restore_state();
        }
        Ok(())
    }
}
