use crate::{
    Page,
    geom::{Path, Transform},
    page::Target,
    paint::{self, FillRule},
    writer::invalid,
};
use pdf_writer::{Name, Ref, types::ColorSpaceOperand};
use std::{
    io::{Result, Write},
    sync::Arc,
};

/// Reusable colored tiling or shading pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    owner: Arc<()>,
    id: Ref,
}
impl<W: Write> Page<'_, W> {
    /// Create a tile in the middle of a page or group. The tile has its own
    /// drawing state and resources. Its commands must fit in a single stream.
    /// Drawing errors invalidate the document because resources may be written.
    pub fn create_pattern(
        &mut self,
        bounds: crate::PageBox,
        step: [f32; 2],
        transform: Transform,
        draw: impl FnOnce(&mut Page<'_, W>) -> Result<()>,
    ) -> Result<Pattern> {
        validate(step, transform)?;
        let settings = crate::PageSettings::new(bounds);
        settings.validate()?;
        let mut tile = Page::new(self.doc, settings);
        tile.nested = true;
        draw(&mut tile)
            .and_then(|()| tile.finish_as_pattern(step[0], step[1], transform))
            .inspect_err(|_| self.doc.writer.invalidate())
    }

    /// Close the drawing opened by [Self::begin_group] as a tiling pattern.
    /// The group's bounds clip the tile. The transform maps tile coordinates
    /// into default user space. No intermediate form is created.
    ///
    /// Invalid geometry and structural tags leave the group open. Tag the
    /// placement in the parent instead of the repeated contents.
    pub fn end_group_as_pattern(
        &mut self,
        step: [f32; 2],
        transform: Transform,
    ) -> Result<Pattern> {
        validate(step, transform)?;
        self.check_tile()?;
        self.take_group()?
            .write_tile(step, transform)
            .inspect_err(|_| self.doc.writer.invalidate())
    }

    fn check_tile(&self) -> Result<()> {
        let marks = &self.drawing.marks;
        marks.validate(false, false)?;
        if marks.tagged_child {
            return Err(invalid("tagged group cannot be repeated in a pattern"));
        }
        Ok(())
    }

    /// Write a single tile clipped to the media box, without creating a page.
    /// Steps specify the nonzero spacing between tile origins in pattern space.
    /// The matrix maps pattern space into default user space.
    pub fn finish_as_pattern(
        self,
        x_step: f32,
        y_step: f32,
        transform: Transform,
    ) -> Result<Pattern> {
        let step = [x_step, y_step];
        validate(step, transform)?;
        self.check_tile()?;
        self.write_tile(step, transform)
    }

    fn write_tile(self, step: [f32; 2], transform: Transform) -> Result<Pattern> {
        let id = self.doc.reserve()?;
        let owner = self.doc.owner.clone();
        self.emit(
            Target::Tile {
                id,
                step,
                matrix: paint::matrix(transform),
            },
            |_| {},
        )?;
        Ok(Pattern { owner, id })
    }
    /// Map a registered gradient into default user space for filling or stroking.
    /// Include the current transformation in this matrix to follow a local path.
    /// A sweep has unit radius around its center before the transform.
    pub fn gradient_pattern(
        &mut self,
        gradient: crate::GradientId,
        transform: Transform,
    ) -> Result<Pattern> {
        let (shading_id, center) = gradient.resolve(self.doc)?;
        let transform = match center {
            Some([x, y]) => transform.pre_translate(x, y),
            None => transform,
        };
        validate_matrix(transform)?;
        let id = if let Some((_, id)) = self
            .doc
            .gradient_patterns
            .get(&shading_id)
            .copied()
            .filter(|(t, _)| *t == transform)
        {
            id
        } else {
            let id = self.doc.reserve()?;
            self.doc.object(id, |chunk| {
                chunk
                    .shading_pattern(id)
                    .shading_ref(shading_id)
                    .matrix(paint::matrix(transform));
            })?;
            self.doc
                .gradient_patterns
                .insert(shading_id, (transform, id));
            id
        };
        Ok(Pattern {
            owner: self.doc.owner.clone(),
            id,
        })
    }

    /// Stroke with a tiling or shading pattern in place of the stroke color.
    pub fn stroke_pattern(
        &mut self,
        pattern: &Pattern,
        path: &Path,
        stroke: &paint::Stroke,
    ) -> Result<()> {
        stroke.validate()?;
        self.use_pattern(pattern)?;
        let c = &mut self.drawing.content;
        pattern.apply_stroke(c.save_state());
        stroke.apply_style(c);
        paint::append(c, path);
        c.stroke().restore_state();
        Ok(())
    }

    pub(crate) fn use_pattern(&mut self, pattern: &Pattern) -> Result<()> {
        if !Arc::ptr_eq(&self.doc.owner, &pattern.owner) {
            return Err(invalid("pattern belongs to another document"));
        }
        self.drawing.patterns.insert(pattern.id);
        Ok(())
    }
    /// Select a pattern as the current nonstroking paint, including for text.
    /// Use save_state and restore_state to scope this change.
    pub fn set_fill_pattern(&mut self, pattern: &Pattern) -> Result<()> {
        self.use_pattern(pattern)?;
        pattern.apply_fill(&mut self.drawing.content);
        Ok(())
    }

    /// Fill a rectangle with a tiling or shading pattern without building
    /// a path buffer. The current nonstroking paint is restored afterwards.
    pub fn fill_pattern_rect(&mut self, pattern: &Pattern, rect: crate::geom::Rect) -> Result<()> {
        if ![rect.x(), rect.y(), rect.width(), rect.height()]
            .into_iter()
            .all(crate::writer::encodable_coordinate)
        {
            return Err(invalid("invalid pattern rectangle"));
        }
        self.use_pattern(pattern)?;
        let c = &mut self.drawing.content;
        pattern.apply_fill(c.save_state());
        c.rect(rect.x(), rect.y(), rect.width(), rect.height())
            .fill_nonzero()
            .restore_state();
        Ok(())
    }

    /// Fill a path with a pattern defined earlier in this document.
    pub fn fill_pattern(&mut self, pattern: &Pattern, path: &Path, rule: FillRule) -> Result<()> {
        self.use_pattern(pattern)?;
        pattern.apply_fill(self.drawing.content.save_state());
        paint::append(&mut self.drawing.content, path);
        match rule {
            FillRule::EvenOdd => self.drawing.content.fill_even_odd(),
            FillRule::NonZero => self.drawing.content.fill_nonzero(),
        }
        .restore_state();
        Ok(())
    }
}

fn validate([x_step, y_step]: [f32; 2], transform: Transform) -> Result<()> {
    if [x_step, y_step]
        .iter()
        .any(|v| !crate::writer::encodable_coordinate(*v) || *v == 0.)
    {
        return Err(invalid("invalid pattern spacing"));
    }
    validate_matrix(transform)
}
fn validate_matrix(transform: Transform) -> Result<()> {
    if !paint::encodable_matrix(transform) || !transform.invert().is_some_and(|t| t.is_finite()) {
        return Err(invalid("invalid pattern transform"));
    }
    Ok(())
}

impl Pattern {
    fn apply_fill(&self, content: &mut pdf_writer::Content) {
        content
            .set_fill_color_space(ColorSpaceOperand::Pattern)
            .set_fill_pattern([], Name(format!("P{}", self.id.get()).as_bytes()));
    }
    pub(crate) fn apply_stroke(&self, content: &mut pdf_writer::Content) {
        content
            .set_stroke_color_space(ColorSpaceOperand::Pattern)
            .set_stroke_pattern([], Name(format!("P{}", self.id.get()).as_bytes()));
    }
}
