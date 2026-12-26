//! Optional page-local geometry. Consume each stream before it is released.
//! Only the graphics stack, current path envelope and accumulated bounds
//! cross a flush. Text positions come from the shaper, before CID encoding.
use super::*;
use crate::geom::{Point, Transform};
use std::collections::{BTreeMap, VecDeque};

fn union(dst: &mut Option<Rect>, r: Rect) {
    *dst = Some(match *dst {
        None => r,
        Some(d) => enclosing(d, r),
    });
}

fn enclosing(d: Rect, r: Rect) -> Rect {
    Rect::new(
        d.x1.min(r.x1),
        d.y1.min(r.y1),
        d.x2.max(r.x2),
        d.y2.max(r.y2),
    )
}

fn intersection(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.x1.max(b.x1),
        a.y1.max(b.y1),
        a.x2.min(b.x2),
        a.y2.min(b.y2),
    )
}

fn mapped_point(t: Transform, x: f32, y: f32) -> Result<Point> {
    let mut point = Point::from_xy(x, y);
    t.map_point(&mut point);
    if !point.x.is_finite() || !point.y.is_finite() {
        return Err(invalid("page bounds overflow"));
    }
    Ok(point)
}

fn mapped(t: Transform, r: Rect) -> Result<Rect> {
    if t.is_identity() && r.x1 <= r.x2 && r.y1 <= r.y2 && r.x2.is_finite() && r.y2.is_finite() {
        return Ok(r);
    }
    let mut points = [
        Point::from_xy(r.x1, r.y1),
        Point::from_xy(r.x1, r.y2),
        Point::from_xy(r.x2, r.y2),
        Point::from_xy(r.x2, r.y1),
    ];
    t.map_points(&mut points);
    let mut bounds = None;
    for Point { x, y } in points {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid("page bounds overflow"));
        }
        union(&mut bounds, Rect::new(x, y, x, y));
    }
    Ok(bounds.unwrap())
}

#[derive(Clone, Copy)]
struct State {
    ctm: Transform,
    clip: Option<Rect>,
    width: f32,
    miter: f32,
    join_miter: bool,
    square: bool,
    round: bool,
    horizontal_scale: f32,
    rise: f32,
    char_spacing: f32,
    word_spacing: f32,
}
impl Default for State {
    fn default() -> Self {
        Self {
            ctm: Transform::identity(),
            clip: None,
            width: 1.,
            miter: 10.,
            join_miter: true,
            square: false,
            round: false,
            horizontal_scale: 1.,
            rise: 0.,
            char_spacing: 0.,
            word_spacing: 0.,
        }
    }
}
impl State {
    fn stroke(self, r: Rect, joins: bool, rectangles: bool) -> Result<Rect> {
        let cap = if self.square {
            std::f32::consts::SQRT_2
        } else {
            1.
        };
        let factor = if joins && self.join_miter {
            cap.max(self.miter)
        } else {
            cap
        };
        // A hairline has a device-dependent width. Allow one point at 72 dpi.
        let radius = 0.5 * self.width;
        let extent = |x: f32, y: f32| {
            if self.width == 0. {
                0.5 * factor
            } else if rectangles {
                // A right-angle miter extends by one half-width along
                // each local axis, including under rotation and shear.
                radius * (x.abs() + y.abs())
            } else {
                radius * factor * x.hypot(y)
            }
        };
        let dx = extent(self.ctm.sx, self.ctm.kx);
        let dy = extent(self.ctm.ky, self.ctm.sy);
        let r = Rect::new(r.x1 - dx, r.y1 - dy, r.x2 + dx, r.y2 + dy);
        PageSettings::new(r).validate()?;
        Ok(r)
    }
}

// The scanner sees inherited text state only after shaping. Keep the
// range of local x offsets to bound the displacement caused by Tz.
struct TextBounds {
    rect: Rect,
    left: f32,
    right: f32,
    // Standard fonts advance relative to the previous code. Positioned
    // glyphs supply their own origins and need no extra gaps here.
    ordinary_gaps: f32,
    space_gaps: f32,
}

#[derive(Default)]
pub(crate) struct Fit {
    state: State,
    stack: Vec<State>,
    path: Option<Rect>,
    // A move contributes only when a segment uses it, possibly after a flush.
    pending_move: Option<Point>,
    // Closed single-point subpaths affect round strokes, never fills or clips.
    closed_points: Option<Rect>,
    segments: u8,
    non_rect: bool,
    rectangle_ctm: Option<Transform>,
    clipping: bool,
    bounds: Option<Rect>,
    forms: BTreeMap<Ref, Rect>,
    // One aggregate per BT in the current chunk. When a text object
    // straddles a flush, start the next chunk with its continuation.
    text: VecDeque<Option<TextBounds>>,
    inside_text: bool,
}
impl Fit {
    pub(crate) fn begin_text(&mut self) {
        self.text.push_back(None);
    }
    pub(crate) fn standard_text(
        &mut self,
        rect: Rect,
        left: f32,
        right: f32,
        ordinary_gaps: usize,
        space_gaps: usize,
    ) -> Result<()> {
        PageSettings::new(rect).validate()?;
        self.text.push_back(Some(TextBounds {
            rect,
            left,
            right,
            ordinary_gaps: ordinary_gaps as f32,
            space_gaps: space_gaps as f32,
        }));
        Ok(())
    }
    pub(crate) fn glyph(&mut self, rect: Rect, left: f32, right: f32) -> Result<()> {
        PageSettings::new(rect).validate()?;
        let current = self
            .text
            .back_mut()
            .ok_or_else(|| invalid("missing text bounds"))?;
        if let Some(run) = current {
            run.rect = enclosing(run.rect, rect);
            run.left = run.left.min(left);
            run.right = run.right.max(right);
        } else {
            *current = Some(TextBounds {
                rect,
                left,
                right,
                ordinary_gaps: 0.,
                space_gaps: 0.,
            });
        }
        Ok(())
    }
    pub(crate) fn form(&mut self, id: Ref, bounds: Rect) -> Result<()> {
        PageSettings::new(bounds).validate()?;
        if self.forms.get(&id).is_some_and(|r| *r != bounds) {
            return Err(invalid("conflicting form bounds"));
        }
        self.forms.insert(id, bounds);
        Ok(())
    }
    pub(crate) fn include(&mut self, r: Rect) {
        union(&mut self.bounds, r);
    }
    fn paint(&mut self, r: Rect) {
        let r = self.state.clip.map_or(r, |clip| intersection(r, clip));
        if r.x1 < r.x2 && r.y1 < r.y2 {
            self.include(r);
        }
    }
    fn close_subpath(&mut self) {
        if let Some(Point { x, y }) = self.pending_move {
            union(&mut self.closed_points, Rect::new(x, y, x, y));
        } else {
            self.segments = self.segments.saturating_add(1);
        }
    }
    fn end_path(&mut self, op: &[u8]) -> Result<()> {
        let closed = matches!(op, b"s" | b"b" | b"b*");
        if closed {
            self.close_subpath();
        }
        let stroke = !matches!(op, b"n" | b"f" | b"f*" | b"F");
        if let Some(points) = self.closed_points.take()
            && stroke
            && self.state.round
        {
            self.paint(self.state.stroke(points, false, false)?);
        }
        self.pending_move = None;
        let path = self.path.take();
        if let Some(mut r) = path
            && op != b"n"
        {
            if stroke {
                let rectangles = !self.non_rect && self.rectangle_ctm == Some(self.state.ctm);
                r = self
                    .state
                    .stroke(r, self.segments > 1 || closed, rectangles)?;
            }
            self.paint(r);
        }
        if self.clipping {
            let r = path.unwrap_or(Rect::new(0., 0., 0., 0.));
            self.state.clip = Some(self.state.clip.map_or(r, |c| intersection(c, r)));
        }
        self.clipping = false;
        self.segments = 0;
        self.non_rect = false;
        self.rectangle_ctm = None;
        Ok(())
    }
    fn text_bounds(&mut self) -> Result<()> {
        if let Some(r) = self
            .text
            .pop_front()
            .ok_or_else(|| invalid("use the text API on automatically sized pages"))?
        {
            let delta = self.state.horizontal_scale - 1.;
            // Bound every prefix even when Tc and Tc + Tw have opposite
            // signs. Only the two gap counts survive until the BT is scanned.
            let mut lo = 0.;
            let mut hi = 0.;
            for (count, gap) in [
                (r.ordinary_gaps, self.state.char_spacing),
                (
                    r.space_gaps,
                    self.state.char_spacing + self.state.word_spacing,
                ),
            ] {
                if count != 0. {
                    let distance = count * gap * self.state.horizontal_scale;
                    if !distance.is_finite() {
                        return Err(invalid("text spacing overflow"));
                    }
                    lo += distance.min(0.);
                    hi += distance.max(0.);
                }
            }
            let a = delta * r.left;
            let b = delta * r.right;
            let rect = Rect::new(
                r.rect.x1 + a.min(b) + lo,
                r.rect.y1 + self.state.rise,
                r.rect.x2 + a.max(b) + hi,
                r.rect.y2 + self.state.rise,
            );
            self.paint(mapped(self.state.ctm, rect)?);
        }
        Ok(())
    }

    pub(super) fn scan(
        &mut self,
        mut bytes: &[u8],
        objects: &BTreeMap<String, XObject>,
        last: bool,
    ) -> Result<Option<Rect>> {
        if self.inside_text {
            self.text_bounds()?;
        }
        let mut args = [0f32; 6];
        let mut n = 0;
        let mut name = &[][..];
        let mut nesting = 0usize;
        while !bytes.is_empty() {
            // Short whole coordinates are common in tables. Decode them
            // in one pass without a second UTF-8 and float scan.
            if nesting == 0 && n < 6 && bytes[0].is_ascii_digit() {
                let mut value = 0u32;
                let mut len = 0;
                while len < 9 && bytes.get(len).is_some_and(u8::is_ascii_digit) {
                    value = 10 * value + u32::from(bytes[len] - b'0');
                    len += 1;
                }
                if bytes.get(len).is_some_and(u8::is_ascii_whitespace) {
                    args[n] = value as f32;
                    n += 1;
                    bytes = &bytes[len + 1..];
                    continue;
                }
            }
            let op = crate::validation::content_token(&mut bytes);
            match op {
                b"[" | b"<<" => {
                    nesting += 1;
                    continue;
                }
                b"]" | b">>" => {
                    nesting = nesting.saturating_sub(1);
                    continue;
                }
                _ if nesting > 0 => continue,
                [b'%', ..] | [0 | b' ' | b'\n' | b'\r' | b'\t' | b'\x0c'] => continue,
                [b'/', key @ ..] => {
                    name = key;
                    continue;
                }
                [b'0'..=b'9' | b'-' | b'+' | b'.', ..] => {
                    if n < 6 {
                        args[n] = std::str::from_utf8(op)
                            .ok()
                            .and_then(|v| v.parse::<f32>().ok())
                            .filter(|v| v.is_finite())
                            .ok_or_else(|| invalid("invalid content number"))?;
                    }
                    n += 1;
                    continue;
                }
                _ => {}
            }
            let count = match op {
                b"cm" | b"c" => 6,
                b"re" | b"v" | b"y" => 4,
                b"l" | b"m" => 2,
                b"w" | b"M" | b"J" | b"j" | b"Tz" | b"Ts" | b"Tc" | b"Tw" => 1,
                _ => n,
            };
            if n != count {
                return Err(invalid("invalid geometry operands"));
            }
            let [a, b, c, d, e, f] = args;
            let t = self.state.ctm;
            match op {
                b"q" => self.stack.push(self.state),
                b"Q" => {
                    self.state = self
                        .stack
                        .pop()
                        .ok_or_else(|| invalid("unbalanced graphics state"))?
                }
                b"cm" => self.state.ctm = t.pre_concat(Transform::from_row(a, b, c, d, e, f)),
                b"Tz" => self.state.horizontal_scale = a / 100.,
                b"Tc" => self.state.char_spacing = a,
                b"Tw" => self.state.word_spacing = a,
                b"Ts" => self.state.rise = a,
                b"w" => self.state.width = a.abs(),
                b"M" => self.state.miter = a,
                b"J" => {
                    self.state.square = a == 2.;
                    self.state.round = a == 1.;
                }
                b"j" => self.state.join_miter = a == 0.,
                b"h" => self.close_subpath(),
                b"re" => {
                    self.pending_move = None;
                    if *self.rectangle_ctm.get_or_insert(t) != t {
                        self.non_rect = true;
                    }
                    union(&mut self.path, mapped(t, Rect::new(a, b, a + c, b + d))?);
                    self.segments = 2;
                }
                b"m" => self.pending_move = Some(mapped_point(t, a, b)?),
                b"l" | b"c" | b"v" | b"y" => {
                    self.non_rect = true;
                    self.segments = self.segments.saturating_add(1);
                    if let Some(Point { x, y }) = self.pending_move.take() {
                        union(&mut self.path, Rect::new(x, y, x, y));
                    }
                    for &[x, y] in args[..n].as_chunks::<2>().0 {
                        let Point { x, y } = mapped_point(t, x, y)?;
                        union(&mut self.path, Rect::new(x, y, x, y));
                    }
                }
                b"W" | b"W*" => self.clipping = true,
                b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                    self.end_path(op)?
                }
                b"Do" => {
                    let obj = object_named(name, objects)
                        .ok_or_else(|| invalid("unknown XObject extent"))?;
                    let r = if obj.image {
                        Rect::new(0., 0., 1., 1.)
                    } else {
                        *self.forms.get(&obj.id).ok_or_else(|| {
                            invalid("form bounds required for automatic page size")
                        })?
                    };
                    self.paint(mapped(t, r)?);
                }
                b"sh" => self.paint(
                    self.state
                        .clip
                        .ok_or_else(|| invalid("unbounded shading on fitted page"))?,
                ),
                b"BT" => {
                    self.inside_text = true;
                    self.text_bounds()?;
                }
                b"ET" => self.inside_text = false,
                b"BI" => {
                    bytes = crate::inline_image::after(bytes)
                        .ok_or_else(|| invalid("unknown inline image extent"))?;
                    self.paint(mapped(t, Rect::new(0., 0., 1., 1.))?);
                }
                _ => {}
            }
            n = 0;
            name = &[];
        }
        if self.inside_text && !last {
            self.begin_text();
        }
        if last && (self.inside_text || !self.text.is_empty() || !self.stack.is_empty()) {
            return Err(invalid("unbalanced fitted page content"));
        }
        Ok(self.bounds)
    }
}
