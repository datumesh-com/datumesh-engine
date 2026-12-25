//! Bounded caches of immutable, content-addressed things: parsed descriptors and receipts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use datumesh_core::Receipt;

/// A map from a hash to a value that never changes for that hash; when it holds `capacity`
/// entries, or values of `max_bytes` by its estimate, it starts afresh.
pub(crate) struct Cache<V> {
    map: Mutex<(HashMap<String, V>, usize)>,
    capacity: usize,
    max_bytes: usize,
    weight: fn(&V) -> usize,
}

impl<V: Clone> Cache<V> {
    pub(crate) fn new(capacity: usize) -> Cache<V> {
        Cache::weighed(capacity, usize::MAX, |_| 0)
    }

    pub(crate) fn weighed(capacity: usize, max_bytes: usize, weight: fn(&V) -> usize) -> Cache<V> {
        Cache { map: Mutex::new((HashMap::new(), 0)), capacity, max_bytes, weight }
    }

    pub(crate) fn get(&self, key: &str) -> Option<V> {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).0.get(key).cloned()
    }

    pub(crate) fn insert(&self, key: String, value: V) {
        let w = (self.weight)(&value);
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let (m, bytes) = &mut *guard;
        if w > self.max_bytes {
            return;
        }
        if m.len() >= self.capacity || bytes.saturating_add(w) > self.max_bytes {
            m.clear();
            *bytes = 0;
        }
        if m.insert(key, value).is_none() {
            *bytes += w;
        }
    }
}

/// A receipt as stored: its canonical bytes, parsed.
pub(crate) struct Parsed {
    pub(crate) bytes: Arc<Vec<u8>>,
    pub(crate) receipt: Receipt,
}

impl Parsed {
    /// An estimate of the bytes it takes: the bytes, the payload of the parsed form and its texts, and the maps of its
    /// arguments.
    pub(crate) fn weight(p: &Arc<Parsed>) -> usize {
        2_500 + p.bytes.len() * 3 + p.receipt.inputs().len() * 40
    }
}
