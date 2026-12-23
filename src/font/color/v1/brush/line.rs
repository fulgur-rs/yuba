use super::*;

pub(super) fn mix(a: Stop, b: Stop, t: f32, offset: f32) -> Stop {
    let (p, q) = ((1. - t) * a.alpha, t * b.alpha);
    let alpha = p + q;
    let rgb = if alpha == 0. {
        b.rgb
    } else {
        let from = decode(a.rgb);
        let to = decode(b.rgb);
        encode(std::array::from_fn(|k| (from[k] * p + to[k] * q) / alpha))
    };
    Stop { offset, rgb, alpha }
}

fn reserve(left: &mut usize, n: usize) -> Result<()> {
    *left = left
        .checked_sub(n)
        .ok_or_else(|| invalid("COLR padding exceeds stop budget"))?;
    Ok(())
}

// Sample the visible side of each discontinuity. PDF needs one stop at
// either endpoint. Interpolation outside the visible turn is unnecessary.
fn boundary(stops: &[Stop], offset: f32) -> Stop {
    let i = stops.partition_point(|s| s.offset < offset || (offset == 0. && s.offset == offset));
    if i == 0 {
        return Stop { offset, ..stops[0] };
    }
    if i == stops.len() {
        return Stop {
            offset,
            ..stops[i - 1]
        };
    }
    let (a, b) = (stops[i - 1], stops[i]);
    if a.offset == offset {
        return a;
    }
    if b.offset == offset {
        return b;
    }
    mix(a, b, (offset - a.offset) / (b.offset - a.offset), offset)
}

fn visible_turn(stops: &mut Vec<Stop>, left: &mut usize) -> Result<()> {
    let start = boundary(stops, 0.);
    let end = boundary(stops, 1.);
    let lower = stops.partition_point(|s| s.offset <= 0.);
    let upper = stops.partition_point(|s| s.offset < 1.);
    let count = upper - lower + 2;
    reserve(left, count.saturating_sub(stops.len()))?;
    if count > stops.len() {
        stops.resize(count, end);
    }
    stops.copy_within(lower..upper, 1);
    stops.truncate(count);
    stops[0] = start;
    stops[count - 1] = end;
    Ok(())
}

/// Return the geometry interval or None for an undefined repetition.
pub(super) fn prepare(
    stops: &mut Vec<Stop>,
    spread: GradientSpread,
    angles: Option<[f32; 2]>,
    left: &mut usize,
) -> Result<Option<std::ops::Range<f32>>> {
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let mut lo = stops[0].offset;
    let mut hi = stops.last().unwrap().offset;
    let pad = spread == GradientSpread::Pad;
    if lo == hi && !pad {
        return Ok(None);
    }
    // OpenType angles are half-turns biased by -1.
    let sweep = angles.map(|[a, b]| {
        (
            (f64::from(a) + 1.) * 0.5,
            (f64::from(b) - f64::from(a)) * 0.5,
        )
    });
    if let Some((start, span)) = sweep {
        if pad {
            for s in stops.iter_mut() {
                s.offset = (start + span * f64::from(s.offset)) as f32;
            }
            if span < 0. {
                stops.reverse();
            }
            visible_turn(stops, left)?;
            return Ok(Some(0.0..1.0));
        }
        if span == 0. {
            return Ok(None);
        }
    }
    if pad {
        // Treat coincident endpoints as interior hard edges. Extending the
        // geometry keeps both sides visible even at offset zero or one.
        let first = stops[0];
        let last = *stops.last().unwrap();
        let low = lo == hi || stops[1].offset == lo;
        let high = lo == hi || stops[stops.len() - 2].offset == hi;
        reserve(left, usize::from(low) + usize::from(high))?;
        if low {
            lo -= 1.;
            if lo == first.offset {
                return Err(unsupported("COLR stop exceeds precision"));
            }
            stops.insert(
                0,
                Stop {
                    offset: lo,
                    ..first
                },
            );
        }
        if high {
            hi += 1.;
            if hi == last.offset {
                return Err(unsupported("COLR stop exceeds precision"));
            }
            stops.push(Stop { offset: hi, ..last });
        }
    } else {
        // At a period boundary only the inward-facing colors contribute.
        let first = stops.partition_point(|s| s.offset == lo) - 1;
        let last = stops.partition_point(|s| s.offset < hi);
        stops.truncate(last + 1);
        stops.drain(..first);
    }
    for s in stops.iter_mut() {
        s.offset = (s.offset - lo) / (hi - lo);
    }
    if let Some((start, span)) = sweep {
        let turn = |x: f32| (start + span * f64::from(x)) as f32;
        (lo, hi) = (turn(lo), turn(hi));
        if lo > hi {
            std::mem::swap(&mut lo, &mut hi);
            stops.reverse();
            for s in stops.iter_mut() {
                s.offset = 1. - s.offset;
            }
        }
        if lo == hi {
            return Err(unsupported("COLR period exceeds precision"));
        }
    }
    Ok(Some(lo..hi))
}
