//! Single-colorant separation spaces.
use crate::{
    Document, Page,
    geom::Path,
    paint::{self, Color, FillRule, Stroke},
    writer::invalid,
};
use pdf_writer::{Name, Ref, writers::ColorSpace};
use std::{
    io::{Result, Write},
    sync::Arc,
};

/// A named printing ink or one of the two reserved separation names.
#[derive(Clone, Copy, Debug)]
pub enum Colorant<'a> {
    Named(&'a str),
    /// Apply the tint on every plate, e.g. for registration marks.
    All,
    /// Apply no ink.
    None,
}

/// A reusable separation with a single linear tint transform.
#[derive(Clone, Debug)]
pub struct SpotColor {
    owner: Arc<()>,
    id: Ref,
    resource: String,
}

impl SpotColor {
    pub(crate) fn reference(&self, doc: &Document<impl Write>) -> Result<Ref> {
        if !Arc::ptr_eq(&self.owner, &doc.owner) {
            return Err(invalid("ink belongs to another document"));
        }
        Ok(self.id)
    }
}

impl<W: Write> Document<W> {
    /// Define an ink and its full-tint alternate color. Each ink name must
    /// have one consistent alternate color throughout the document.
    pub fn register_spot(&mut self, colorant: Colorant<'_>, alternate: Color) -> Result<SpotColor> {
        let name = match colorant {
            Colorant::Named(name)
                if name.is_empty() || name.contains('\0') || matches!(name, "All" | "None") =>
            {
                return Err(invalid("invalid or reserved ink name"));
            }
            Colorant::Named(name) => name,
            Colorant::All => "All",
            Colorant::None => "None",
        };
        let id = if let Some(&(color, id)) = self.spots.get(name) {
            if color != alternate {
                return Err(invalid("conflicting alternate ink color"));
            }
            id
        } else {
            let id = self.reserve()?;
            let defaults = self.colors;
            let (values, n) = paint::samples(alternate);
            let paper = if n == 4 { 0. } else { 1. };
            self.object(id, |chunk| {
                let mut sep = chunk
                    .indirect(id)
                    .start::<ColorSpace>()
                    .separation(Name(name.as_bytes()));
                defaults.write(sep.alternate_color_space(), n);
                sep.tint_exponential()
                    .domain([0., 1.])
                    .c0(std::iter::repeat_n(paper, n))
                    .c1(values.into_iter().take(n).map(|v| f32::from(v) / 255.))
                    .n(1.);
            })?;
            self.spots.insert(name.to_owned(), (alternate, id));
            self.colors_locked = true;
            id
        };
        Ok(SpotColor {
            owner: self.owner.clone(),
            resource: format!("Ink{}", id.get()),
            id,
        })
    }
}

impl<W: Write> Page<'_, W> {
    fn use_spot<'s>(&mut self, ink: &'s SpotColor, tint: f32) -> Result<Name<'s>> {
        let id = ink.reference(self.doc)?;
        if !(0.0..=1.0).contains(&tint) {
            return Err(invalid("invalid ink tint"));
        }
        self.drawing.color_spaces.spots.insert(id);
        Ok(Name(ink.resource.as_bytes()))
    }

    /// Set the nonstroking ink, including text. Tints range from 0 to 1.
    pub fn set_fill_spot(&mut self, ink: &SpotColor, tint: f32) -> Result<()> {
        let name = self.use_spot(ink, tint)?;
        self.content()
            .set_fill_color_space(name)
            .set_fill_color([tint]);
        Ok(())
    }

    /// Set the stroking ink. Tints range from 0 to 1.
    pub fn set_stroke_spot(&mut self, ink: &SpotColor, tint: f32) -> Result<()> {
        let name = self.use_spot(ink, tint)?;
        self.content()
            .set_stroke_color_space(name)
            .set_stroke_color([tint]);
        Ok(())
    }

    /// Fill the path with ink while preserving the surrounding drawing state.
    pub fn fill_spot(
        &mut self,
        ink: &SpotColor,
        tint: f32,
        path: &Path,
        rule: FillRule,
    ) -> Result<()> {
        let path = paint::CheckedPath::new(path)?;
        let name = self.use_spot(ink, tint)?;
        let c = self.content();
        c.save_state()
            .set_fill_color_space(name)
            .set_fill_color([tint]);
        path.append(c);
        match rule {
            FillRule::NonZero => c.fill_nonzero(),
            FillRule::EvenOdd => c.fill_even_odd(),
        }
        .restore_state();
        Ok(())
    }

    /// Use the stroke geometry with the selected ink replacing the stroke color.
    pub fn stroke_spot(
        &mut self,
        ink: &SpotColor,
        tint: f32,
        path: &Path,
        stroke: &Stroke,
    ) -> Result<()> {
        stroke.validate()?;
        let path = paint::CheckedPath::new(path)?;
        let name = self.use_spot(ink, tint)?;
        let c = self.content();
        c.save_state()
            .set_stroke_color_space(name)
            .set_stroke_color([tint]);
        stroke.apply_style(c);
        path.append(c);
        c.stroke().restore_state();
        Ok(())
    }
}
