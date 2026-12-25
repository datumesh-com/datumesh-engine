//! What a read that stores nothing made (since 0.8.1): [`keep_unstored`]; and how much a question that stopped at its limit
//! kept: [`kept_at_limit`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// The receipts and slice manifests that reads which store nothing made while [`keep_unstored`] ran, as
/// [`Engine`](crate::Engine) would have stored them (since 0.8.1).
///
/// A read as of a past time stores nothing when the engine does not store past reads
/// ([`EngineBuilder::store_past_reads`](crate::EngineBuilder::store_past_reads)): the receipts of the computed cells
/// it evaluated, and the manifests of the slices it read, are discarded, and a computed receipt carries the time it
/// was issued, so evaluating again gives another receipt. A caller that shows the lineage of such an answer takes
/// them from here. Nothing here is stored. A scenario ([`Engine::whatif`](crate::Engine::whatif)) gives nothing.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unstored {
    /// The canonical bytes of each receipt made, by receipt hash.
    pub receipts: BTreeMap<String, Vec<u8>>,
    /// The canonical bytes of each slice manifest read fresh, by slice entry (`slice:...`), as a receipt cites it.
    pub manifests: BTreeMap<String, Vec<u8>>,
}

impl Unstored {
    /// Whether nothing was kept.
    pub fn is_empty(&self) -> bool {
        self.receipts.is_empty() && self.manifests.is_empty()
    }

    fn merge(&mut self, other: Unstored) {
        self.receipts.extend(other.receipts);
        self.manifests.extend(other.manifests);
    }
}

thread_local! {
    static KEPT: RefCell<Option<Unstored>> = const { RefCell::new(None) };
}

/// Runs `f` and returns its result with what every read that stores nothing made on this thread while it ran
/// ([`Unstored`]); since 0.8.1. The engine evaluates on the calling thread, so a call into any engine on this thread
/// (directly, or through a caller such as a mesh that calls it on the same thread) is kept; a read handed to another
/// thread is not. A read that stores is unchanged, and nothing else is changed: what is stored, memoised or
/// answered is the same as without it. Nested calls each get what was made inside them, and the outer one too.
pub fn keep_unstored<T>(f: impl FnOnce() -> T) -> (T, Unstored) {
    struct Restore(Option<Option<Unstored>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                KEPT.with(|k| *k.borrow_mut() = outer);
            }
        }
    }
    let outer = KEPT.with(|k| k.borrow_mut().replace(Unstored::default()));
    let mut restore = Restore(Some(outer));
    let out = f();
    let kept = KEPT.with(|k| k.borrow_mut().take()).unwrap_or_default();
    let mut outer = restore.0.take().flatten();
    if let Some(o) = outer.as_mut() {
        o.merge(kept.clone());
    }
    KEPT.with(|k| *k.borrow_mut() = outer);
    (out, kept)
}

thread_local! {
    /// While [`kept_at_limit`] runs: what the questions that stopped kept, none while none stopped.
    static AT_LIMIT: Cell<Option<Option<u64>>> = const { Cell::new(None) };
}

/// Runs `f` and returns its result with how many computed cells were kept by the questions that stopped at their limit
/// on this thread while it ran, in engines that keep them
/// ([`EngineBuilder::keep_at_limit`](crate::EngineBuilder::keep_at_limit)): `None` when no such question stopped (one of an
/// engine that keeps nothing included), `Some(0)` when one stopped and had finished none, so that asking it again stops at
/// the same place. Nested calls each get what happened inside them, and the outer one too. Provisional.
pub fn kept_at_limit<T>(f: impl FnOnce() -> T) -> (T, Option<u64>) {
    /// Puts back the outer count, with what was counted inside, when `f` ends or panics.
    struct Outer(Option<Option<u64>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            let inner = AT_LIMIT.take().flatten();
            AT_LIMIT.set(self.0.map(|outer| match (outer, inner) {
                (None, None) => None,
                (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
            }));
        }
    }
    let _outer = Outer(AT_LIMIT.replace(Some(None)));
    let out = f();
    (out, AT_LIMIT.get().flatten())
}

/// A question of an engine that keeps what is finished stopped at its limit, having kept `cells`.
pub(crate) fn stopped(cells: usize) {
    if let Some(counted) = AT_LIMIT.get() {
        AT_LIMIT.set(Some(Some(counted.unwrap_or(0) + cells as u64)));
    }
}

/// Whether [`keep_unstored`] runs on this thread.
pub(crate) fn keeping() -> bool {
    KEPT.with(|k| k.borrow().is_some())
}

/// Keeps a receipt and the manifests a read that stores nothing made (when [`keep_unstored`] runs).
pub(crate) fn keep<'a>(
    receipts: impl Iterator<Item = (&'a str, &'a [u8])>,
    manifests: impl Iterator<Item = (&'a str, &'a [u8])>,
) {
    KEPT.with(|k| {
        if let Some(u) = k.borrow_mut().as_mut() {
            u.receipts.extend(receipts.map(|(h, b)| (h.to_string(), b.to_vec())));
            u.manifests.extend(manifests.map(|(e, b)| (e.to_string(), b.to_vec())));
        }
    });
}
