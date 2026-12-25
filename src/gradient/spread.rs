use super::{Gradient, StopColor, Stops, invalid};
use crate::geom::Rect;
use std::io::{Result, Write};

/// How a gradient continues beyond its original interval.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GradientSpread {
    #[default]
    Pad,
    Repeat,
    Reflect,
}

pub(super) struct Periods {
    pub shape: Gradient,
    pub mapping: Mapping,
    pub local: Option<([f32; 6], f32)>,
}

#[derive(Clone, Copy)]
pub(super) enum Mapping {
    Pad {
        start: f32,
        end: f32,
    },
    Periodic {
        start: f32,
        span: f32,
        reflect: bool,
    },
}

fn extend_axis(
    axis: [f32; 4],
    radius: Option<f32>,
    corners: impl Iterator<Item = (f64, f64)>,
) -> Result<(Gradient, f64, f64)> {
    let [x, y, x1, y1] = axis.map(f64::from);
    let (dx, dy) = (x1 - x, y1 - y);
    let length2 = dx * dx + dy * dy;
    if length2 == 0. || !length2.is_finite() {
        return Err(invalid("invalid gradient axis"));
    }
    // Equal-radius circles intersect within one radius on either
    // side of the projected point. Both roots must fit so that
    // the PDF renderer can select the later intersection.
    let margin = f64::from(radius.unwrap_or_default()) / length2.sqrt();
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for (a, b) in corners {
        let t = ((a - x) * dx + (b - y) * dy) / length2;
        lo = lo.min((t - margin).floor());
        hi = hi.max((t + margin).ceil());
    }
    let [a, b, c, d] = [x + lo * dx, y + lo * dy, x + hi * dx, y + hi * dy].map(|v| v as f32);
    let extended = match radius {
        Some(r) => Gradient::Radial([a, b, r, c, d, r]),
        None => Gradient::Linear([a, b, c, d]),
    };
    Ok((extended, lo, hi - lo))
}

impl Periods {
    /// Extend the axis to cover the requested rectangle. Compute the
    /// projection in f64 to avoid overflow when squaring PDF coordinates.
    pub fn new(shape: Gradient, spread: GradientSpread, bounds: Rect) -> Result<Self> {
        let corners = [bounds.left(), bounds.right()].into_iter().flat_map(|x| {
            [bounds.top(), bounds.bottom()]
                .into_iter()
                .map(move |y| (f64::from(x), f64::from(y)))
        });
        let mut local = None;
        let (shape, start, span) = match shape {
            Gradient::Linear(axis) => extend_axis(axis, None, corners)?,
            Gradient::Radial([x, y, r, x1, y1, end]) if end == r => {
                extend_axis([x, y, x1, y1], Some(r), corners)?
            }
            Gradient::Radial(v) => {
                let [x, y, r, x1, y1, r1] = v.map(f64::from);
                let (dx, dy, dr) = (x1 - x, y1 - y, r1 - r);
                let speed = dx.hypot(dy);
                let growth = (dr.abs() - speed).abs();
                if r < 0. || r1 < 0. || !growth.is_finite() {
                    return Err(invalid("invalid repeated radii"));
                }
                // At the apex the extrapolated circle has radius zero.
                // By the reverse triangle inequality, every point on the
                // circle is at least |t - apex| * growth from the apex.
                // This also bounds both intersections for an exterior focus.
                let apex = -r / dr;
                let (a, b) = (x + apex * dx, y + apex * dy);
                let distance = corners
                    .clone()
                    .map(|(u, v)| (u - a).hypot(v - b))
                    .fold(0., f64::max);
                if speed <= dr.abs() && growth <= dr.abs() / 256. {
                    // No finite end circle can cover a rectangle touching the
                    // tangent. Map a unit half-square onto the visible half-plane,
                    // with its x axis pointing along the line of centers.
                    // A shrinking family occupies the opposite half-plane,
                    // and its parameter decreases with distance from the apex.
                    // Near tangency the distant end loses phase precision.
                    // Use the same local frame but retain the quadratic term.
                    let span = distance / speed.copysign(dr);
                    let (u, v) = (dx * span, dy * span);
                    let matrix = [u, v, -v, u, a, b].map(|n| n as f32);
                    if !matrix.into_iter().all(crate::writer::encodable_coordinate)
                        || matrix[..2] == [0., 0.]
                    {
                        return Err(invalid("invalid tangent gradient transform"));
                    }
                    let k = (dr.abs() - speed) * (dr.abs() + speed) / (speed * speed);
                    local = Some((matrix, k as f32));
                    // Reduce the phase before converting it to a PDF real.
                    // A large number of whole periods would erase the fraction.
                    let period = if spread == GradientSpread::Reflect {
                        2.
                    } else {
                        1.
                    };
                    (shape, apex.rem_euclid(period), span)
                } else {
                    let extent = distance / growth;
                    // Keep the original direction. Reversing the circles
                    // would change which root wins at an exterior focus.
                    let (lo, hi) = if speed > dr.abs() {
                        // For an exterior focus, |t| * speed <= |P-C| + r + |t| * |dr|.
                        // Intersect with this bound to avoid a distant apex
                        // when the radii are nearly equal.
                        let limit = corners
                            .map(|(u, v)| (u - x).hypot(v - y) + r)
                            .fold(0., f64::max)
                            / growth;
                        let limit = limit.ceil().max(1.);
                        if dr > 0. {
                            (apex.max(-limit), (apex + extent).ceil().clamp(1., limit))
                        } else {
                            ((apex - extent).floor().clamp(-limit, 0.), apex.min(limit))
                        }
                    } else if dr > 0. {
                        (apex, (apex + extent).ceil().max(1.))
                    } else {
                        ((apex - extent).floor().min(0.), apex)
                    };
                    let circle = |t| {
                        if t == apex {
                            [a, b, 0.]
                        } else {
                            [x + t * dx, y + t * dy, r + t * dr]
                        }
                    };
                    let [x0, y0, r0] = circle(lo);
                    let [x1, y1, r1] = circle(hi);
                    (
                        Gradient::Radial([x0, y0, r0, x1, y1, r1].map(|v| v as f32)),
                        lo,
                        hi - lo,
                    )
                }
            }
            Gradient::Sweep(_) => return Err(invalid("a sweep already covers a full turn")),
        };
        let start = start as f32;
        let span = span as f32;
        if !start.is_finite() || !span.is_finite() || span == 0. || (span < 0. && local.is_none()) {
            return Err(invalid("gradient extent overflow"));
        }
        Ok(Self {
            shape,
            mapping: Mapping::Periodic {
                start,
                span,
                reflect: spread == GradientSpread::Reflect,
            },
            local,
        })
    }

    fn phase(&self, code: &mut impl Write) -> Result<()> {
        if let Some((_, k)) = self.local
            && k > 0.
        {
            // k*t² + 2*x*t = x²+y². Rationalize the positive-x
            // branch to avoid subtraction of nearly identical values.
            // Stack before the sign test: x, squared distance, radical.
            write!(
                code,
                "dup mul exch dup dup mul 3 -1 roll add 2 copy {k} mul exch dup mul add sqrt 2 index 0 gt {{ 3 -1 roll add div }} {{ exch pop exch sub {k} div }} ifelse "
            )?;
        } else if self.local.is_some() {
            // (x-t)^2 + y^2 = t^2. At the boundary choose the apex
            // instead of dividing by zero. Inputs stay within [-1,1].
            code.write_all(b"exch dup 0 le { pop pop 0 } { dup 3 1 roll dup mul exch dup mul add exch 2 mul div } ifelse ")?;
        } else if let Gradient::Sweep([_, _, angle]) = self.shape {
            // Convert (x, y) to turns. atan consumes y before x and is
            // undefined at the origin, where we choose the starting ray.
            let angle = angle.rem_euclid(360.);
            write!(
                code,
                "2 copy abs exch abs add 0 eq {{ pop pop 0 }} {{ exch atan {angle} sub dup 0 lt {{ 360 add }} if 360 div }} ifelse "
            )?;
        }
        let (start, span, reflect) = match self.mapping {
            Mapping::Pad { start, end } => {
                // Clamp before division so even a narrow interval has exact
                // endpoint colors and no large out-of-range quotient.
                return write!(
                    code,
                    "dup {start} le {{ pop 0 }} {{ dup {end} ge {{ pop 1 }} {{ {start} sub {end} {start} sub div }} ifelse }} ifelse "
                );
            }
            Mapping::Periodic {
                start,
                span,
                reflect,
            } => (start, span, reflect),
        };
        write!(code, "{span} mul {start} add ")?;
        if reflect {
            // Triangle wave, including negative coordinates. No conversion
            // to an integer or modulo operation with a signed remainder.
            code.write_all(b"dup 2 div floor 2 mul sub 1 sub abs 1 exch sub ")?;
        } else {
            code.write_all(b"dup floor sub ")?;
        }
        Ok(())
    }
}

pub(super) fn function(
    code: &mut impl Write,
    stops: impl Stops,
    periods: Option<&Periods>,
) -> Result<()> {
    code.write_all(b"{ ")?;
    // A padded shading already supplies a coordinate in [0, 1]. Keep
    // its right endpoint at 1 instead of wrapping it back to 0.
    if let Some(p) = periods {
        p.phase(code)?;
    }
    // Limit the total number of procedures as well as the largest
    // jump across an ifelse arm. Readers impose limits on both.
    if stops.len() <= 513 {
        interpolate(code, stops, 9)?;
    } else {
        // Divide a budget of 512 leaves between power-of-two groups.
        // Each group adds one guard and two procedures per internal
        // node, so all groups together use at most 1022 procedures.
        let spans = stops.len() - 1;
        let groups = spans.div_ceil(512).next_power_of_two().min(512);
        let depth = 9 - groups.ilog2() as u8;
        let chunk = spans.div_ceil(groups);
        for start in (0..stops.len() - 1).step_by(chunk) {
            let end = (start + chunk).min(stops.len() - 1);
            let limit = stops.at(end).0;
            if limit == stops.at(start).0 {
                continue;
            }
            if end == stops.len() - 1 {
                code.write_all(b"dup 1 le { ")?;
            } else {
                write!(code, "dup {limit} lt {{ ")?;
            }
            interpolate(code, stops.slice(start..end + 1), depth)?;
            // The coordinate is in [0, 1]. Leave a sentinel above the
            // result so every subsequent guard skips its clause.
            code.write_all(b"2 } if ")?;
        }
        code.write_all(b"pop ")?;
    }
    code.write_all(b"}")
}

// At x = 1 the numerator and denominator must match exactly. Serializing
// start and (1 - start) independently as decimals can shift an extended
// endpoint by several color levels for a very narrow final interval.
fn width(code: &mut impl Write, start: f32, end: f32) -> Result<()> {
    if end == 1. && start != 0. {
        write!(code, "1 {start} sub ")
    } else {
        write!(code, "{} ", end - start)
    }
}

// Each branch consumes one coordinate and returns the color components.
// Split overlapping slices at a shared stop. An all-equal half contains
// no intervals, but its shared endpoint preserves the hard edge.
fn interpolate(code: &mut impl Write, stops: impl Stops, depth: u8) -> Result<()> {
    if depth == 0 && stops.len() > 2 {
        return select_interval(code, stops);
    }
    if stops.len() > 2 {
        let mid = (stops.len() - 1) / 2;
        let left = stops.slice(0..mid + 1);
        let right = stops.slice(mid..stops.len());
        let split = stops.at(mid).0;
        if split == stops.at(0).0 {
            return interpolate(code, right, depth);
        }
        if split == stops.at(stops.len() - 1).0 {
            return interpolate(code, left, depth);
        }
        write!(code, "dup {split} lt {{ ")?;
        interpolate(code, left, depth - 1)?;
        code.write_all(b"} { ")?;
        interpolate(code, right, depth - 1)?;
        return code.write_all(b"} ifelse ");
    }
    let pair = [stops.at(0), stops.at(1)];
    let (a, n) = pair[0].1.samples();
    let (b, _) = pair[1].1.samples();
    write!(code, "{} sub ", pair[0].0)?;
    width(code, pair[0].0, pair[1].0)?;
    code.write_all(b"div ")?;
    for i in 0..n {
        if i + 1 < n {
            code.write_all(b"dup ")?;
        }
        write!(
            code,
            "{} mul {} add 255 div ",
            i32::from(b[i]) - i32::from(a[i]),
            a[i]
        )?;
        if i + 1 < n {
            code.write_all(b"exch ")?;
        }
    }
    Ok(())
}

// At a leaf, choose the last interval starting at or before x. Keep
// the coordinate and one tuple of interpolation operands on the stack.
// A zero-width interval never contributes, even at a hard edge.
fn select_interval(code: &mut impl Write, stops: impl Stops) -> Result<()> {
    let n = stops.at(0).1.samples().1;
    let tuple = 2 * n + 2;
    let both = 2 * tuple;
    for (i, pair) in stops.pairs().filter(|p| p[0].0 < p[1].0).enumerate() {
        let (a, _) = pair[0].1.samples();
        let (b, _) = pair[1].1.samples();
        for j in (0..n).rev() {
            write!(code, "{} {} ", a[j], i32::from(b[j]) - i32::from(a[j]))?;
        }
        let start = pair[0].0;
        width(code, start, pair[1].0)?;
        write!(code, "{start} ")?;
        if i != 0 {
            // floor((x-start)/2) + 1 is zero below the boundary and
            // one at or above it. Swap tuples only in the latter case.
            write!(
                code,
                "{both} index {start} sub 2 div floor cvi 1 add {tuple} mul {both} exch roll "
            )?;
            for _ in 0..tuple {
                code.write_all(b"pop ")?;
            }
        }
    }
    // x, (base, delta) in reverse channel order, width, start.
    write!(code, "{tuple} index exch sub exch div ")?;
    // Keep t for the next channel. Move each finished component below
    // all remaining operands, then remove x from under the result.
    for j in 0..n {
        if j + 1 < n {
            write!(code, "dup 4 1 roll mul add 255 div {} 1 roll ", 2 * (n - j))?;
        } else {
            code.write_all(b"mul add 255 div ")?;
        }
    }
    write!(code, "{} -1 roll pop ", n + 1)
}
