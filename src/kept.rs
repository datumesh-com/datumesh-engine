//! Kept lists: the slices over stored functions that requests read, kept between requests so that many computed cells
//! over one list read its members from the store once.
//!
//! A kept list is one shared [`SliceRead`]: the memo's answers that read it hold the same copy. It holds facts of the
//! store only (members, times, the members' licences), never a decision: names, licences accepted, declarations and a
//! scenario's overrides are judged by each request. Nothing here is told of writes. A list is used only after the
//! store has said, in this request, that no version of the slice was stored since it was read (`Req::kept_slice`), and
//! only as of its own asof or later; one a later version may change with the asof alone is never kept.
//!
//! The lock is held for map operations only: never while the store is asked, nor while a list is freed.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::eval::SliceRead;

pub(crate) struct KeptLists {
    /// The most members held in all; 0 keeps nothing.
    capacity: usize,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// By slice id.
    lists: HashMap<String, Kept>,
    /// The slice ids by when they were last used, the oldest first.
    order: BTreeMap<u64, String>,
    members: usize,
    tick: u64,
    /// How many times the lists were cleared: a list read before a clear is not kept after it.
    cleared: u64,
}

struct Kept {
    read: Arc<SliceRead>,
    /// A sequence number of the function (`fn_seq`) at which the list was the slice's.
    at: i64,
    used: u64,
}

/// What a list counts against the capacity: its members, an empty one as one.
fn cost(s: &SliceRead) -> usize {
    s.members.len().max(1)
}

impl State {
    fn remove(&mut self, id: &str) -> Option<Arc<SliceRead>> {
        let k = self.lists.remove(id)?;
        self.order.remove(&k.used);
        self.members -= cost(&k.read);
        Some(k.read)
    }
}

impl KeptLists {
    pub(crate) fn new(capacity: usize) -> KeptLists {
        KeptLists { capacity, state: Mutex::new(State::default()) }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.capacity > 0
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The list kept of slice `id`, with the function's sequence number it was last known to stand at; and the count
    /// of clears, for [`put`](KeptLists::put).
    pub(crate) fn get(&self, id: &str) -> (u64, Option<(Arc<SliceRead>, i64)>) {
        let mut guard = self.lock();
        let s = &mut *guard;
        let cleared = s.cleared;
        let Some(k) = s.lists.get_mut(id) else { return (cleared, None) };
        s.tick += 1;
        if let Some(key) = s.order.remove(&k.used) {
            s.order.insert(s.tick, key);
        }
        k.used = s.tick;
        (cleared, Some((k.read.clone(), k.at)))
    }

    /// The list `read` of slice `id` was found to stand at the function's sequence number `at`.
    pub(crate) fn confirm(&self, id: &str, read: &Arc<SliceRead>, at: i64) {
        if let Some(k) = self.lock().lists.get_mut(id).filter(|k| Arc::ptr_eq(&k.read, read)) {
            k.at = k.at.max(at);
        }
    }

    /// The list `read` of slice `id` no longer stands.
    pub(crate) fn forget(&self, id: &str, read: &Arc<SliceRead>) {
        let mut s = self.lock();
        if s.lists.get(id).is_some_and(|k| Arc::ptr_eq(&k.read, read)) {
            let gone = s.remove(id);
            drop(s);
            drop(gone);
        }
    }

    /// Keeps `read`, unless the lists were cleared since `cleared` or it is longer than the capacity; the lists used
    /// least recently go first. Its `seen_seq` was read before its members, so it stands for the function at that
    /// number too. Returns the copy to use: the one held already when that is the same reading (two requests at once).
    pub(crate) fn put(&self, cleared: u64, read: Arc<SliceRead>) -> Arc<SliceRead> {
        let mut guard = self.lock();
        let s = &mut *guard;
        if s.cleared != cleared {
            return read;
        }
        let id = read.slice.id().to_string();
        if let Some(k) = s.lists.get(&id) {
            if k.read.seen_seq > read.seen_seq {
                return read;
            }
            if k.read.seen_seq == read.seen_seq && k.read.entry == read.entry && k.read.asof <= read.asof {
                return k.read.clone();
            }
        }
        // Freed after the lock is released.
        let mut gone = vec![s.remove(&id)];
        let n = cost(&read);
        if n <= self.capacity {
            while s.members + n > self.capacity {
                let Some(oldest) = s.order.values().next().cloned() else { break };
                gone.push(s.remove(&oldest));
            }
            s.tick += 1;
            s.members += n;
            s.order.insert(s.tick, id.clone());
            s.lists.insert(id, Kept { read: read.clone(), at: read.seen_seq, used: s.tick });
        }
        drop(guard);
        drop(gone);
        read
    }

    /// Drops every list, and refuses those of the requests running.
    pub(crate) fn clear(&self) {
        let mut s = self.lock();
        let cleared = s.cleared + 1;
        let gone = std::mem::replace(&mut *s, State { cleared, ..State::default() });
        drop(s);
        drop(gone);
    }

    /// An estimate of the bytes the lists take, each shared with the answers that hold it.
    pub(crate) fn approx_bytes(&self) -> usize {
        self.lock().lists.values().map(|k| k.read.shared_bytes()).sum()
    }
}
