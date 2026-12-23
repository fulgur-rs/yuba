//! Reuse the shaper's glyph positions and the font database's original buffers.
use crate::{FontData, FontId, Glyph, Page, paint::matrix, writer::invalid};
use std::{
    collections::HashMap,
    io::{Result, Write},
    sync::Arc,
};
use usvg::fontdb::{Database, ID, Source};

#[derive(Clone, Copy)]
struct Font {
    id: FontId,
    upem: f32,
    color: bool,
    bitmap: bool,
}
#[derive(Default)]
pub(super) struct Fonts(HashMap<(*const Database, ID), Font>);
impl Fonts {
    fn resolve(&mut self, page: &mut Page<'_, impl Write>, db: &Database, id: ID) -> Result<Font> {
        let key = (std::ptr::from_ref(db), id);
        if let Some(font) = self.0.get(&key) {
            return Ok(*font);
        }
        let (source, index) = db
            .face_source(id)
            .ok_or_else(|| invalid("unknown SVG font"))?;
        // Other crates can enable fontdb's file-backed variants via feature unification.
        #[allow(unreachable_patterns)]
        let data: FontData = match source {
            Source::Binary(bytes) => bytes,
            _ => db
                .with_face_data(id, |b, _| Arc::new(b.to_vec()))
                .ok_or_else(|| invalid("unavailable SVG font"))?,
        };
        let face = ttf_parser::Face::parse(data.as_ref().as_ref(), index)
            .map_err(|_| invalid("invalid SVG font"))?;
        let tables = face.tables();
        let upem = f32::from(face.units_per_em());
        let bitmap = tables.cbdt.is_some()
            && tables.glyf.is_none()
            && tables.cff.is_none()
            && tables.cff2.is_none();
        let color = tables.colr.is_some()
            || tables.svg.is_some()
            || tables.sbix.is_some()
            || tables.cbdt.is_some();
        let font = Font {
            id: page.doc.register_font(data, index, &[])?,
            upem,
            color,
            bitmap,
        };
        self.0.insert(key, font);
        Ok(font)
    }

    /// Painted spans can use native PDF text directly. When a node needs
    /// complex paint, preserve SVG paint order with the flattened artwork and
    /// emit the matching invisible text once for selection.
    pub fn draw(
        &mut self,
        page: &mut Page<'_, impl Write>,
        db: &Database,
        node: &usvg::Text,
    ) -> Result<bool> {
        let mut direct = true;
        let visible = node.layouted().iter().filter(|s| {
            s.visible
                && (s
                    .fill
                    .as_ref()
                    .is_some_and(|f| super::path::visible(f.paint()))
                    || s.stroke
                        .as_ref()
                        .is_some_and(|s| super::path::visible(s.paint())))
        });
        for span in visible.clone() {
            direct &= span.stroke.is_none()
                && span.underline.is_none()
                && span.overline.is_none()
                && span.line_through.is_none()
                && span.fill.as_ref().is_some_and(|f| {
                    matches!(f.paint(), usvg::Paint::Color(_)) && f.opacity().get() == 1.
                });
            for g in &span.positioned_glyphs {
                if g.id.0 > u32::from(u16::MAX) {
                    return Err(invalid("SVG glyph ID exceeds the PDF font range"));
                }
                direct &= !self.resolve(page, db, g.font)?.color;
            }
        }
        for span in visible {
            let size = span.font_size.get();
            // A change in translation only needs another text matrix.
            // Keep the font and the linear part of the transform for the run.
            let mut remaining = span.positioned_glyphs.as_slice();
            while let Some(first) = remaining.first() {
                let font = self.0[&(std::ptr::from_ref(db), first.font)];
                let base = first.outline_transform();
                let count = 1 + remaining[1..]
                    .iter()
                    .take_while(|g| {
                        if first.font != g.font {
                            return false;
                        }
                        let t = g.outline_transform();
                        [base.sx, base.ky, base.kx, base.sy] == [t.sx, t.ky, t.kx, t.sy]
                    })
                    .count();
                let (run, rest) = remaining.split_at(count);
                remaining = rest;
                if font.bitmap {
                    continue;
                }
                let scale = font.upem / size;
                let transform = base.pre_scale(scale, scale);
                if !transform.is_finite() {
                    return Err(invalid("invalid SVG glyph transform"));
                }
                page.content().save_state().transform(matrix(transform));
                let inverse = transform
                    .invert()
                    .ok_or_else(|| invalid("singular SVG glyph transform"))?;
                let glyphs = run.iter().map(|g| {
                    let t = g.outline_transform();
                    let mut point = crate::geom::Point::from_xy(t.tx, t.ty);
                    inverse.map_point(&mut point);
                    Glyph {
                        id: g.id.0 as u16, // checked before emitting text
                        x: point.x,
                        y: point.y,
                        text: &g.text,
                    }
                });
                if direct {
                    let usvg::Paint::Color(c) = span.fill.as_ref().unwrap().paint() else {
                        unreachable!()
                    };
                    page.content().set_fill_rgb(
                        f32::from(c.red) / 255.,
                        f32::from(c.green) / 255.,
                        f32::from(c.blue) / 255.,
                    );
                    page.draw_glyphs_iter(font.id, size, glyphs)?;
                } else {
                    page.draw_invisible_clustered_glyphs(font.id, size, glyphs.enumerate())?;
                }
                page.content().restore_state();
            }
        }
        Ok(direct)
    }
}
