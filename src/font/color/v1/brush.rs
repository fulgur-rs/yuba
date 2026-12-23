use super::*;
use crate::{Gradient, GradientSpread, paint::Color};
use read_fonts::tables::colr::{ColorLine, Extend, VarColorLine};

enum Line<'a> {
    Static(ColorLine<'a>),
    Variable(VarColorLine<'a>),
}

fn linear([x, y, x1, y1, x2, y2]: [f32; 6]) -> Option<Gradient> {
    // Project p1 onto the normal of p0-p2. The projection can be
    // small compared to the original coordinates, so use f64.
    let [x, y, x1, y1, x2, y2] = [x, y, x1, y1, x2, y2].map(f64::from);
    let nx = y2 - y;
    let ny = x - x2;
    let dot = (x1 - x) * nx + (y1 - y) * ny;
    if dot == 0. {
        return None;
    }
    let scale = dot / (nx * nx + ny * ny);
    Some(Gradient::Linear([
        x as f32,
        y as f32,
        (x + nx * scale) as f32,
        (y + ny * scale) as f32,
    ]))
}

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
    colr: &mut Instance<'_>,
    palette: &mut Palette<'a>,
    left: &mut usize,
) -> Result<Option<Brush<'a>>> {
    *left = left
        .checked_sub(1)
        .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
    let mut angles = None;
    let (mut shape, line) = match paint {
        Paint::VarSolid(s) => {
            let [delta] = colr.deltas(s.var_index_base())?;
            let c = palette.color(s.palette_index())?;
            let a = s.alpha().apply_float_delta(delta).clamp(0., 1.);
            return Ok((a > 0. && c.is_none_or(|v| v.alpha() > 0)).then_some(Brush::Solid(c, a)));
        }
        Paint::Solid(s) => {
            let c = palette.color(s.palette_index())?;
            let a = s.alpha().to_f32().clamp(0., 1.);
            return Ok((a > 0. && c.is_none_or(|v| v.alpha() > 0)).then_some(Brush::Solid(c, a)));
        }
        Paint::SweepGradient(g) => {
            angles = Some([g.start_angle().to_f32(), g.end_angle().to_f32()]);
            (
                Gradient::Sweep([
                    g.center_x().to_i16().into(),
                    g.center_y().to_i16().into(),
                    0.,
                ]),
                Line::Static(g.color_line().map_err(bad)?),
            )
        }
        Paint::VarSweepGradient(g) => {
            let [x, y, start, end] = colr.deltas(g.var_index_base())?;
            angles = Some([
                g.start_angle().apply_float_delta(start),
                g.end_angle().apply_float_delta(end),
            ]);
            (
                Gradient::Sweep([
                    g.center_x().apply_float_delta(x),
                    g.center_y().apply_float_delta(y),
                    0.,
                ]),
                Line::Variable(g.color_line().map_err(bad)?),
            )
        }
        Paint::LinearGradient(g) => {
            let Some(shape) = linear(
                [g.x0(), g.y0(), g.x1(), g.y1(), g.x2(), g.y2()].map(|v| f32::from(v.to_i16())),
            ) else {
                return Ok(None);
            };
            (shape, Line::Static(g.color_line().map_err(bad)?))
        }
        Paint::VarLinearGradient(g) => {
            let [a, b, c, d, e, f] = colr.deltas(g.var_index_base())?;
            let Some(shape) = linear([
                g.x0().apply_float_delta(a),
                g.y0().apply_float_delta(b),
                g.x1().apply_float_delta(c),
                g.y1().apply_float_delta(d),
                g.x2().apply_float_delta(e),
                g.y2().apply_float_delta(f),
            ]) else {
                return Ok(None);
            };
            (shape, Line::Variable(g.color_line().map_err(bad)?))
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
            Line::Static(g.color_line().map_err(bad)?),
        ),
        Paint::VarRadialGradient(g) => {
            let [a, b, c, d, e, f] = colr.deltas(g.var_index_base())?;
            (
                Gradient::Radial([
                    g.x0().apply_float_delta(a),
                    g.y0().apply_float_delta(b),
                    g.radius0().apply_float_delta(c),
                    g.x1().apply_float_delta(d),
                    g.y1().apply_float_delta(e),
                    g.radius1().apply_float_delta(f),
                ]),
                Line::Variable(g.color_line().map_err(bad)?),
            )
        }
        _ => return Err(unsupported("unsupported COLR glyph brush")),
    };
    if let Gradient::Radial(v) = shape
        && (v[..3] == v[3..] || (v[2] <= 0. && v[2] == v[5]))
    {
        return Ok(None);
    }
    let (extend, count) = match &line {
        Line::Static(l) => (l.extend(), l.num_stops()),
        Line::Variable(l) => (l.extend(), l.num_stops()),
    };
    let spread = match extend {
        Extend::Pad => GradientSpread::Pad,
        Extend::Repeat => GradientSpread::Repeat,
        Extend::Reflect => GradientSpread::Reflect,
        _ => return Err(invalid("invalid COLR extend mode")),
    };
    let count = usize::from(count);
    *left = left
        .checked_sub(count)
        .ok_or_else(|| invalid("COLR glyph exceeds stop budget"))?;
    let mut stops = Vec::with_capacity(count);
    let mut push = |index, offset, alpha: f32| -> Result<()> {
        let alpha = alpha.clamp(0., 1.);
        let (rgb, opacity) = if let Some(c) = palette.color(index)? {
            ([c.red(), c.green(), c.blue()], f32::from(c.alpha()) / 255.)
        } else if alpha == 0. {
            ([0; 3], 0.)
        } else {
            palette.used_foreground = true;
            (palette.foreground, 1.)
        };
        stops.push(Stop {
            offset,
            rgb,
            alpha: alpha * opacity,
        });
        Ok(())
    };
    match line {
        Line::Static(l) => {
            for s in l.color_stops() {
                push(
                    s.palette_index(),
                    s.stop_offset().to_f32(),
                    s.alpha().to_f32(),
                )?;
            }
        }
        Line::Variable(l) => {
            for s in l.color_stops() {
                let [offset, alpha] = colr.deltas(s.var_index_base())?;
                push(
                    s.palette_index(),
                    s.stop_offset().apply_float_delta(offset),
                    s.alpha().apply_float_delta(alpha),
                )?;
            }
        }
    }
    if stops.len() != count {
        return Err(invalid("truncated COLR color line"));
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
        Gradient::Radial(v) => {
            remap(v);
            if v[2] < 0. || v[5] < 0. {
                if v[2] == v[5] {
                    return Ok(None);
                }
                positive_radii(v, spread, &mut stops)?;
            }
        }
        Gradient::Sweep(_) => {
            // OpenType stores half-turns biased by -1. PDF samples one turn.
            let mut arc = angles.unwrap().map(|v| (v + 1.) * 0.5);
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

#[derive(Default)]
pub(super) struct Forms {
    masks: HashMap<(Ref, crate::GradientId), Group>,
    sweeps: HashMap<crate::GradientId, Group>,
}

impl Brush<'_> {
    pub(super) fn draw<W: Write>(
        self,
        page: &mut Page<'_, W>,
        group: &Group,
        bounds: Rect,
        forms: &mut Forms,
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
                        let mask = match forms.masks.entry((group.id, opacity)) {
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
                if matches!(shape, Gradient::Sweep(_)) && period.is_none() {
                    // Some rasterizers paint both sides of a mesh seam.
                    // Composite the opaque fan before applying the soft mask.
                    let fan = match forms.sweeps.entry(id) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            page.begin_group(bounds)?;
                            page.fill_gradient(id, &path, rule)?;
                            e.insert(page.end_group(Default::default())?)
                        }
                    };
                    page.with_transparency(style, |p| p.draw_group(fan))
                } else {
                    page.with_transparency(style, |p| p.fill_gradient(id, &path, rule))
                }
            }
        }
    }
}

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

// Translate by whole periods for repeating gradients. For padded gradients,
// trim the invisible side at the apex and interpolate its new endpoint in
// premultiplied linear light. Keep circle order for exterior focal points.
fn positive_radii(v: &mut [f32; 6], spread: GradientSpread, stops: &mut Vec<Stop>) -> Result<()> {
    // Rounding distant centers can change which side of the cone is
    // visible. A periodic shift must also preserve the original direction.
    let class = |v: [f32; 6]| {
        let [x, y, r, u, w, s] = v.map(f64::from);
        (u - x).hypot(w - y).partial_cmp(&(s - r).abs())
    };
    let before = class(*v);
    normalize_radii(v, spread, stops)?;
    if !v.iter().all(|c| c.is_finite()) || class(*v) != before {
        return Err(unsupported("COLR radial geometry exceeds precision"));
    }
    Ok(())
}

fn normalize_radii(v: &mut [f32; 6], spread: GradientSpread, stops: &mut Vec<Stop>) -> Result<()> {
    let [x, y, r, u, w, s] = v.map(f64::from);
    let dr = s - r;
    let circle = |t: f64| {
        [
            (x + t * (u - x)) as f32,
            (y + t * (w - y)) as f32,
            (r + t * dr) as f32,
        ]
    };
    if spread != GradientSpread::Pad {
        let period = if spread == GradientSpread::Reflect {
            2.
        } else {
            1.
        };
        let shift = (-r.min(s) / dr.abs() / period).ceil() * period.copysign(dr);
        v[..3].copy_from_slice(&circle(shift));
        v[3..].copy_from_slice(&circle(shift + 1.));
        if v[2] < 0. || v[5] < 0. || v[2] == v[5] {
            return Err(unsupported("COLR radial phase exceeds precision"));
        }
        return Ok(());
    }
    let apex = -r / dr;
    let mut tip = circle(apex);
    tip[2] = 0.;
    if dr < 0. {
        v[3..].copy_from_slice(&tip);
    } else {
        v[..3].copy_from_slice(&tip);
    }
    if r.max(s) <= 0. {
        // The entire visible cone is in the endpoint extension.
        // A constant extension permits moving the second circle far
        // enough from the tip to preserve its direction when rounded.
        let step = apex.abs().max(1.);
        let endpoint = if dr < 0. {
            v[..3].copy_from_slice(&circle(apex - step));
            stops[0]
        } else {
            v[3..].copy_from_slice(&circle(apex + step));
            *stops.last().unwrap()
        };
        stops.truncate(2);
        stops[0] = Stop {
            offset: 0.,
            ..endpoint
        };
        stops[1] = Stop {
            offset: 1.,
            ..endpoint
        };
        return Ok(());
    }
    // Select the visible side of a discontinuity at radius zero.
    let i = stops.partition_point(|s| {
        let t = f64::from(s.offset);
        if dr < 0. { t < apex } else { t <= apex }
    });
    if i == 0 || i == stops.len() {
        return Err(unsupported("COLR radial cut exceeds precision"));
    }
    let a = stops[i - 1];
    let b = stops[i];
    let t = ((apex - f64::from(a.offset)) / f64::from(b.offset - a.offset)) as f32;
    let (p, q) = ((1. - t) * a.alpha, t * b.alpha);
    let alpha = p + q;
    let rgb = if alpha == 0. {
        if dr < 0. { a.rgb } else { b.rgb }
    } else {
        let from = decode(a.rgb);
        let to = decode(b.rgb);
        encode(std::array::from_fn(|k| (from[k] * p + to[k] * q) / alpha))
    };
    if dr < 0. {
        stops.truncate(i + 1);
        for stop in &mut stops[..i] {
            stop.offset = (f64::from(stop.offset) / apex) as f32;
        }
        stops[i] = Stop {
            offset: 1.,
            rgb,
            alpha,
        };
    } else {
        stops.drain(..i - 1);
        for stop in &mut stops[1..] {
            stop.offset = ((f64::from(stop.offset) - apex) / (1. - apex)) as f32;
        }
        stops[0] = Stop {
            offset: 0.,
            rgb,
            alpha,
        };
    }
    Ok(())
}

// CPAL specifies linear-light interpolation. Approximate the sRGB transfer
// curve with segments, charging each added stop to the same expansion budget.
fn linear_light(stops: &[Stop], left: &mut usize) -> Result<Vec<(f32, Color)>> {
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
    fn distant_apex_cannot_turn_an_exterior_cone_into_concentric_circles() {
        for spread in [
            GradientSpread::Pad,
            GradientSpread::Repeat,
            GradientSpread::Reflect,
        ] {
            let mut v = [3., 500., -16777216., 5., 500., -16777215.];
            let mut stops = vec![
                Stop {
                    offset: 0.,
                    rgb: [255, 0, 0],
                    alpha: 1.,
                },
                Stop {
                    offset: 1.,
                    rgb: [0, 0, 255],
                    alpha: 1.,
                },
            ];
            match positive_radii(&mut v, spread, &mut stops) {
                Ok(()) => assert!(
                    (v[3] - v[0]).abs() > (v[5] - v[2]).abs(),
                    "{spread:?} {v:?}"
                ),
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::Unsupported),
            }
        }
    }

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
