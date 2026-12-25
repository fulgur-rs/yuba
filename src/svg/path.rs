use crate::{
    Gradient, GradientSpread, GroupOptions, MaskType, Page, Pattern, Transparency,
    paint::{self, Color, Fill, FillRule, LineCap, LineJoin, Stroke},
    writer::invalid,
};
use std::io::{Result, Write};
use usvg::{Paint, PaintOrder};

// The tree owns every tile throughout traversal.
pub(super) type Patterns = std::collections::HashMap<*const usvg::Pattern, Pattern>;

fn rule(path: &usvg::Path) -> FillRule {
    match path.fill().map(usvg::Fill::rule) {
        Some(usvg::FillRule::EvenOdd) => FillRule::EvenOdd,
        _ => FillRule::NonZero,
    }
}
pub(super) fn clip(page: &mut Page<'_, impl Write>, path: &usvg::Path) -> Result<()> {
    paint::fill_path(
        page.content(),
        path.data(),
        Fill {
            color: Color::Gray(255),
            rule: rule(path),
        },
    )
}
// A clipped miter requires an expanded outline instead of a PDF stroke.
fn stroke_style(s: &usvg::Stroke) -> Option<Stroke> {
    let join = match s.linejoin() {
        usvg::LineJoin::Miter => LineJoin::Miter,
        usvg::LineJoin::Round => LineJoin::Round,
        usvg::LineJoin::Bevel => LineJoin::Bevel,
        usvg::LineJoin::MiterClip => return None,
    };
    let dash = s.dasharray().unwrap_or_default().to_vec();
    let period = dash.iter().sum::<f32>() * if dash.len() % 2 == 1 { 2. } else { 1. };
    Some(Stroke {
        width: s.width().get(),
        dash_offset: if period > 0. {
            s.dashoffset().rem_euclid(period)
        } else {
            0.
        },
        dash,
        cap: match s.linecap() {
            usvg::LineCap::Butt => LineCap::Butt,
            usvg::LineCap::Square => LineCap::Square,
            usvg::LineCap::Round => LineCap::Round,
        },
        join,
        miter_limit: s.miterlimit().get(),
        ..Default::default()
    })
}

pub(super) fn draw(
    page: &mut Page<'_, impl Write>,
    path: &usvg::Path,
    patterns: &Patterns,
) -> Result<()> {
    let stroke_first = path.paint_order() == PaintOrder::StrokeAndFill;
    // B/B* can knock out the underlying fill in a transparent stroke.
    // Use a single path only when neither pass needs alpha compositing.
    if !stroke_first
        && let (Some(f), Some(s)) = (path.fill(), path.stroke())
        && f.opacity().get() == 1.
        && s.opacity().get() == 1.
        && let (Paint::Color(fc), Paint::Color(sc)) = (f.paint(), s.paint())
        && path.data().bounds().to_non_zero_rect().is_some()
        && let Some(mut style) = stroke_style(s)
    {
        style.color = color(*sc);
        let fill = Fill {
            color: color(*fc),
            rule: rule(path),
        };
        return paint::fill_and_stroke_path(page.content(), path.data(), fill, &style);
    }
    for stroke in [stroke_first, !stroke_first] {
        if stroke {
            if let Some(s) = path.stroke().filter(|s| visible(s.paint())) {
                let Some(style) = stroke_style(s) else {
                    let outline = crate::geom::stroke_outline(
                        path.data(),
                        &s.to_tiny_skia(),
                        path.abs_transform(),
                    )?;
                    apply(
                        page,
                        path,
                        s.paint(),
                        s.opacity().get(),
                        Pass::Outline(&outline),
                        patterns,
                    )?;
                    continue;
                };
                apply(
                    page,
                    path,
                    s.paint(),
                    s.opacity().get(),
                    Pass::Stroke(style),
                    patterns,
                )?;
            }
        } else if let Some(f) = path.fill().filter(|f| visible(f.paint()))
            && path.data().bounds().to_non_zero_rect().is_some()
        {
            apply(
                page,
                path,
                f.paint(),
                f.opacity().get(),
                Pass::Fill,
                patterns,
            )?;
        }
    }
    Ok(())
}
fn color(c: usvg::Color) -> Color {
    Color::Rgb(c.red, c.green, c.blue)
}
// SVG 2 §14.2.3.2 leaves the background untouched when both circles
// coincide. The other paint pass and clipping geometry remain independent.
pub(super) fn visible(ink: &Paint) -> bool {
    !matches!(ink, Paint::RadialGradient(g)
        if g.fx() == g.cx() && g.fy() == g.cy() && g.fr().get() == g.r().get())
}

enum Pass<'a> {
    Fill,
    Stroke(Stroke),
    Outline(&'a tiny_skia_path::Path),
}

fn apply(
    page: &mut Page<'_, impl Write>,
    path: &usvg::Path,
    ink: &Paint,
    opacity: f32,
    pass: Pass<'_>,
    patterns: &Patterns,
) -> Result<()> {
    if opacity != 1. {
        return page.with_transparency(Transparency::opacity(opacity), |p| {
            apply(p, path, ink, 1., pass, patterns)
        });
    }
    let (data, fill_rule, bounds, stroke) = match pass {
        Pass::Outline(data) => (data, FillRule::NonZero, data.bounds(), None),
        Pass::Fill => (path.data(), rule(path), path.bounding_box(), None),
        Pass::Stroke(style) => (
            path.data(),
            rule(path),
            path.stroke_bounding_box(),
            Some(style),
        ),
    };
    let draw = |page: &mut Page<'_, _>, pattern: &Pattern| match &stroke {
        Some(style) => page.stroke_pattern(pattern, data, style),
        None => page.fill_pattern(pattern, data, fill_rule),
    };
    let (shape, base): (_, &usvg::BaseGradient) = match ink {
        Paint::Color(c) => {
            let color = color(*c);
            if let Some(mut style) = stroke {
                style.color = color;
                return paint::stroke_path(page.content(), data, &style);
            }
            return paint::fill_path(
                page.content(),
                data,
                Fill {
                    rule: fill_rule,
                    color,
                },
            );
        }
        Paint::LinearGradient(g) => (Gradient::Linear([g.x1(), g.y1(), g.x2(), g.y2()]), g),
        Paint::RadialGradient(g) => (
            Gradient::Radial([g.fx(), g.fy(), g.fr().get(), g.cx(), g.cy(), g.r().get()]),
            g,
        ),
        Paint::Pattern(p) => return draw(page, &patterns[&std::sync::Arc::as_ptr(p)]),
    };
    let spread = match base.spread_method() {
        usvg::SpreadMethod::Pad => GradientSpread::Pad,
        usvg::SpreadMethod::Repeat => GradientSpread::Repeat,
        usvg::SpreadMethod::Reflect => GradientSpread::Reflect,
    };
    let inv = base
        .transform()
        .invert()
        .ok_or_else(|| invalid("singular SVG gradient"))?;
    let Some(rect) = bounds.to_non_zero_rect() else {
        return Ok(());
    };
    let bounds = rect
        .to_rect()
        .transform(inv)
        .ok_or_else(|| invalid("invalid SVG gradient bounds"))?;
    // SVG extends the end colors when the first or last offset is
    // interior. Expose those extra stops without copying the source.
    let stops = base.stops();
    let first = stops.first().ok_or_else(|| invalid("empty SVG gradient"))?;
    let last = stops.last().unwrap();
    let prefix = usize::from(first.offset().get() > 0.);
    let len = prefix + stops.len() + usize::from(last.offset().get() < 1.);
    let (id, alpha) =
        page.doc
            .register_rgba_layers(shape.into(), spread, Some(bounds), len, |i| {
                let (s, offset) = if i < prefix {
                    (first, crate::geom::NormalizedF32::ZERO)
                } else if let Some(s) = stops.get(i - prefix) {
                    (s, s.offset())
                } else {
                    (last, crate::geom::NormalizedF32::ONE)
                };
                let c = s.color();
                crate::RgbaStop {
                    offset,
                    color: [
                        c.red,
                        c.green,
                        c.blue,
                        (255. * s.opacity().get()).round() as u8,
                    ],
                }
            })?;
    let pattern = page.gradient_pattern(id, base.transform())?;
    let Some(alpha) = alpha else {
        return draw(page, &pattern);
    };
    let alpha = page.gradient_pattern(alpha, base.transform())?;
    page.begin_group(super::bounds(rect))?;
    page.fill_pattern(
        &alpha,
        &crate::geom::PathBuilder::from_rect(rect.to_rect()),
        FillRule::NonZero,
    )?;
    let mask = page.end_group(GroupOptions::default())?;
    page.with_transparency(
        Transparency {
            mask: Some((mask, MaskType::Luminosity)),
            ..Default::default()
        },
        |p| draw(p, &pattern),
    )
}
