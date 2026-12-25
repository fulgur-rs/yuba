mod opacity;
pub use opacity::RgbaStop;
mod spread;
use crate::{
    Document, IccProfileId, Page, SpotColor,
    geom::Path,
    paint::{self, Color, FillRule, samples},
    writer::invalid,
};
use pdf_writer::{Name, Ref, types::FunctionShadingType};
pub use spread::GradientSpread;
use std::io::{Result, Write};

#[derive(Clone, Copy)]
enum Override {
    Ink(Ref),
    Profile(Ref),
}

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

/// A gradient with an optional explicit interval for its stops.
/// Use [Gradient::interval] to specify the interval or pass a plain
/// [Gradient] to use the full geometry.
#[derive(Clone, Copy, Debug)]
pub struct GradientGeometry {
    shape: Gradient,
    interval: Option<[f32; 2]>,
}

impl From<Gradient> for GradientGeometry {
    fn from(shape: Gradient) -> Self {
        Self {
            shape,
            interval: None,
        }
    }
}

impl Gradient {
    /// Specify where the ramp starts and ends on the fixed geometry.
    /// See [Document::register_gradient_interval] for units and spread rules.
    /// Registration checks that the interval is finite and increasing.
    pub fn interval(self, range: std::ops::Range<f32>) -> GradientGeometry {
        GradientGeometry {
            shape: self,
            interval: Some([range.start, range.end]),
        }
    }
}

/// Document-local shading reference. Remains usable after cache eviction.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct GradientId {
    owner: u64,
    id: Ref,
    sweep: Option<Sweep>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Sweep {
    center: [u32; 2],
    mesh: bool,
}
impl GradientId {
    pub(crate) fn resolve(self, doc: &Document<impl Write>) -> Result<(Ref, Option<[f32; 2]>)> {
        if self.owner != doc.serial {
            return Err(invalid("unregistered gradient"));
        }
        Ok((self.id, self.sweep.map(|s| s.center.map(f32::from_bits))))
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

// Borrow the original stops for both process colors and single-ink tints.
trait StopColor: Copy {
    fn samples(self) -> ([u8; 4], usize);
}

impl StopColor for Color {
    fn samples(self) -> ([u8; 4], usize) {
        samples(self)
    }
}

impl StopColor for u8 {
    fn samples(self) -> ([u8; 4], usize) {
        ([self, 0, 0, 0], 1)
    }
}

// A cheap, borrowed view. A transparency group reads two different
// channels of the same caller-owned slice, including during subdivision.
trait Stops: Copy {
    type Sample: StopColor;
    fn len(self) -> usize;
    fn at(self, index: usize) -> (f32, Self::Sample);
    fn slice(self, range: std::ops::Range<usize>) -> Self;
    fn pairs(self) -> impl ExactSizeIterator<Item = [(f32, Self::Sample); 2]> {
        (1..self.len()).map(move |i| [self.at(i - 1), self.at(i)])
    }
}

impl<C: StopColor> Stops for &[(f32, C)] {
    type Sample = C;
    fn len(self) -> usize {
        <[_]>::len(self)
    }
    fn at(self, index: usize) -> (f32, C) {
        self[index]
    }
    fn slice(self, range: std::ops::Range<usize>) -> Self {
        &self[range]
    }
}

fn components(color: impl StopColor) -> impl Iterator<Item = f32> {
    let (values, n) = color.samples();
    values.into_iter().take(n).map(|v| f32::from(v) / 255.)
}
impl<W: Write> Document<W> {
    /// Request antialiasing for subsequently registered gradient shadings.
    /// Returns the previous setting (initially false). PDF viewers may
    /// ignore this hint. Existing handles keep their original setting.
    pub fn set_gradient_anti_alias(&mut self, enabled: bool) -> bool {
        std::mem::replace(&mut self.gradient_anti_alias, enabled)
    }

    /// Limit each deduplication index for gradients, gradient placements
    /// and transparency states. When full, the next distinct entry starts a
    /// fresh batch. Use None for document-wide reuse (default) or Some(0)
    /// for no indexing. The latest sweep group and one function per color space remain.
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
        self.last_sweep_group = None;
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
        self.register_shading(shape, stops, None, None)
    }

    /// Register a shading covering `bounds` in gradient space.
    /// Use [Gradient::interval] for a partial sweep or a fixed subinterval
    /// of an axis or radius change. The geometry then stays fixed.
    /// Repeating radial gradients allow increasing, equal or decreasing radii.
    /// The circles can also be internally tangent.
    /// Repetition outside the requested bounds is unspecified.
    pub fn register_gradient_with_spread(
        &mut self,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, Color)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        self.register_spread(shape.into(), stops, spread, bounds, None)
    }

    /// Repeat the stops over a subinterval of the gradient's parameter space.
    ///
    /// The full axis, radius change or sweep turn spans `0..1`. For example,
    /// `-0.125..0.375` starts one eighth before the origin and repeats twice.
    /// The geometry stays fixed, with endpoint colors extended beyond its
    /// bounds. Dense repeats use a calculator storing only one period.
    /// Small sweeps of solid sectors use explicit mesh edges.
    pub fn register_repeating_gradient(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.register_gradient_interval(shape, interval, stops, GradientSpread::Repeat)
    }

    /// Map the stops to an explicit increasing interval in gradient space.
    /// One unit is a full axis, radius change or counterclockwise turn
    /// from the starting ray. Pad holds both endpoint colors, Repeat wraps
    /// and Reflect reverses alternate cycles. The geometry stays fixed.
    pub fn register_gradient_interval(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
        spread: GradientSpread,
    ) -> Result<GradientId> {
        self.register_shading(shape, stops, Some(periods(shape, interval, spread)?), None)
    }

    /// Interpret the stops using a registered ICC profile without changing
    /// the document defaults. Components are interpolated in the supplied
    /// space without conversion. See [Self::register_gradient] for stop rules.
    pub fn register_icc_gradient(
        &mut self,
        profile: IccProfileId,
        shape: Gradient,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        let space = self.gradient_profile(profile, stops.first().map(|s| s.1))?;
        self.register_shading(shape, stops, None, space)
    }

    /// Apply [Self::register_gradient_with_spread] with an explicit ICC profile.
    pub fn register_icc_gradient_with_spread(
        &mut self,
        profile: IccProfileId,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, Color)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        let space = self.gradient_profile(profile, stops.first().map(|s| s.1))?;
        self.register_spread(shape.into(), stops, spread, bounds, space)
    }

    /// Apply [Self::register_repeating_gradient] with an explicit ICC profile.
    pub fn register_repeating_icc_gradient(
        &mut self,
        profile: IccProfileId,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        let space = self.gradient_profile(profile, stops.first().map(|s| s.1))?;
        self.register_shading(
            shape,
            stops,
            Some(periods(shape, interval, GradientSpread::Repeat)?),
            space,
        )
    }

    fn gradient_profile(
        &self,
        profile: IccProfileId,
        first: Option<Color>,
    ) -> Result<Option<Override>> {
        let id = self.icc_profile_ref(profile)?;
        let channels = usize::from(profile.channels());
        // shading_key checks the remaining stops against the first one.
        if first.is_none_or(|color| samples(color).1 != channels) {
            return Err(invalid("ICC profile does not match gradient stops"));
        }
        Ok((self.colors.profile(channels) != Some(id)).then_some(Override::Profile(id)))
    }

    /// Register a gradient in a single separation color space. Each stop is
    /// (offset, tint), with 0 for paper and 255 for full ink. The ink must
    /// belong to this document. See [Self::register_gradient] for offset rules.
    ///
    /// ```
    /// use yuba::{Colorant, Document, Gradient, geom::{PathBuilder, Rect}, paint::{Color, FillRule}};
    /// # fn main() -> std::io::Result<()> {
    /// let mut doc = Document::new(Vec::new())?;
    /// doc.use_srgb()?;
    /// let ink = doc.register_spot(Colorant::Named("Red Ink"), Color::Rgb(255, 0, 0))?;
    /// let fade = doc.register_spot_gradient(
    ///     &ink, Gradient::Linear([0., 0., 100., 0.]), &[(0., 0), (1., 255)],
    /// )?;
    /// let mut page = doc.start_page(100., 20.)?;
    /// let strip = PathBuilder::from_rect(Rect::from_xywh(0., 0., 100., 20.).unwrap());
    /// page.fill_gradient(fade, &strip, FillRule::NonZero)?;
    /// page.finish()?;
    /// let pdf = doc.finish()?;
    /// # Ok(()) }
    /// ```
    pub fn register_spot_gradient(
        &mut self,
        ink: &SpotColor,
        shape: Gradient,
        stops: &[(f32, u8)],
    ) -> Result<GradientId> {
        self.register_shading(
            shape,
            stops,
            None,
            Some(Override::Ink(ink.reference(self)?)),
        )
    }

    /// Apply [Self::register_gradient_with_spread] to a single ink.
    /// See [Self::register_spot_gradient] for tint values.
    pub fn register_spot_gradient_with_spread(
        &mut self,
        ink: &SpotColor,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, u8)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        self.register_spread(
            shape.into(),
            stops,
            spread,
            bounds,
            Some(Override::Ink(ink.reference(self)?)),
        )
    }

    /// Repeat ink tints over a parameter interval, including a sweep turn.
    /// See [Self::register_repeating_gradient] for interval semantics.
    pub fn register_repeating_spot_gradient(
        &mut self,
        ink: &SpotColor,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, u8)],
    ) -> Result<GradientId> {
        self.register_shading(
            shape,
            stops,
            Some(periods(shape, interval, GradientSpread::Repeat)?),
            Some(Override::Ink(ink.reference(self)?)),
        )
    }

    fn register_spread(
        &mut self,
        geometry: GradientGeometry,
        stops: impl Stops,
        spread: GradientSpread,
        bounds: impl Into<Option<crate::geom::Rect>>,
        space: Option<Override>,
    ) -> Result<GradientId> {
        let GradientGeometry { shape, interval } = geometry;
        if let Some([a, b]) = interval {
            return self.register_shading(shape, stops, Some(periods(shape, a..b, spread)?), space);
        }
        if spread == GradientSpread::Pad {
            return self.register_shading(shape, stops, None, space);
        }
        let bounds = bounds
            .into()
            .ok_or_else(|| invalid("missing gradient bounds"))?;
        let periods = spread::Periods::new(shape, spread, bounds)?;
        self.register_shading(periods.shape, stops, Some(periods), space)
    }

    fn register_shading(
        &mut self,
        shape: Gradient,
        stops: impl Stops,
        periods: Option<spread::Periods>,
        space: Option<Override>,
    ) -> Result<GradientId> {
        let anti_alias = self.gradient_anti_alias;
        let (key, function_key, coords, count) =
            shading_key(&shape, stops, periods.as_ref(), space, anti_alias)?;
        let center = match shape {
            Gradient::Sweep([x, y, _]) => Some([x.to_bits(), y.to_bits()]),
            _ => None,
        };
        let owner = self.serial;
        let handle = |id, mesh| GradientId {
            owner,
            id,
            sweep: center.map(|center| Sweep { center, mesh }),
        };
        if let Some(&(id, mesh)) = self.gradients.get(&key) {
            return Ok(handle(id, mesh));
        }
        let colors = self.colors;
        let write_attributes = |dict: &mut pdf_writer::Dict<'_>| {
            if anti_alias {
                dict.pair(Name(b"AntiAlias"), true);
            }
            let entry = dict.insert(Name(b"ColorSpace"));
            match space {
                Some(Override::Ink(id)) => entry.primitive(id),
                Some(Override::Profile(id)) => {
                    entry
                        .start::<pdf_writer::writers::ColorSpace>()
                        .icc_based(id);
                }
                None => colors.write(entry.start(), count),
            }
        };
        let compress = self.compress;
        let filter = compress.then_some(Name(b"FlateDecode"));
        let local = periods.as_ref().and_then(|p| p.local);
        let sectors = match (shape, &periods) {
            (Gradient::Sweep(_), Some(p)) => solid_sectors(stops, p),
            _ => None,
        };
        let kind = match shape {
            Gradient::Radial(_) if local.is_some() => FunctionShadingType::Function,
            Gradient::Linear(_) => FunctionShadingType::Axial,
            Gradient::Radial(_) => FunctionShadingType::Radial,
            Gradient::Sweep(_) if periods.is_some() && sectors.is_none() => {
                FunctionShadingType::Function
            }
            Gradient::Sweep([_, _, start]) => {
                let id = self.reserve()?;
                let header = |mesh: &mut pdf_writer::Dict<'_>, ascii| {
                    crate::stream_data::filters(mesh, ascii, filter);
                    mesh.pair(Name(b"ShadingType"), 6)
                        .pair(Name(b"BitsPerCoordinate"), 16)
                        .pair(Name(b"BitsPerComponent"), 8)
                        .pair(Name(b"BitsPerFlag"), 8)
                        .insert(Name(b"Decode"))
                        .array()
                        .items(
                            [-1_f32, 1., -1., 1.]
                                .into_iter()
                                .chain((0..count).flat_map(|_| [0., 1.])),
                        );
                    write_attributes(mesh);
                };
                if let Some(sectors) = sectors {
                    self.writer.write_blocks(
                        id,
                        compress,
                        header,
                        sweep_blocks(start, sectors.as_slice()),
                    )?;
                } else {
                    self.writer
                        .write_blocks(id, compress, header, sweep_blocks(start, stops))?;
                }
                self.gradients.insert(key, (id, true));
                self.colors_locked = true;
                return Ok(handle(id, true));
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
        } else if periods.is_some() || stops.len() > 513 {
            // Dense padded ramps would require a separate object per
            // interval and two Encode entries per interval in one array.
            let id = self.reserve()?;
            let header = |dict: &mut pdf_writer::Dict<'_>, ascii| {
                crate::stream_data::filters(dict, ascii, filter);
                dict.pair(Name(b"FunctionType"), 4);
                let mut input = dict.insert(Name(b"Domain")).array();
                if let Some(domain) = domain {
                    input.items(domain);
                } else {
                    input.items([0_f32, 1.]);
                }
                drop(input);
                dict.insert(Name(b"Range"))
                    .array()
                    .items((0..count).flat_map(|_| [0_f32, 1.]));
            };
            // Keep common ramps in the object batch. Calculator operators
            // and operands are ASCII, including in binary documents.
            if stops.len() <= 128 {
                let mut code = Vec::new();
                spread::function(&mut code, stops, periods.as_ref())?;
                self.writer.write_payload(id, &code, compress, header)?;
            } else {
                let ascii = self.writer.ascii && compress;
                self.writer.stream_at(
                    id,
                    |dict| header(dict, ascii),
                    |out| {
                        crate::stream_data::encode(out, ascii, compress, |out| {
                            let mut code =
                                std::io::BufWriter::with_capacity(crate::writer::BATCH_BYTES, out);
                            let result = spread::function(&mut code, stops, periods.as_ref());
                            // Never retry a failed write during BufWriter::drop.
                            let (out, tail) = code.into_parts();
                            result?;
                            out.write_all(&tail.map_err(std::io::Error::other)?)
                        })
                    },
                )?;
            }
            id
        } else {
            let mut segments = Vec::with_capacity(stops.len() - 1);
            let spans = || stops.pairs().filter(|pair| pair[0].0 < pair[1].0);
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
            write_attributes(&mut shading);
        })?;
        self.gradients.insert(key, (id, false));
        self.colors_locked = true;
        Ok(handle(id, false))
    }
}

fn periods(
    shape: Gradient,
    interval: std::ops::Range<f32>,
    spread: GradientSpread,
) -> Result<spread::Periods> {
    let start = f64::from(interval.start);
    let period = f64::from(interval.end) - start;
    let span = period.recip() as f32;
    if !period.is_finite() || !span.is_finite() || span <= 0. {
        return Err(invalid("invalid gradient interval"));
    }
    let mapping = if spread == GradientSpread::Pad {
        if !(interval.end - interval.start).is_finite() {
            return Err(invalid("gradient interval overflow"));
        }
        spread::Mapping::Pad {
            start: interval.start,
            end: interval.end,
        }
    } else {
        let reflect = spread == GradientSpread::Reflect;
        spread::Mapping::Periodic {
            start: (-start / period).rem_euclid(if reflect { 2. } else { 1. }) as f32,
            span,
            reflect,
        }
    };
    Ok(spread::Periods {
        shape,
        mapping,
        local: None,
    })
}

impl<W: Write> Page<'_, W> {
    /// Set the document-wide hint, including for later pages.
    /// See [Document::set_gradient_anti_alias].
    pub fn set_gradient_anti_alias(&mut self, enabled: bool) -> bool {
        self.doc.set_gradient_anti_alias(enabled)
    }

    /// Register while drawing. See [Document::register_icc_gradient].
    pub fn register_icc_gradient(
        &mut self,
        profile: IccProfileId,
        shape: Gradient,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.doc.register_icc_gradient(profile, shape, stops)
    }

    /// See [Document::register_icc_gradient_with_spread].
    pub fn register_icc_gradient_with_spread(
        &mut self,
        profile: IccProfileId,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, Color)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        self.doc
            .register_icc_gradient_with_spread(profile, shape, stops, spread, bounds)
    }

    /// See [Document::register_repeating_icc_gradient].
    pub fn register_repeating_icc_gradient(
        &mut self,
        profile: IccProfileId,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
    ) -> Result<GradientId> {
        self.doc
            .register_repeating_icc_gradient(profile, shape, interval, stops)
    }

    /// Register while drawing. See [Document::register_spot_gradient].
    pub fn register_spot_gradient(
        &mut self,
        ink: &SpotColor,
        shape: Gradient,
        stops: &[(f32, u8)],
    ) -> Result<GradientId> {
        self.doc.register_spot_gradient(ink, shape, stops)
    }

    /// See [Document::register_spot_gradient_with_spread].
    pub fn register_spot_gradient_with_spread(
        &mut self,
        ink: &SpotColor,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, u8)],
        spread: GradientSpread,
        bounds: crate::geom::Rect,
    ) -> Result<GradientId> {
        self.doc
            .register_spot_gradient_with_spread(ink, shape, stops, spread, bounds)
    }

    /// See [Document::register_repeating_spot_gradient].
    pub fn register_repeating_spot_gradient(
        &mut self,
        ink: &SpotColor,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, u8)],
    ) -> Result<GradientId> {
        self.doc
            .register_repeating_spot_gradient(ink, shape, interval, stops)
    }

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
        shape: impl Into<GradientGeometry>,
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

    /// See [Document::register_gradient_interval].
    pub fn register_gradient_interval(
        &mut self,
        shape: Gradient,
        interval: std::ops::Range<f32>,
        stops: &[(f32, Color)],
        spread: GradientSpread,
    ) -> Result<GradientId> {
        self.doc
            .register_gradient_interval(shape, interval, stops, spread)
    }

    /// Clip a shading to a path without changing the surrounding graphics state.
    pub fn fill_gradient(
        &mut self,
        gradient: GradientId,
        path: &Path,
        rule: FillRule,
    ) -> Result<()> {
        let clip = paint::CheckedPath::new(path)?;
        let (id, center) = gradient.resolve(self.doc)?;
        let mut matrix = None;
        if let Some([x, y]) = center {
            let bounds = path.bounds();
            let dx = (bounds.left() - x).abs().max((bounds.right() - x).abs());
            let dy = (bounds.top() - y).abs().max((bounds.bottom() - y).abs());
            // Circumscribe the clip even at the midpoint of a mesh chord.
            let scale = dx.hypot(dy) * 1.01;
            if !crate::writer::encodable_coordinate(scale) {
                return Err(invalid("sweep extent overflow"));
            }
            if scale == 0. {
                return Ok(());
            }
            matrix = Some([scale, 0., 0., scale, x, y]);
        }
        // Paint the entire unit fan once under a soft mask or opacity.
        // Adjacent mesh patches can otherwise darken their shared edges.
        let unit = crate::PageBox::new(-1., -1., 1., 1.);
        let group = if self.drawing.composite_sweeps && gradient.sweep.is_some_and(|s| s.mesh) {
            if let Some((_, group)) = self.doc.last_sweep_group.filter(|&(key, _)| key == id) {
                Some(group)
            } else {
                self.begin_group(unit)?;
                self.draw_shading(id);
                let group = self.end_group(crate::GroupOptions {
                    isolated: false,
                    knockout: false,
                })?;
                self.doc.last_sweep_group = Some((id, group.id));
                Some(group.id)
            }
        } else {
            None
        };
        self.drawing.content.save_state();
        clip.clip(&mut self.drawing.content, rule);
        if let Some(matrix) = matrix {
            self.drawing.content.transform(matrix);
        }
        let result = if let Some(group) = group {
            self.place_form(&format!("G{}", group.get()), group, Some(unit))
        } else {
            self.draw_shading(id);
            Ok(())
        };
        self.drawing.content.restore_state();
        result
    }

    fn draw_shading(&mut self, id: Ref) {
        self.drawing.shadings.insert(id);
        self.drawing
            .content
            .shading(Name(format!("Sh{}", id.get()).as_bytes()));
    }
}

// Adaptive sampling of a Type 1 shading can miss whole sectors when
// several probes land on the same flat color. Give those edges to the
// renderer explicitly, within the subdivision budget of a single fan.
fn solid_sectors<S: Stops>(stops: S, p: &spread::Periods) -> Option<Vec<(f32, S::Sample)>> {
    let spread::Mapping::Periodic {
        start,
        span,
        reflect: false,
    } = p.mapping
    else {
        return None;
    };
    const LIMIT: usize = 32;
    if span > LIMIT as f32 || !(4..=LIMIT * 2).contains(&stops.len()) {
        return None;
    }
    if stops
        .pairs()
        .any(|w| w[0].0 < w[1].0 && w[0].1.samples() != w[1].1.samples())
    {
        return None;
    }
    let mut edges = Vec::new();
    let start = f64::from(start);
    let span = f64::from(span);
    for cycle in 0..=span.ceil() as usize {
        let position = |t: f32| ((cycle as f64 - start + f64::from(t)) / span).clamp(0., 1.) as f32;
        for pair in stops.pairs() {
            let a = position(pair[0].0);
            let b = position(pair[1].0);
            if a < b {
                // Keep very narrow sectors in the calculator rather than
                // collapsing both rays onto a single 16-bit mesh coordinate.
                if edges.len() == LIMIT * 2 || b - a < 1. / 65535. {
                    return None;
                }
                edges.extend([(a, pair[0].1), (b, pair[1].1)]);
            }
        }
    }
    (!edges.is_empty()).then_some(edges)
}

// A unit fan of degenerate Coons patches. Only the angular coordinate
// changes color. Each chord covers at most 1/32 turn, so the mesh is
// independent of the page size and can be shared between different clips.
// Fill the caller's buffer and return whether another block follows.
// At most 32 extra subdivisions per turn and 65 bytes per CMYK patch
// keep each block below 36 KiB. Carry the shared edge across blocks.
fn sweep_blocks(start: f32, stops: impl Stops) -> impl FnMut(&mut Vec<u8>) -> bool {
    let angle = f64::from(start).rem_euclid(360.).to_radians();
    let point = move |t: f64| {
        let (y, x) = (angle + t * std::f64::consts::TAU).sin_cos();
        [x, y]
    };
    let mut a = point(0.);
    let mut pairs = stops.pairs();
    move |data| {
        for pair in pairs.by_ref().take(512) {
            let (from, n) = pair[0].1.samples();
            let (to, _) = pair[1].1.samples();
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
                        data.push(
                            (f64::from(from[k]) * (1. - t) + f64::from(to[k]) * t).round() as u8,
                        );
                    }
                }
                a = b;
            }
        }
        pairs.len() != 0
    }
}

fn shading_key<'a>(
    shape: &'a Gradient,
    stops: impl Stops,
    periods: Option<&spread::Periods>,
    space: Option<Override>,
    anti_alias: bool,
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
    if !coords
        .iter()
        .copied()
        .all(crate::writer::encodable_coordinate)
        || stops.len() < 2
        || stops.at(0).0 != 0.
        || stops.at(stops.len() - 1).0 != 1.
    {
        return Err(invalid("invalid gradient coordinates or endpoints"));
    }
    let count = stops.at(0).1.samples().1;
    let mut hash = blake3::Hasher::new();
    // Hash the calculator inputs separately from the geometry that
    // places it. Sweep angles and radial cone parameters affect the code.
    hash.update(&[count as u8])
        .update(&stops.len().to_le_bytes());
    if let Some(p) = periods {
        let (mode, a, b) = match p.mapping {
            spread::Mapping::Pad { start, end } => (2, start, end),
            spread::Mapping::Periodic {
                start,
                span,
                reflect,
            } => (u8::from(reflect), start, span),
        };
        hash.update(&[1, mode])
            .update(&a.to_le_bytes())
            .update(&b.to_le_bytes());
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
    for i in 0..stops.len() {
        let (offset, color) = stops.at(i);
        let (bytes, n) = color.samples();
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
    // A numeric function can be shared across spaces. Profile streams and
    // separation dictionaries have distinct document-local object numbers.
    let resource = match space {
        Some(Override::Ink(id) | Override::Profile(id)) => id.get(),
        None => 0,
    };
    hash.update(&resource.to_le_bytes());
    hash.update(&[coords.len() as u8, u8::from(anti_alias)]);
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
    shading_key(&adjusted, stops, None, None, false).map(|_| ())
}
