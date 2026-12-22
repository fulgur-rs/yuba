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

/// Reusable colored tiling pattern with its own resources.
#[derive(Clone, Debug)]
pub struct Pattern {
    owner: Arc<()>,
    id: Ref,
}
impl<W: Write> Page<'_, W> {
    /// Write a single tile clipped to the media box, without creating a page.
    /// Steps specify the nonzero spacing between tile origins in pattern space.
    /// The matrix maps pattern space into default user space.
    pub fn finish_as_pattern(
        self,
        x_step: f32,
        y_step: f32,
        transform: Transform,
    ) -> Result<Pattern> {
        if [x_step, y_step].iter().any(|v| !v.is_finite() || *v == 0.)
            || !transform.is_finite()
            || !transform.invert().is_some_and(|t| t.is_finite())
        {
            return Err(invalid("invalid pattern spacing or transform"));
        }
        let id = self.doc.reserve()?;
        let owner = self.doc.owner.clone();
        self.emit(
            Target::Tile {
                id,
                step: [x_step, y_step],
                matrix: paint::matrix(transform),
            },
            |_| {},
        )?;
        Ok(Pattern { owner, id })
    }
    /// Fill a path with a pattern defined earlier in this document.
    pub fn fill_pattern(&mut self, pattern: &Pattern, path: &Path, rule: FillRule) -> Result<()> {
        if !Arc::ptr_eq(&self.doc.owner, &pattern.owner) {
            return Err(invalid("pattern belongs to another document"));
        }
        self.drawing.patterns.insert(pattern.id);
        self.drawing
            .content
            .save_state()
            .set_fill_color_space(ColorSpaceOperand::Pattern)
            .set_fill_pattern([], Name(format!("P{}", pattern.id.get()).as_bytes()));
        paint::append(&mut self.drawing.content, path);
        match rule {
            FillRule::EvenOdd => self.drawing.content.fill_even_odd(),
            FillRule::NonZero => self.drawing.content.fill_nonzero(),
        }
        .restore_state();
        Ok(())
    }
}
