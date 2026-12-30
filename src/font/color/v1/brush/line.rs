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

#[cfg(test)]
mod tests {
    use super::*;
    use GradientSpread::{Pad, Reflect, Repeat};

    fn stop(offset: f32, red: u8) -> Stop {
        Stop {
            offset,
            rgb: [red, 0, 0],
            alpha: 1.,
        }
    }

    fn colors(stops: &[Stop]) -> Vec<(f32, u8)> {
        stops.iter().map(|s| (s.offset, s.rgb[0])).collect()
    }

    #[test]
    fn padding_keeps_both_sides_of_a_hard_edge() -> Result<()> {
        let mut stops = vec![stop(0., 10), stop(0., 20)];
        assert!(prepare(&mut stops, Pad, None, &mut 1).is_err());
        let mut left = 2;
        assert_eq!(prepare(&mut stops, Pad, None, &mut left)?, Some(-1.0..1.0));
        assert_eq!(left, 0);
        assert_eq!(colors(&stops), [(0., 10), (0.5, 10), (0.5, 20), (1., 20)]);
        Ok(())
    }

    #[test]
    fn sweep_clips_to_inward_colors_at_discontinuities() -> Result<()> {
        let mut stops = vec![stop(1., 30), stop(0., 10), stop(0., 20), stop(1., 40)];
        assert_eq!(
            prepare(&mut stops, Pad, Some([-1., 1.]), &mut 0)?,
            Some(0.0..1.0)
        );
        assert_eq!(colors(&stops), [(0., 20), (1., 30)]);
        Ok(())
    }

    #[test]
    fn clockwise_sweep_pads_only_the_missing_endpoints() -> Result<()> {
        let mut stops = vec![stop(0., 10), stop(1., 20)];
        let mut left = 2;
        prepare(&mut stops, Pad, Some([0.5, -0.5]), &mut left)?;
        assert_eq!(left, 0);
        assert_eq!(colors(&stops), [(0., 20), (0.25, 20), (0.75, 10), (1., 10)]);
        Ok(())
    }

    #[test]
    fn sweep_boundary_interpolates_in_premultiplied_linear_light() -> Result<()> {
        let mut stops = vec![
            stop(-1., 0),
            stop(1., 255),
            Stop {
                alpha: 0.,
                ..stop(3., 0)
            },
        ];
        prepare(&mut stops, Pad, Some([-1., 0.]), &mut 0)?;
        assert_eq!(colors(&stops), [(0., 188), (0.5, 255), (1., 255)]);
        assert_eq!(stops[2].alpha, 0.5);
        Ok(())
    }

    #[test]
    fn reversed_period_discards_outer_colors_and_mirrors_offsets() -> Result<()> {
        for spread in [Repeat, Reflect] {
            let mut stops = vec![
                stop(0., 1),
                stop(0., 2),
                stop(0.25, 3),
                stop(1., 4),
                stop(1., 5),
            ];
            assert_eq!(
                prepare(&mut stops, spread, Some([1., 0.]), &mut 0)?,
                Some(0.5..1.0)
            );
            assert_eq!(colors(&stops), [(0., 4), (0.75, 3), (1., 2)]);
            assert_eq!(prepare(&mut stops, spread, Some([0., 0.]), &mut 0)?, None);
            let mut coincident = vec![stop(1., 1), stop(1., 2)];
            assert_eq!(prepare(&mut coincident, spread, None, &mut 0)?, None);
        }
        Ok(())
    }
}
