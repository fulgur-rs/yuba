use super::*;
use crate::{Gradient, GradientSpread, paint::Color};
use read_fonts::tables::colr::Extend;

pub(super) enum Brush<'a> {
    Solid(Option<&'a ColorRecord>, f32),
    Gradient {
        shape: Gradient,
        spread: GradientSpread,
        stops: Vec<(f32, Color)>,
        alpha: f32,
        period: Option<std::ops::Range<f32>>,
    },
}

pub(super) fn resolve<'a>(
    paint: Paint<'_>,
    palette: &Palette<'a>,
    left: &mut usize,
) -> Result<Option<Brush<'a>>> {
    *left = left
        .checked_sub(1)
        .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
    let mut angles = None;
    let (mut shape, line) = match paint {
        Paint::Solid(s) => {
            let c = palette.color(s.palette_index())?;
            let a = s.alpha().to_f32().clamp(0., 1.);
            return Ok((a > 0. && c.is_none_or(|v| v.alpha() > 0)).then_some(Brush::Solid(c, a)));
        }
        Paint::SweepGradient(g) => {
            // OpenType stores half-turns biased by -1. PDF samples
            // the positive x axis first and covers exactly one turn.
            angles = Some([
                (g.start_angle().to_f32() + 1.) * 0.5,
                (g.end_angle().to_f32() + 1.) * 0.5,
            ]);
            (
                Gradient::Sweep([
                    g.center_x().to_i16().into(),
                    g.center_y().to_i16().into(),
                    0.,
                ]),
                g.color_line().map_err(bad)?,
            )
        }
        Paint::LinearGradient(g) => {
            // Project p1 onto the normal of p0-p2. The projection can be
            // small compared to the original coordinates, so use f64.
            let x = f64::from(g.x0().to_i16());
            let y = f64::from(g.y0().to_i16());
            let nx = f64::from(g.y2().to_i16()) - y;
            let ny = x - f64::from(g.x2().to_i16());
            let dot = (f64::from(g.x1().to_i16()) - x) * nx + (f64::from(g.y1().to_i16()) - y) * ny;
            if dot == 0. {
                return Ok(None);
            }
            let scale = dot / (nx * nx + ny * ny);
            (
                Gradient::Linear([
                    x as f32,
                    y as f32,
                    (x + nx * scale) as f32,
                    (y + ny * scale) as f32,
                ]),
                g.color_line().map_err(bad)?,
            )
        }
        Paint::RadialGradient(g) => (
            Gradient::Radial([
                g.x0().to_i16().into(),
                g.y0().to_i16().into(),
                g.radius0().to_u16().into(),
                g.x1().to_i16().into(),
                g.y1().to_i16().into(),
                g.radius1().to_u16().into(),
            ]),
            g.color_line().map_err(bad)?,
        ),
        _ => return Err(unsupported("unsupported COLR glyph brush")),
    };
    if let Gradient::Radial(v) = shape
        && (v[..3] == v[3..] || (v[2] == 0. && v[5] == 0.))
    {
        return Ok(None);
    }
    let spread = match line.extend() {
        Extend::Pad => GradientSpread::Pad,
        Extend::Repeat => GradientSpread::Repeat,
        Extend::Reflect => GradientSpread::Reflect,
        _ => return Err(invalid("invalid COLR extend mode")),
    };
    let records = line.color_stops();
    *left = left
        .checked_sub(records.len())
        .ok_or_else(|| invalid("COLR glyph exceeds stop budget"))?;
    let mut stops = Vec::with_capacity(records.len());
    let mut alpha = None;
    for stop in records {
        let c = palette
            .color(stop.palette_index())?
            .ok_or_else(|| unsupported("unsupported COLR foreground stop"))?;
        let a = stop.alpha().to_f32().clamp(0., 1.) * f32::from(c.alpha()) / 255.;
        if alpha.replace(a).is_some_and(|prev| prev != a) {
            return Err(unsupported("unsupported COLR varying gradient alpha"));
        }
        stops.push((
            stop.stop_offset().to_f32(),
            Color::Rgb(c.red(), c.green(), c.blue()),
        ));
    }
    let Some(a) = alpha.filter(|a| *a > 0.) else {
        return Ok(None);
    };
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let lo = stops[0].0;
    let hi = stops.last().unwrap().0;
    if lo == hi {
        return Err(unsupported("unsupported constant COLR color line"));
    }
    for (offset, _) in &mut stops {
        *offset = (*offset - lo) / (hi - lo);
    }
    let remap = |coords: &mut [f32]| {
        let (start, end) = coords.split_at_mut(coords.len() / 2);
        for (x, y) in start.iter_mut().zip(end) {
            let delta = *y - *x;
            *y = *x + hi * delta;
            *x += lo * delta;
        }
    };
    let mut period = None;
    match &mut shape {
        Gradient::Linear(v) => remap(v),
        Gradient::Radial(v) => remap(v),
        Gradient::Sweep(_) => {
            let mut arc = angles.unwrap();
            remap(&mut arc);
            if arc[0] > arc[1] {
                arc.reverse();
                stops.reverse();
                for (t, _) in &mut stops {
                    *t = 1. - *t;
                }
            }
            if spread == GradientSpread::Pad {
                if arc[0] < 0. || arc[1] > 1. {
                    return Err(unsupported("unsupported COLR sweep outside one turn"));
                }
                for (t, _) in &mut stops {
                    *t = arc[0] + *t * (arc[1] - arc[0]);
                }
                *left = left
                    .checked_sub(usize::from(arc[0] > 0.) + usize::from(arc[1] < 1.))
                    .ok_or_else(|| invalid("COLR padding exceeds stop budget"))?;
                if arc[0] > 0. {
                    stops.insert(0, (0., stops[0].1));
                }
                if arc[1] < 1. {
                    stops.push((1., stops.last().unwrap().1));
                }
            } else if arc[0] == arc[1] {
                return Ok(None);
            } else {
                period = Some(arc[0]..arc[1]);
            }
        }
    }
    let stops = linear_light(&stops, left)?;
    Ok(Some(Brush::Gradient {
        shape,
        spread,
        stops,
        alpha: a,
        period,
    }))
}

impl Brush<'_> {
    pub(super) fn draw<W: Write>(
        self,
        page: &mut Page<'_, W>,
        group: &Group,
        bounds: Rect,
    ) -> Result<()> {
        match self {
            Self::Solid(c, a) => page.paint_layer(group, c, a),
            Self::Gradient {
                shape,
                spread,
                stops,
                alpha: a,
                period,
            } => {
                let rect = crate::geom::Rect::from_ltrb(bounds.x1, bounds.y1, bounds.x2, bounds.y2)
                    .ok_or_else(|| invalid("invalid COLR bounds"))?;
                let id = if let Some(range) = period {
                    page.doc.register_periodic_gradient(
                        shape,
                        range,
                        &stops,
                        spread == GradientSpread::Reflect,
                    )?
                } else {
                    page.doc
                        .register_gradient_with_spread(shape, &stops, spread, rect)?
                };
                // Paint the shading in glyph space. Inheriting a pattern
                // across a form boundary gives inconsistent origins in readers.
                page.with_transparency(
                    Transparency {
                        mask: Some((group.clone(), crate::MaskType::Alpha)),
                        ..Transparency::opacity(a)
                    },
                    |p| {
                        p.fill_gradient(
                            id,
                            &crate::geom::PathBuilder::from_rect(rect),
                            crate::paint::FillRule::NonZero,
                        )
                    },
                )
            }
        }
    }
}

// CPAL specifies linear-light interpolation. Approximate the sRGB transfer
// curve with segments, charging each added stop to the same expansion budget.
fn linear_light(stops: &[(f32, Color)], left: &mut usize) -> Result<Vec<(f32, Color)>> {
    fn decode(c: Color) -> [f32; 3] {
        let Color::Rgb(r, g, b) = c else {
            unreachable!()
        };
        [r, g, b].map(|v| {
            let x = f32::from(v) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
    }
    fn encode(rgb: [f32; 3]) -> [u8; 3] {
        rgb.map(|x| {
            let v = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            };
            (v * 255.).round() as u8
        })
    }
    let mut out = Vec::with_capacity(stops.len());
    out.push(stops[0]);
    let mut pending = Vec::new();
    for pair in stops.windows(2) {
        let (mut start, c) = pair[0];
        let mut a = decode(c);
        let mut from = encode(a);
        let (end, c) = pair[1];
        let b = decode(c);
        pending.push((end, b, encode(b)));
        while let Some(&(end, b, to)) = pending.last() {
            let mid = (start + end) * 0.5;
            let half = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
            let sample = encode(half);
            if mid > start
                && mid < end
                && (0..3).any(|i| {
                    (2 * i16::from(sample[i]) - i16::from(from[i]) - i16::from(to[i])).abs() > 2
                })
            {
                *left = left
                    .checked_sub(1)
                    .ok_or_else(|| invalid("COLR interpolation exceeds stop budget"))?;
                pending.push((mid, half, sample));
            } else {
                pending.pop();
                out.push((end, Color::Rgb(to[0], to[1], to[2])));
                (start, a, from) = (end, b, to);
            }
        }
    }
    Ok(out)
}

impl Brush<'_> {
    pub(super) fn check(&self, bounds: Rect) -> Result<()> {
        if let Self::Gradient {
            shape,
            spread,
            stops,
            ..
        } = self
        {
            let rect = crate::geom::Rect::from_ltrb(bounds.x1, bounds.y1, bounds.x2, bounds.y2)
                .ok_or_else(|| invalid("invalid COLR bounds"))?;
            crate::gradient::check_gradient(*shape, stops, *spread, rect)
                .map_err(|_| unsupported("unsupported COLR gradient geometry or stops"))?;
        }
        Ok(())
    }
}
