//! Shape and draw a single run with the registered font and variation axes.
//! For paragraph layout, bidirectional itemization, fallback or sideways
//! glyphs, position runs externally and use [Page::draw_glyphs].
use crate::{FontId, Glyph, Page, writer::invalid};
pub use rustybuzz::{Direction, Feature, Language, Script};
use std::io::{Result, Write};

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

impl<W: Write> Page<'_, W> {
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
        let registered = self
            .doc
            .fonts
            .get(font.slot)
            .filter(|f| f.id == font)
            .ok_or_else(|| invalid("unknown font"))?;
        if !size.is_finite() || size <= 0. || !origin.iter().all(|v| v.is_finite()) {
            return Err(invalid("invalid text size or origin"));
        }
        if text.is_empty() {
            return Ok(origin);
        }
        let vertical = matches!(
            options.direction,
            Some(Direction::TopToBottom | Direction::BottomToTop)
        );
        let run = ShapedRun::new(registered, size, origin, text, options)?;
        if vertical {
            self.draw_vertical_clustered_glyphs(font, size, run.glyphs(origin, text))?;
        } else {
            self.draw_clustered_glyphs(font, size, run.glyphs(origin, text))?;
        }
        Ok(run.end)
    }
}

/// Validated positioning shared by direct drawing and field appearances.
/// Cluster offsets refer to the original UTF-8 string.
#[derive(Debug)]
pub(crate) struct ShapedRun {
    shaped: rustybuzz::GlyphBuffer,
    scale: f64,
    reverse: bool,
    end: [f32; 2],
}

impl ShapedRun {
    pub(crate) fn new(
        registered: &crate::font::Font,
        size: f32,
        origin: [f32; 2],
        text: &str,
        options: TextOptions<'_>,
    ) -> Result<Self> {
        u32::try_from(text.len()).map_err(|_| invalid("text exceeds shaping cluster range"))?;
        let face = registered.shaping_face()?;
        let scale = f64::from(size) / f64::from(face.units_per_em());
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        if let Some(d) = options.direction {
            buffer.set_direction(d);
        }
        if let Some(s) = options.script {
            buffer.set_script(s);
        }
        if let Some(l) = options.language {
            buffer.set_language(l);
        }
        buffer.guess_segment_properties();
        let reverse = matches!(
            buffer.direction(),
            Direction::RightToLeft | Direction::BottomToTop
        );
        let shaped = rustybuzz::shape(&face, options.features, buffer);
        let infos = shaped.glyph_infos();
        let positions = shaped.glyph_positions();
        let mut end = origin.map(f64::from);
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
            end[0] += f64::from(p.x_advance) * scale;
            end[1] += f64::from(p.y_advance) * scale;
        }
        let end = end.map(|x| x as f32);
        if !end.iter().all(|v| v.is_finite()) {
            return Err(invalid("text advance overflow"));
        }
        Ok(Self {
            shaped,
            scale,
            reverse,
            end,
        })
    }
    pub(crate) fn glyphs<'a>(
        &'a self,
        origin: [f32; 2],
        text: &'a str,
    ) -> impl Iterator<Item = (usize, Glyph<'a>)> + 'a {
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
