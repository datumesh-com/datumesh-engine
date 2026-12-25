//! Engine 0.8.1 speed repair, kept lists across `clear_memo` (track 1, 25 Dec). datumesh-local calls `clear_memo` after
//! every question that stored versions of its own, which dropped the kept lists. Now: `clear_memo` keeps the lists (and a
//! list is dropped only when the store says it changed); the answers stay right after another writer; and a separate way
//! frees the lists.
//!
//! API ASSUMED (provisional; one addition besides `kept_lists`, see tests/kept_lists.rs):
//!
//! ```text
//! Engine::clear_kept(&self)   // drops every kept list (and the bytes of them); the memo is not touched
//! ```
//!
//! and the existing `Engine::memo_stats()` plus the `MemoStats::bytes` of tests/kept_memory.rs for "freed". Does not compile
//! until both exist. The statement counts are those of tests/kept_lists_support (`counted`, `member_reads`).

mod common;
#[path = "kept_lists_support/mod.rs"]
mod support;

use common::*;
use support::*;

/// After `clear_memo` the list is not read again: 15 new cells, a clear between each, 0 member reads after the cold one.
#[test]
fn clear_memo_keeps_the_lists() {
    for memo0 in [false, true] {
        let w = world();
        let wire = common::wire::Wire::start(&w.db().config);
        let e = counted(&w, &wire, memo0, |b| b.kept_lists(1_000_000));
        for (i, s) in ["a", "b", "c"].iter().enumerate() {
            w.publish(&temp(&w, "north", s), &((i + 1) * 10).to_string(), &t(10, i as u32));
        }
        assert_eq!(receipt_of(&e.get(&total(&w, "north"), Some(&t20())).unwrap()).value(), &num("60"));
        wire.take();
        for k in 1..=15 {
            e.clear_memo();
            let a = e.get(&totalk(&w, "north", k), Some(&t20())).unwrap();
            assert_eq!(receipt_of(&a).value(), &num(&(60 + k).to_string()));
        }
        assert_eq!(member_reads(&wire.take()), 0, "memo0 {memo0}: the lists survived 15 clears");
    }
}

/// After another writer stored, a clear and a read are right at once (the list is dropped because the store says it
/// changed, not because of the clear), whichever kind of write it was; compared with an engine that keeps nothing.
#[test]
fn after_another_writer_the_answers_are_right_whatever_the_clears() {
    for (name, sc) in scenarios() {
        for (told, memo0) in [(false, true), (true, false), (true, true)] {
            let (a, b) = (world(), world());
            let ea = engine(&a, told, memo0, |x| x.kept_lists(1_000_000));
            let eb = engine(&b, told, memo0, |x| x.kept_lists(0));
            let (mut ra, mut rb) = (Run::new(&a, &ea, true), Run::new(&b, &eb, true));
            // The clear that local makes after every question.
            (ra.clear_after, rb.clear_after) = (true, true);
            sc(&mut ra);
            sc(&mut rb);
            assert_eq!(ra.seen, rb.seen, "{name}, told {told}, memo0 {memo0}");
        }
    }
}

/// The separate way to free them: `clear_kept` drops the lists (the next request reads the members again, one
/// statement), the answers stay right, and what is kept is back to nothing.
#[test]
fn a_separate_call_frees_the_lists() {
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b.kept_lists(1_000_000));
    for (i, s) in ["a", "b", "c"].iter().enumerate() {
        w.publish(&temp(&w, "north", s), &((i + 1) * 10).to_string(), &t(10, i as u32));
    }
    assert_eq!(receipt_of(&e.get(&totalk(&w, "north", 1), Some(&t20())).unwrap()).value(), &num("61"));
    assert!(e.memo_stats().bytes > 0, "the list is kept");
    wire.take();
    assert_eq!(receipt_of(&e.get(&totalk(&w, "north", 2), Some(&t20())).unwrap()).value(), &num("62"));
    assert_eq!(member_reads(&wire.take()), 0, "kept");
    e.clear_kept();
    assert_eq!(e.memo_stats().bytes, 0, "freed");
    assert_eq!(receipt_of(&e.get(&totalk(&w, "north", 3), Some(&t20())).unwrap()).value(), &num("63"));
    assert_eq!(member_reads(&wire.take()), 1, "read again, once");
    assert_eq!(receipt_of(&e.get(&totalk(&w, "north", 4), Some(&t20())).unwrap()).value(), &num("64"));
    assert_eq!(member_reads(&wire.take()), 0, "and kept again");
}
