//! Reuse one outline subset when a batch uses identical glyph ordering.
use super::{Document, FontData, FontId, GlyphRemapper, Page};
use std::{
    io::{Result, Write},
    sync::{Arc, Mutex, MutexGuard},
};

/// Opt-in, single-entry cache for one shared font source.
///
/// Create a separate cache per batch or tenant. A subset can reveal the
/// glyphs used in a document. The cache holds the original font by reference
/// and never stores text, Unicode mappings or PDF object references.
/// Clones share the same entry. Concurrent misses can compute independently.
#[derive(Clone)]
pub struct FontSubsetCache(Arc<Source>);

struct Source {
    data: FontData,
    limit: usize,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    last: Option<Entry>,
    hits: u64,
}

struct Entry {
    source: (usize, usize),
    index: u32,
    axes: Box<[([u8; 4], f32)]>,
    glyphs: Box<[u16]>,
    subset: Arc<Vec<u8>>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.subset.capacity() + size_of_val(&*self.axes) + size_of_val(&*self.glyphs)
    }
}

impl FontSubsetCache {
    /// Limit retained subset data and its lookup key to `max_bytes`.
    /// The source font, fixed metadata and in-flight work are separate.
    /// An oversized result is still embedded and leaves the cache unchanged.
    pub fn new(data: FontData, max_bytes: usize) -> Self {
        Self(Arc::new(Source {
            data,
            limit: max_bytes,
            state: Mutex::default(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Retained subset buffer capacity plus the glyph and variation keys.
    pub fn bytes(&self) -> usize {
        self.state().last.as_ref().map_or(0, Entry::bytes)
    }

    /// Number of subset computations avoided across all clones.
    pub fn hits(&self) -> u64 {
        self.state().hits
    }

    pub(super) fn subset(
        &self,
        bytes: &[u8],
        index: u32,
        axes: &[([u8; 4], f32)],
        map: &GlyphRemapper,
        build: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Arc<Vec<u8>>> {
        // The source Arc stays alive. Also distinguish slices if an AsRef
        // implementation exposes different regions of that source.
        let source = (bytes.as_ptr() as usize, bytes.len());
        {
            let mut state = self.state();
            if let Some(entry) = &state.last
                && entry.source == source
                && entry.index == index
                && entry.axes.as_ref() == axes
                && entry.glyphs.iter().copied().eq(map.remapped_gids())
            {
                let subset = entry.subset.clone();
                state.hits = state.hits.saturating_add(1);
                return Ok(subset);
            }
        }
        let subset = Arc::new(build()?);
        let cost = subset
            .capacity()
            .checked_add(size_of_val(axes))
            .and_then(|n| n.checked_add(usize::from(map.num_gids()) * size_of::<u16>()));
        if cost.is_some_and(|n| n <= self.0.limit) {
            let next = Entry {
                source,
                index,
                axes: axes.into(),
                glyphs: map.remapped_gids().collect(),
                subset: subset.clone(),
            };
            self.state().last = Some(next);
        }
        Ok(subset)
    }
}

impl<W: Write> Document<W> {
    /// Register the cache's font with the same validation and document-local
    /// glyph allocation as [Self::register_font]. If already registered,
    /// the most recent cache selected for this instance is used at embedding.
    pub fn register_cached_font(
        &mut self,
        cache: &FontSubsetCache,
        index: u32,
        axes: &[([u8; 4], f32)],
    ) -> Result<FontId> {
        let id = self.register_font(cache.0.data.clone(), index, axes)?;
        self.fonts[id.slot].subset_cache = Some(cache.clone());
        Ok(id)
    }
}

impl<W: Write> Page<'_, W> {
    /// Register a shared font during page drawing. See [Document::register_cached_font].
    pub fn register_cached_font(
        &mut self,
        cache: &FontSubsetCache,
        index: u32,
        axes: &[([u8; 4], f32)],
    ) -> Result<FontId> {
        self.doc.register_cached_font(cache, index, axes)
    }
}
