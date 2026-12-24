use super::{Gradient, StopColor, invalid};
use crate::geom::Rect;
use std::io::{Result, Write};

/// How a linear or radial gradient continues beyond its original interval.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GradientSpread {
    #[default]
    Pad,
    Repeat,
    Reflect,
}

pub(super) struct Periods {
    pub shape: Gradient,
    pub start: f32,
    pub span: f32,
    pub reflect: bool,
    pub local: Option<([f32; 6], f32)>,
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
            start,
            span,
            reflect: spread == GradientSpread::Reflect,
            local,
        })
    }

    pub fn function(&self, stops: &[(f32, impl StopColor)]) -> Result<Vec<u8>> {
        let mut code = Vec::new();
        code.extend_from_slice(b"{ ");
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
            code.extend_from_slice(b"exch dup 0 le { pop pop 0 } { dup 3 1 roll dup mul exch dup mul add exch 2 mul div } ifelse ");
        } else if let Gradient::Sweep([_, _, angle]) = self.shape {
            // Convert (x, y) to turns. atan consumes y before x and is
            // undefined at the origin, where we choose the starting ray.
            let angle = angle.rem_euclid(360.);
            write!(
                code,
                "2 copy abs exch abs add 0 eq {{ pop pop 0 }} {{ exch atan {angle} sub dup 0 lt {{ 360 add }} if 360 div }} ifelse "
            )?;
        }
        write!(code, "{} mul {} add ", self.span, self.start)?;
        if self.reflect {
            // Triangle wave, including negative coordinates. No conversion
            // to an integer or modulo operation with a signed remainder.
            code.extend_from_slice(b"dup 2 div floor 2 mul sub 1 sub abs 1 exch sub ");
        } else {
            code.extend_from_slice(b"dup floor sub ");
        }
        let spans: Vec<_> = stops.windows(2).filter(|w| w[0].0 < w[1].0).collect();
        interpolate(&mut code, &spans)?;
        code.push(b'}');
        Ok(code)
    }
}

// Each branch consumes one coordinate and returns the color components.
// A balanced tree keeps calculator nesting logarithmic in the stop count.
fn interpolate(code: &mut Vec<u8>, spans: &[&[(f32, impl StopColor)]]) -> Result<()> {
    if spans.len() > 1 {
        let (l, r) = spans.split_at(spans.len() / 2);
        write!(code, "dup {} lt {{ ", r[0][0].0)?;
        interpolate(code, l)?;
        code.extend_from_slice(b"} { ");
        interpolate(code, r)?;
        code.extend_from_slice(b"} ifelse ");
        return Ok(());
    }
    let pair = spans[0];
    let (a, n) = pair[0].1.samples();
    let (b, _) = pair[1].1.samples();
    write!(code, "{} sub {} div ", pair[0].0, pair[1].0 - pair[0].0)?;
    for i in 0..n {
        if i + 1 < n {
            code.extend_from_slice(b"dup ");
        }
        write!(
            code,
            "{} mul {} add 255 div ",
            i32::from(b[i]) - i32::from(a[i]),
            a[i]
        )?;
        if i + 1 < n {
            code.extend_from_slice(b"exch ");
        }
    }
    Ok(())
}
