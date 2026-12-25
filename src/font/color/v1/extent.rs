//! Choose a finite operand first for SrcIn and DestIn. Resolve instance-
//! dependent brushes once and transfer them to the main walk.
use super::*;

enum Step<'a> {
    Visit(Paint<'a>),
    // Visit the other operand only if the first did not settle the result.
    Other(Paint<'a>, bool),
    Layers(std::ops::Range<usize>),
    Finish(usize),
}

struct Prepared<'a> {
    stops: usize,
    brush: Option<brush::Brush<'a>>,
}

#[derive(Default)]
pub(super) struct Extents<'a> {
    // None marks an active node. Share finished results across nested masks.
    bounds: HashMap<usize, Option<bool>>,
    prepared: HashMap<usize, Prepared<'a>>,
    reserved: usize,
}

impl<'a> Extents<'a> {
    pub(super) fn resolve(
        &mut self,
        paint: Paint<'a>,
        colr: &mut Instance<'a>,
        palette: &mut Palette<'a>,
        left: &mut usize,
    ) -> Result<Option<brush::Brush<'a>>> {
        let key = paint.offset_data().as_ref().as_ptr() as usize;
        if let Some(prepared) = self.prepared.remove(&key) {
            // Charge stops here so replay costs include the correct subtree.
            self.reserved -= prepared.stops;
            *left = left
                .checked_sub(prepared.stops)
                .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
            return Ok(prepared.brush);
        }
        brush::resolve(paint, colr, palette, left)
    }

    pub(super) fn unbounded(
        &mut self,
        colr: &mut Instance<'a>,
        palette: &mut Palette<'a>,
        root: Paint<'a>,
        mut left: usize,
        pending: &mut Option<std::io::Error>,
    ) -> Result<bool> {
        // The usual outline vs. solid case needs no extra storage.
        left = left
            .checked_sub(self.reserved)
            .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
        let mut stack = Vec::new();
        let mut next = Some(Step::Visit(root));
        let mut unbounded = false;
        while let Some(step) = next.take().or_else(|| stack.pop()) {
            let paint = match step {
                Step::Finish(key) => {
                    self.bounds.insert(key, Some(unbounded));
                    continue;
                }
                Step::Other(_, when) if unbounded != when => continue,
                Step::Visit(paint) | Step::Other(paint, _) => paint,
                Step::Layers(mut range) => {
                    if unbounded {
                        continue;
                    }
                    let Some(i) = range.next() else { continue };
                    stack.push(Step::Layers(range));
                    colr.v1_layer(i).map_err(bad)?.0
                }
            };
            left = left
                .checked_sub(1)
                .ok_or_else(|| invalid("COLR glyph exceeds paint budget"))?;
            let key = paint.offset_data().as_ref().as_ptr() as usize;
            match &paint {
                Paint::Glyph(_) => {
                    unbounded = false;
                    continue;
                }
                Paint::Solid(s) => {
                    let color = palette.color(s.palette_index())?;
                    unbounded = s.alpha().to_f32() > 0. && color.is_none_or(|c| c.alpha() != 0);
                    continue;
                }
                p if is_brush(p) => {
                    // Gradients can vanish through geometry or stop opacity.
                    use std::collections::hash_map::Entry;
                    let prepared = match self.prepared.entry(key) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => {
                            let before = left;
                            let brush = defer_unsupported(
                                brush::resolve(paint, colr, palette, &mut left),
                                pending,
                            )?;
                            let stops = before - left;
                            self.reserved += stops;
                            e.insert(Prepared { stops, brush })
                        }
                    };
                    unbounded = prepared.brush.is_some();
                    continue;
                }
                _ => {}
            }
            // Transform offsets point forward. Walk these chains in
            // constant space, without one stack and cache entry per matrix.
            if let Some(child) = transformed_child(&paint)? {
                if child.offset_data().as_ref().as_ptr() as usize == key {
                    return Err(invalid("cyclic COLR paint"));
                }
                next = Some(Step::Visit(child));
                continue;
            }
            if let Some(cached) = self.bounds.get(&key) {
                unbounded = cached.ok_or_else(|| invalid("cyclic COLR paint"))?;
                continue;
            }
            self.bounds.insert(key, None);
            stack.push(Step::Finish(key));
            match paint {
                Paint::Composite(c) => {
                    use CompositeMode::*;
                    let source = c.source_paint().map_err(bad)?;
                    let backdrop = c.backdrop_paint().map_err(bad)?;
                    match c.composite_mode() {
                        Clear => unbounded = false,
                        Src | SrcOut | DestAtop => next = Some(Step::Visit(source)),
                        Dest | DestOut | SrcAtop => next = Some(Step::Visit(backdrop)),
                        Unknown => return Err(invalid("invalid COLR composite mode")),
                        mode => {
                            // In needs both operands unbounded. Blends and
                            // normal stacking need only one unbounded operand.
                            stack.push(Step::Other(source, matches!(mode, SrcIn | DestIn)));
                            next = Some(Step::Visit(backdrop));
                        }
                    }
                }
                Paint::ColrLayers(l) => {
                    unbounded = false;
                    stack.push(Step::Layers(layer_range(l)?));
                }
                Paint::ColrGlyph(g) => {
                    let id = g.glyph_id().into();
                    if colr.clip_list().is_some() && colr.v1_clip_box(id).map_err(bad)?.is_some() {
                        unbounded = false;
                    } else {
                        let (child, _) = colr
                            .v1_base_glyph(id)
                            .map_err(bad)?
                            .ok_or_else(|| invalid("missing nested COLR glyph"))?;
                        next = Some(Step::Visit(child));
                    }
                }
                _ => return Err(invalid("invalid COLR paint")),
            }
        }
        Ok(unbounded)
    }
}

fn transformed_child<'a>(paint: &Paint<'a>) -> Result<Option<Paint<'a>>> {
    macro_rules! child {
        ($($kind:ident),+) => {
            match paint {
                $(Paint::$kind(v) => v.paint().map(Some).map_err(bad),)+
                _ => Ok(None),
            }
        };
    }
    child!(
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
    )
}
