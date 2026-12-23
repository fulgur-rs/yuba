//! Reuse emitted objects without coupling handle validity to cache lifetime.
use std::hash::{Hash, RandomState};

pub(crate) struct Index<K, V> {
    entries: hashbrown::HashMap<K, V, RandomState>,
    limit: Option<usize>,
}

impl<K, V> Default for Index<K, V> {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            limit: None,
        }
    }
}

impl<K: Eq + Hash, V> Index<K, V> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn bytes(&self) -> usize {
        self.entries.allocation_size()
    }
    pub fn enabled(&self) -> bool {
        self.limit != Some(0)
    }
    pub fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }
    pub fn clear(&mut self) {
        self.entries = Default::default();
    }
    // Report eviction so a caller can invalidate its last-hit shortcut.
    pub fn set_limit(&mut self, limit: Option<usize>) -> bool {
        self.limit = limit;
        if let Some(n) = limit {
            if n < self.len() {
                self.clear();
                return true;
            }
            self.entries.shrink_to(n);
        }
        false
    }
    pub fn insert(&mut self, key: K, value: V) -> bool {
        if !self.enabled() {
            return false;
        }
        let full = self.limit == Some(self.len());
        if full {
            if let Some(old) = self.entries.get_mut(&key) {
                *old = value;
                return false;
            }
            self.entries.clear();
        }
        self.entries.insert(key, value);
        full
    }
}
