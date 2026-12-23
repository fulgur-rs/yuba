use super::*;
use crate::{Gradient, GradientSpread, paint::Color};
use read_fonts::tables::colr::Extend;

#[derive(Clone, Copy)]
struct Stop {
    offset: f32,
    rgb: [u8; 3],
    alpha: f32,
}

pub(super) enum Opacity {
    Uniform(f32),
    Gradient(Vec<(f32, Color)>),
}

pub(super) enum Brush<'a> {
    Solid(Option<&'a ColorRecord>, f32),
    Gradient {
        shape: Gradient,
        spread: GradientSpread,
        stops: Vec<(f32, Color)>,
        alpha: Opacity,
        period: Option<std::ops::Range<f32>>,
    },
}

pub(super) fn resolve<'a>(
    paint: Paint<'_>,
    palette: &mut Palette<'a>,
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

    for stop in records {
        let alpha = stop.alpha().to_f32().clamp(0., 1.);
        let (rgb, opacity) = if let Some(c) = palette.color(stop.palette_index())? {
            ([c.red(), c.green(), c.blue()], f32::from(c.alpha()) / 255.)
        } else if alpha == 0. {
            ([0; 3], 0.)
        } else {
            palette.used_foreground = true;
            (palette.foreground, 1.)
        };
        stops.push(Stop {
            offset: stop.stop_offset().to_f32(),
            rgb,
            alpha: alpha * opacity,
        });
    }
    if stops.iter().all(|s| s.alpha == 0.) {
        return Ok(None);
    }
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let lo = stops[0].offset;
    let hi = stops.last().unwrap().offset;
    if lo == hi {
        return Err(unsupported("unsupported constant COLR color line"));
    }
    for stop in &mut stops {
        stop.offset = (stop.offset - lo) / (hi - lo);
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
                for stop in &mut stops {
                    stop.offset = 1. - stop.offset;
                }
            }
            if spread == GradientSpread::Pad {
                if arc[0] < 0. || arc[1] > 1. {
                    return Err(unsupported("unsupported COLR sweep outside one turn"));
                }
                for stop in &mut stops {
                    stop.offset = arc[0] + stop.offset * (arc[1] - arc[0]);
                }
                *left = left
                    .checked_sub(usize::from(arc[0] > 0.) + usize::from(arc[1] < 1.))
                    .ok_or_else(|| invalid("COLR padding exceeds stop budget"))?;
                if arc[0] > 0. {
                    stops.insert(
                        0,
                        Stop {
                            offset: 0.,
                            ..stops[0]
                        },
                    );
                }
                if arc[1] < 1. {
                    stops.push(Stop {
                        offset: 1.,
                        ..*stops.last().unwrap()
                    });
                }
            } else if arc[0] == arc[1] {
                return Ok(None);
            } else {
                period = Some(arc[0]..arc[1]);
            }
        }
    }
    let alpha = if stops.iter().all(|s| s.alpha == stops[0].alpha) {
        Opacity::Uniform(stops[0].alpha)
    } else {
        Opacity::Gradient(
            stops
                .iter()
                .map(|s| {
                    // Match the RGB mask group even with a custom gray profile.
                    let v = (s.alpha * 255.).round() as u8;
                    (s.offset, Color::Rgb(v, v, v))
                })
                .collect(),
        )
    };
    let stops = linear_light(&stops, left)?;
    Ok(Some(Brush::Gradient {
        shape,
        spread,
        stops,
        alpha,
        period,
    }))
}

impl Brush<'_> {
    pub(super) fn draw<W: Write>(
        self,
        page: &mut Page<'_, W>,
        group: &Group,
        bounds: Rect,
        masks: &mut HashMap<(Ref, crate::GradientId), Group>,
    ) -> Result<()> {
        match self {
            Self::Solid(c, a) => page.paint_layer(group, c, a),
            Self::Gradient {
                shape,
                spread,
                stops,
                alpha,
                period,
            } => {
                let rect = crate::geom::Rect::from_ltrb(bounds.x1, bounds.y1, bounds.x2, bounds.y2)
                    .ok_or_else(|| invalid("invalid COLR bounds"))?;
                let register = |page: &mut Page<'_, W>, colors: &[(f32, Color)]| {
                    if let Some(range) = period.clone() {
                        page.doc.register_periodic_gradient(
                            shape,
                            range,
                            colors,
                            spread == GradientSpread::Reflect,
                        )
                    } else {
                        page.doc
                            .register_gradient_with_spread(shape, colors, spread, rect)
                    }
                };
                let id = register(page, &stops)?;
                let path = crate::geom::PathBuilder::from_rect(rect);
                let rule = crate::paint::FillRule::NonZero;
                // A PDF graphics state has one soft mask. Intersect the
                // opacity field with the cached outline in its own form.
                let outline = Transparency {
                    mask: Some((group.clone(), crate::MaskType::Alpha)),
                    ..Default::default()
                };
                let style = match alpha {
                    Opacity::Uniform(a) => Transparency {
                        mask: outline.mask,
                        ..Transparency::opacity(a)
                    },
                    Opacity::Gradient(gray) => {
                        let opacity = register(page, &gray)?;
                        let mask = match masks.entry((group.id, opacity)) {
                            std::collections::hash_map::Entry::Occupied(e) => e.get().clone(),
                            std::collections::hash_map::Entry::Vacant(e) => {
                                page.begin_group(bounds)?;
                                page.with_transparency(outline, |p| {
                                    p.fill_gradient(opacity, &path, rule)
                                })?;
                                e.insert(page.end_group(Default::default())?).clone()
                            }
                        };
                        Transparency {
                            mask: Some((mask, crate::MaskType::Luminosity)),
                            ..Default::default()
                        }
                    }
                };
                page.with_transparency(style, |p| p.fill_gradient(id, &path, rule))
            }
        }
    }
}

// CPAL specifies linear-light interpolation. Approximate the sRGB transfer
// curve with segments, charging each added stop to the same expansion budget.
fn linear_light(stops: &[Stop], left: &mut usize) -> Result<Vec<(f32, Color)>> {
    fn decode(rgb: [u8; 3]) -> [f32; 3] {
        rgb.map(|v| {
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
    let mut pending = Vec::new();
    for pair in stops.windows(2) {
        let [first, last] = [pair[0], pair[1]];
        // A zero-alpha endpoint has the limiting hue of the other
        // endpoint. At an interior transparent stop the hues may differ.
        let mut from = if first.alpha == 0. {
            last.rgb
        } else {
            first.rgb
        };
        let to = if last.alpha == 0. {
            first.rgb
        } else {
            last.rgb
        };
        let mut start = first.offset;
        let color = Color::Rgb(from[0], from[1], from[2]);
        if out.is_empty() {
            out.push((start, color));
        } else if first.alpha == 0. && out.last().unwrap().1 != color {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| invalid("COLR interpolation exceeds stop budget"))?;
            out.push((start, color));
        }
        let mut a = decode(from);
        let mut opacity = first.alpha;
        pending.push((last.offset, decode(to), to, last.alpha));
        while let Some(&(end, b, to, alpha)) = pending.last() {
            let mid = (start + end) * 0.5;
            // Interpolate premultiplied components and divide by the
            // interpolated alpha. Common weight factors cancel.
            let mix = |x: f32, y: f32| {
                let (x, y) = (x * opacity, y * alpha);
                if x + y == 0. {
                    a
                } else {
                    std::array::from_fn(|i| (a[i] * x + b[i] * y) / (x + y))
                }
            };
            let half = mix(1., 1.);
            let sample = encode(half);
            let needs_split = |sample: [u8; 3], x: i16, y: i16| {
                (0..3).any(|i| {
                    ((x + y) * i16::from(sample[i]) - x * i16::from(from[i]) - y * i16::from(to[i]))
                        .abs()
                        > x + y
                })
            };
            // With varying opacity the two transfer curves may cancel at
            // the midpoint. Also sample each side of a possible inflection.
            if mid > start
                && mid < end
                && (needs_split(sample, 1, 1)
                    || opacity != alpha
                        && from != to
                        && (needs_split(encode(mix(3., 1.)), 3, 1)
                            || needs_split(encode(mix(1., 3.)), 1, 3)))
            {
                *left = left
                    .checked_sub(1)
                    .ok_or_else(|| invalid("COLR interpolation exceeds stop budget"))?;
                pending.push((mid, half, sample, (opacity + alpha) * 0.5));
            } else {
                pending.pop();
                out.push((end, Color::Rgb(to[0], to[1], to[2])));
                (start, a, from, opacity) = (end, b, to, alpha);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_can_hide_transfer_curve_error_at_the_midpoint() {
        let stops = [
            Stop {
                offset: 0.,
                rgb: [255; 3],
                alpha: 0.272,
            },
            Stop {
                offset: 1.,
                rgb: [0; 3],
                alpha: 1.,
            },
        ];
        let colors = linear_light(&stops, &mut 1000).unwrap();
        // The encoded midpoint is 128, as it would be with no subdivision.
        // At 75%, linear red is .068/.818, which encodes to about 81.
        let pair = colors
            .windows(2)
            .find(|p| p[0].0 <= 0.75 && 0.75 <= p[1].0)
            .unwrap();
        let [(x, Color::Rgb(a, _, _)), (y, Color::Rgb(b, _, _))] = pair else {
            panic!()
        };
        let value = *a as f32 + (*b as f32 - *a as f32) * (0.75 - x) / (y - x);
        assert!((value - 81.).abs() <= 2., "{value}");
    }
}
