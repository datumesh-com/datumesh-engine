//! Bounded caches of immutable, content-addressed things: parsed descriptors and receipts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use datumesh_core::Receipt;

/// A map from a hash to a value that never changes for that hash. It holds at most `capacity` entries, and values of at
/// most `max_bytes` by its estimate, in two halves: when the younger is full, the older one goes and the younger takes its
/// place; a value found in the older one moves to the younger. So what is in use stays.
pub(crate) struct Cache<V> {
    halves: Mutex<Halves<V>>,
    /// The entries and bytes of a half.
    capacity: usize,
    max_bytes: usize,
    weight: fn(&V) -> usize,
}

struct Halves<V> {
    young: HashMap<String, V>,
    /// The bytes of the younger half.
    bytes: usize,
    old: HashMap<String, V>,
}

impl<V: Clone> Cache<V> {
    pub(crate) fn new(capacity: usize) -> Cache<V> {
        Cache::weighed(capacity, usize::MAX, |_| 0)
    }

    pub(crate) fn weighed(capacity: usize, max_bytes: usize, weight: fn(&V) -> usize) -> Cache<V> {
        let halves = Mutex::new(Halves { young: HashMap::new(), bytes: 0, old: HashMap::new() });
        Cache { halves, capacity: capacity.div_ceil(2), max_bytes: max_bytes / 2, weight }
    }

    pub(crate) fn get(&self, key: &str) -> Option<V> {
        let mut h = self.halves.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(v) = h.young.get(key) {
            return Some(v.clone());
        }
        let (key, v) = h.old.remove_entry(key)?;
        self.put(&mut h, key, v.clone());
        Some(v)
    }

    pub(crate) fn insert(&self, key: String, value: V) {
        self.put(&mut self.halves.lock().unwrap_or_else(|p| p.into_inner()), key, value);
    }

    fn put(&self, h: &mut Halves<V>, key: String, value: V) {
        let w = (self.weight)(&value);
        if w > self.max_bytes {
            return;
        }
        if h.young.len() >= self.capacity || h.bytes.saturating_add(w) > self.max_bytes {
            h.old = std::mem::take(&mut h.young);
            h.bytes = 0;
        }
        if h.young.insert(key, value).is_none() {
            h.bytes += w;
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
