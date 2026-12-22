use crate::{
    Document, Page,
    geom::Path,
    paint::{self, Color, FillRule},
    writer::invalid,
};
use pdf_writer::{Name, types::FunctionShadingType};
use std::io::{Result, Write};

/// Gradient geometry in the current PDF coordinate system.
/// Both endpoint colors extend beyond the parameter interval.
#[derive(Clone, Copy, Debug)]
pub enum Gradient {
    /// Start and end points [x0, y0, x1, y1].
    Linear([f32; 4]),
    /// Start and end circles [x0, y0, r0, x1, y1, r1].
    Radial([f32; 6]),
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct GradientId([u8; 32]);

fn samples(color: Color) -> ([u8; 4], usize) {
    match color {
        Color::Gray(g) => ([g, 0, 0, 0], 1),
        Color::Rgb(r, g, b) => ([r, g, b, 0], 3),
        Color::Cmyk(c, m, y, k) => ([c, m, y, k], 4),
    }
}
fn components(color: Color) -> impl Iterator<Item = f32> {
    let (values, n) = samples(color);
    values.into_iter().take(n).map(|v| f32::from(v) / 255.)
}
impl<W: Write> Document<W> {
    /// Register a gradient with strictly increasing stops from 0 to 1.
    /// All stops must use the same device color space.
    pub fn register_gradient(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        let (kind, coords): (FunctionShadingType, &[f32]) = match &shape {
            Gradient::Linear(v) if v[..2] != v[2..] => (FunctionShadingType::Axial, v),
            Gradient::Radial(v)
                if v[..3] != v[3..] && v[2] >= 0. && v[5] >= 0. && (v[2] > 0. || v[5] > 0.) =>
            {
                (FunctionShadingType::Radial, v)
            }
            _ => return Err(invalid("degenerate gradient")),
        };
        if !coords.iter().all(|v| v.is_finite())
            || stops.len() < 2
            || stops[0].0 != 0.
            || stops.last().unwrap().0 != 1.
        {
            return Err(invalid("invalid gradient coordinates or endpoints"));
        }
        let count = samples(stops[0].1).1;
        let mut hash = blake3::Hasher::new();
        hash.update(&[coords.len() as u8, count as u8]);
        for v in coords {
            hash.update(&v.to_le_bytes());
        }
        let mut previous = -1.;
        for &(offset, color) in stops {
            let (bytes, n) = samples(color);
            if !offset.is_finite() || offset <= previous || n != count {
                return Err(invalid("inconsistent gradient stops"));
            }
            previous = offset;
            hash.update(&offset.to_le_bytes()).update(&bytes);
        }
        let key = GradientId(hash.finalize().into());
        if self.gradients.contains_key(&key) {
            return Ok(key);
        }
        let mut segments = Vec::with_capacity(stops.len() - 1);
        for pair in stops.windows(2) {
            let id = self.reserve()?;
            self.object(id, |chunk| {
                chunk
                    .exponential_function(id)
                    .domain([0., 1.])
                    .c0(components(pair[0].1))
                    .c1(components(pair[1].1))
                    .n(1.);
            })?;
            segments.push(id);
        }
        let function = if segments.len() == 1 {
            segments[0]
        } else {
            let id = self.reserve()?;
            self.object(id, |chunk| {
                chunk
                    .stitching_function(id)
                    .domain([0., 1.])
                    .functions(segments.iter().copied())
                    .bounds(stops[1..stops.len() - 1].iter().map(|s| s.0))
                    .encode(segments.iter().flat_map(|_| [0., 1.]));
            })?;
            id
        };
        let id = self.reserve()?;
        self.object(id, |chunk| {
            let mut shading = chunk.function_shading(id);
            shading
                .shading_type(kind)
                .coords(coords.iter().copied())
                .function(function)
                .extend([true, true]);
            match count {
                1 => shading.color_space().device_gray(),
                3 => shading.color_space().device_rgb(),
                _ => shading.color_space().device_cmyk(),
            }
        })?;
        self.gradients.insert(key, id);
        Ok(key)
    }
}

impl<W: Write> Page<'_, W> {
    /// Clip a shading to a path without changing the surrounding graphics state.
    pub fn fill_gradient(
        &mut self,
        gradient: GradientId,
        path: &Path,
        rule: FillRule,
    ) -> Result<()> {
        let id = *self
            .doc
            .gradients
            .get(&gradient)
            .ok_or_else(|| invalid("unregistered gradient"))?;
        self.shadings.insert(id);
        self.content.save_state();
        paint::append(&mut self.content, path);
        match rule {
            FillRule::EvenOdd => self.content.clip_even_odd(),
            FillRule::NonZero => self.content.clip_nonzero(),
        }
        .end_path()
        .shading(Name(format!("Sh{}", id.get()).as_bytes()))
        .restore_state();
        Ok(())
    }
}
