//! Evaluate paint graphs iteratively. Keep a cursor per layer list, so a
//! large branch factor cannot multiply the size of the pending stack.
mod brush;
mod composite;
mod instance;
use super::*;
use composite::{Base, Composite};
use instance::Instance;
use read_fonts::tables::colr::{ClipBox, Colr, CompositeMode, Paint};
use read_fonts::tables::variations::FloatItemDeltaTarget;
use std::collections::HashSet;
use tiny_skia_path::Transform;

enum Step<'a> {
    Visit(Paint<'a>, Transform),
    Layers(std::ops::Range<usize>, Transform),
    Leave(usize),
    RestoreClip(Option<Rect>),
    FinishMask(u16, Transform, Option<Rect>),
    Discard(Paint<'a>, Transform),
    Resume,
    Source(Composite, Paint<'a>, Transform, usize),
    Compose(Composite, Option<Rect>, usize),
}

fn unsupported(message: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, message)
}

fn bad(_: read_fonts::ReadError) -> std::io::Error {
    invalid("invalid COLR v1 reference")
}

impl<W: Write> Page<'_, W> {
    pub(super) fn paint_v1<'a>(
        &mut self,
        id: FontId,
        face: &Face<'_>,
        colr: &Colr<'a>,
        mut palette: Palette<'a>,
        gid: u16,
        root: Paint<'a>,
    ) -> Result<(Group, bool)> {
        let b = face.global_bounding_box();
        let outlines = Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        );
        let colr = &mut Instance::new(colr.clone(), face)?;
        colr.remaining = self.doc.colr_limits.max_variation_work;
        let clip = clip_box(colr, gid)?;
        self.begin_group(clip.unwrap_or(outlines))?;
        // Masks and sweep forms use local glyph coordinates. Drop the lookup table
        // once the complete color glyph has been emitted.
        let mut forms = brush::Forms::default();
        let mut backdrops = Vec::new();
        let mut gradient = None;
        let mut events = 0usize;
        let mut foreground = None;
        let bounds = walk(
            colr,
            &mut palette,
            root,
            Geometry {
                count: face.number_of_glyphs(),
                outlines,
                clip,
            },
            self.doc.colr_limits,
            |event, bounds| {
                events += 1;
                match event {
                    Event::BeginMask(_) => self.begin_group(bounds)?,
                    Event::FinishMask(key, t) => {
                        self.set_group_bounds(bounds)?;
                        let isolate = !self.drawing.states.is_empty();
                        let art = self.end_group(Default::default())?;
                        if let Some(mut mask) = self.layer_outline(id, face, key, outlines)? {
                            if !t.is_identity() {
                                self.begin_group(bounds)?;
                                self.content().transform(crate::paint::matrix(t));
                                self.draw_group(&mask)?;
                                mask = self.end_group(Default::default())?;
                            }
                            // Isolate child graphics states so Ghostscript
                            // keeps the outer outline mask when a child uses
                            // its own soft mask. Preserve the child's RGB for
                            // composites that also need its color.
                            let art = if isolate {
                                self.begin_group(bounds)?;
                                self.draw_group(&art)?;
                                self.end_group(Default::default())?
                            } else {
                                art
                            };
                            self.with_transparency(
                                Transparency {
                                    mask: Some((mask, crate::MaskType::Alpha)),
                                    ..Default::default()
                                },
                                |p| p.draw_group(&art),
                            )?;
                        }
                    }
                    Event::Fill(t, area, brush) => {
                        self.content()
                            .save_state()
                            .transform(crate::paint::matrix(t));
                        gradient = brush.fill(self, area, &mut forms)?.map(|id| (id, t, area));
                        self.content().restore_state();
                    }
                    Event::Backdrop(_) => {
                        gradient = None;
                        self.begin_group(bounds)?;
                    }
                    Event::Source(base) => {
                        self.set_group_bounds(bounds)?;
                        let backdrop = self.end_group(Default::default())?;
                        self.begin_group(bounds)?;
                        // Atop = B_alpha * (S_premul + (1 - S_alpha) * B_color).
                        // Seed the source group with the unassociated base color.
                        // The backdrop mask supplies both shape and opacity once.
                        match base {
                            Base::Solid(rgb) => {
                                self.content().save_state();
                                if let Some(rgb) = rgb {
                                    let [r, g, b] = rgb.map(|v| f32::from(v) / 255.);
                                    self.content().set_fill_rgb(r, g, b);
                                }
                                self.content()
                                    .rect(
                                        bounds.x1,
                                        bounds.y1,
                                        bounds.x2 - bounds.x1,
                                        bounds.y2 - bounds.y1,
                                    )
                                    .fill_nonzero()
                                    .restore_state();
                            }
                            Base::Gradient => {
                                // A missing outline leaves an empty mask.
                                if let Some((id, t, area)) = gradient.take() {
                                    let rect = crate::geom::Rect::from_ltrb(
                                        area.x1, area.y1, area.x2, area.y2,
                                    )
                                    .ok_or_else(|| invalid("invalid COLR bounds"))?;
                                    self.content()
                                        .save_state()
                                        .transform(crate::paint::matrix(t));
                                    self.fill_gradient(
                                        id,
                                        &crate::geom::PathBuilder::from_rect(rect),
                                        crate::paint::FillRule::NonZero,
                                    )?;
                                    self.content().restore_state();
                                }
                            }
                            Base::Empty => {}
                            Base::Mixed => composite::seed_atop(self, bounds, &backdrop)?,
                        }
                        backdrops.push(backdrop);
                    }
                    Event::Compose(mode) => {
                        self.set_group_bounds(bounds)?;
                        let source = self.end_group(Default::default())?;
                        let backdrop = backdrops.pop().expect("balanced composite traversal");
                        mode.draw(self, bounds, backdrop, source)?;
                    }
                    Event::Clip(points) => {
                        let [a, b, c, d] = points;
                        self.content()
                            .save_state()
                            .move_to(a.x, a.y)
                            .line_to(b.x, b.y)
                            .line_to(c.x, c.y)
                            .line_to(d.x, d.y)
                            .close_path()
                            .clip_nonzero()
                            .end_path();
                    }
                    Event::Restore => {
                        self.content().restore_state();
                    }
                    Event::Layer(key, t, brush) => {
                        if let Some(group) = self.layer_outline(id, face, key, outlines)? {
                            if events == 1
                                && clip.is_none()
                                && t.is_identity()
                                && matches!(brush, brush::Brush::Solid(None, 1.))
                            {
                                foreground = Some(key);
                            }
                            self.content()
                                .save_state()
                                .transform(crate::paint::matrix(t));
                            gradient = brush
                                .draw(self, &group, outlines, &mut forms)?
                                .map(|id| (id, t, outlines));
                            self.content().restore_state();
                        }
                    }
                }
                Ok(())
            },
        )?;
        if let Some(layer) = foreground.filter(|_| events == 1) {
            self.doc.fonts[id.slot]
                .color
                .as_mut()
                .unwrap()
                .foreground_outlines
                .insert(gid, layer);
        }
        self.set_group_bounds(bounds)?;
        Ok((self.end_group(Default::default())?, palette.used_foreground))
    }
}

fn clip_box(colr: &mut Instance<'_>, gid: u16) -> Result<Option<Rect>> {
    if colr.clip_list().is_none() {
        return Ok(None);
    }
    let rect = match colr.v1_clip_box(gid.into()).map_err(bad)? {
        Some(ClipBox::Format1(c)) => Rect::new(
            c.x_min().to_i16().into(),
            c.y_min().to_i16().into(),
            c.x_max().to_i16().into(),
            c.y_max().to_i16().into(),
        ),
        Some(ClipBox::Format2(c)) => {
            let [x, y, r, t] = colr.deltas(c.var_index_base())?;
            Rect::new(
                c.x_min().apply_float_delta(x).floor(),
                c.y_min().apply_float_delta(y).floor(),
                c.x_max().apply_float_delta(r).ceil(),
                c.y_max().apply_float_delta(t).ceil(),
            )
        }
        None => return Ok(None),
    };
    if rect.x1 >= rect.x2 || rect.y1 >= rect.y2 {
        return Err(invalid("invalid COLR clip"));
    }
    Ok(Some(rect))
}

fn corners(r: Rect, t: Transform) -> Result<[tiny_skia_path::Point; 4]> {
    let point = tiny_skia_path::Point::from_xy;
    let mut points = [
        point(r.x1, r.y1),
        point(r.x2, r.y1),
        point(r.x2, r.y2),
        point(r.x1, r.y2),
    ];
    t.map_points(&mut points);
    if points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err(invalid("invalid transformed COLR bounds"));
    }
    Ok(points)
}

fn extend_bounds(bounds: &mut Rect, source: Rect, t: Transform) -> Result<()> {
    include_points(bounds, corners(source, t)?);
    Ok(())
}

fn include_points(bounds: &mut Rect, points: [tiny_skia_path::Point; 4]) {
    for point in points {
        bounds.x1 = bounds.x1.min(point.x);
        bounds.y1 = bounds.y1.min(point.y);
        bounds.x2 = bounds.x2.max(point.x);
        bounds.y2 = bounds.y2.max(point.y);
    }
}

fn transform<'a>(p: Paint<'a>, colr: &mut Instance<'_>) -> Result<(Paint<'a>, Transform)> {
    use read_fonts::types::FWord;
    let f = |v: FWord| f32::from(v.to_i16());
    let around = |t: Transform, x: f32, y: f32| {
        Transform::from_translate(x, y)
            .pre_concat(t)
            .pre_translate(-x, -y)
    };
    let skew = |x: f32, y: f32| {
        Transform::from_skew(
            -(x * 180.).to_radians().tan(),
            (y * 180.).to_radians().tan(),
        )
    };
    // Variable fields occur in delta-set order. Each field type determines
    // its own fixed-point scale, including mixed angle/coordinate records.
    macro_rules! values {
        ($record:ident, $($field:ident),+) => {{
            let [$($field),+] = colr.deltas($record.var_index_base())?;
            [$($record.$field().apply_float_delta($field)),+]
        }};
    }
    let result = match p {
        Paint::Skew(v) => (
            v.paint(),
            skew(v.x_skew_angle().to_f32(), v.y_skew_angle().to_f32()),
        ),
        Paint::SkewAroundCenter(v) => (
            v.paint(),
            around(
                skew(v.x_skew_angle().to_f32(), v.y_skew_angle().to_f32()),
                f(v.center_x()),
                f(v.center_y()),
            ),
        ),
        Paint::VarTransform(v) => {
            let m = v.transform().map_err(bad)?;
            let [xx, yx, xy, yy, dx, dy] = values!(m, xx, yx, xy, yy, dx, dy);
            (v.paint(), Transform::from_row(xx, yx, xy, yy, dx, dy))
        }
        Paint::VarTranslate(v) => {
            let [dx, dy] = values!(v, dx, dy);
            (v.paint(), Transform::from_translate(dx, dy))
        }
        Paint::VarScale(v) => {
            let [scale_x, scale_y] = values!(v, scale_x, scale_y);
            (v.paint(), Transform::from_scale(scale_x, scale_y))
        }
        Paint::VarScaleAroundCenter(v) => {
            let [scale_x, scale_y, center_x, center_y] =
                values!(v, scale_x, scale_y, center_x, center_y);
            (
                v.paint(),
                around(Transform::from_scale(scale_x, scale_y), center_x, center_y),
            )
        }
        Paint::VarScaleUniform(v) => {
            let [scale] = values!(v, scale);
            (v.paint(), Transform::from_scale(scale, scale))
        }
        Paint::VarScaleUniformAroundCenter(v) => {
            let [scale, center_x, center_y] = values!(v, scale, center_x, center_y);
            (
                v.paint(),
                around(Transform::from_scale(scale, scale), center_x, center_y),
            )
        }
        Paint::VarRotate(v) => {
            let [angle] = values!(v, angle);
            (v.paint(), Transform::from_rotate(angle * 180.))
        }
        Paint::VarRotateAroundCenter(v) => {
            let [angle, center_x, center_y] = values!(v, angle, center_x, center_y);
            (
                v.paint(),
                Transform::from_rotate_at(angle * 180., center_x, center_y),
            )
        }
        Paint::VarSkew(v) => {
            let [x_skew_angle, y_skew_angle] = values!(v, x_skew_angle, y_skew_angle);
            (v.paint(), skew(x_skew_angle, y_skew_angle))
        }
        Paint::VarSkewAroundCenter(v) => {
            let [x_skew_angle, y_skew_angle, center_x, center_y] =
                values!(v, x_skew_angle, y_skew_angle, center_x, center_y);
            (
                v.paint(),
                around(skew(x_skew_angle, y_skew_angle), center_x, center_y),
            )
        }
        Paint::Translate(v) => (v.paint(), Transform::from_translate(f(v.dx()), f(v.dy()))),
        Paint::Transform(v) => {
            let m = v.transform().map_err(bad)?;
            (
                v.paint(),
                Transform::from_row(
                    m.xx().to_f32(),
                    m.yx().to_f32(),
                    m.xy().to_f32(),
                    m.yy().to_f32(),
                    m.dx().to_f32(),
                    m.dy().to_f32(),
                ),
            )
        }
        Paint::Scale(v) => (
            v.paint(),
            Transform::from_scale(v.scale_x().to_f32(), v.scale_y().to_f32()),
        ),
        Paint::ScaleAroundCenter(v) => (
            v.paint(),
            around(
                Transform::from_scale(v.scale_x().to_f32(), v.scale_y().to_f32()),
                f(v.center_x()),
                f(v.center_y()),
            ),
        ),
        Paint::ScaleUniform(v) => (
            v.paint(),
            Transform::from_scale(v.scale().to_f32(), v.scale().to_f32()),
        ),
        Paint::ScaleUniformAroundCenter(v) => (
            v.paint(),
            around(
                Transform::from_scale(v.scale().to_f32(), v.scale().to_f32()),
                f(v.center_x()),
                f(v.center_y()),
            ),
        ),
        Paint::Rotate(v) => (v.paint(), Transform::from_rotate(v.angle().to_f32() * 180.)),
        Paint::RotateAroundCenter(v) => (
            v.paint(),
            Transform::from_rotate_at(v.angle().to_f32() * 180., f(v.center_x()), f(v.center_y())),
        ),
        _ => return Err(unsupported("unsupported COLR v1 paint")),
    };
    Ok((result.0.map_err(bad)?, result.1))
}

enum Event<'a> {
    BeginMask(Transform),
    FinishMask(u16, Transform),
    Fill(Transform, Rect, brush::Brush<'a>),
    Backdrop(bool),
    Source(Base),
    Compose(Composite),
    Clip([tiny_skia_path::Point; 4]),
    Restore,
    Layer(u16, Transform, brush::Brush<'a>),
}

struct Geometry {
    count: u16,
    outlines: Rect,
    clip: Option<Rect>,
}

fn mapped_bounds(rect: Rect, t: Transform) -> Result<Rect> {
    let mut bounds = Rect::new(
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    extend_bounds(&mut bounds, rect, t)?;
    crate::PageSettings::new(bounds).validate()?;
    Ok(bounds)
}

fn is_brush(p: &Paint<'_>) -> bool {
    matches!(
        p,
        Paint::Solid(_)
            | Paint::VarSolid(_)
            | Paint::LinearGradient(_)
            | Paint::VarLinearGradient(_)
            | Paint::RadialGradient(_)
            | Paint::VarRadialGradient(_)
            | Paint::SweepGradient(_)
            | Paint::VarSweepGradient(_)
    )
}

// Inspect only the linear transform prefix. The real traversal still
// checks every reference, matrix, variation and budget. Do not evaluate
// variation deltas twice or follow an unbounded chain on malformed input.
fn transformed_brush(mut paint: Paint<'_>, left: usize) -> Result<bool> {
    for _ in 0..left {
        macro_rules! child {
            ($($kind:ident),+) => {
                match paint {
                    $(Paint::$kind(ref v) => v.paint().map_err(bad)?,)+
                    _ => return Ok(is_brush(&paint)),
                }
            };
        }
        let next = child!(
            Transform,
            VarTransform,
            Translate,
            VarTranslate,
            Scale,
            VarScale,
            ScaleAroundCenter,
            VarScaleAroundCenter,
            ScaleUniform,
            VarScaleUniform,
            ScaleUniformAroundCenter,
            VarScaleUniformAroundCenter,
            Rotate,
            VarRotate,
            RotateAroundCenter,
            VarRotateAroundCenter,
            Skew,
            VarSkew,
            SkewAroundCenter,
            VarSkewAroundCenter
        );
        // Child offsets are unsigned and relative to their parent.
        if next.offset_data().as_ref().as_ptr() == paint.offset_data().as_ref().as_ptr() {
            return Err(invalid("cyclic COLR paint"));
        }
        paint = next;
    }
    Err(invalid("COLR glyph exceeds paint budget"))
}

fn charge_replays(start: usize, left: usize, extra_visits: usize) -> Result<usize> {
    (start - left)
        .checked_mul(extra_visits)
        .and_then(|extra| left.checked_sub(extra))
        .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))
}

// A renderer may fall back for unsupported paints. Validate the rest
// of the graph before allowing that, including all sibling operands.
// Only applied to brush resolution and preflight, never writer errors.
fn defer_unsupported<T: Default>(
    result: Result<T>,
    pending: &mut Option<std::io::Error>,
) -> Result<T> {
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            pending.get_or_insert(e);
            Ok(T::default())
        }
        other => other,
    }
}

fn walk<'a>(
    colr: &mut Instance<'a>,
    palette: &mut Palette<'a>,
    root: Paint<'a>,
    Geometry {
        count,
        outlines,
        mut clip,
    }: Geometry,
    limits: ColrLimits,
    mut emit: impl FnMut(Event<'a>, Rect) -> Result<()>,
) -> Result<Rect> {
    let mut pending = None;
    let explicit = clip.is_some();
    let mut bounds = clip.unwrap_or(outlines);
    let mut stack = vec![Step::Visit(root, Transform::default())];
    let mut active = HashSet::new();
    let mut left = limits.layers.unwrap_or(65536);
    let mut composite_depth = 0usize;
    // Still traverse discarded operands to validate references and charge
    // the paint budget. No PDF resources are needed for those operands.
    let mut discarded = 0;
    // A nested composite makes the enclosing base complex. Its completion
    // sets Mixed, so only the innermost base needs to be tracked.
    let mut base = Base::Mixed;
    while let Some(step) = stack.pop() {
        let current_base = base;
        let mut send = |event| {
            if discarded != 0 {
                return Ok(());
            }
            if !explicit {
                match &event {
                    Event::Layer(_, t, _) | Event::BeginMask(t) if !t.is_identity() => {
                        extend_bounds(&mut bounds, outlines, *t)?
                    }
                    Event::Clip(points) => include_points(&mut bounds, *points),
                    _ => {}
                }
            }
            match &event {
                Event::Backdrop(true) => base = Base::Empty,
                Event::Compose(_) => base = Base::Mixed,
                Event::Layer(_, _, brush) | Event::Fill(_, _, brush)
                    if !matches!(base, Base::Mixed) =>
                {
                    base.observe(brush)
                }
                _ => {}
            }
            emit(event, bounds)
        };
        let (paint, t) = match step {
            Step::Visit(p, t) => (p, t),
            Step::Discard(p, t) => {
                discarded += 1;
                stack.push(Step::Resume);
                stack.push(Step::Visit(p, t));
                continue;
            }
            Step::Resume => {
                discarded -= 1;
                continue;
            }
            Step::Layers(mut list, t) => {
                if let Some(index) = list.next() {
                    stack.push(Step::Layers(list, t));
                    stack.push(Step::Visit(colr.v1_layer(index).map_err(bad)?.0, t));
                }
                continue;
            }
            Step::Source(mode, second, t, start) => {
                // The second operand only contributes within the first
                // one's extent. Use the accumulated glyph bounds as a
                // conservative rectangle, including transformed outlines.
                let seed = if discarded == 0 && matches!(mode, Composite::Atop) {
                    if matches!(current_base, Base::Mixed) {
                        // The base supplies premultiplied color, inverse
                        // alpha for division, and the final alpha mask.
                        left = charge_replays(start, left, 2)?;
                    }
                    current_base
                } else {
                    Base::Empty
                };
                send(Event::Source(seed))?;
                let mode = if matches!((mode, seed), (Composite::Atop, Base::Empty)) {
                    Composite::Empty
                } else {
                    mode
                };
                stack.push(Step::Compose(mode, clip, start));
                stack.push(Step::Visit(second, t));
                if !matches!(mode, Composite::Blend(_) | Composite::Arithmetic { .. })
                    && clip.is_none()
                {
                    clip = Some(bounds);
                }
                continue;
            }
            Step::Compose(mode, previous, start) => {
                // The alpha form is read twice (unassociation and masking).
                // RGB reads each operand once, plus once for the opposite
                // alpha in Xor. Charge repeated visits including any nested
                // arithmetic before emitting a reusable composite.
                if let Composite::Arithmetic { xor } = mode {
                    left = charge_replays(start, left, if xor { 3 } else { 2 })?;
                }
                clip = previous;
                if discarded == 0 {
                    composite_depth -= 1;
                }
                send(Event::Compose(mode))?;
                continue;
            }
            Step::FinishMask(key, t, previous) => {
                clip = previous;
                if discarded == 0 {
                    composite_depth -= 1;
                }
                send(Event::FinishMask(key, t))?;
                continue;
            }
            Step::RestoreClip(previous) => {
                clip = previous;
                send(Event::Restore)?;
                continue;
            }
            Step::Leave(addr) => {
                active.remove(&addr);
                continue;
            }
        };
        left = left
            .checked_sub(1)
            .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
        let addr = paint.offset_data().as_ref().as_ptr() as usize;
        if !active.insert(addr) {
            return Err(invalid("cyclic COLR paint"));
        }
        stack.push(Step::Leave(addr));
        match paint {
            Paint::Composite(c) => {
                let backdrop = c.backdrop_paint().map_err(bad)?;
                let source = c.source_paint().map_err(bad)?;
                // Normal source-over is associative. Schedule simple modes
                // directly, keeping intermediate forms for masks and blends.
                match c.composite_mode() {
                    // A discarded subtree emits no drawing events, but both
                    // children must still pass cycle, offset and budget checks.
                    CompositeMode::Xor | CompositeMode::Plus if discarded != 0 => {
                        stack.push(Step::Visit(source, t));
                        stack.push(Step::Visit(backdrop, t));
                    }
                    CompositeMode::Clear => {
                        stack.push(Step::Discard(source, t));
                        stack.push(Step::Discard(backdrop, t));
                    }
                    CompositeMode::Src => {
                        stack.push(Step::Visit(source, t));
                        stack.push(Step::Discard(backdrop, t));
                    }
                    CompositeMode::Dest => {
                        stack.push(Step::Discard(source, t));
                        stack.push(Step::Visit(backdrop, t));
                    }
                    CompositeMode::SrcOver => {
                        stack.push(Step::Visit(source, t));
                        stack.push(Step::Visit(backdrop, t));
                    }
                    CompositeMode::DestOver => {
                        stack.push(Step::Visit(backdrop, t));
                        stack.push(Step::Visit(source, t));
                    }
                    mode => {
                        let reverse = mode == CompositeMode::DestAtop;
                        let mut mode = Composite::new(mode)?;
                        let mut first = backdrop;
                        let mut second = source;
                        if reverse {
                            std::mem::swap(&mut first, &mut second);
                        }
                        if let Composite::Mask { swap, invert } = &mut mode {
                            // In is bounded by either operand. Out is bounded
                            // only by the artwork, never by the inverted mask.
                            let reverse = clip.is_none()
                                && if *invert {
                                    !*swap
                                } else {
                                    transformed_brush(first.clone(), left)?
                                };
                            if reverse {
                                std::mem::swap(&mut first, &mut second);
                                *swap = !*swap;
                            }
                        }
                        if discarded == 0 {
                            if composite_depth >= limits.max_composite_depth {
                                return Err(invalid("COLR glyph exceeds composite depth budget"));
                            }
                            composite_depth += 1;
                        }
                        send(Event::Backdrop(matches!(mode, Composite::Atop)))?;
                        stack.push(Step::Source(mode, second, t, left));
                        stack.push(Step::Visit(first, t));
                    }
                }
            }
            Paint::ColrLayers(l) => {
                let first = l.first_layer_index() as usize;
                let end = first
                    .checked_add(usize::from(l.num_layers()))
                    .ok_or_else(|| invalid("invalid layer range"))?;
                stack.push(Step::Layers(first..end, t));
            }
            Paint::ColrGlyph(g) => {
                let key = g.glyph_id().to_u16();
                if key >= count {
                    return Err(invalid("invalid nested COLR glyph"));
                }
                let (child, _) = colr
                    .v1_base_glyph(key.into())
                    .map_err(bad)?
                    .ok_or_else(|| invalid("missing nested COLR glyph"))?;
                if let Some(r) = clip_box(colr, key)? {
                    let [a, b, c, d] = corners(r, t)?;
                    send(Event::Clip([a, b, c, d]))?;
                    stack.push(Step::RestoreClip(clip));
                    clip = Some(mapped_bounds(r, t)?);
                }
                stack.push(Step::Visit(child, t));
            }
            Paint::Glyph(g) => {
                let key = g.glyph_id().to_u16();
                if key >= count {
                    return Err(invalid("invalid layer glyph"));
                }
                let child = g.paint().map_err(bad)?;
                if is_brush(&child) {
                    left = left
                        .checked_sub(1)
                        .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
                    if let Some(brush) = defer_unsupported(
                        brush::resolve(child, colr, palette, &mut left),
                        &mut pending,
                    )? {
                        send(Event::Layer(key, t, brush))?;
                    }
                } else {
                    // A glyph clips its entire child graph. The transform
                    // applied to the child must not move this outline.
                    if discarded == 0 {
                        if composite_depth >= limits.max_composite_depth {
                            return Err(invalid("COLR glyph exceeds composite depth budget"));
                        }
                        composite_depth += 1;
                    }
                    stack.push(Step::FinishMask(key, t, clip));
                    clip = Some(mapped_bounds(outlines, t)?);
                    send(Event::BeginMask(t))?;
                    stack.push(Step::Visit(child, t));
                }
            }
            leaf if is_brush(&leaf) => {
                if let Some(brush) =
                    defer_unsupported(brush::resolve(leaf, colr, palette, &mut left), &mut pending)?
                {
                    if discarded != 0 {
                        continue;
                    }
                    let Some(area) = clip else {
                        pending.get_or_insert_with(|| unsupported("unbounded COLR brush"));
                        continue;
                    };
                    let inverse = t
                        .invert()
                        .ok_or_else(|| invalid("singular COLR brush transform"))?;
                    send(Event::Fill(t, mapped_bounds(area, inverse)?, brush))?;
                }
            }
            other => {
                let (child, local) = transform(other, colr)?;
                let combined = t.pre_concat(local);
                if !combined.is_finite() {
                    return Err(invalid("non-finite COLR transform"));
                }
                stack.push(Step::Visit(child, combined));
            }
        }
    }

    pending.map_or(Ok(bounds), Err)
}

/// Check the COLR v1 paints used by a run before committing a page to a
/// forward-only writer. Pass the same palette and layer limit as for drawing.
/// Repeated glyph IDs are checked once. Other glyph formats, outline data,
/// subsetting and output errors are outside the scope of this check.
/// An unsupported paint returns [`std::io::ErrorKind::Unsupported`]. Invalid
/// references and budget failures return [`std::io::ErrorKind::InvalidData`].
pub fn check_colr_v1(
    data: &[u8],
    index: u32,
    palette: u16,
    glyphs: impl IntoIterator<Item = u16>,
    limit: Option<usize>,
) -> Result<()> {
    check_colr_v1_with_foreground(data, index, palette, glyphs, limit, [0; 3]).map(|_| ())
}

/// Like [`check_colr_v1`], using the RGB foreground that will be supplied
/// to [`Page::set_glyph_foreground`]. Returns true when the check depends
/// on that color. Interpolation may need a different number of stops.
pub fn check_colr_v1_with_foreground(
    data: &[u8],
    index: u32,
    palette: u16,
    glyphs: impl IntoIterator<Item = u16>,
    limit: Option<usize>,
    foreground: [u8; 3],
) -> Result<bool> {
    ColrLimits {
        layers: limit,
        ..Default::default()
    }
    .check_v1(data, index, palette, glyphs, foreground)
}

impl ColrLimits {
    /// Like [check_colr_v1_with_foreground] with explicit depth and work budgets.
    pub fn check_v1(
        self,
        data: &[u8],
        index: u32,
        palette: u16,
        glyphs: impl IntoIterator<Item = u16>,
        foreground: [u8; 3],
    ) -> Result<bool> {
        self.check_instance(data, index, palette, &[], glyphs, foreground)
    }

    /// Check the same user-space variation axes as [Document::register_font].
    pub fn check_instance(
        self,
        data: &[u8],
        index: u32,
        palette: u16,
        axes: &[([u8; 4], f32)],
        glyphs: impl IntoIterator<Item = u16>,
        foreground: [u8; 3],
    ) -> Result<bool> {
        let raw = FontRef::from_index(data, index).map_err(bad)?;
        let face = face_instance(data, index, axes)?;
        let mut colr = Instance::new(raw.colr().map_err(bad)?, &face)?;
        if colr.version() != 1 {
            return Err(invalid("expected COLR v1"));
        }
        let mut palette = Palette::new(&raw, palette, foreground)?;
        let b = face.global_bounding_box();
        let outlines = Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        );
        let mut seen = HashSet::new();
        let mut status = Ok(());
        let mut check = |gid: u16| -> Result<()> {
            if gid >= face.number_of_glyphs() {
                return Err(invalid("invalid base glyph"));
            }
            if colr.base_glyph_list().is_none() {
                return Ok(());
            }
            let Some((root, _)) = colr.v1_base_glyph(gid.into()).map_err(bad)? else {
                return Ok(());
            };
            colr.remaining = self.max_variation_work;
            let clip = clip_box(&mut colr, gid)?;
            let mut pending = None;
            let bounds = walk(
                &mut colr,
                &mut palette,
                root,
                Geometry {
                    count: face.number_of_glyphs(),
                    outlines,
                    clip,
                },
                self,
                |event, _| {
                    defer_unsupported(
                        match event {
                            Event::Fill(_, area, brush) => brush.check(area),
                            Event::Layer(_, _, brush) => brush.check(outlines),
                            _ => Ok(()),
                        },
                        &mut pending,
                    )
                },
            )?;
            crate::PageSettings::new(bounds).validate()?;
            pending.map_or(Ok(()), Err)
        };
        for gid in glyphs {
            if seen.insert(gid)
                && let Err(error) = check(gid)
            {
                // One unsupported glyph should not route a later invalid
                // glyph to an alternative renderer.
                if error.kind() != std::io::ErrorKind::Unsupported {
                    return Err(error);
                }
                status = Err(error);
            }
        }
        status.map(|_| palette.used_foreground)
    }
}
