//! Solid vector paint. Coordinates are in points unless a transform is active.
use crate::{
    geom::{Path, PathSegment, Point, Transform},
    writer::{encodable_coordinate, invalid},
};
use pdf_writer::{
    Content, Rect,
    types::{LineCapStyle, LineJoinStyle},
};
use std::io::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Gray(u8),
    Rgb(u8, u8, u8),
    Cmyk(u8, u8, u8, u8),
}

pub(crate) fn samples(color: Color) -> ([u8; 4], usize) {
    match color {
        Color::Gray(g) => ([g, 0, 0, 0], 1),
        Color::Rgb(r, g, b) => ([r, g, b, 0], 3),
        Color::Cmyk(c, m, y, k) => ([c, m, y, k], 4),
    }
}

impl Color {
    fn apply(self, c: &mut Content, stroke: bool) {
        let n = |v: u8| f32::from(v) / 255.;
        match (self, stroke) {
            (Self::Gray(g), false) => c.set_fill_gray(n(g)),
            (Self::Gray(g), true) => c.set_stroke_gray(n(g)),
            (Self::Rgb(r, g, b), false) => c.set_fill_rgb(n(r), n(g), n(b)),
            (Self::Rgb(r, g, b), true) => c.set_stroke_rgb(n(r), n(g), n(b)),
            (Self::Cmyk(a, b, y, k), false) => c.set_fill_cmyk(n(a), n(b), n(y), n(k)),
            (Self::Cmyk(a, b, y, k), true) => c.set_stroke_cmyk(n(a), n(b), n(y), n(k)),
        };
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}
#[derive(Debug, Clone, Copy)]
pub struct Fill {
    pub color: Color,
    pub rule: FillRule,
}
impl From<Color> for Fill {
    fn from(color: Color) -> Self {
        Self {
            color,
            rule: FillRule::NonZero,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}
#[derive(Debug, Clone, Copy, Default)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}
#[derive(Debug, Clone)]
pub struct Stroke {
    pub color: Color,
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f32,
    pub dash: Vec<f32>,
    pub dash_offset: f32,
}
impl Default for Stroke {
    fn default() -> Self {
        Self {
            color: Color::Gray(0),
            width: 1.,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 10.,
            dash: Vec::new(),
            dash_offset: 0.,
        }
    }
}
impl Stroke {
    pub(crate) fn validate(&self) -> Result<()> {
        if !encodable_coordinate(self.width)
            || self.width < 0.
            || !encodable_coordinate(self.miter_limit)
            || self.miter_limit < 1.
            || !encodable_coordinate(self.dash_offset)
            || self.dash_offset < 0.
            || self
                .dash
                .iter()
                .any(|d| !encodable_coordinate(*d) || *d < 0.)
            || (!self.dash.is_empty() && self.dash.iter().all(|d| *d == 0.))
        {
            return Err(invalid("invalid stroke parameters"));
        }
        Ok(())
    }
    pub(crate) fn apply(&self, c: &mut Content) {
        self.color.apply(c, true);
        self.apply_style(c);
    }
    pub(crate) fn apply_style(&self, c: &mut Content) {
        c.set_line_width(self.width)
            .set_line_cap(match self.cap {
                LineCap::Butt => LineCapStyle::ButtCap,
                LineCap::Round => LineCapStyle::RoundCap,
                LineCap::Square => LineCapStyle::ProjectingSquareCap,
            })
            .set_line_join(match self.join {
                LineJoin::Miter => LineJoinStyle::MiterJoin,
                LineJoin::Round => LineJoinStyle::RoundJoin,
                LineJoin::Bevel => LineJoinStyle::BevelJoin,
            })
            .set_miter_limit(self.miter_limit)
            .set_dash_pattern(self.dash.iter().copied(), self.dash_offset);
    }
}

pub(crate) fn matrix(t: Transform) -> [f32; 6] {
    [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty]
}

pub(crate) fn encodable_matrix(t: Transform) -> bool {
    matrix(t).into_iter().all(encodable_coordinate)
}

// The cached bounds include control points. The elevated controls of a
// quadratic are convex combinations, so only extreme paths need a second walk.
#[derive(Clone, Copy)]
pub(crate) struct CheckedPath<'a>(&'a Path);

impl<'a> CheckedPath<'a> {
    pub(crate) fn new(path: &'a Path) -> Result<Self> {
        use crate::writer::I32_BOUNDARY as EDGE;
        let b = path.bounds();
        if b.left() <= -EDGE || b.top() <= -EDGE || b.right() >= EDGE || b.bottom() >= EDGE {
            check_extreme_path(path)?;
        }
        Ok(Self(path))
    }

    pub(crate) fn clip(self, content: &mut Content, rule: FillRule) {
        self.append(content);
        match rule {
            FillRule::NonZero => content.clip_nonzero(),
            FillRule::EvenOdd => content.clip_even_odd(),
        }
        .end_path();
    }

    pub(crate) fn append(self, c: &mut Content) {
        for segment in segments(self.0) {
            match segment {
                Segment::Move(p) => c.move_to(p.x, p.y),
                Segment::Line(p) => c.line_to(p.x, p.y),
                Segment::Cubic(a, b, p) => c.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y),
                Segment::Close => c.close_path(),
            };
        }
    }
}

// Validate and emit the same cubic operands, including rounding after
// elevating a quadratic and the return to the start after a close.
enum Segment {
    Move(Point),
    Line(Point),
    Cubic(Point, Point, Point),
    Close,
}

fn segments(path: &Path) -> impl Iterator<Item = Segment> + '_ {
    let mut start = Point::zero();
    let mut prev = start;
    path.segments().map(move |segment| {
        let (next, command) = match segment {
            PathSegment::MoveTo(p) => {
                start = p;
                (p, Segment::Move(p))
            }
            PathSegment::LineTo(p) => (p, Segment::Line(p)),
            PathSegment::QuadTo(q, p) => {
                let mix = |a: f32, b: f32| ((f64::from(a) + 2. * f64::from(b)) / 3.) as f32;
                let control = |a: Point| Point::from_xy(mix(a.x, q.x), mix(a.y, q.y));
                (p, Segment::Cubic(control(prev), control(p), p))
            }
            PathSegment::CubicTo(a, b, p) => (p, Segment::Cubic(a, b, p)),
            PathSegment::Close => (start, Segment::Close),
        };
        prev = next;
        command
    })
}

#[cold]
fn check_extreme_path(path: &Path) -> Result<()> {
    let ok = |p: Point| encodable_coordinate(p.x) && encodable_coordinate(p.y);
    if !segments(path).all(|segment| match segment {
        Segment::Move(p) | Segment::Line(p) => ok(p),
        Segment::Cubic(a, b, p) => ok(a) && ok(b) && ok(p),
        Segment::Close => true,
    }) {
        return Err(invalid("invalid path coordinate"));
    }
    Ok(())
}

/// Intersect the current PDF clip with this path. Save and restore the
/// graphics state around the affected marks to limit the clip's scope.
/// Invalid coordinates leave the stream untouched.
pub fn clip_path(content: &mut Content, path: &Path, rule: FillRule) -> Result<()> {
    CheckedPath::new(path)?.clip(content, rule);
    Ok(())
}

/// Paint in the content stream's current coordinates. The surrounding
/// graphics state is restored afterwards.
pub fn fill_path(content: &mut Content, path: &Path, fill: Fill) -> Result<()> {
    let path = CheckedPath::new(path)?;
    content.save_state();
    draw(content, path, Some(fill), None);
    content.restore_state();
    Ok(())
}

/// Stroke a path in the current coordinates without changing the caller's
/// graphics state. Invalid stroke parameters leave the stream untouched.
pub fn stroke_path(content: &mut Content, path: &Path, stroke: &Stroke) -> Result<()> {
    draw_stroked(content, path, None, stroke)
}

/// Fill and then stroke a single path using one PDF painting operator.
/// Invalid stroke parameters leave the stream untouched, including the fill.
/// Restores the surrounding graphics state.
pub fn fill_and_stroke_path(
    content: &mut Content,
    path: &Path,
    fill: Fill,
    stroke: &Stroke,
) -> Result<()> {
    draw_stroked(content, path, Some(fill), stroke)
}

fn draw_stroked(
    content: &mut Content,
    path: &Path,
    fill: Option<Fill>,
    stroke: &Stroke,
) -> Result<()> {
    stroke.validate()?;
    let path = CheckedPath::new(path)?;
    content.save_state();
    draw(content, path, fill, Some(stroke));
    content.restore_state();
    Ok(())
}

/// Fill one compound path of rectangles without allocating a path buffer.
/// With [FillRule::EvenOdd], an inner rectangle cuts a hole in the outer one.
/// Restores the graphics state and emits nothing for an empty slice.
pub fn fill_rects(content: &mut Content, rects: &[crate::geom::Rect], fill: Fill) -> Result<()> {
    if rects.is_empty() {
        return Ok(());
    }
    validate_rects(rects)?;
    content.save_state();
    draw_rects(content, rects, Some(fill), None);
    content.restore_state();
    Ok(())
}

pub(crate) fn validate_rects(rects: &[crate::geom::Rect]) -> Result<()> {
    if rects.iter().any(|r| {
        ![r.x(), r.y(), r.width(), r.height()]
            .into_iter()
            .all(encodable_coordinate)
    }) {
        return Err(invalid("invalid rectangle operand"));
    }
    Ok(())
}

fn draw_rects(
    c: &mut Content,
    rects: &[crate::geom::Rect],
    fill: Option<Fill>,
    stroke: Option<&Stroke>,
) {
    if !rects.is_empty() {
        paint(c, fill, stroke, |c| {
            for rect in rects {
                c.rect(rect.x(), rect.y(), rect.width(), rect.height());
            }
        });
    }
}

fn draw(c: &mut Content, path: CheckedPath<'_>, fill: Option<Fill>, stroke: Option<&Stroke>) {
    paint(c, fill, stroke, |c| path.append(c));
}

fn paint(
    c: &mut Content,
    fill: Option<Fill>,
    stroke: Option<&Stroke>,
    geometry: impl FnOnce(&mut Content),
) {
    if fill.is_none() && stroke.is_none() {
        return;
    }
    if let Some(f) = fill {
        f.color.apply(c, false);
    }
    if let Some(s) = stroke {
        s.apply(c);
    }
    geometry(c);
    match (fill.map(|f| f.rule), stroke.is_some()) {
        (None, _) => c.stroke(),
        (Some(FillRule::NonZero), false) => c.fill_nonzero(),
        (Some(FillRule::EvenOdd), false) => c.fill_even_odd(),
        (Some(FillRule::NonZero), true) => c.fill_nonzero_and_stroke(),
        (Some(FillRule::EvenOdd), true) => c.fill_even_odd_and_stroke(),
    };
}

/// Scoped, top-left-origin drawing. Transforms and clips nest. Paint choices
/// persist across pops. Dropping the surface restores the page graphics state.
pub struct Surface<'a> {
    content: &'a mut Content,
    fill: Option<Fill>,
    stroke: Option<Stroke>,
    ctm: Transform,
    stack: Vec<Transform>,
}
impl<'a> Surface<'a> {
    pub(crate) fn new(content: &'a mut Content, media: Rect, parent: Transform) -> Self {
        let local = Transform::from_row(1., 0., 0., -1., media.x1, media.y2);
        // The enclosing scope has already emitted its transform.
        content.save_state().transform(matrix(local));
        Self {
            content,
            fill: Some(Color::Gray(0).into()),
            stroke: None,
            ctm: parent.pre_concat(local),
            stack: Vec::new(),
        }
    }
    pub fn set_fill(&mut self, fill: Option<Fill>) {
        self.fill = fill;
    }
    pub fn get_fill(&self) -> Option<&Fill> {
        self.fill.as_ref()
    }
    pub fn set_stroke(&mut self, stroke: Option<Stroke>) -> Result<()> {
        if let Some(s) = &stroke {
            s.validate()?;
        }
        self.stroke = stroke;
        Ok(())
    }
    pub fn get_stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref()
    }
    pub fn draw_path(&mut self, path: &Path) -> Result<()> {
        draw(
            self.content,
            CheckedPath::new(path)?,
            self.fill,
            self.stroke.as_ref(),
        );
        Ok(())
    }
    /// Draw the rectangles together using the current fill and stroke.
    /// Overlaps follow the current fill rule.
    pub fn draw_rects(&mut self, rects: &[crate::geom::Rect]) -> Result<()> {
        validate_rects(rects)?;
        draw_rects(self.content, rects, self.fill, self.stroke.as_ref());
        Ok(())
    }
    /// Map surface coordinates into the current page or group. Includes
    /// enclosing [page transforms](crate::Page::with_transform), the top-left
    /// origin and active surface transforms. Excludes raw content operators,
    /// page rotation and any later placement of the group.
    pub fn ctm(&self) -> Transform {
        self.ctm
    }
    pub fn push_transform(&mut self, t: Transform) -> Result<()> {
        let next = self.ctm.pre_concat(t);
        if !encodable_matrix(t) || !next.is_finite() {
            return Err(invalid("invalid transform"));
        }
        self.stack.push(self.ctm);
        self.content.save_state().transform(matrix(t));
        self.ctm = next;
        Ok(())
    }
    pub fn push_clip_path(&mut self, path: &Path, rule: FillRule) -> Result<()> {
        let path = CheckedPath::new(path)?;
        self.stack.push(self.ctm);
        self.content.save_state();
        path.clip(self.content, rule);
        Ok(())
    }
    pub fn pop(&mut self) -> Result<()> {
        self.ctm = self
            .stack
            .pop()
            .ok_or_else(|| invalid("unmatched graphics state pop"))?;
        self.content.restore_state();
        Ok(())
    }
    /// Report unbalanced pushes, restoring the page even on error.
    pub fn finish(self) -> Result<()> {
        if self.stack.is_empty() {
            Ok(())
        } else {
            Err(invalid("unbalanced graphics state"))
        }
    }
}
impl Drop for Surface<'_> {
    fn drop(&mut self) {
        for _ in 0..=self.stack.len() {
            self.content.restore_state();
        }
    }
}
