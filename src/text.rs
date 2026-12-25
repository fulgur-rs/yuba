//! Shape and draw a single run with the registered font and variation axes.
//! For paragraph layout, bidirectional itemization, fallback or sideways
//! glyphs, position runs externally and use [Page::draw_glyphs].
use crate::{Document, FontId, Glyph, GlyphPaint, GlyphStroke, Page, WritingMode, writer::invalid};
pub use harfrust::{Direction, Feature, Language, Script, Tag as FeatureTag};
use std::{
    io::{Result, Write},
    sync::{Arc, Mutex},
};

/// OpenType shaping parameters for one uniform text run.
#[derive(Clone, Debug, Default)]
pub struct TextOptions<'a> {
    /// Guessed from the script when omitted. TopToBottom uses upright glyphs.
    pub direction: Option<Direction>,
    /// Guessed from the string when omitted.
    pub script: Option<Script>,
    /// Language-specific glyph selection.
    pub language: Option<Language>,
    /// OpenType feature overrides. Ranges use UTF-8 byte offsets.
    pub features: &'a [Feature],
}

/// A single shaped run that can be placed repeatedly while its font is
/// registered. The run borrows the source text and owns glyph positions.
/// It does not retain a page, the document, or the font buffer.
#[derive(Debug)]
pub struct TextRun<'a> {
    font: FontId,
    size: f32,
    text: &'a str,
    writing: WritingMode,
    shaped: Option<ShapedRun>,
}

impl<W: Write> Document<W> {
    /// Shape once for measurement, repeated placement or outline drawing.
    /// No PDF objects or font subset entries are created until drawing.
    pub fn shape_text<'a>(
        &self,
        font: FontId,
        size: f32,
        text: &'a str,
        options: TextOptions<'_>,
    ) -> Result<TextRun<'a>> {
        self.shape_with_buffer(font, size, text, options, None)
    }

    fn shape_with_buffer<'a>(
        &self,
        font: FontId,
        size: f32,
        text: &'a str,
        options: TextOptions<'_>,
        scratch: Option<&mut harfrust::Buffer>,
    ) -> Result<TextRun<'a>> {
        let registered = self
            .fonts
            .get(font.slot)
            .filter(|f| f.id == font)
            .ok_or_else(|| invalid("unknown font"))?;
        if !size.is_finite() || size <= 0. {
            return Err(invalid("invalid text size"));
        }
        let writing = match options.direction {
            Some(Direction::TopToBottom | Direction::BottomToTop) => WritingMode::Vertical,
            _ => WritingMode::Horizontal,
        };
        let shaped = if text.is_empty() {
            None
        } else {
            Some(ShapedRun::with_buffer(
                &self.plans,
                registered,
                size,
                text,
                options,
                scratch.map(std::mem::take).unwrap_or_default(),
            )?)
        };
        Ok(TextRun {
            font,
            size,
            text,
            writing,
            shaped,
        })
    }
}

impl TextRun<'_> {
    /// Total pen displacement in points, with positive Y up.
    pub fn advance(&self) -> [f32; 2] {
        self.shaped
            .as_ref()
            .map_or([0.; 2], |run| run.advance.map(|v| v as f32))
    }

    fn end(&self, origin: [f32; 2]) -> Result<[f32; 2]> {
        let [dx, dy] = self.shaped.as_ref().map_or([0.; 2], |run| run.advance);
        let end = [
            (f64::from(origin[0]) + dx) as f32,
            (f64::from(origin[1]) + dy) as f32,
        ];
        if !end.iter().all(|v| v.is_finite()) {
            return Err(invalid("invalid text origin or advance overflow"));
        }
        Ok(end)
    }

    /// Draw selectable text at the supplied pen origin and return the final
    /// pen position. Use [GlyphPaint::Invisible] after painting separate
    /// outlines to supply one logical copy for text extraction.
    pub fn draw(
        &self,
        page: &mut Page<'_, impl Write>,
        origin: [f32; 2],
        paint: GlyphPaint<'_>,
    ) -> Result<[f32; 2]> {
        let end = self.end(origin)?;
        let glyphs = self.shaped.iter().flat_map(|r| r.glyphs(origin, self.text));
        page.draw_clustered_glyphs_with(self.font, self.size, glyphs, self.writing, paint)?;
        Ok(end)
    }

    /// Stroke this run with solid or patterned paint, optionally filling it
    /// first. Text stays selectable. Returns the final pen position.
    pub fn stroke<'s>(
        &self,
        page: &mut Page<'_, impl Write>,
        origin: [f32; 2],
        stroke: impl Into<GlyphStroke<'s>>,
        fill: bool,
    ) -> Result<[f32; 2]> {
        let end = self.end(origin)?;
        let glyphs = self.shaped.iter().flat_map(|r| r.glyphs(origin, self.text));
        page.stroke_clustered_glyphs_with(
            self.font,
            self.size,
            glyphs,
            self.writing,
            stroke,
            fill,
        )?;
        Ok(end)
    }

    /// Fill the glyph outlines or paint color artwork without adding
    /// extractable text. Returns the final pen position.
    pub fn draw_outlines(
        &self,
        page: &mut Page<'_, impl Write>,
        origin: [f32; 2],
    ) -> Result<[f32; 2]> {
        let end = self.end(origin)?;
        page.draw_glyph_outlines(self.font, self.size, self.outlines(origin))?;
        Ok(end)
    }

    /// Stroke outlines without adding extractable text. Set `paint_color`
    /// only when no separate fill pass paints the color artwork.
    pub fn stroke_outlines<'s>(
        &self,
        page: &mut Page<'_, impl Write>,
        origin: [f32; 2],
        stroke: impl Into<GlyphStroke<'s>>,
        paint_color: bool,
    ) -> Result<[f32; 2]> {
        let end = self.end(origin)?;
        page.stroke_mixed_glyph_outlines(
            self.font,
            self.size,
            self.outlines(origin),
            stroke,
            paint_color,
        )?;
        Ok(end)
    }

    fn outlines(&self, origin: [f32; 2]) -> impl Iterator<Item = Glyph<'_>> {
        self.shaped
            .iter()
            .flat_map(move |r| r.glyphs(origin, self.text))
            .map(|(_, g)| g)
    }
}

impl<W: Write> Page<'_, W> {
    /// See [Document::shape_text]. The result can outlive this page.
    pub fn shape_text<'a>(
        &self,
        font: FontId,
        size: f32,
        text: &'a str,
        options: TextOptions<'_>,
    ) -> Result<TextRun<'a>> {
        self.doc.shape_text(font, size, text, options)
    }

    /// Draw a single run with automatic script and direction selection.
    /// See [Self::draw_text_with] for coordinates and return value.
    pub fn draw_text(
        &mut self,
        font: FontId,
        size: f32,
        origin: [f32; 2],
        text: &str,
    ) -> Result<[f32; 2]> {
        self.draw_text_with(font, size, origin, text, TextOptions::default())
    }

    /// Shape one run and return the final pen position. Coordinates are in
    /// current PDF user space, with positive Y up. The origin is the first
    /// visual glyph's pen position (left edge for horizontal output).
    /// Missing glyphs are an error. No line wrapping or fallback is applied.
    pub fn draw_text_with(
        &mut self,
        font: FontId,
        size: f32,
        origin: [f32; 2],
        text: &str,
        options: TextOptions<'_>,
    ) -> Result<[f32; 2]> {
        if !origin.iter().all(|v| v.is_finite()) {
            return Err(invalid("invalid text origin"));
        }
        let mut scratch = self.doc.text_buffer.take();
        let run = self
            .doc
            .shape_with_buffer(font, size, text, options, scratch.as_deref_mut())?;
        let end = run.draw(self, origin, GlyphPaint::Fill)?;
        if let Some(mut run) = run.shaped {
            // Use both input bytes and output glyphs as a retention heuristic.
            // HarfRust does not expose its actual allocated capacity.
            const MAX_ITEMS: usize = crate::writer::BATCH_BYTES
                / (std::mem::size_of::<harfrust::GlyphInfo>()
                    + std::mem::size_of::<harfrust::GlyphPosition>());
            if text.len() <= MAX_ITEMS && run.shaped.len() <= MAX_ITEMS {
                run.shaped.reset();
                **scratch.get_or_insert_with(Default::default) = run.shaped;
            } else {
                scratch = None;
            }
        }
        self.doc.text_buffer = scratch;
        Ok(end)
    }
}

// Two entries cover alternating scripts or writing directions. The plan
// depends on the registered face (including axes), but not on size, glyph
// positions or source bytes. Never retain per-string feature ranges.
#[derive(Default)]
pub(crate) struct Plans(Mutex<[Option<Arc<Plan>>; 2]>);

struct Plan {
    font: FontId,
    compiled: harfrust::ShapePlan,
}

impl Plans {
    pub(crate) fn release_from(&mut self, start: usize) {
        let slots = self.0.get_mut().unwrap();
        for slot in slots.iter_mut() {
            if slot.as_ref().is_some_and(|plan| plan.font.slot >= start) {
                *slot = None;
            }
        }
        if slots[0].is_none() {
            slots.swap(0, 1);
        }
    }

    fn get(
        &self,
        font: FontId,
        face: &harfrust::Font,
        buffer: &harfrust::Buffer,
        features: &[Feature],
    ) -> Option<Arc<Plan>> {
        // Keep only HarfRust's inline feature capacity. Ranged features
        // belong to one string and must not evict shared plans.
        if features.len() > 4
            || features
                .iter()
                .any(|f| f.start != Feature::GLOBAL_START || f.end != Feature::GLOBAL_END)
        {
            return None;
        }
        let direction = buffer.direction();
        let script = buffer.script();
        let language = buffer.language();
        let key = harfrust::ShapePlanKey::new(face, script, direction)
            .language(language)
            .features(features);
        {
            let mut slots = self.0.lock().unwrap();
            if let Some(i) = slots.iter().position(|entry| {
                entry
                    .as_ref()
                    .is_some_and(|p| p.font == font && key.matches(&p.compiled))
            }) {
                slots.swap(0, i);
                return slots[0].clone();
            }
        }
        // Compile and shape outside the lock. Concurrent measurements may
        // populate the same entry independently without sharing buffers.
        let plan = Arc::new(Plan {
            font,
            compiled: harfrust::ShapePlan::new(face, direction, script, language, features),
        });
        let mut slots = self.0.lock().unwrap();
        slots[1] = slots[0].replace(plan.clone());
        Some(plan)
    }
}

/// Validated positioning shared by direct drawing and field appearances.
/// Cluster offsets refer to the original UTF-8 string.
#[derive(Debug)]
pub(crate) struct ShapedRun {
    shaped: harfrust::Buffer,
    scale: f64,
    reverse: bool,
    advance: [f64; 2],
}

impl ShapedRun {
    pub(crate) fn new(
        plans: &Plans,
        registered: &crate::font::Font,
        size: f32,
        text: &str,
        options: TextOptions<'_>,
    ) -> Result<Self> {
        Self::with_buffer(
            plans,
            registered,
            size,
            text,
            options,
            harfrust::Buffer::new(),
        )
    }

    fn with_buffer(
        plans: &Plans,
        registered: &crate::font::Font,
        size: f32,
        text: &str,
        options: TextOptions<'_>,
        mut buffer: harfrust::Buffer,
    ) -> Result<Self> {
        u32::try_from(text.len()).map_err(|_| invalid("text exceeds shaping cluster range"))?;
        let face = registered.shaping_face()?;
        let scale = f64::from(size) / f64::from(face.units_per_em());
        buffer.push_str(text);
        if let Some(d) = options.direction {
            buffer.set_direction(d);
        }
        buffer.set_script(options.script);
        buffer.set_language(options.language);
        buffer.guess_segment_properties();
        let reverse = matches!(
            buffer.direction(),
            Direction::RightToLeft | Direction::BottomToTop
        );
        let plan = plans.get(registered.id, face, &buffer, options.features);
        let settings = harfrust::ShapeOptions::default()
            .features(options.features)
            .plan(plan.as_ref().map(|p| &p.compiled));
        harfrust::shape(&harfrust::ShaperFont::new(face), &mut buffer, settings)
            .map_err(|_| invalid("cannot shape text run"))?;
        // HarfRust reports exhausted shaping budgets separately from API
        // errors. Never turn a partial run into a successful PDF operation.
        if !buffer.allocation_successful() {
            return Err(invalid("text shaping buffer exhausted"));
        }
        let shaped = buffer;
        let infos = shaped.glyph_infos();
        let positions = shaped.glyph_positions();
        let mut advance = [0.; 2];
        for (i, (g, p)) in infos.iter().zip(positions).enumerate() {
            if g.glyph_id == 0 {
                return Err(invalid("missing glyph in text run"));
            }
            if !text.is_char_boundary(g.cluster as usize) {
                return Err(invalid("invalid cluster offset"));
            }
            if i != 0 {
                let prev = infos[i - 1].cluster;
                if (reverse && prev < g.cluster) || (!reverse && prev > g.cluster) {
                    return Err(invalid("unordered shaping clusters"));
                }
            }
            advance[0] += f64::from(p.x_advance) * scale;
            advance[1] += f64::from(p.y_advance) * scale;
        }
        if !advance.iter().all(|&v| (v as f32).is_finite()) {
            return Err(invalid("text advance overflow"));
        }
        Ok(Self {
            shaped,
            scale,
            reverse,
            advance,
        })
    }
    pub(crate) fn glyphs<'a>(
        &'a self,
        origin: [f32; 2],
        text: &'a str,
    ) -> impl Iterator<Item = (usize, Glyph<'a>)> + Clone + 'a {
        let infos = self.shaped.glyph_infos();
        let positions = self.shaped.glyph_positions();
        let scale = self.scale;
        let reverse = self.reverse;
        // Find the logical end only on the first glyph of each cluster.
        // The forward scans are disjoint, even for long combining sequences.
        let mut pen = origin.map(f64::from);
        infos
            .iter()
            .zip(positions)
            .enumerate()
            .map(move |(i, (g, p))| {
                let prev = i.checked_sub(1).map(|j| infos[j].cluster);
                let source = if prev == Some(g.cluster) {
                    ""
                } else {
                    let limit = if reverse {
                        prev
                    } else {
                        infos[i + 1..]
                            .iter()
                            .find(|n| n.cluster != g.cluster)
                            .map(|n| n.cluster)
                    };
                    &text[g.cluster as usize..limit.map_or(text.len(), |n| n as usize)]
                };
                let glyph = Glyph {
                    id: g.glyph_id as u16,
                    x: (pen[0] + f64::from(p.x_offset) * scale) as f32,
                    y: (pen[1] + f64::from(p.y_offset) * scale) as f32,
                    text: source,
                };
                pen[0] += f64::from(p.x_advance) * scale;
                pen[1] += f64::from(p.y_advance) * scale;
                (g.cluster as usize, glyph)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;
    #[allow(dead_code)]
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/common/test_font.rs"
        ));
    }

    fn font() -> Arc<Vec<u8>> {
        let cmap = fixture::words(&[0, 1, 3, 1, 0, 12, 6, 14, 0, 65, 2, 1, 2]);
        fixture::fixture(vec![(b"cmap", cmap)])
    }

    fn latest(doc: &Document<Vec<u8>>) -> Weak<Plan> {
        Arc::downgrade(doc.plans.0.lock().unwrap()[0].as_ref().unwrap())
    }

    #[test]
    fn direct_text_reuses_only_empty_scratch() -> Result<()> {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(font(), 0, &[])?;
        let mut page = doc.start_page(200., 200.)?;
        let origin = [10., 120.];
        page.draw_text(id, 10., origin, "")?;
        assert!(page.doc.text_buffer.is_none());
        let vertical = TextOptions {
            direction: Some(Direction::TopToBottom),
            ..Default::default()
        };
        page.draw_text_with(id, 10., origin, "AB", vertical)?;
        let scratch = page.doc.text_buffer.as_deref().unwrap();
        assert!(scratch.is_empty());
        assert_eq!(scratch.direction(), Direction::Invalid);
        let first = std::ptr::from_ref(scratch);
        assert_eq!(page.draw_text(id, 10., origin, "BA")?, [30., 120.]);
        assert_eq!(
            first,
            std::ptr::from_ref(page.doc.text_buffer.as_deref().unwrap())
        );
        assert!(page.draw_text(id, 10., origin, "Z").is_err());
        assert_eq!(page.draw_text(id, 10., origin, "AB")?, [30., 120.]);
        page.finish()?;
        let mut next = doc.start_page(200., 200.)?;
        assert!(next.doc.text_buffer.as_ref().unwrap().is_empty());
        next.draw_text(id, 0.01, origin, &"A".repeat(4096))?;
        assert!(next.doc.text_buffer.is_none());
        next.draw_text(id, 10., origin, "A")?;
        assert!(next.doc.text_buffer.is_some());
        next.finish()?;
        doc.finish_fonts()?;
        assert!(doc.text_buffer.is_none());
        doc.finish()?;
        Ok(())
    }

    #[test]
    fn alternating_directions_share_plans_across_sizes() -> Result<()> {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(font(), 0, &[])?;
        doc.shape_text(id, 12., "AB", Default::default())?;
        let horizontal = latest(&doc);
        let vertical = TextOptions {
            direction: Some(Direction::TopToBottom),
            ..Default::default()
        };
        doc.shape_text(id, 12., "AB", vertical)?;
        let upright = latest(&doc);
        assert!(!horizontal.ptr_eq(&upright));
        assert_eq!(
            doc.shape_text(id, 15., "BAA", Default::default())?
                .advance(),
            [45., 0.]
        );
        assert!(horizontal.ptr_eq(&latest(&doc)));
        let custom = TextOptions {
            features: &["kern[0:1]=0".parse().unwrap()],
            ..Default::default()
        };
        doc.shape_text(id, 12., "AB", custom)?;
        assert!(horizontal.ptr_eq(&latest(&doc)));
        assert!(upright.upgrade().is_some());
        doc.finish_fonts()?;
        assert!(horizontal.upgrade().is_none() && upright.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn global_features_reuse_plans_by_ordered_tag_and_value() -> Result<()> {
        let mut doc = Document::new(Vec::new())?;
        let id = doc.register_font(font(), 0, &[])?;
        let shape = |size, text, features: &[Feature]| -> Result<_> {
            doc.shape_text(
                id,
                size,
                text,
                TextOptions {
                    features,
                    ..Default::default()
                },
            )?;
            Ok(latest(&doc))
        };
        let default = shape(10., "A", &[])?;
        let off = "kern=0".parse().unwrap();
        let on = "kern=1".parse().unwrap();
        let liga = "liga=0".parse().unwrap();
        let custom = shape(10., "A", &[off])?;
        assert!(!custom.ptr_eq(&default));
        assert!(default.ptr_eq(&shape(12., "B", &[])?));
        assert!(custom.ptr_eq(&shape(14., "BA", &[off])?));
        let enabled = shape(10., "A", &[on])?;
        assert!(!enabled.ptr_eq(&custom));
        assert!(default.upgrade().is_none());
        assert!(custom.ptr_eq(&shape(10., "A", &[off])?));
        assert!(!custom.ptr_eq(&shape(10., "A", &[liga])?));
        let pair = shape(10., "A", &[off, liga])?;
        let reversed = shape(10., "A", &[liga, off])?;
        assert!(!pair.ptr_eq(&reversed));
        assert!(reversed.ptr_eq(&shape(10., "A", &[off; 5])?));
        doc.finish_fonts()?;
        assert!(pair.upgrade().is_none() && reversed.upgrade().is_none());
        Ok(())
    }

    #[test]
    fn language_script_and_face_are_distinct_and_retired_together() -> Result<()> {
        let mut doc = Document::new(Vec::new())?;
        let shared = doc.register_font(font(), 0, &[])?;
        let section = doc.register_font(font(), 0, &[])?;
        doc.shape_text(shared, 10., "A", Default::default())?;
        let latin = latest(&doc);
        let mut options = TextOptions {
            language: Some("ja".parse().unwrap()),
            ..Default::default()
        };
        doc.shape_text(shared, 10., "A", options.clone())?;
        let localized = latest(&doc);
        assert!(!latin.ptr_eq(&localized));
        options.script = Some(Script::HAN);
        doc.shape_text(shared, 10., "A", options.clone())?;
        let han = latest(&doc);
        assert!(!localized.ptr_eq(&han));
        assert!(latin.upgrade().is_none());
        doc.shape_text(section, 10., "A", options.clone())?;
        let other = latest(&doc);
        assert!(!han.ptr_eq(&other));
        doc.finish_fonts_from(section)?;
        assert!(other.upgrade().is_none());
        doc.shape_text(shared, 10., "A", options)?;
        assert!(han.ptr_eq(&latest(&doc)));
        Ok(())
    }
}
