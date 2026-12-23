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
pub(super) fn clip(page: &mut Page<'_, impl Write>, path: &usvg::Path) {
    paint::fill_path(
        page.content(),
        path.data(),
        Fill {
            color: Color::Gray(255),
            rule: rule(path),
        },
    );
}
pub(super) fn draw(
    page: &mut Page<'_, impl Write>,
    path: &usvg::Path,
    patterns: &Patterns,
) -> Result<()> {
    let stroke_first = path.paint_order() == PaintOrder::StrokeAndFill;
    for stroke in [stroke_first, !stroke_first] {
        if stroke {
            if let Some(s) = path.stroke().filter(|s| visible(s.paint())) {
                let join = match s.linejoin() {
                    usvg::LineJoin::Miter => LineJoin::Miter,
                    usvg::LineJoin::Round => LineJoin::Round,
                    usvg::LineJoin::Bevel => LineJoin::Bevel,
                    usvg::LineJoin::MiterClip => {
                        let outline = clipped_stroke(path, s)?;
                        apply(
                            page,
                            path,
                            s.paint(),
                            s.opacity().get(),
                            Pass::Outline(&outline),
                            patterns,
                        )?;
                        continue;
                    }
                };
                let dash = s.dasharray().unwrap_or_default().to_vec();
                let period = dash.iter().sum::<f32>() * if dash.len() % 2 == 1 { 2. } else { 1. };
                let style = Stroke {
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

// PDF has no clipped miter join. Expand only this stroke in local
// coordinates, preserving the original paint space. The stroker expects
// dashes to be applied separately to the centerline.
fn clipped_stroke(path: &usvg::Path, stroke: &usvg::Stroke) -> Result<tiny_skia_path::Path> {
    let style = stroke.to_tiny_skia();
    let scale = tiny_skia_path::PathStroker::compute_resolution_scale(&path.abs_transform());
    let dashed;
    let center = if let Some(dash) = &style.dash {
        dashed = path
            .data()
            .dash(dash, scale)
            .ok_or_else(|| invalid("cannot expand SVG dash pattern"))?;
        &dashed
    } else {
        path.data()
    };
    center
        .stroke(&style, scale)
        .ok_or_else(|| invalid("cannot expand SVG miter-clip stroke"))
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
            paint::fill_path(
                page.content(),
                data,
                Fill {
                    rule: fill_rule,
                    color,
                },
            );
            return Ok(());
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
    let register = |page: &mut Page<'_, _>, alpha: bool| -> Result<Pattern> {
        let mut stops = Vec::with_capacity(base.stops().len() + 2);
        for s in base.stops() {
            let c = if alpha {
                Color::Gray((255. * s.opacity().get()).round() as u8)
            } else {
                color(s.color())
            };
            stops.push((s.offset().get(), c));
        }
        let first = *stops.first().ok_or_else(|| invalid("empty SVG gradient"))?;
        if first.0 > 0. {
            stops.insert(0, (0., first.1));
        }
        let last = *stops.last().unwrap();
        if last.0 < 1. {
            stops.push((1., last.1));
        }
        let id = page
            .doc
            .register_gradient_with_spread(shape, &stops, spread, bounds)?;
        page.gradient_pattern(id, base.transform())
    };
    let pattern = register(page, false)?;
    if base.stops().iter().all(|s| s.opacity().get() == 1.) {
        return draw(page, &pattern);
    }
    let alpha = register(page, true)?;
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
