mod spread;
use crate::{
    Document, Page,
    geom::Path,
    paint::{self, Color, FillRule, samples},
    writer::invalid,
};
use pdf_writer::{Name, Ref, types::FunctionShadingType};
pub use spread::GradientSpread;
use std::io::{Result, Write};

/// Gradient geometry in the current PDF coordinate system.
/// By default both endpoint colors extend beyond the parameter interval.
#[derive(Clone, Copy, Debug)]
pub enum Gradient {
    /// Start and end points [x0, y0, x1, y1].
    Linear([f32; 4]),
    /// Start and end circles [x0, y0, r0, x1, y1, r1].
    Radial([f32; 6]),
    /// One counterclockwise turn [center_x, center_y, start_degrees] from the positive x axis.
    Sweep([f32; 3]),
}

/// Document-local shading reference. Remains usable after cache eviction.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct GradientId {
    owner: u64,
    id: Ref,
    center: Option<[u32; 2]>,
}
impl GradientId {
    pub(crate) fn resolve(self, doc: &Document<impl Write>) -> Result<(Ref, Option<[f32; 2]>)> {
        if self.owner != doc.serial {
            return Err(invalid("unregistered gradient"));
        }
        Ok((self.id, self.center.map(|p| p.map(f32::from_bits))))
    }
}

// Keep just the last color function in each color space. In particular,
// an interleaved grayscale opacity ramp does not displace its RGB ramp.
#[derive(Default)]
pub(crate) struct Functions([Option<(blake3::Hash, pdf_writer::Ref)>; 3]);
impl Functions {
    fn slot(&mut self, channels: usize) -> &mut Option<(blake3::Hash, pdf_writer::Ref)> {
        &mut self.0[match channels {
            1 => 0,
            3 => 1,
            4 => 2,
            _ => unreachable!(),
        }]
    }
}

fn components(color: Color) -> impl Iterator<Item = f32> {
    let (values, n) = samples(color);
    values.into_iter().take(n).map(|v| f32::from(v) / 255.)
}
impl<W: Write> Document<W> {
    /// Limit each deduplication index for gradients, gradient placements
    /// and transparency states. When full, the next distinct entry starts a
    /// fresh batch. Use None for document-wide reuse (default) or Some(0)
    /// for no indexing. A fixed last color function per color space remains.
    pub fn set_paint_cache_limit(&mut self, limit: Option<usize>) {
        self.gradients.set_limit(limit);
        self.gradient_patterns.set_limit(limit);
        self.states.set_limit(limit);
    }
    /// Release paint indexes and recent functions without invalidating
    /// existing gradients, groups or patterns. Image caching is independent.
    pub fn clear_paint_cache(&mut self) {
        self.gradients.clear();
        self.gradient_patterns.clear();
        self.states.clear();
        self.gradient_functions = Default::default();
    }
    /// Register a gradient with nondecreasing stops from 0 to 1.
    /// Repeated interior offsets make a hard edge between the first
    /// and last colors at that offset. Each endpoint must occur once.
    /// All stops must use the same device color space.
    pub fn register_gradient(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.register_shading(shape, stops, None)
    }

    /// Register an axial or radial shading covering `bounds` in gradient space.
    /// Repeating radial gradients allow increasing, equal or decreasing radii.
    /// The circles can also be internally tangent.
    /// Repetition outside the requested bounds is unspecified.
    pub fn register_gradient_with_spread(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        if spread == GradientSpread::Pad {
            return self.register_gradient(shape, stops);
        }
        let periods = spread::Periods::new(shape, spread, bounds)?;
        self.register_shading(periods.shape, stops, Some(periods))
    }

    /// Repeat the stops over a subinterval of the gradient's parameter space.
    ///
    /// The full axis, radius change or sweep turn spans `0..1`. For example,
    /// `-0.125..0.375` starts one eighth before the origin and repeats twice.
    /// The geometry stays fixed, with endpoint colors extended beyond its
    /// bounds. The PDF calculator function stores only one period.
    pub fn register_repeating_gradient(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.register_periodic_gradient(shape, interval, stops, false)
    }

    pub(crate) fn register_periodic_gradient(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
        reflect: bool,
    ) -> Result<GradientId> {
        let start = f64::from(interval.start);
        let period = f64::from(interval.end) - start;
        let span = period.recip() as f32;
        if !period.is_finite() || !span.is_finite() || span <= 0. {
            return Err(invalid("invalid gradient interval"));
        }
        let periods = spread::Periods {
            shape,
            start: (-start / period).rem_euclid(if reflect { 2. } else { 1. }) as f32,
            span,
            reflect,
            local: None,
        };
        self.register_shading(shape, stops, Some(periods))
    }

    fn register_shading(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
        periods: Option<spread::Periods>,
    ) -> Result<GradientId> {
        let (key, function_key, coords, count) = shading_key(&shape, stops, periods.as_ref())?;
        let center = match shape {
            Gradient::Sweep([x, y, _]) => Some([x.to_bits(), y.to_bits()]),
            _ => None,
        };
        let owner = self.serial;
        let handle = |id| GradientId { owner, id, center };
        if let Some(&id) = self.gradients.get(&key) {
            return Ok(handle(id));
        }
        let colors = self.colors;
        let local = periods.as_ref().and_then(|p| p.local);
        let kind = match shape {
            Gradient::Radial(_) if local.is_some() => FunctionShadingType::Function,
            Gradient::Linear(_) => FunctionShadingType::Axial,
            Gradient::Radial(_) => FunctionShadingType::Radial,
            Gradient::Sweep(_) if periods.is_some() => FunctionShadingType::Function,
            Gradient::Sweep([_, _, start]) => {
                let mesh_bytes = sweep_mesh(start, stops);
                let data = self.writer.stream_data(&mesh_bytes)?;
                let id = self.reserve()?;
                self.object(id, |chunk| {
                    let mut mesh = chunk.stream_shading(id, data.bytes());
                    data.filters(&mut mesh, None);
                    mesh.shading_type(pdf_writer::writers::StreamShadingType::CoonsPatch)
                        .bits_per_coordinate(16)
                        .bits_per_component(8)
                        .bits_per_flag(8)
                        .decode(
                            [-1., 1., -1., 1.]
                                .into_iter()
                                .chain((0..count).flat_map(|_| [0., 1.])),
                        );
                    colors.write(mesh.color_space(), count);
                })?;
                self.gradients.insert(key, id);
                self.colors_locked = true;
                return Ok(handle(id));
            }
        };
        let domain = if let Some((_, k)) = local {
            Some([if k > 0. { -1. } else { 0. }, 1., -1., 1.])
        } else {
            center.map(|_| [-1., 1., -1., 1.])
        };
        let function = if let Some((_, id)) = self
            .gradient_functions
            .slot(count)
            .filter(|(key, _)| *key == function_key)
        {
            id
        } else if let Some(p) = periods {
            let code = p.function(stops)?;
            let id = self.reserve()?;
            self.object(id, |chunk| {
                let mut f = chunk.post_script_function(id, &code);
                if let Some(domain) = domain {
                    f.domain(domain);
                } else {
                    f.domain([0., 1.]);
                }
                f.range((0..count).flat_map(|_| [0., 1.]));
            })?;
            id
        } else {
            let mut segments = Vec::with_capacity(stops.len() - 1);
            let spans = || stops.windows(2).filter(|pair| pair[0].0 < pair[1].0);
            for pair in spans() {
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
            if segments.len() == 1 {
                segments[0]
            } else {
                let id = self.reserve()?;
                self.object(id, |chunk| {
                    chunk
                        .stitching_function(id)
                        .domain([0., 1.])
                        .functions(segments.iter().copied())
                        .bounds(spans().skip(1).map(|pair| pair[0].0))
                        .encode(segments.iter().flat_map(|_| [0., 1.]));
                })?;
                id
            }
        };
        *self.gradient_functions.slot(count) = Some((function_key, function));
        let id = self.reserve()?;
        self.object(id, |chunk| {
            let mut shading = chunk.function_shading(id);
            shading.shading_type(kind).function(function);
            if let Some(domain) = domain {
                shading.domain(domain);
                if let Some((matrix, _)) = local {
                    shading.matrix(matrix);
                }
            } else {
                shading.coords(coords.iter().copied()).extend([true, true]);
            }
            colors.write(shading.color_space(), count);
        })?;
        self.gradients.insert(key, id);
        self.colors_locked = true;
        Ok(handle(id))
    }
}

impl<W: Write> Page<'_, W> {
    /// Register during drawing, sharing the document cache even across page flushes.
    /// See [Document::register_gradient].
    pub fn register_gradient(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.doc.register_gradient(shape, stops)
    }

    /// Register during drawing, sharing the document cache even across page flushes.
    /// See [Document::register_gradient_with_spread].
    pub fn register_gradient_with_spread(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        self.doc
            .register_gradient_with_spread(shape, stops, spread, bounds)
    }

    /// Register during drawing, sharing the document cache even across page flushes.
    /// See [Document::register_repeating_gradient].
    pub fn register_repeating_gradient(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.doc.register_repeating_gradient(shape, interval, stops)
    }

    /// Clip a shading to a path without changing the surrounding graphics state.
    pub fn fill_gradient(
        &mut self,
        gradient: GradientId,
        path: &Path,
        rule: FillRule,
    ) -> Result<()> {
        let (id, center) = gradient.resolve(self.doc)?;
        let mut matrix = None;
        if let Some([x, y]) = center {
            let bounds = path.bounds();
            let dx = (bounds.left() - x).abs().max((bounds.right() - x).abs());
            let dy = (bounds.top() - y).abs().max((bounds.bottom() - y).abs());
            // Circumscribe the clip even at the midpoint of a mesh chord.
            let scale = dx.hypot(dy) * 1.01;
            if !scale.is_finite() {
                return Err(invalid("sweep extent overflow"));
            }
            if scale == 0. {
                return Ok(());
            }
            matrix = Some([scale, 0., 0., scale, x, y]);
        }
        self.drawing.shadings.insert(id);
        self.drawing.content.save_state();
        paint::clip_path(&mut self.drawing.content, path, rule);
        if let Some(matrix) = matrix {
            self.drawing.content.transform(matrix);
        }
        self.drawing
            .content
            .shading(Name(format!("Sh{}", id.get()).as_bytes()))
            .restore_state();
        Ok(())
    }
}

// A unit fan of degenerate Coons patches. Only the angular coordinate
// changes color. Each chord covers at most 1/32 turn, so the mesh is
// independent of the page size and can be shared between different clips.
fn sweep_mesh(start: f32, stops: &[(f32, Color)]) -> Vec<u8> {
    let mut data = Vec::new();
    let angle = f64::from(start).rem_euclid(360.).to_radians();
    let point = |t: f64| {
        let (y, x) = (angle + t * std::f64::consts::TAU).sin_cos();
        [x, y]
    };
    let mut a = point(0.);
    for pair in stops.windows(2) {
        let (from, n) = samples(pair[0].1);
        let (to, _) = samples(pair[1].1);
        let base = f64::from(pair[0].0);
        let span = f64::from(pair[1].0) - base;
        let steps = (span * 32.).ceil() as u32;
        for i in 0..steps {
            let u = f64::from(i) / f64::from(steps);
            let v = f64::from(i + 1) / f64::from(steps);
            let b = point(base + span * v);
            data.push(0);
            // Twelve control points around center -> a -> b -> center.
            let center = [0., 0.];
            for (p, q) in [(center, a), (a, b), (b, center), (center, center)] {
                for j in 0..3 {
                    for k in 0..2 {
                        let c = p[k] + (q[k] - p[k]) * f64::from(j) / 3.;
                        data.extend_from_slice(
                            &(((c + 1.) * 32767.5).round() as u16).to_be_bytes(),
                        );
                    }
                }
            }
            for t in [u, u, v, v] {
                for k in 0..n {
                    data.push((f64::from(from[k]) * (1. - t) + f64::from(to[k]) * t).round() as u8);
                }
            }
            a = b;
        }
    }
    data
}

fn shading_key<'a>(
    shape: &'a Gradient,
    stops: &[(f32, Color)],
    periods: Option<&spread::Periods>,
) -> Result<(blake3::Hash, blake3::Hash, &'a [f32], usize)> {
    let coords: &[f32] = match shape {
        Gradient::Linear(v) if v[..2] != v[2..] => v,
        Gradient::Radial(v)
            if v[..3] != v[3..] && v[2] >= 0. && v[5] >= 0. && (v[2] > 0. || v[5] > 0.) =>
        {
            v
        }
        Gradient::Sweep(v) => v,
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
    // Hash the calculator inputs separately from the geometry that
    // places it. Sweep angles and radial cone parameters affect the code.
    hash.update(&[count as u8])
        .update(&stops.len().to_le_bytes());
    if let Some(p) = periods {
        hash.update(&[1, u8::from(p.reflect)])
            .update(&p.start.to_le_bytes())
            .update(&p.span.to_le_bytes());
        if let Some((_, k)) = p.local {
            hash.update(&[1]).update(&k.to_le_bytes());
        } else if let Gradient::Sweep([_, _, angle]) = shape {
            hash.update(&[2]).update(&angle.to_le_bytes());
        } else {
            hash.update(&[0]);
        }
    } else {
        hash.update(&[0]);
    }
    let mut previous = -1.;
    for &(offset, color) in stops {
        let (bytes, n) = samples(color);
        if !offset.is_finite()
            || offset < previous
            || (offset == previous && (offset == 0. || offset == 1.))
            || n != count
        {
            return Err(invalid("inconsistent gradient stops"));
        }
        previous = offset;
        hash.update(&offset.to_le_bytes()).update(&bytes);
    }

    let function = hash.finalize();
    hash.update(&[coords.len() as u8]);
    for v in coords {
        hash.update(&v.to_le_bytes());
    }
    if let Some((matrix, _)) = periods.and_then(|p| p.local) {
        for n in matrix {
            hash.update(&n.to_le_bytes());
        }
    }
    Ok((hash.finalize(), function, coords, count))
}
pub(crate) fn check_gradient(
    shape: Gradient,
    stops: &[(f32, Color)],
    spread: GradientSpread,
    bounds: crate::geom::Rect,
) -> Result<()> {
    let adjusted = if spread != GradientSpread::Pad && !matches!(shape, Gradient::Sweep(_)) {
        spread::Periods::new(shape, spread, bounds)?.shape
    } else {
        shape
    };
    shading_key(&adjusted, stops, None).map(|_| ())
}
