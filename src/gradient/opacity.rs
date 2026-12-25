use super::{
    Color, Document, FillRule, Gradient, GradientGeometry, GradientId, GradientSpread, Page,
};
use crate::{
    Group, GroupOptions, IccProfileId, MaskType, PageBox, PageSettings, SpotColor, Transparency,
    geom::{PathBuilder, Rect},
    writer::invalid,
};
use std::io::{Result, Write};

/// An unpremultiplied RGB stop with an independent alpha byte.
/// The fourth component is 0 for transparent and 255 for opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RgbaStop {
    pub offset: crate::geom::NormalizedF32,
    pub color: [u8; 4],
}

#[derive(Clone, Copy)]
struct Layer<F> {
    start: usize,
    len: usize,
    sample: F,
}

impl<F: Fn(usize) -> (f32, Color) + Copy> Layer<F> {
    fn new(len: usize, sample: F) -> Self {
        Self {
            start: 0,
            len,
            sample,
        }
    }
}

impl<F: Fn(usize) -> (f32, Color) + Copy> super::Stops for Layer<F> {
    type Sample = Color;
    fn len(self) -> usize {
        self.len
    }
    fn at(self, index: usize) -> (f32, Color) {
        (self.sample)(self.start + index)
    }
    fn slice(self, range: std::ops::Range<usize>) -> Self {
        Self {
            start: self.start + range.start,
            len: range.len(),
            ..self
        }
    }
}

impl<W: Write> Document<W> {
    /// Register separate color and coverage shadings for custom patterns and clips.
    /// Stops follow [Self::register_gradient]. Supply local bounds for Repeat or
    /// Reflect unless the shape has an explicit [Gradient::interval].
    ///
    /// The second handle is absent for fully opaque stops. Otherwise paint
    /// it as a luminosity mask, even for uniform non-opaque alpha. Both
    /// shadings borrow the stops only during registration.
    pub fn register_rgba_gradient(
        &mut self,
        shape: impl Into<GradientGeometry>,
        stops: &[RgbaStop],
        spread: GradientSpread,
        bounds: Option<Rect>,
    ) -> Result<(GradientId, Option<GradientId>)> {
        self.register_rgba_layers(shape.into(), spread, bounds, stops.len(), |i| stops[i])
    }

    pub(crate) fn register_rgba_layers(
        &mut self,
        geometry: GradientGeometry,
        spread: GradientSpread,
        bounds: Option<Rect>,
        len: usize,
        stop: impl Fn(usize) -> RgbaStop + Copy,
    ) -> Result<(GradientId, Option<GradientId>)> {
        let ramp = Layer::new(len, |i| {
            let s = stop(i);
            let [r, g, b, _] = s.color;
            (s.offset.get(), Color::Rgb(r, g, b))
        });
        let color = self.register_spread(geometry, ramp, spread, bounds, None)?;
        if (0..len).all(|i| stop(i).color[3] == 255) {
            return Ok((color, None));
        }
        let colors = self.colors;
        let coverage = Layer::new(len, |i| {
            let s = stop(i);
            (s.offset.get(), colors.mask_sample(s.color[3]))
        });
        let mask = self.register_spread(geometry, coverage, spread, bounds, None)?;
        Ok((color, Some(mask)))
    }
}

impl<W: Write> Page<'_, W> {
    /// See [Document::register_rgba_gradient].
    pub fn register_rgba_gradient(
        &mut self,
        shape: impl Into<GradientGeometry>,
        stops: &[RgbaStop],
        spread: GradientSpread,
        bounds: Option<Rect>,
    ) -> Result<(GradientId, Option<GradientId>)> {
        self.doc
            .register_rgba_gradient(shape, stops, spread, bounds)
    }

    /// Create a reusable vector gradient clipped to a rectangle in local PDF coordinates.
    /// Each stop contains a position, color and opacity (0 transparent, 255 opaque).
    /// [Gradient::interval] applies to both the colors and their opacity.
    /// Stop and spread rules follow [Self::register_gradient_with_spread].
    ///
    /// Paint with [Self::draw_group], optionally inside a transform or clip.
    /// Varying opacity uses a luminosity mask. Even fully opaque results are
    /// transparency groups, so use [Self::fill_gradient] for PDF/A-1.
    pub fn create_gradient_group(
        &mut self,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, Color, u8)],
        spread: GradientSpread,
        bounds: Rect,
    ) -> Result<Group> {
        self.gradient_group(shape.into(), stops, spread, bounds, |color| color, None)
    }

    /// Create a [gradient group](Self::create_gradient_group) whose color
    /// stops use a registered ICC profile. Opacity is independent of the
    /// profile and ranges from 0 (transparent) to 255 (opaque).
    pub fn create_icc_gradient_group(
        &mut self,
        profile: IccProfileId,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, Color, u8)],
        spread: GradientSpread,
        bounds: Rect,
    ) -> Result<Group> {
        let space = self
            .doc
            .gradient_profile(profile, stops.first().map(|s| s.1))?;
        self.gradient_group(shape.into(), stops, spread, bounds, |color| color, space)
    }

    /// Create a [gradient group](Self::create_gradient_group) in a single
    /// separation. Each stop is (position, tint, opacity). Tint ranges from
    /// 0 (paper) to 255 (full ink) independently of opacity.
    pub fn create_spot_gradient_group(
        &mut self,
        ink: &SpotColor,
        shape: impl Into<GradientGeometry>,
        stops: &[(f32, u8, u8)],
        spread: GradientSpread,
        bounds: Rect,
    ) -> Result<Group> {
        let space = super::Override::Ink(ink.reference(self.doc)?);
        // A tint uses a single sample. The override supplies the separation.
        self.gradient_group(
            shape.into(),
            stops,
            spread,
            bounds,
            Color::Gray,
            Some(space),
        )
    }

    fn gradient_group<C: Copy>(
        &mut self,
        geometry: GradientGeometry,
        stops: &[(f32, C, u8)],
        spread: GradientSpread,
        bounds: Rect,
        sample: impl Fn(C) -> Color + Copy,
        space: Option<super::Override>,
    ) -> Result<Group> {
        let settings = PageSettings::new(PageBox::new(
            bounds.left(),
            bounds.top(),
            bounds.right(),
            bounds.bottom(),
        ));
        settings.validate()?;
        let &(_, _, alpha) = stops.first().ok_or_else(|| invalid("empty gradient"))?;
        let ramp = Layer::new(stops.len(), |i| (stops[i].0, sample(stops[i].1)));
        let color = self
            .doc
            .register_spread(geometry, ramp, spread, bounds, space)?;
        let path = PathBuilder::from_rect(bounds);
        let shading_group = |doc: &mut crate::Document<W>, id, options| {
            let mut layer = Page::new(doc, settings);
            layer.nested = true;
            layer.fill_gradient(id, &path, FillRule::NonZero)?;
            layer.finish_as_group(options)
        };
        let style = if stops.iter().all(|s| s.2 == alpha) {
            (alpha != 255).then(|| Transparency::opacity(f32::from(alpha) / 255.))
        } else {
            let colors = self.doc.colors;
            let coverage = Layer::new(stops.len(), |i| {
                (stops[i].0, colors.mask_sample(stops[i].2))
            });
            let opacity = self
                .doc
                .register_spread(geometry, coverage, spread, bounds, None)?;
            let mask = shading_group(self.doc, opacity, GroupOptions::default())?;
            Some(Transparency {
                mask: Some((mask, MaskType::Luminosity)),
                ..Default::default()
            })
        };
        // Some renderers paint neighboring sweep patches over the same pixel.
        // Composite the assembled mesh once so opacity cannot accumulate there.
        let options = GroupOptions {
            isolated: false,
            knockout: false,
        };
        let Some(style) = style else {
            return shading_group(self.doc, color, options);
        };
        let mesh = if geometry.interval.is_none() && matches!(geometry.shape, Gradient::Sweep(_)) {
            Some(shading_group(self.doc, color, options)?)
        } else {
            None
        };
        let mut layer = Page::new(self.doc, settings);
        layer.nested = true;
        layer.with_transparency(style, |p| match &mesh {
            Some(group) => p.draw_group(group),
            None => p.fill_gradient(color, &path, FillRule::NonZero),
        })?;
        layer.finish_as_group(options)
    }
}
