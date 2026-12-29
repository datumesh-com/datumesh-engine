//! The memo: answers known to hold over an interval of asofs, dropped when a stored version
//! they depend on is added (the dirty set).
//!
//! An answer for cell C holds for every asof in `[lo, hi)` given the store as it was read
//! and its function names resolving as recorded (checked on every use, see
//! [`Ans::names`]). Adding a stored version can change that, so
//! [`Memo::invalidate`] drops the answers of the cell and of every cell that read it,
//! transitively, through the memo's own index of who read what (the cell-level dependents
//! of the answers it holds: a dirty mark can only matter to an answer it holds).
//!
//! An evaluation that was running when an invalidation happened may have read the old
//! version: every evaluation registers the revision it started at ([`Memo::begin`]), every
//! invalidation bumps the revision and marks the cells it reached dirty at it, and
//! [`Memo::end`] refuses an answer whose cell or whose inputs were marked dirty after the
//! evaluation began (and marks it dirty in turn, for the answers that read it). Answers are
//! inserted inputs first, so the refusal propagates. Marks are kept only while an evaluation
//! that began before them is running.
//!
//! Slices over stored functions are not in that index (their members are many, and a new
//! member is in no answer yet): each answer that read one registers the slice object, and an
//! invalidation with the new version's receipt drops the readers of every registered slice
//! that contains it (`Slice::contains`); without the receipt, every such reader. Versions
//! added while evaluations run are kept with their revision, and [`Memo::end`] refuses an
//! answer one of whose slices contains one added after the evaluation began. A slice of the rows of one value is found by
//! every value the cell ever recorded ([`Added`]), and one read at keys by its cells and its keys ([`Watch`]). Members of
//! slices over computed functions are in the index like single inputs, but not those of a list kept between requests: the
//! list outlives its members' answers, and with them their way from the stored cells. An answer that read one depends on
//! the stored functions the list rests on, any version of which ends the list too.
//!
//! Correctness does not depend on the memo: a miss validates the store's computed version
//! (or computes one). The memo only saves that work, so losing it (a restart) is harmless.
//!
//! # The bound
//!
//! What is kept has a limit, in entries and in bytes by an estimate that counts each shared thing once
//! ([`crate::size`]); past it the cells and the kept lists used least recently go. Dropping an answer must not break
//! the way from a stored cell to the answers above it, which an invalidation walks: a dropped cell that others still
//! read keeps its place in the index (not its answers) until none does, and one that leaves the index while an
//! evaluation runs is marked dirty, so that an answer made from it meanwhile is not kept. A slice over a computed
//! function is one place in the index, between its members and its readers, however many read it.
//!
//! # Kept lists
//!
//! The lists that requests read are kept too, so that many computed cells over one list read its members once. A kept list is one shared [`SliceRead`]: the answers that read it hold the same copy.
//! One over a stored function holds facts of the store only (members, times, the members' licences), never a decision: names, licences accepted,
//! declarations and a scenario's overrides are judged by each request. A scenario as of now keeps what it reads of a stored function as
//! any question does, as it is recorded; its changes are laid over a copy of its own (`Req::in_scope`). It is not told of writes: a list is used only
//! after the store has said, in this request, that no version of the slice was stored since it was read
//! (`Req::kept_slice`), and only as of its own asof or later; one a later version may change with the asof alone is
//! never kept. One over a computed function holds its members' answers, and is used while nothing they rest on moved
//! (`Req::list_stands`, one statement); it is dropped when the accepted licences change.
//!
//! A list is kept, found and dropped by its key, [`SliceRead::key`]: the slice id, and for a slice of a computed function
//! at cells the runtime gave, a hash of those cells too. The slice id does not say which cells were given.
//!
//! The lock is held for map operations only: never while the store is asked, nor while what was dropped is freed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use datumesh_core::{Receipt, Scalar, Slice};
use datumesh_store::KeySet;

use crate::engine::MemoStats;
use crate::eval::{Ans, FaultAns, SliceRead, Use};
use crate::size::{Ledger, Obj};

/// What a request learned and the memo may keep: a value, or a fault (SPEC 15.12, memoised as
/// a value is). Learned inputs come before the answers reading them.
#[derive(Clone, Debug)]
pub(crate) enum Entry {
    Value(Arc<Ans>),
    Fault(Arc<FaultAns>),
}

impl Entry {
    fn id(&self) -> &str {
        match self {
            Entry::Value(a) => &a.id,
            Entry::Fault(f) => &f.id,
        }
    }

    fn memo(&self) -> bool {
        match self {
            Entry::Value(a) => a.memo,
            Entry::Fault(f) => f.memo,
        }
    }

    fn deps(&self) -> Vec<&String> {
        match self {
            Entry::Value(a) => a.deps().collect(),
            Entry::Fault(f) => f.deps().collect(),
        }
    }

    fn inputs(&self) -> &[Use] {
        match self {
            Entry::Value(a) => &a.inputs,
            Entry::Fault(f) => &f.inputs,
        }
    }

    /// The stored functions the kept lists over computed functions it read rest on.
    pub(crate) fn fns(&self) -> impl Iterator<Item = &String> {
        self.inputs().iter().flat_map(|u| match u {
            Use::Slice(l) => l.fns().into_iter().flatten(),
            Use::Cell { .. } => None.into_iter().flatten(),
        })
    }

    fn obj(&self) -> Obj {
        match self {
            Entry::Value(a) => Obj::Ans(a.clone()),
            Entry::Fault(f) => Obj::Fault(f.clone()),
        }
    }

    fn patterns(&self) -> Vec<&Arc<Watch>> {
        match self {
            Entry::Value(a) => a.patterns().collect(),
            Entry::Fault(f) => f.patterns().collect(),
        }
    }
}

/// The most kept: see [`EngineBuilder::memo_capacity`](crate::EngineBuilder::memo_capacity), `kept_lists` and
/// `cache_bytes`.
pub(crate) struct Limits {
    /// Answers; 0 turns the memo off.
    pub(crate) entries: usize,
    /// Members of kept lists; 0 keeps none.
    pub(crate) members: usize,
    /// Bytes of both, by the estimate.
    pub(crate) bytes: usize,
}

pub(crate) struct Memo {
    limits: Limits,
    state: Mutex<State>,
}

/// A cell id, or the entry of a slice over a computed function: one text, shared by the index.
type Id = Arc<str>;

/// By what a new stored version finds the answers that read a slice over a stored function.
#[derive(Debug)]
pub(crate) struct Watch {
    /// [`SliceRead::key`]: the slice id does not say at which keys it was read.
    pub(crate) key: String,
    pub(crate) slice: Arc<Slice>,
    /// The keys it was read at; none for the whole slice.
    pub(crate) keys: Option<Arc<KeySet>>,
}

impl Watch {
    /// Whether the slice may have changed with the version: its cell is one of the slice, new or known, at one of the keys,
    /// and for a value slice one that ever had the value. What the cell had before is in no receipt of the new version.
    fn catches(&self, v: &Added) -> bool {
        let (cells, value) = match self.slice.value_part() {
            Some((cells, value)) => (cells, Some(value)),
            None => (&*self.slice, None),
        };
        cells.contains(&v.receipt)
            && value.is_none_or(|d| v.receipt.value() == d || v.values.as_ref().is_none_or(|all| all.contains(d)))
            && self.keys.as_ref().is_none_or(|k| k.contains(&v.receipt.cell().args))
    }

    fn by_value(&self) -> bool {
        self.slice.value_part().is_some()
    }
}

/// A stored version that was added: a receipt of its cell, and every value the cell's versions recorded, none when that is
/// not known (then it may be any).
#[derive(Debug)]
pub(crate) struct Added {
    pub(crate) receipt: Receipt,
    pub(crate) values: Option<Vec<Scalar>>,
}

/// A slice and the cells whose answers read it.
type Readers = (Arc<Watch>, HashSet<Id>);

/// A cell's place: its answers and what reads what. It stays while there is an answer or a reader.
#[derive(Default)]
struct Node {
    live: Vec<Arc<Ans>>,
    /// Faults (SPEC 15.12) held: counted with the answers.
    faults: Vec<Arc<FaultAns>>,
    /// Answers dropped by an invalidation, kept as candidates to recheck (from memory) before the store's version
    /// is looked at.
    stale: Vec<Arc<Ans>>,
    /// When it was last used (its key in `State::order`); 0 with no answer.
    used: u64,
    /// The cells whose answers read it.
    readers: HashSet<Id>,
    /// What its answers read: the other end of `readers`, and of `State::patterns`.
    reads: Vec<Id>,
    patterns: Vec<Arc<Watch>>,
    /// The stored functions its answers follow (`State::functions`).
    fns: Vec<Id>,
}

impl Node {
    fn answers(&self) -> bool {
        !(self.live.is_empty() && self.faults.is_empty())
    }
}

/// A list kept, by its key ([`SliceRead::key`]).
struct Kept {
    read: Arc<SliceRead>,
    /// A sequence number of the function (`fn_seq`) at which the list was the slice's.
    at: i64,
    used: u64,
}

#[derive(Default)]
struct State {
    rev: u64,
    nodes: HashMap<Id, Node>,
    /// The cells with answers (stale ones too) by when they were last used.
    order: BTreeMap<u64, Id>,
    tick: u64,
    count: usize,
    stale_count: usize,
    edges: usize,
    /// Cell id to the revision at which it was last marked dirty.
    dirty: HashMap<String, u64>,
    /// Revisions at which running evaluations began, with how many began at each.
    active: BTreeMap<u64, usize>,
    /// The slices over stored functions that held answers read, by function hash and key
    /// ([`Watch::key`]), with the cells whose answers read them: a new stored version of a cell the slice
    /// contains drops them.
    patterns: HashMap<String, HashMap<String, Readers>>,
    pattern_count: usize,
    /// How many of them are of the rows of one value.
    value_count: usize,
    pattern_edges: usize,
    /// Stored functions, by hash, with the cells whose answers read a kept list that rests on them: any new version of
    /// one drops them.
    functions: HashMap<Id, HashSet<Id>>,
    function_edges: usize,
    /// Stored versions added while evaluations ran, with the revision: what is known of them (none
    /// when the receipt could not be read), to refuse answers of slices they fall into.
    added: Vec<(u64, Option<Arc<Added>>)>,
    /// The revision of the last [`Memo::clear`]: an evaluation that began before it keeps
    /// nothing (it may have read what the clear was for). Since 0.8.1.
    cleared: u64,
    /// The kept lists, by key, and by when they were last used.
    lists: HashMap<String, Kept>,
    list_order: BTreeMap<u64, String>,
    members: usize,
    /// How many times the lists were cleared: a list read before a clear is not kept after it.
    lists_cleared: u64,
    /// The answers and lists held, each once.
    held: Ledger,
}

/// What a kept list counts against the members' limit: its members, an empty one as one.
fn cost(s: &SliceRead) -> usize {
    s.members.len().max(1)
}

/// The estimate of a node with its key (the id's text, the entries of the map and of the order), of an edge (both
/// ends) and of a pattern.
const NODE_BYTES: usize = 480;
const EDGE_BYTES: usize = 56;
const PATTERN_BYTES: usize = 700;

impl Memo {
    pub(crate) fn new(limits: Limits) -> Memo {
        Memo { limits, state: Mutex::new(State::default()) }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.limits.entries > 0
    }

    pub(crate) fn keeps_lists(&self) -> bool {
        self.limits.members > 0
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// An answer for `cell_id` holding at `asof` (its names still to be checked).
    pub(crate) fn get(&self, cell_id: &str, asof: &str) -> Option<Arc<Ans>> {
        if !self.enabled() {
            return None;
        }
        let mut s = self.lock();
        let found = holding(&s.nodes.get(cell_id)?.live, asof)?;
        s.touch(cell_id);
        Some(found)
    }

    /// A fault for `cell_id` holding at `asof` (its names still to be checked).
    pub(crate) fn get_fault(&self, cell_id: &str, asof: &str) -> Option<Arc<FaultAns>> {
        if !self.enabled() {
            return None;
        }
        let mut s = self.lock();
        let found = s
            .nodes
            .get(cell_id)?
            .faults
            .iter()
            .find(|f| f.lo.as_str() <= asof && f.hi.as_deref().is_none_or(|h| asof < h))
            .cloned()?;
        s.touch(cell_id);
        Some(found)
    }

    /// A dropped answer for `cell_id` that held at `asof` before it was dropped.
    pub(crate) fn stale(&self, cell_id: &str, asof: &str) -> Option<Arc<Ans>> {
        if !self.enabled() {
            return None;
        }
        holding(&self.lock().nodes.get(cell_id)?.stale, asof)
    }

    /// Drops the answers of `cell_id`; those of the cells that read it stay, each judged by its own request.
    pub(crate) fn drop_cell(&self, cell_id: &str) {
        let mut gone = Vec::new();
        let mut s = self.lock();
        s.rev += 1;
        let id = s.nodes.get_key_value(cell_id).map(|(k, _)| k.clone());
        if let Some(id) = id {
            s.drop_answers(id, &mut gone);
        }
        drop(s);
        drop(gone);
    }

    /// Registers an evaluation; returns the revision it began at.
    pub(crate) fn begin(&self) -> u64 {
        let mut s = self.lock();
        let rev = s.rev;
        *s.active.entry(rev).or_default() += 1;
        rev
    }

    /// Ends an evaluation begun at `start`, keeping `learned` (inputs before their readers)
    /// unless something they depend on was marked dirty since.
    pub(crate) fn end(&self, start: u64, learned: &[Entry]) {
        let mut gone = Vec::new();
        let mut s = self.lock();
        // Cleared since the evaluation began: what it read may be what the clear dropped.
        if self.enabled() && start >= s.cleared {
            for e in learned {
                if !e.memo() {
                    continue;
                }
                let deps = e.deps();
                let patterns = e.patterns();
                let mut mark = std::iter::once(e.id())
                    .chain(deps.iter().map(|d| d.as_str()))
                    .filter_map(|c| s.dirty.get(c))
                    .max()
                    .copied();
                // A version added since, of a cell one of its slices contains.
                for (rev, r) in s.added.iter().filter(|(rev, _)| *rev > start) {
                    let hit = match r {
                        Some(v) => {
                            let f = &v.receipt.cell().fn_hash;
                            patterns.iter().any(|p| p.catches(v)) || e.fns().any(|x| x == f)
                        }
                        None => !patterns.is_empty() || e.fns().next().is_some(),
                    };
                    if hit {
                        mark = Some(mark.map_or(*rev, |m| m.max(*rev)));
                    }
                }
                if let Some(m) = mark.filter(|m| *m > start) {
                    let d = s.dirty.entry(e.id().to_string()).or_default();
                    *d = (*d).max(m);
                    continue;
                }
                s.insert(e, &mut gone);
            }
            // Only once all are in: an answer finds the inputs it was made from.
            s.shrink(&self.limits, &mut gone);
        }
        s.finish(start);
        drop(s);
        drop(gone);
    }

    /// Ends an evaluation begun at `start` that keeps nothing.
    pub(crate) fn abort(&self, start: u64) {
        self.lock().finish(start);
    }

    /// Whether [`invalidate`](Memo::invalidate) needs the receipt of the version added: some
    /// answer read a slice over a stored function or a kept list, or an evaluation is running.
    pub(crate) fn wants_receipts(&self) -> bool {
        let s = self.lock();
        s.pattern_count > 0 || !s.functions.is_empty() || !s.active.is_empty()
    }

    /// Whether [`invalidate`](Memo::invalidate) needs the values of the cell too: some answer read the rows of a value.
    pub(crate) fn wants_values(&self) -> bool {
        self.lock().value_count > 0
    }

    /// A stored version of `cell_id` was added (what is known of it in `added`): drops its
    /// answers and those of every cell that read it, or read a slice it falls into (see [`Watch::catches`]),
    /// transitively. Without the receipt, every answer that read a slice over a stored
    /// function is dropped.
    pub(crate) fn invalidate(&self, cell_id: &str, added: Option<Arc<Added>>) {
        let mut gone = Vec::new();
        let mut s = self.lock();
        s.rev += 1;
        let rev = s.rev;
        let track = !s.active.is_empty();
        let mut queue: Vec<Id> = vec![Id::from(cell_id)];
        // The readers of slices the new version falls into.
        match &added {
            Some(v) => {
                let f = &v.receipt.cell().fn_hash;
                let mut by_value = 0;
                if let Some(by_id) = s.patterns.get_mut(f) {
                    by_id.retain(|_, (watch, readers)| {
                        if watch.catches(v) {
                            queue.extend(readers.drain());
                            by_value += usize::from(watch.by_value());
                            false
                        } else {
                            true
                        }
                    });
                    if by_id.is_empty() {
                        s.patterns.remove(f);
                    }
                }
                s.value_count -= by_value;
            }
            None => {
                s.value_count = 0;
                for (_, by_id) in s.patterns.drain() {
                    for (_, (_, readers)) in by_id {
                        queue.extend(readers);
                    }
                }
            }
        }
        s.pattern_edges -= queue.len() - 1;
        // The readers of kept lists over computed functions that rest on its function.
        let lists: Vec<HashSet<Id>> = match &added {
            Some(v) => s.functions.remove(v.receipt.cell().fn_hash.as_str()).into_iter().collect(),
            None => s.functions.drain().map(|(_, readers)| readers).collect(),
        };
        for readers in lists {
            s.function_edges -= readers.len();
            queue.extend(readers);
        }
        s.pattern_count = s.patterns.values().map(HashMap::len).sum();
        if track {
            s.added.push((rev, added));
        }
        let mut seen: HashSet<Id> = HashSet::new();
        while let Some(c) = queue.pop() {
            if !seen.insert(c.clone()) {
                continue;
            }
            if track {
                s.dirty.insert(c.to_string(), rev);
            }
            let Some(n) = s.nodes.get_mut(&c) else { continue };
            let live = std::mem::take(&mut n.live);
            // A fault is dropped, not kept to recheck: it has no receipt to validate.
            let faults = std::mem::take(&mut n.faults);
            let readers = std::mem::take(&mut n.readers);
            let (l, f) = (live.len(), faults.len());
            n.stale.extend(live);
            s.count -= l + f;
            s.stale_count += l;
            s.edges -= readers.len();
            s.let_go(faults.into_iter().map(Obj::Fault), &mut gone);
            queue.extend(readers);
            s.unindex(c);
        }
        drop(s);
        drop(gone);
    }

    /// Drops every answer, and refuses those of the evaluations running (since 0.8.1: they
    /// began before the clear, so they may rest on what it dropped). The lists stay.
    pub(crate) fn clear(&self) {
        let mut s = self.lock();
        s.rev += 1;
        s.cleared = s.rev;
        let mut held = Ledger::default();
        for k in s.lists.values() {
            held.hold(Obj::List(k.read.clone()));
        }
        let gone = (
            std::mem::take(&mut s.nodes),
            std::mem::take(&mut s.order),
            std::mem::take(&mut s.patterns),
            std::mem::take(&mut s.functions),
            std::mem::replace(&mut s.held, held),
        );
        s.pattern_count = 0;
        s.value_count = 0;
        s.pattern_edges = 0;
        s.function_edges = 0;
        s.count = 0;
        s.stale_count = 0;
        s.edges = 0;
        drop(s);
        drop(gone);
    }

    pub(crate) fn stats(&self) -> MemoStats {
        let s = self.lock();
        let bytes = s.bytes();
        MemoStats {
            slice_patterns: s.pattern_count,
            stale: s.stale_count,
            entries: s.count,
            cells: s.nodes.values().filter(|n| n.answers()).count(),
            dependent_edges: s.edges,
            dirty: s.dirty.len(),
            approx_bytes: bytes,
            bytes,
        }
    }

    /// The list kept under the key `id` ([`SliceRead::key`]), with the function's sequence number it was last known to stand at; and the count
    /// of clears, for [`put_list`](Memo::put_list).
    pub(crate) fn list(&self, id: &str) -> (u64, Option<(Arc<SliceRead>, i64)>) {
        let mut guard = self.lock();
        let s = &mut *guard;
        let cleared = s.lists_cleared;
        let Some(k) = s.lists.get_mut(id) else { return (cleared, None) };
        s.tick += 1;
        if let Some(key) = s.list_order.remove(&k.used) {
            s.list_order.insert(s.tick, key);
        }
        k.used = s.tick;
        (cleared, Some((k.read.clone(), k.at)))
    }

    /// The list `read` of slice `id` was found to stand at the function's sequence number `at`.
    pub(crate) fn confirm_list(&self, id: &str, read: &Arc<SliceRead>, at: i64) {
        let mut s = self.lock();
        if let Some(k) = s.lists.get_mut(id).filter(|k| Arc::ptr_eq(&k.read, read)) {
            k.at = k.at.max(at);
        }
    }

    /// The list `read` of slice `id` no longer stands.
    pub(crate) fn forget_list(&self, id: &str, read: &Arc<SliceRead>) {
        let mut gone = Vec::new();
        let mut s = self.lock();
        if s.lists.get(id).is_some_and(|k| Arc::ptr_eq(&k.read, read)) {
            s.drop_list(id, &mut gone);
        }
        drop(s);
        drop(gone);
    }

    /// Keeps `read`, unless the lists were cleared since `cleared` or it is over a limit by itself; what was used least
    /// recently goes first. Its order number was read before its members, so it stands for the function at that number
    /// too. Returns the copy to use: the one held already when that is the same reading (two requests at once).
    pub(crate) fn put_list(&self, cleared: u64, read: Arc<SliceRead>) -> Arc<SliceRead> {
        let mut gone = Vec::new();
        let mut guard = self.lock();
        let s = &mut *guard;
        if s.lists_cleared != cleared {
            return read;
        }
        let id = read.key.clone();
        if let Some(k) = s.lists.get(&id) {
            if k.read.seq() > read.seq() {
                return read;
            }
            if k.read.seq() == read.seq() && k.read.entry == read.entry && k.read.asof <= read.asof {
                return k.read.clone();
            }
        }
        s.drop_list(&id, &mut gone);
        let n = cost(&read);
        // Not kept, rather than everything else dropped for it.
        if n <= self.limits.members && read.own_bytes() <= self.limits.bytes {
            while s.members + n > self.limits.members {
                let Some(oldest) = s.list_order.values().next().cloned() else { break };
                s.drop_list(&oldest, &mut gone);
            }
            s.tick += 1;
            s.members += n;
            s.held.hold(Obj::List(read.clone()));
            s.list_order.insert(s.tick, id.clone());
            s.lists.insert(id, Kept { read: read.clone(), at: read.seq(), used: s.tick });
            s.shrink(&self.limits, &mut gone);
        }
        drop(guard);
        drop(gone);
        read
    }

    /// Drops the kept lists (`computed`: those over computed functions only), and refuses those of the requests running.
    pub(crate) fn clear_lists(&self, computed: bool) {
        let mut gone = Vec::new();
        let mut s = self.lock();
        s.lists_cleared += 1;
        let ids: Vec<String> =
            s.lists.iter().filter(|(_, k)| k.read.computed || !computed).map(|(id, _)| id.clone()).collect();
        for id in ids {
            s.drop_list(&id, &mut gone);
        }
        drop(s);
        drop(gone);
    }

    /// The copy to use of `read`, a slice over a computed function: the one the held answers share when it is the same
    /// reading (the same answers of the same members), else `read`.
    pub(crate) fn share(&self, read: Arc<SliceRead>) -> Arc<SliceRead> {
        let held = self.lock().held.computed(&read.entry);
        match held {
            Some(h)
                if h.key == read.key
                    && h.member_ans.len() == read.member_ans.len()
                    && h.member_ans.iter().zip(&read.member_ans).all(|(a, b)| Arc::ptr_eq(a, b)) =>
            {
                h
            }
            _ => read,
        }
    }
}

/// The answer of `list` holding at `asof`.
fn holding(list: &[Arc<Ans>], asof: &str) -> Option<Arc<Ans>> {
    list.iter().find(|a| a.lo.as_str() <= asof && a.hi.as_deref().is_none_or(|h| asof < h)).cloned()
}

impl State {
    /// The estimate of what is kept: the answers and lists, each once, and the index.
    fn bytes(&self) -> usize {
        self.held.bytes()
            + self.nodes.len() * NODE_BYTES
            + (self.edges + self.pattern_edges + self.function_edges) * EDGE_BYTES
            + self.pattern_count * PATTERN_BYTES
            + self.functions.len() * NODE_BYTES
    }

    /// The key of `id`, its node made if there is none.
    fn node(&mut self, id: &str) -> Id {
        if let Some((k, _)) = self.nodes.get_key_value(id) {
            return k.clone();
        }
        let k = Id::from(id);
        self.nodes.insert(k.clone(), Node::default());
        k
    }

    /// `to`'s answers read `from`.
    fn edge(&mut self, from: &str, to: &Id) {
        let from = self.node(from);
        if self.nodes.get_mut(&from).is_some_and(|n| n.readers.insert(to.clone())) {
            self.edges += 1;
            if let Some(n) = self.nodes.get_mut(to) {
                n.reads.push(from);
            }
        }
    }

    /// The cell was used now.
    fn touch(&mut self, id: &str) {
        let Some((key, _)) = self.nodes.get_key_value(id) else { return };
        let key = key.clone();
        self.tick += 1;
        let tick = self.tick;
        if let Some(n) = self.nodes.get_mut(id) {
            self.order.remove(&n.used);
            n.used = tick;
            self.order.insert(tick, key);
        }
    }

    /// The memo no longer holds `list`: each goes to `gone`, freed after the lock.
    fn let_go(&mut self, list: impl Iterator<Item = Obj>, gone: &mut Vec<Obj>) {
        for o in list {
            self.held.release(o.clone());
            gone.push(o);
        }
    }

    fn insert(&mut self, e: &Entry, gone: &mut Vec<Obj>) {
        let id = self.node(e.id());
        let Some(n) = self.nodes.get_mut(&id) else { return };
        let held = match e {
            Entry::Value(a) => n.live.iter().any(|x| x.hash == a.hash && x.lo == a.lo && x.hi == a.hi),
            Entry::Fault(f) => {
                n.faults.iter().any(|x| x.fault == f.fault && x.stop == f.stop && x.lo == f.lo && x.hi == f.hi)
            }
        };
        if held {
            self.touch(&id);
            return;
        }
        let stale = match e {
            Entry::Value(_) => std::mem::take(&mut n.stale),
            Entry::Fault(_) => Vec::new(),
        };
        match e {
            Entry::Value(a) => n.live.push(a.clone()),
            Entry::Fault(f) => n.faults.push(f.clone()),
        }
        self.count += 1;
        self.stale_count -= stale.len();
        self.held.hold(e.obj());
        self.let_go(stale.into_iter().map(Obj::Ans), gone);
        self.touch(&id);
        for u in e.inputs() {
            match u {
                Use::Cell { id: d, .. } => self.edge(d, &id),
                // A kept list: by the functions it rests on.
                Use::Slice(l) if l.fns().is_some() => {
                    for f in l.fns().into_iter().flatten() {
                        let f = match self.functions.get_key_value(f.as_str()) {
                            Some((k, _)) => k.clone(),
                            None => Id::from(f.as_str()),
                        };
                        if self.functions.entry(f.clone()).or_default().insert(id.clone()) {
                            self.function_edges += 1;
                            if let Some(n) = self.nodes.get_mut(&id) {
                                n.fns.push(f);
                            }
                        }
                    }
                }
                // One place for the list, read by its readers: its members' edges are made once.
                Use::Slice(l) if l.computed => {
                    let list = self.node(&l.entry);
                    if self.nodes.get(&list).is_some_and(|n| n.reads.is_empty()) {
                        for m in &l.members {
                            self.edge(&m.id, &list);
                        }
                    }
                    self.edge(&l.entry, &id);
                }
                Use::Slice(l) => {
                    let p = &l.watch;
                    let by_id = self.patterns.entry(p.slice.fn_hash().to_string()).or_default();
                    let mut made = false;
                    let (_, readers) = by_id.entry(p.key.clone()).or_insert_with(|| {
                        made = true;
                        (p.clone(), HashSet::new())
                    });
                    self.pattern_count += usize::from(made);
                    self.value_count += usize::from(made && p.by_value());
                    if readers.insert(id.clone()) {
                        self.pattern_edges += 1;
                        if let Some(n) = self.nodes.get_mut(&id) {
                            n.patterns.push(p.clone());
                        }
                    }
                }
            }
        }
        if let Entry::Fault(f) = e {
            for d in &f.faulted {
                self.edge(d, &id);
            }
        }
    }

    /// Takes the cell `start` out of what it reads, and with it every cell with no answer that only it read; a node left
    /// with nothing goes. While evaluations run, each that read something is marked dirty: an answer made from it can
    /// no longer be reached through it.
    fn unindex(&mut self, start: Id) {
        let track = !self.active.is_empty();
        let mut work = vec![start];
        while let Some(id) = work.pop() {
            let Some(n) = self.nodes.get_mut(&id) else { continue };
            let reads = std::mem::take(&mut n.reads);
            let patterns = std::mem::take(&mut n.patterns);
            let fns = std::mem::take(&mut n.fns);
            if n.live.is_empty() && n.faults.is_empty() && n.stale.is_empty() {
                self.order.remove(&n.used);
                n.used = 0;
                if n.readers.is_empty() {
                    self.nodes.remove(&id);
                }
            }
            if track && !(reads.is_empty() && patterns.is_empty() && fns.is_empty()) {
                self.dirty.insert(id.to_string(), self.rev);
            }
            for d in reads {
                let Some(n) = self.nodes.get_mut(&d) else { continue };
                if n.readers.remove(&id) {
                    self.edges -= 1;
                }
                if n.readers.is_empty() && !n.answers() {
                    work.push(d);
                }
            }
            for f in fns {
                let Some(readers) = self.functions.get_mut(&f) else { continue };
                if readers.remove(&id) {
                    self.function_edges -= 1;
                }
                if readers.is_empty() {
                    self.functions.remove(&f);
                }
            }
            for p in patterns {
                let Some(by_id) = self.patterns.get_mut(p.slice.fn_hash()) else { continue };
                let Some((_, readers)) = by_id.get_mut(&p.key) else { continue };
                if readers.remove(&id) {
                    self.pattern_edges -= 1;
                }
                if readers.is_empty() {
                    by_id.remove(&p.key);
                    self.pattern_count -= 1;
                    self.value_count -= usize::from(p.by_value());
                    if by_id.is_empty() {
                        self.patterns.remove(p.slice.fn_hash());
                    }
                }
            }
        }
    }

    /// Drops the answers of the cell `id`; its place in the index stays while other cells read it.
    fn drop_answers(&mut self, id: Id, gone: &mut Vec<Obj>) {
        let Some(n) = self.nodes.get_mut(&id) else { return };
        let live = std::mem::take(&mut n.live);
        let faults = std::mem::take(&mut n.faults);
        let stale = std::mem::take(&mut n.stale);
        self.order.remove(&n.used);
        n.used = 0;
        let unread = n.readers.is_empty();
        self.count -= live.len() + faults.len();
        self.stale_count -= stale.len();
        self.let_go(live.into_iter().chain(stale).map(Obj::Ans).chain(faults.into_iter().map(Obj::Fault)), gone);
        if unread {
            self.unindex(id);
        }
    }

    fn drop_list(&mut self, id: &str, gone: &mut Vec<Obj>) {
        let Some(k) = self.lists.remove(id) else { return };
        self.list_order.remove(&k.used);
        self.members -= cost(&k.read);
        self.let_go(std::iter::once(Obj::List(k.read)), gone);
    }

    /// Drops what was used least recently until what is kept is within the limits.
    fn shrink(&mut self, limits: &Limits, gone: &mut Vec<Obj>) {
        // Above every evaluation running: see [`State::unindex`].
        self.rev += 1;
        loop {
            let over_bytes = self.bytes() > limits.bytes;
            if !over_bytes && self.count + self.stale_count <= limits.entries {
                return;
            }
            let answer = self.order.first_key_value().map(|(t, id)| (*t, id.clone()));
            let list = self.list_order.first_key_value().map(|(t, id)| (*t, id.clone()));
            match (answer, list) {
                (Some((a, _)), Some((l, id))) if over_bytes && l < a => self.drop_list(&id, gone),
                (Some((_, id)), _) => self.drop_answers(id, gone),
                (None, Some((_, id))) if over_bytes => self.drop_list(&id, gone),
                _ => return,
            }
        }
    }

    fn finish(&mut self, start: u64) {
        if let Some(n) = self.active.get_mut(&start) {
            *n -= 1;
            if *n == 0 {
                self.active.remove(&start);
            }
        }
        // Marks matter only to evaluations that began before them.
        match self.active.keys().next().copied() {
            None => {
                self.dirty.clear();
                self.added.clear();
            }
            Some(oldest) => {
                self.dirty.retain(|_, m| *m > oldest);
                self.added.retain(|(m, _)| *m > oldest);
            }
        }
    }
}
