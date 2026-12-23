//! Recover individual ToUnicode entries under a shared ActualText span.
use super::{BTreeMap, Face, Font, FontData, GlyphId};
use crate::validation::SourceId;

#[derive(Default)]
pub(crate) struct Mapping {
    pub value: Box<str>,
    pub source: Option<SourceId>,
    // A shared CID can be shown by either Type 0 resource. Remember the
    // writing mode alongside the source of the current mapping.
    pub vertical: bool,
    inferred: bool,
}

impl Mapping {
    pub fn empty(source: Option<SourceId>, vertical: bool) -> Self {
        Self {
            source,
            vertical,
            ..Self::default()
        }
    }

    // Inferred values are only used under ActualText, so replacing them
    // cannot change the logical text of pages already emitted. Keep the
    // first explicit mapping stable and mark later alternatives instead.
    pub fn set_explicit(&mut self, text: &str, source: Option<SourceId>, vertical: bool) -> bool {
        if self.value.is_empty() || self.inferred {
            self.value = text.into();
            self.source = source;
            self.vertical = vertical;
            self.inferred = false;
            false
        } else {
            self.value.as_ref() != text
        }
    }
}

// Borrow only the current source slice. Build the index at most once per
// cluster and only if a shown glyph still needs a mapping. Its size is
// bounded by distinct font glyphs, even for repeated combining marks.
#[derive(Default)]
pub(super) struct Cluster<'a> {
    source: Option<&'a str>,
    codes: BTreeMap<u16, Option<&'a str>>,
}

impl<'a> Cluster<'a> {
    pub fn start(&mut self, source: &'a str) {
        self.source = Some(source);
    }

    pub fn record(
        &mut self,
        font: &mut Font,
        cid: u16,
        gid: u16,
        source: Option<SourceId>,
        vertical: bool,
    ) {
        let mapping = font
            .text
            .entry(cid)
            .or_insert_with(|| Mapping::empty(source, vertical));
        if mapping.value.is_empty()
            && let Some(value) = self.lookup(&font.data, font.index, gid)
        {
            mapping.value = value.into();
            mapping.inferred = true;
            mapping.source = source;
            mapping.vertical = vertical;
        }
    }

    fn lookup(&mut self, data: &FontData, index: u32, gid: u16) -> Option<&'a str> {
        if gid == 0 {
            return None;
        }
        if let Some(source) = self.source.take() {
            self.codes.clear();
            let face = Face::parse(data.as_ref().as_ref(), index).ok()?;
            let mut chars = source.char_indices().peekable();
            while let Some((start, ch)) = chars.next() {
                let glyph = if let Some((_, selector)) = chars.next_if(
                    |&(_, c)| matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'),
                ) {
                    face.glyph_variation_index(ch, selector)
                } else {
                    face.glyph_index(ch)
                };
                let Some(GlyphId(id)) = glyph else { continue };
                let end = chars.peek().map_or(source.len(), |&(at, _)| at);
                let candidate = Some(&source[start..end]);
                let code = self.codes.entry(id).or_insert(candidate);
                if *code != candidate {
                    // More than one source character maps to this ID.
                    *code = None;
                }
            }
        }
        self.codes.get(&gid).copied().flatten()
    }
}
