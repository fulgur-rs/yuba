use super::{Color, FillRule, Gradient, GradientSpread, Page};
use crate::{
    Group, GroupOptions, MaskType, PageBox, PageSettings, Transparency,
    geom::{PathBuilder, Rect},
    writer::invalid,
};
use std::io::{Result, Write};

impl<W: Write> Page<'_, W> {
    /// Create a reusable vector gradient clipped to a rectangle in local PDF coordinates.
    /// Each stop contains a position, color and opacity (0 transparent, 255 opaque).
    /// Stop and spread rules follow [Self::register_gradient_with_spread].
    ///
    /// Paint with [Self::draw_group], optionally inside a transform or clip.
    /// Varying opacity uses a luminosity mask. Even fully opaque results are
    /// transparency groups, so use [Self::fill_gradient] for PDF/A-1.
    pub fn create_gradient_group(
        &mut self,
        shape: Gradient,
        stops: &[(f32, Color, u8)],
        spread: GradientSpread,
        bounds: Rect,
    ) -> Result<Group> {
        let settings = PageSettings::new(PageBox::new(
            bounds.left(),
            bounds.top(),
            bounds.right(),
            bounds.bottom(),
        ));
        settings.validate()?;
        let &(_, _, alpha) = stops.first().ok_or_else(|| invalid("empty gradient"))?;
        let mut ramp: Vec<_> = stops.iter().map(|&(pos, color, _)| (pos, color)).collect();
        let color = self.register_gradient_with_spread(shape, &ramp, spread, bounds)?;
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
            for (entry, stop) in ramp.iter_mut().zip(stops) {
                entry.1 = self.doc.colors.mask_sample(stop.2);
            }
            let opacity = self.register_gradient_with_spread(shape, &ramp, spread, bounds)?;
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
        let mesh = if matches!(shape, Gradient::Sweep(_)) {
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
