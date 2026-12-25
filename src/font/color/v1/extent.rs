//! Choose a finite operand first for SrcIn and DestIn without resolving
//! variation deltas or building artwork. The main walk still validates and
//! charges both operands, including discarded branches and repeated paints.
use super::*;

// A fully transparent solid contributes no area. Do not resolve
// variation deltas twice: variable opacity may change at this instance.
fn leaf(paint: &Paint<'_>, palette: &Palette<'_>) -> Result<Option<bool>> {
    Ok(match paint {
        Paint::Glyph(_) => Some(false),
        Paint::Solid(s) => {
            let color = palette.color(s.palette_index())?;
            Some(s.alpha().to_f32() > 0. && color.is_none_or(|c| c.alpha() != 0))
        }
        Paint::VarSolid(s) => Some(
            palette
                .color(s.palette_index())?
                .is_none_or(|c| c.alpha() != 0),
        ),
        p if is_brush(p) => Some(true),
        _ => None,
    })
}

enum Step<'a> {
    Visit(Paint<'a>),
    // Visit the other operand only if the first did not settle the result.
    Other(Paint<'a>, bool),
    Layers(std::ops::Range<usize>),
    Finish(usize),
}

// None marks an active node. Share finished results across nested masks
// so a deep chain never requires a fresh scan at each mask.
#[derive(Default)]
pub(super) struct Extents(HashMap<usize, Option<bool>>);

impl Extents {
    pub(super) fn unbounded<'a>(
        &mut self,
        colr: &Colr<'a>,
        palette: &Palette<'_>,
        root: Paint<'a>,
        mut left: usize,
    ) -> Result<bool> {
        // The usual outline vs. solid case needs no extra storage.
        let mut stack = Vec::new();
        let mut next = Some(Step::Visit(root));
        let mut unbounded = false;
        while let Some(step) = next.take().or_else(|| stack.pop()) {
            let paint = match step {
                Step::Finish(key) => {
                    self.0.insert(key, Some(unbounded));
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
            if let Some(result) = leaf(&paint, palette)? {
                unbounded = result;
                continue;
            }
            // Transform offsets point forward. Walk these chains in
            // constant space, without one stack and cache entry per matrix.
            let key = paint.offset_data().as_ref().as_ptr() as usize;
            if let Some(child) = transformed_child(&paint)? {
                if child.offset_data().as_ref().as_ptr() as usize == key {
                    return Err(invalid("cyclic COLR paint"));
                }
                next = Some(Step::Visit(child));
                continue;
            }
            if let Some(cached) = self.0.get(&key) {
                unbounded = cached.ok_or_else(|| invalid("cyclic COLR paint"))?;
                continue;
            }
            self.0.insert(key, None);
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
