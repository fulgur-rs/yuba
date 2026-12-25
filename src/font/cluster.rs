//! Recover individual ToUnicode entries under a shared ActualText span.
use super::{BTreeMap, Face, Font, FontData, GlyphId};
use crate::validation::SourceId;
use std::cell::OnceCell;

// Subset codes are assigned consecutively. Codes drawn without text may
// leave gaps, so allocate slots only within blocks that need mappings.
#[derive(Default)]
pub(crate) struct Mappings {
    first: usize,
    blocks: Vec<Vec<Option<Mapping>>>,
}

impl Mappings {
    const BLOCK: usize = 64;

    #[inline]
    pub(super) fn entry(&mut self, cid: u16) -> &mut Option<Mapping> {
        let index = usize::from(cid) / Self::BLOCK;
        let i = match index.checked_sub(self.first) {
            Some(i) if i < self.blocks.len() => i,
            _ => self.add_block(index),
        };
        let j = usize::from(cid) % Self::BLOCK;
        let block = &mut self.blocks[i];
        if j >= block.len() {
            block.resize_with(j + 1, || None);
        }
        &mut block[j]
    }

    #[cold]
    fn add_block(&mut self, index: usize) -> usize {
        if self.blocks.is_empty() {
            self.first = index;
        } else if index < self.first {
            // A previously unmapped code got text on a later page. Move
            // the directory once, leaving room for all earlier codes.
            self.blocks
                .resize_with(self.first + self.blocks.len(), Vec::new);
            self.blocks.rotate_right(self.first);
            self.first = 0;
            return index;
        }
        let i = index - self.first;
        self.blocks.resize_with(i + 1, Vec::new);
        i
    }

    pub(super) fn get(&self, cid: u16) -> Option<&Mapping> {
        let cid = usize::from(cid);
        self.blocks
            .get((cid / Self::BLOCK).checked_sub(self.first)?)?
            .get(cid % Self::BLOCK)?
            .as_ref()
    }

    fn indexed<T>(
        first: usize,
        blocks: impl Iterator<Item = impl IntoIterator<Item = T>>,
    ) -> impl Iterator<Item = (u16, T)> {
        blocks.enumerate().flat_map(move |(i, block)| {
            let base = (first + i) * Self::BLOCK;
            block
                .into_iter()
                .enumerate()
                .map(move |(j, slot)| ((base + j) as u16, slot))
        })
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (u16, &Mapping)> {
        Self::indexed(self.first, self.blocks.iter())
            .filter_map(|(cid, slot)| Some((cid, slot.as_ref()?)))
    }

    // Release each block as the output CMap grows.
    pub(super) fn into_entries(self) -> impl Iterator<Item = (u16, Mapping)> {
        Self::indexed(self.first, self.blocks.into_iter())
            .filter_map(|(cid, slot)| Some((cid, slot?)))
    }
}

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
    #[inline]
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
pub(super) struct Cluster<'a, 'font> {
    data: &'font OnceCell<FontData>,
    face: OnceCell<Option<Box<Face<'font>>>>,
    measured: Option<&'font Face<'font>>,
    source: Option<&'a str>,
    codes: BTreeMap<u16, Option<&'a str>>,
}

impl<'a, 'font> Cluster<'a, 'font> {
    pub fn new(data: &'font OnceCell<FontData>, measured: Option<&'font Face<'font>>) -> Self {
        Self {
            data,
            face: OnceCell::new(),
            measured,
            source: None,
            codes: BTreeMap::new(),
        }
    }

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
            .get_or_insert_with(|| Mapping::empty(source, vertical));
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
            // A substituted glyph may never resolve. Parse at most once per
            // run, keeping the shared bytes alive across page stream flushes.
            let face = self.measured.or_else(|| {
                self.face
                    .get_or_init(|| {
                        let bytes = self.data.get_or_init(|| data.clone());
                        Face::parse(bytes.as_ref().as_ref(), index)
                            .ok()
                            .map(Box::new)
                    })
                    .as_deref()
            })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_cids_keep_unseen_gaps_out_of_the_unicode_map() {
        let mut map = Mappings::default();
        map.entry(65534)
            .get_or_insert_default()
            .set_explicit("語", None, false);
        assert_eq!(map.blocks.len(), 1);
        assert!(map.get(1).is_none());
        assert_eq!(map.iter().next().unwrap().0, 65534);
        for cid in [128, 1, 0, 127, 63, 64] {
            let entry = map.entry(cid).get_or_insert_default();
            assert!(!entry.set_explicit("語", None, false));
        }
        assert!(map.get(65).is_none());
        assert_eq!(map.get(65534).unwrap().value.as_ref(), "語");
        let expected = [0, 1, 63, 64, 127, 128, 65534];
        assert!(map.iter().map(|(cid, _)| cid).eq(expected));
        assert!(map.blocks.iter().map(Vec::capacity).sum::<usize>() < 1024);
        assert!(map.into_entries().map(|(cid, _)| cid).eq(expected));
    }
}
