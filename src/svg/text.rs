//! Reuse the shaper's glyph positions and the font database's original buffers.
use crate::{FontData, FontId, Glyph, Page, writer::invalid};
use std::{
    collections::HashMap,
    io::{Result, Write},
    sync::Arc,
};
use usvg::fontdb::{Database, ID, Source};

struct Axis {
    tag: [u8; 4],
    min_value: f32,
    def_value: f32,
    max_value: f32,
}
struct Font {
    data: FontData,
    index: u32,
    axes: Vec<Axis>,
    default: Option<FontId>,
    upem: f32,
    color: bool,
}
fn coordinates(
    axes: &[Axis],
    variations: &[usvg::FontVariation],
    optical_size: Option<f32>,
) -> Result<Vec<([u8; 4], f32)>> {
    // usvg supplies CSS axes even for static faces. Keep only non-default
    // coordinates supported by this face, in the order of its fvar table.
    let mut coords = Vec::new();
    for axis in axes {
        let tag = axis.tag;
        let value = variations
            .iter()
            .rev()
            .find(|v| v.tag == tag)
            .map(|v| v.value)
            .or(if tag == *b"opsz" { optical_size } else { None });
        if let Some(value) = value {
            if !value.is_finite() {
                return Err(invalid("invalid SVG font variation"));
            }
            let value = value.max(axis.min_value).min(axis.max_value);
            if value != axis.def_value {
                coords.push((tag, value));
            }
        }
    }
    Ok(coords)
}

impl Font {
    fn instance(
        &mut self,
        page: &mut Page<'_, impl Write>,
        span: &usvg::layout::Span,
        size: f32,
    ) -> Result<FontId> {
        let auto = span.font_optical_sizing == usvg::FontOpticalSizing::Auto;
        let coords = coordinates(&self.axes, &span.variations, auto.then_some(size))?;
        if coords.is_empty()
            && let Some(id) = self.default
        {
            return Ok(id);
        }
        let id = page
            .doc
            .register_font(self.data.clone(), self.index, &coords)?;
        if coords.is_empty() {
            self.default = Some(id);
        }
        Ok(id)
    }
}

#[derive(Default)]
pub(super) struct Fonts {
    faces: HashMap<(*const Database, ID), Font>,
    // Preflight may resolve multiple faces of one collection before registration.
    new_files: Vec<FontData>,
}
impl Fonts {
    fn resolve(
        &mut self,
        doc: &crate::Document<impl Write>,
        db: &Database,
        id: ID,
    ) -> Result<&mut Font> {
        let key = (std::ptr::from_ref(db), id);
        let slot = match self.faces.entry(key) {
            std::collections::hash_map::Entry::Occupied(font) => return Ok(font.into_mut()),
            std::collections::hash_map::Entry::Vacant(slot) => slot,
        };
        let (source, index) = db
            .face_source(id)
            .ok_or_else(|| invalid("unknown SVG font"))?;
        // Other crates can enable fontdb's file-backed variants via feature unification.
        #[allow(unreachable_patterns)]
        let data: FontData = match source {
            Source::Binary(bytes) => bytes,
            _ => db
                .with_face_data(id, |bytes, _| {
                    // A path can be replaced between draws. Compare the bytes
                    // borrowed from fontdb before copying the whole collection.
                    if let Some(data) = self
                        .new_files
                        .iter()
                        .chain(doc.fonts.iter().map(crate::font::Font::source_data))
                        .find(|data| data.as_ref().as_ref() == bytes)
                    {
                        return data.clone();
                    }
                    let data: FontData = Arc::new(bytes.to_vec());
                    self.new_files.push(data.clone());
                    data
                })
                .ok_or_else(|| invalid("unavailable SVG font"))?,
        };
        use skrifa::MetadataProvider;
        let face = crate::font::Face::parse(data.as_ref().as_ref(), index)
            .map_err(|_| invalid("invalid SVG font"))?;
        let upem = f32::from(face.units_per_em());
        let color = [b"COLR", b"SVG ", b"sbix", b"CBDT"]
            .iter()
            .any(|tag| face.table(tag).is_some());
        let font = Font {
            axes: face
                .font
                .axes()
                .iter()
                .map(|a| Axis {
                    tag: a.tag().to_be_bytes(),
                    min_value: a.min_value(),
                    max_value: a.max_value(),
                    def_value: a.default_value(),
                })
                .collect(),
            data,
            index,
            default: None,
            upem,
            color,
        };
        Ok(slot.insert(font))
    }

    // The filter preflight already charged these nodes. Walk just the
    // source children in order, excluding masks, patterns and filter inputs.
    pub(super) fn filtered(
        &mut self,
        page: &mut Page<'_, impl Write>,
        db: &Database,
        group: &usvg::Group,
    ) -> Result<()> {
        if group.opacity().get() == 0. {
            return Ok(());
        }
        let mut stack = vec![(group.children().iter(), group.transform())];
        while let Some((children, parent)) = stack.last_mut() {
            match children.next() {
                None => {
                    stack.pop();
                }
                Some(usvg::Node::Group(child)) if child.opacity().get() > 0. => {
                    let transform = parent.pre_concat(child.transform());
                    stack.push((child.children().iter(), transform));
                }
                Some(usvg::Node::Text(t)) => {
                    let matrix = super::checked_matrix(*parent)?;
                    page.content().save_state().transform(matrix);
                    self.draw(page, db, t, true)?;
                    page.content().restore_state();
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Painted spans can use native PDF text directly. When a node needs
    /// complex paint, preserve SVG paint order with the flattened artwork and
    /// emit the matching invisible text once for selection.
    pub fn draw(
        &mut self,
        page: &mut Page<'_, impl Write>,
        db: &Database,
        node: &usvg::Text,
        selection_only: bool,
    ) -> Result<bool> {
        // Decorations inherit their paint separately. Even a span with
        // no visible glyph paint can contribute a flattened underline.
        let mut direct =
            !selection_only
                && node.layouted().iter().filter(|s| s.visible).all(|s| {
                    s.underline.is_none() && s.overline.is_none() && s.line_through.is_none()
                });
        let visible = node.layouted().iter().filter(|s| {
            s.visible
                && (s
                    .fill
                    .as_ref()
                    .is_some_and(|f| f.opacity().get() > 0. && super::path::visible(f.paint()))
                    || s.stroke
                        .as_ref()
                        .is_some_and(|s| s.opacity().get() > 0. && super::path::visible(s.paint())))
        });
        for span in visible.clone() {
            direct &= span.stroke.is_none()
                && span.fill.as_ref().is_some_and(|f| {
                    matches!(f.paint(), usvg::Paint::Color(_)) && f.opacity().get() == 1.
                });
            for face in span.positioned_glyphs.chunk_by(|a, b| a.font == b.font) {
                if face.iter().any(|g| g.id.0 > u32::from(u16::MAX)) {
                    return Err(invalid("SVG glyph ID exceeds the PDF font range"));
                }
                direct &= !self.resolve(page.doc, db, face[0].font)?.color;
            }
        }
        for span in visible {
            for face in span
                .positioned_glyphs
                .chunk_by(|a, b| a.font == b.font && a.font_size() == b.font_size())
            {
                let font = self.resolve(page.doc, db, face[0].font)?;
                let size = face[0].font_size();
                let id = font.instance(page, span, size)?;
                let scale = font.upem / size;
                // Rotated glyphs can use the same font instance. Only a
                // change in the linear transform needs a new text matrix.
                for run in face.chunk_by(|a, b| {
                    let a = a.outline_transform();
                    let b = b.outline_transform();
                    [a.sx, a.ky, a.kx, a.sy] == [b.sx, b.ky, b.kx, b.sy]
                }) {
                    let base = run[0].outline_transform();
                    let transform = base.pre_scale(scale, scale);
                    let matrix = super::checked_matrix(transform)?;
                    let inverse = transform
                        .invert()
                        .ok_or_else(|| invalid("singular SVG glyph transform"))?;
                    page.content().save_state().transform(matrix);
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
                        page.draw_glyphs_iter(id, size, glyphs)?;
                    } else {
                        page.draw_invisible_clustered_glyphs(id, size, glyphs.enumerate())?;
                    }
                    page.content().restore_state();
                }
            }
        }
        Ok(direct)
    }
}

#[test]
fn svg_axes_follow_the_face_and_explicit_optical_size_wins() {
    use usvg::FontVariation as V;
    let axis = |tag: &[u8; 4], min_value, def_value, max_value| Axis {
        tag: *tag,
        min_value,
        def_value,
        max_value,
    };
    let axes = [axis(b"wght", 100., 400., 900.), axis(b"opsz", 8., 12., 72.)];
    let v = [
        V::new(*b"opsz", 26.),
        V::new(*b"wght", 1000.),
        V::new(*b"wdth", 50.),
    ];
    assert_eq!(
        coordinates(&axes, &v, Some(40.)).unwrap(),
        [(*b"wght", 900.), (*b"opsz", 26.)]
    );
    assert_eq!(
        coordinates(&axes, &[], Some(80.)).unwrap(),
        [(*b"opsz", 72.)]
    );
    assert!(
        coordinates(&axes, &[V::new(*b"wght", 400.)], Some(12.))
            .unwrap()
            .is_empty()
    );
    assert!(coordinates(&axes, &[], None).unwrap().is_empty());
    assert!(coordinates(&axes, &[V::new(*b"wght", f32::NAN)], None).is_err());
}
