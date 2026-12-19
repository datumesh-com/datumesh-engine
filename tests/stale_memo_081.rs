//! Engine 0.8.1: the stale read of datumesh-local 0.7.0. A process whose memo held an input another
//! process had replaced computed from the old input and stored the result with a lineage check that
//! later readers took as fresh. Written by the implementer for its own change (new tests only).
//!
//! "Another process" here is a write the engine is not told of: an engine built with `World::builder`
//! is not in the world's list, so `World::publish` does not call its `stored_version_added`.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_engine::Engine;
use datumesh_store::Store;

const S: &str = "rates.example.org/s";
const MID: &str = "calc.example.net/mid";
const TOTAL: &str = "calc.example.net/total";

/// mid = s + 0; total = mid * 2 (as mid + mid).
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.native_fn(MID, &[S], &[], |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("0"))));
    w.native_fn(TOTAL, &[MID], &[], |_, i, _| {
        let m = i.read(MID, &args(&[]))?;
        Ok(add(&m, &m))
    });
    w
}

/// An engine the world does not tell of its writes: a long-lived process beside another writer.
fn untold(w: &World) -> Arc<Engine> {
    Arc::new(w.builder().build().unwrap())
}

fn value(e: &Engine, w: &World, f: &str) -> String {
    receipt_of(&e.get(&w.cellref(f, &[]), None).unwrap()).value().lexical().to_string()
}

/// Part 2: a new receipt that read a stored cell from the memo is not stored when the store holds
/// another version of it; the value is answered, and the next request, its memo cleared, is right.
#[test]
fn a_result_read_from_a_replaced_memo_input_is_not_stored() {
    let w = world();
    let s = w.cell(S, &[]);
    w.publish(&s, "10", &t(10, 0));
    let a = untold(&w);
    assert_eq!(value(&a, &w, S), "10");
    w.publish(&s, "20", &t(11, 0));
    // A's memo still holds s = 10: mid is computed from it, and answered.
    assert_eq!(value(&a, &w, MID), "10", "the stale value is answered");
    assert_eq!(w.db().count("computed_versions"), 0, "but not stored");
    // The memo was cleared: A's next request reads s from the store.
    assert_eq!(value(&a, &w, MID), "20");
    assert_eq!(value(&w.engine(), &w, MID), "20", "a fresh engine");
    assert_eq!(w.db().count("computed_versions"), 1);
}

/// Part 1's engine side: once told the order number its memo knows through, a computation is born no
/// later than it, so a result computed from a memo answer that predates a later version is judged by
/// that version on its next read.
#[test]
fn a_computation_is_born_no_later_than_the_memo_is_known_through() {
    let w = world();
    let s = w.cell(S, &[]);
    w.publish(&s, "10", &t(10, 0));
    let a = untold(&w);
    let store = w.db().store();
    assert_eq!(value(&a, &w, MID), "10");
    let known = store.seq_horizon().unwrap();
    a.memo_known_through(known);
    w.publish(&s, "20", &t(11, 0));
    assert!(store.seq_horizon().unwrap() > known);
    // total reads mid from A's memo (computed from s = 10): the only memo input is computed, so it is stored,
    // born at the order number A's memo is known through, below s's new version.
    assert_eq!(value(&a, &w, TOTAL), "20");
    let total = w.cell(TOTAL, &[]);
    let (_, check) = store.held_check(&total.id(), NOW).unwrap().expect("total's version");
    assert!(check.expect("its lineage check").born_seq <= known, "born no later than the memo was known through");
    // A fresh engine does not take it as fresh.
    assert_eq!(value(&w.engine(), &w, TOTAL), "40");
}

/// Part 3: a version stored by an engine whose memo was stale (0.8.0), with a lineage check born after
/// the input it cites was replaced, is found stale on read, whatever its order numbers say.
#[test]
fn a_held_version_citing_an_input_replaced_before_it_was_born_is_computed_again() {
    // The stale version is made in a world of its own (same keys, functions and first version of s).
    let other = world();
    other.publish(&other.cell(S, &[]), "10", &t(10, 0));
    let mid = other.cell(MID, &[]);
    let r = receipt_of(&other.engine().get(&other.cellref(MID, &[]), None).unwrap());
    let (_, check) = other.db().store().held_check(&mid.id(), NOW).unwrap().unwrap();
    let lineage = check.unwrap().lineage;
    let bytes = other.stored_bytes(r.hash());

    let w = world();
    let s = w.cell(S, &[]);
    w.publish(&s, "10", &t(10, 0));
    w.publish(&s, "20", &t(11, 0));
    let store = w.db().store();
    let h = store.put_receipt(&bytes).unwrap();
    let born = store.seq_horizon().unwrap();
    store.put_computed_checked(&mid.id(), r.tx(), &h, &lineage, (born, NOW)).unwrap();
    assert_eq!(value(&w.engine(), &w, MID), "20", "the held version cites s = 10, replaced before it was born");
    assert_eq!(value(&w.engine(), &w, MID), "20", "and again, from the version computed in its place");
}

/// Early cutoff is unchanged: a version kept across a change of its input (its value equal) still holds
/// for a fresh engine with no walk of its function.
#[test]
fn a_version_kept_by_early_cutoff_is_still_held() {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.native_fn(MID, &[S], &[], |_, i, _| Ok(num(if int(&i.read(S, &args(&[]))?) >= 10 { "1" } else { "0" })));
    let s = w.cell(S, &[]);
    w.publish(&s, "20", &t(10, 0));
    assert_eq!(value(&w.engine(), &w, MID), "1");
    w.publish(&s, "30", &t(11, 0));
    assert_eq!(value(&w.engine(), &w, MID), "1", "recomputed once, kept");
    w.reset_calls();
    assert_eq!(value(&w.engine(), &w, MID), "1");
    assert_eq!(w.calls(MID), 0, "held: its check moved past the change, and s's new version came after it was born");
}
