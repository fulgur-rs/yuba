//! Evaluate paint graphs iteratively. Keep a cursor per layer list, so a
//! large branch factor cannot multiply the size of the pending stack.
use super::*;
use read_fonts::tables::colr::{ClipBox, Colr, Paint};
use std::collections::HashSet;
use tiny_skia_path::Transform;

enum Step<'a> {
    Visit(Paint<'a>, Transform),
    Layers(std::ops::Range<usize>, Transform),
    Leave(usize),
    RestoreClip,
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
        palette: Palette<'_>,
        gid: u16,
        root: Paint<'a>,
    ) -> Result<Group> {
        let b = face.global_bounding_box();
        let outlines = Rect::new(
            b.x_min.into(),
            b.y_min.into(),
            b.x_max.into(),
            b.y_max.into(),
        );
        let clip = clip_box(colr, gid)?;
        let explicit = clip.is_some();
        let mut bounds = clip.unwrap_or(outlines);
        self.begin_group(bounds)?;
        let mut stack = vec![Step::Visit(root, Transform::default())];
        let mut active = HashSet::new();
        let mut left = self.doc.color_glyph_layer_limit.unwrap_or(65536);
        while let Some(step) = stack.pop() {
            let (paint, t) = match step {
                Step::Visit(p, t) => (p, t),
                Step::Layers(mut list, t) => {
                    if let Some(index) = list.next() {
                        stack.push(Step::Layers(list, t));
                        stack.push(Step::Visit(colr.v1_layer(index).map_err(bad)?.0, t));
                    }
                    continue;
                }
                Step::RestoreClip => {
                    self.content().restore_state();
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
                Paint::ColrLayers(l) => {
                    let first = l.first_layer_index() as usize;
                    let end = first
                        .checked_add(usize::from(l.num_layers()))
                        .ok_or_else(|| invalid("invalid layer range"))?;
                    stack.push(Step::Layers(first..end, t));
                }
                Paint::ColrGlyph(g) => {
                    let key = g.glyph_id().to_u16();
                    if key >= face.number_of_glyphs() {
                        return Err(invalid("invalid nested COLR glyph"));
                    }
                    let (child, _) = colr
                        .v1_base_glyph(key.into())
                        .map_err(bad)?
                        .ok_or_else(|| invalid("missing nested COLR glyph"))?;
                    if let Some(r) = clip_box(colr, key)? {
                        let [a, b, c, d] = corners(r, t)?;
                        self.content()
                            .save_state()
                            .move_to(a.x, a.y)
                            .line_to(b.x, b.y)
                            .line_to(c.x, c.y)
                            .line_to(d.x, d.y)
                            .close_path()
                            .clip_nonzero()
                            .end_path();
                        stack.push(Step::RestoreClip);
                    }
                    stack.push(Step::Visit(child, t));
                }
                Paint::Glyph(g) => {
                    let key = g.glyph_id().to_u16();
                    if key >= face.number_of_glyphs() {
                        return Err(invalid("invalid layer glyph"));
                    }
                    let Paint::Solid(s) = g.paint().map_err(bad)? else {
                        return Err(invalid("unsupported COLR glyph brush"));
                    };
                    left = left
                        .checked_sub(1)
                        .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
                    let c = palette.color(s.palette_index())?;
                    let alpha = s.alpha().to_f32().clamp(0., 1.);
                    if alpha == 0. || c.is_some_and(|c| c.alpha() == 0) {
                        continue;
                    }
                    if let Some(group) = self.layer_outline(id, face, key, outlines)? {
                        if !explicit && !t.is_identity() {
                            extend_bounds(&mut bounds, outlines, t)?;
                        }
                        self.content()
                            .save_state()
                            .transform(crate::paint::matrix(t));
                        self.paint_layer(&group, c, alpha)?;
                        self.content().restore_state();
                    }
                }
                other => {
                    let (child, local) = transform(other)?;
                    let combined = t.pre_concat(local);
                    if !combined.is_finite() {
                        return Err(invalid("non-finite COLR transform"));
                    }
                    stack.push(Step::Visit(child, combined));
                }
            }
        }
        self.set_group_bounds(bounds)?;
        self.end_group(Default::default())
    }
}

fn clip_box(colr: &Colr<'_>, gid: u16) -> Result<Option<Rect>> {
    if colr.clip_list().is_none() {
        return Ok(None);
    }
    match colr.v1_clip_box(gid.into()).map_err(bad)? {
        Some(ClipBox::Format1(c)) => {
            let rect = Rect::new(
                c.x_min().to_i16().into(),
                c.y_min().to_i16().into(),
                c.x_max().to_i16().into(),
                c.y_max().to_i16().into(),
            );
            if rect.x1 >= rect.x2 || rect.y1 >= rect.y2 {
                return Err(invalid("invalid COLR clip"));
            }
            Ok(Some(rect))
        }
        Some(_) => Err(invalid("unsupported variable COLR clip")),
        None => Ok(None),
    }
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
    for point in corners(source, t)? {
        bounds.x1 = bounds.x1.min(point.x);
        bounds.y1 = bounds.y1.min(point.y);
        bounds.x2 = bounds.x2.max(point.x);
        bounds.y2 = bounds.y2.max(point.y);
    }
    Ok(())
}

fn transform(p: Paint<'_>) -> Result<(Paint<'_>, Transform)> {
    use read_fonts::types::FWord;
    let f = |v: FWord| f32::from(v.to_i16());
    let around = |t: Transform, x: FWord, y: FWord| {
        Transform::from_translate(f(x), f(y))
            .pre_concat(t)
            .pre_translate(-f(x), -f(y))
    };
    let skew = |x: f32, y: f32| {
        Transform::from_skew(
            -(x * 180.).to_radians().tan(),
            (y * 180.).to_radians().tan(),
        )
    };
    let result = match p {
        Paint::Skew(v) => (
            v.paint(),
            skew(v.x_skew_angle().to_f32(), v.y_skew_angle().to_f32()),
        ),
        Paint::SkewAroundCenter(v) => (
            v.paint(),
            around(
                skew(v.x_skew_angle().to_f32(), v.y_skew_angle().to_f32()),
                v.center_x(),
                v.center_y(),
            ),
        ),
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
                v.center_x(),
                v.center_y(),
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
                v.center_x(),
                v.center_y(),
            ),
        ),
        Paint::Rotate(v) => (v.paint(), Transform::from_rotate(v.angle().to_f32() * 180.)),
        Paint::RotateAroundCenter(v) => (
            v.paint(),
            Transform::from_rotate_at(v.angle().to_f32() * 180., f(v.center_x()), f(v.center_y())),
        ),
        _ => return Err(invalid("unsupported COLR v1 paint")),
    };
    Ok((result.0.map_err(bad)?, result.1))
}
