//! Nonembedded Type 1 faces for PDF 1.x.
mod symbols;
use crate::{Document, Page, font::SEGMENT_GLYPHS, invalid};
use pdf_writer::{Name, Str};
use std::io::{Result, Write};

/// Viewer-supplied fonts. Use embedded fonts for portable metrics, PDF/A
/// and accessible documents. These faces are unavailable in PDF 2.0.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum StandardFont {
    Courier,
    CourierBold,
    CourierBoldOblique,
    CourierOblique,
    Helvetica,
    HelveticaBold,
    HelveticaBoldOblique,
    HelveticaOblique,
    TimesRoman,
    TimesBold,
    TimesBoldItalic,
    TimesItalic,
    Symbol,
    ZapfDingbats,
}
impl StandardFont {
    /// All fourteen faces.
    pub const ALL: [Self; 14] = [
        Self::Courier,
        Self::CourierBold,
        Self::CourierBoldOblique,
        Self::CourierOblique,
        Self::Helvetica,
        Self::HelveticaBold,
        Self::HelveticaBoldOblique,
        Self::HelveticaOblique,
        Self::TimesRoman,
        Self::TimesBold,
        Self::TimesBoldItalic,
        Self::TimesItalic,
        Self::Symbol,
        Self::ZapfDingbats,
    ];
    /// PDF BaseFont name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Courier => "Courier",
            Self::CourierBold => "Courier-Bold",
            Self::CourierBoldOblique => "Courier-BoldOblique",
            Self::CourierOblique => "Courier-Oblique",
            Self::Helvetica => "Helvetica",
            Self::HelveticaBold => "Helvetica-Bold",
            Self::HelveticaBoldOblique => "Helvetica-BoldOblique",
            Self::HelveticaOblique => "Helvetica-Oblique",
            Self::TimesRoman => "Times-Roman",
            Self::TimesBold => "Times-Bold",
            Self::TimesBoldItalic => "Times-BoldItalic",
            Self::TimesItalic => "Times-Italic",
            Self::Symbol => "Symbol",
            Self::ZapfDingbats => "ZapfDingbats",
        }
    }
    /// Returns the single-byte code accepted by [Page::draw_standard_text].
    /// Symbol uses the native glyph meanings, including U+2206 (increment),
    /// U+2126 (ohm sign) and U+00B5 (micro sign). Their Greek lookalikes
    /// are not aliases. Use an embedded font for arbitrary Unicode.
    pub fn encode(self, c: char) -> Option<u8> {
        match self {
            Self::Symbol => symbols::symbol(c),
            Self::ZapfDingbats => symbols::dingbats(c),
            _ => encode(c),
        }
    }

    pub(crate) const fn bit(self) -> u16 {
        1 << self as u8
    }
    pub(crate) const fn win_ansi(self) -> bool {
        !matches!(self, Self::Symbol | Self::ZapfDingbats)
    }
}

pub(crate) fn encode(c: char) -> Option<u8> {
    match c {
        // WinAnsi maps 0xa0 and 0xad to ordinary space and hyphen.
        ' '..='~' | '¡'..='¬' | '®'..='ÿ' => Some(c as u8),
        '€' => Some(128),
        '‚' => Some(130),
        'ƒ' => Some(131),
        '„' => Some(132),
        '…' => Some(133),
        '†' => Some(134),
        '‡' => Some(135),
        'ˆ' => Some(136),
        '‰' => Some(137),
        'Š' => Some(138),
        '‹' => Some(139),
        'Œ' => Some(140),
        'Ž' => Some(142),
        '‘' => Some(145),
        '’' => Some(146),
        '“' => Some(147),
        '”' => Some(148),
        '•' => Some(149),
        '–' => Some(150),
        '—' => Some(151),
        '˜' => Some(152),
        '™' => Some(153),
        'š' => Some(154),
        '›' => Some(155),
        'œ' => Some(156),
        'ž' => Some(158),
        'Ÿ' => Some(159),
        _ => None,
    }
}

impl<W: Write> Document<W> {
    pub(crate) fn standard_font(&mut self, font: StandardFont) -> Result<pdf_writer::Ref> {
        use std::collections::btree_map::Entry;
        if self.version().0 != 1 {
            return Err(invalid("standard fonts require PDF 1.x"));
        }
        match self.standard_fonts.entry(font) {
            Entry::Occupied(entry) => Ok(*entry.get()),
            Entry::Vacant(entry) => {
                let id = self.writer.reserve()?;
                self.writer.object(id, |c| {
                    let mut face = c.type1_font(id);
                    face.base_font(Name(font.name().as_bytes()));
                    if font.win_ansi() {
                        face.encoding_predefined(Name(b"WinAnsiEncoding"));
                    }
                })?;
                entry.insert(id);
                Ok(id)
            }
        }
    }
}

impl<W: Write> Page<'_, W> {
    /// Draw a Unicode line using WinAnsi or the native Symbol or ZapfDingbats
    /// encoding. Characters outside [StandardFont::encode] cause an error
    /// before any part of the run is emitted.
    pub fn draw_standard_text(
        &mut self,
        font: StandardFont,
        size: f32,
        origin: [f32; 2],
        text: &str,
    ) -> Result<()> {
        if font.win_ansi() && text.bytes().all(|c| matches!(c, b' '..=b'~')) {
            return self.draw_standard_codes(font, size, origin, text.as_bytes());
        }
        let mut count = 0;
        for c in text.chars() {
            if font.encode(c).is_none() {
                return Err(invalid("text outside standard font encoding"));
            }
            count += 1;
        }
        self.standard_run(font, size, origin, count, text.as_bytes(), |page| {
            let mut codes = text.chars().filter_map(|c| font.encode(c));
            let mut block = [0u8; SEGMENT_GLYPHS];
            loop {
                let mut len = 0;
                // Fill the current segment before starting another Tj.
                let used = page.drawing.segment_glyphs.unwrap_or(0);
                let capacity = if used == SEGMENT_GLYPHS {
                    SEGMENT_GLYPHS
                } else {
                    SEGMENT_GLYPHS - used
                };
                for b in codes.by_ref().take(capacity) {
                    block[len] = b;
                    len += 1;
                }
                if len == 0 {
                    return Ok(());
                }
                page.standard_chunk(&block[..len])?;
            }
        })
    }

    /// Show raw one-byte codes in the font's encoding. Use WinAnsi for
    /// Latin faces and native codes for Symbol or ZapfDingbats.
    pub fn draw_standard_codes(
        &mut self,
        font: StandardFont,
        size: f32,
        origin: [f32; 2],
        codes: &[u8],
    ) -> Result<()> {
        self.standard_run(font, size, origin, codes.len(), codes, |page| {
            page.standard_chunk(codes)
        })
    }

    fn standard_run(
        &mut self,
        font: StandardFont,
        size: f32,
        [x, y]: [f32; 2],
        count: usize,
        source: &[u8],
        show: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if !size.is_finite() || size <= 0. || !x.is_finite() || !y.is_finite() {
            return Err(invalid("invalid standard font placement"));
        }
        if count == 0 {
            return Ok(());
        }
        if self.drawing.standard_fonts & font.bit() == 0 {
            self.doc.standard_font(font)?;
        }
        let key = Name(font.name().as_bytes());
        self.drawing.standard_fonts |= font.bit();
        if let Some(fit) = &mut self.drawing.fit {
            // Viewer-supplied fonts have no embedded outlines. Reserve a
            // conservative em envelope for the run, including overhang.
            // All supported encodings map only ASCII space to code 32.
            // Spacing after the final code does not move any ink.
            let spaces = source[..source.len() - 1]
                .iter()
                .filter(|&&b| b == b' ')
                .count();
            let right = size * (1. + 1.5 * count as f32);
            fit.standard_text(
                pdf_writer::Rect::new(x - size, y - size, x + right, y + 1.5 * size),
                -size,
                right,
                count - 1 - spaces,
                spaces,
            )?;
        }
        self.content()
            .begin_text()
            .set_font(key, size)
            .set_text_matrix([1., 0., 0., 1., x, y]);
        show(self)?;
        self.content().end_text();
        Ok(())
    }

    fn standard_chunk(&mut self, mut codes: &[u8]) -> Result<()> {
        while !codes.is_empty() {
            if self.drawing.segment_glyphs == Some(SEGMENT_GLYPHS) {
                self.flush_content()?;
            }
            let n = codes
                .len()
                .min(SEGMENT_GLYPHS - self.drawing.segment_glyphs.unwrap_or(0));
            self.content().show(Str(&codes[..n]));
            if let Some(count) = &mut self.drawing.segment_glyphs {
                *count += n;
            }
            codes = &codes[n..];
        }
        Ok(())
    }
}
