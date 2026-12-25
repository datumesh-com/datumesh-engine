//! Engine 0.8.1 speed repair, "kept lists" (track 1, 25 Dec): an engine that keeps stored-cell lists between
//! requests against one that keeps nothing, over the same calls. The repair must change no answer, no receipt hash
//! and no error: every scenario of tests/kept_lists_support is run in two worlds built alike (same keys, clock,
//! functions, stored versions), one engine with `kept_lists(cap)` and one with `kept_lists(0)`; the transcripts
//! (value and receipt hash of each answer, the text of each error), the receipts the mesh signed and the rows of
//! the store must be equal, and the values are asserted against what is true.
//!
//! THE API ASSUMED (one builder method; the name is provisional):
//!
//! ```text
//! impl EngineBuilder {
//!     /// How much of the stored-cell lists the engine keeps between requests: at most `members` members in all
//!     /// (a list costs its number of members; kept while the total is at most the cap), the least recently used
//!     /// list dropped first; 0 keeps nothing (today's behaviour). Default: on (the default cap is not tested).
//!     pub fn kept_lists(self, members: usize) -> Self;
//! }
//! ```
//!
//! Nothing else is new. These tests do not compile until the method exists; tests/kept_lists_guard.rs holds the
//! same scenarios on the default engine and compiles and runs today.
//!
//! Groups: A comparison tests (on against off, each scenario, every mode, three caps); B counted claims (member
//! reads, record writes, the cap and least recently used); C records and receipts; D threads.

mod common;
#[path = "kept_lists_support/mod.rs"]
mod support;

use std::sync::Arc;

use common::*;
use datumesh_engine::{EngineBuilder, ManifestPolicy};
use support::*;

/// A cap large enough to keep everything these tests read.
const BIG: usize = 100_000;

fn keep(cap: usize) -> impl FnOnce(EngineBuilder) -> EngineBuilder {
    move |b| b.kept_lists(cap)
}

// ---- A: comparison ------------------------------------------------------------------------------------------------

/// Two worlds built alike: `body` runs the scenario in each and returns the world and engine's transcript.
fn same_everywhere<W>(
    make: impl Fn() -> W,
    world_of: impl Fn(&W) -> &World,
    run: impl Fn(&W, bool, usize) -> Vec<String>,
    told_note: &str,
    cap: usize,
) {
    let (a, b) = (make(), make());
    let (seen_on, seen_off) = (run(&a, true, cap), run(&b, true, 0));
    assert_eq!(seen_on, seen_off, "{told_note}: the transcripts differ (cap {cap})");
    let (wa, wb) = (world_of(&a), world_of(&b));
    assert_eq!(wa.issued_receipts(), wb.issued_receipts(), "{told_note}: the receipts the mesh signed (cap {cap})");
    assert_eq!(rows(wa), rows(wb), "{told_note}: rows stored (cap {cap})");
    assert_eq!(wa.db().count("member_sets"), wb.db().count("member_sets"), "{told_note}: member-set rows");
    assert_eq!(wa.db().count("manifests"), wb.db().count("manifests"), "{told_note}: manifests");
}

/// (told, memo0, strict): told with a memo, told with none, another writer with none (the three that must be right),
/// and another writer with a memo (the memo's own staleness: compared only).
const MODES: [(bool, bool, bool); 4] =
    [(true, false, true), (true, true, true), (false, true, true), (false, false, false)];

fn compare(sc: fn(&mut Run), caps: &[usize], modes: &[(bool, bool, bool)]) {
    for &(told, memo0, strict) in modes {
        for &cap in caps {
            same_everywhere(
                world,
                |w| w,
                |w, on, c| {
                    let e = engine(w, told, memo0, keep(if on { c } else { 0 }));
                    let mut r = Run::new(w, &e, strict);
                    sc(&mut r);
                    r.seen
                },
                &format!("told {told}, memo0 {memo0}"),
                cap,
            );
        }
    }
}

macro_rules! compare_tests {
    ($fnname:ident, $sc:path) => {
        #[test]
        fn $fnname() {
            compare($sc, &[BIG], &MODES);
            // A cap that holds one list, and one that holds none of these lists: answers stay right.
            compare($sc, &[5, 2], &[(true, true, true), (true, false, true), (false, true, true)]);
        }
    };
}

compare_tests!(a_new_member_is_in_the_next_answer, sc_new_member);
compare_tests!(a_corrected_member_is_in_the_next_answer, sc_corrected_member);
compare_tests!(a_backfilled_member_is_in_the_next_answer_and_in_the_earlier_asofs, sc_backfill);
compare_tests!(a_version_after_the_asof_and_reads_at_earlier_and_later_times, sc_after_the_asof);
compare_tests!(an_empty_list_and_its_first_member, sc_empty_list);
compare_tests!(a_write_to_another_slice_of_the_function_is_harmless, sc_other_slice);
compare_tests!(different_computed_cells_over_one_list_are_right_after_a_write, sc_shared_list);
compare_tests!(after_clear_memo_nothing_stale_is_served, sc_clear);
compare_tests!(a_whatif_over_a_list_never_leaks_into_it_and_is_right_when_it_is_kept, sc_whatif);
compare_tests!(reads_at_now_and_at_explicit_times, sc_now_and_then);

fn compare_fx(sc: fn(&Fx, &mut Run), caps: &[usize]) {
    for &(told, memo0, strict) in &MODES {
        for &cap in caps {
            same_everywhere(
                fx_world,
                |x| &x.w,
                |x, on, c| {
                    let e = engine(&x.w, told, memo0, keep(if on { c } else { 0 }));
                    let mut r = Run::new(&x.w, &e, strict);
                    sc(x, &mut r);
                    r.seen
                },
                &format!("told {told}, memo0 {memo0}"),
                cap,
            );
        }
    }
}

/// A member withdrawn between two requests, also by another writer: the answer time carries the withdrawal
/// (`withdrawn_at`: its tx and asof), as without keeping.
#[test]
fn a_withdrawn_member_counts_in_the_answer_time() {
    compare_fx(sc_withdrawal, &[BIG, 5]);
}

#[test]
fn a_withdrawal_stored_after_the_list_was_kept_at_a_later_time() {
    compare_fx(sc_withdrawal_after_kept_later, &[BIG, 5]);
}

/// Accepted licences changed between requests: the same refusal, with the same text, as without keeping.
#[test]
fn accepted_licences_changed_between_requests_refuse_as_without_keeping() {
    for (told, memo0) in [(true, false), (true, true), (false, true), (false, false)] {
        for cap in [BIG, 2] {
            same_everywhere(
                licensed_world,
                |w| w,
                |w, on, c| {
                    let e = local_engine(w, told, &[], |b| {
                        let b = b.kept_lists(if on { c } else { 0 });
                        if memo0 {
                            b.memo_capacity(0)
                        } else {
                            b
                        }
                    });
                    let mut r = Run::new(w, &e, true);
                    sc_licences(&mut r);
                    r.seen
                },
                &format!("licences, told {told}, memo0 {memo0}"),
                cap,
            );
        }
    }
}

// ---- B: counted claims --------------------------------------------------------------------------------------------

/// Member reads (`slice_values` statements) of many requests for different computed cells over one list: one for
/// the cold read, none for the 15 others, one again after another writer stored a member; none turns it all off.
#[test]
fn a_list_is_read_once_for_many_requests_and_again_after_another_writer_stored() {
    for memo0 in [false, true] {
        let w = world();
        let wire = common::wire::Wire::start(&w.db().config);
        let e = counted(&w, &wire, memo0, keep(BIG));
        let c = count_run(&w, &wire, &e);
        assert!(c.cold >= 1, "memo0 {memo0}: {}", c.cold);
        assert_eq!(c.after, 0, "memo0 {memo0}: 15 other computed cells over the same list");
        assert_eq!(c.after_write, 1, "memo0 {memo0}: the list read again once, by the first request after the write");

        let w = world();
        let wire = common::wire::Wire::start(&w.db().config);
        let e = counted(&w, &wire, memo0, keep(0));
        let c = count_run(&w, &wire, &e);
        assert!(c.after >= 10, "memo0 {memo0}, kept_lists(0): each computed cell reads the list ({})", c.after);
        assert!(c.after_write >= 5, "memo0 {memo0}, kept_lists(0): {}", c.after_write);
    }
}

/// A list's member-set row and manifest are written at its first request, not again by the same process.
#[test]
fn a_list_record_is_written_once() {
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, false, keep(BIG));
    let c = count_run(&w, &wire, &e);
    assert_eq!(c.records_after, 0, "15 requests over the list written at the first one");
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, false, keep(0));
    let c = count_run(&w, &wire, &e);
    assert!(
        c.records_after >= 15,
        "kept_lists(0) writes (and the store ignores) at every request: {}",
        c.records_after
    );
}

/// One request's member reads, for a new computed cell (a fresh `k`) over `region`'s list.
fn reads_for(w: &World, wire: &common::wire::Wire, e: &datumesh_engine::Engine, region: &str, k: i32) -> usize {
    wire.take();
    let a = e.get(&totalk(w, region, k), Some(&t20())).unwrap();
    assert_eq!(receipt_of(&a).value(), &num(&(6 + k).to_string()), "{region} k {k}");
    member_reads(&wire.take())
}

/// A cap in members, least recently used first: lists of three members under a cap of 8 hold two lists, not three.
#[test]
fn the_cap_drops_the_least_recently_used_list_first() {
    let w = world();
    for region in ["r1", "r2", "r3"] {
        for (i, s) in ["a", "b", "c"].iter().enumerate() {
            w.publish(&temp(&w, region, s), &(i + 1).to_string(), &t(10, i as u32));
        }
    }
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, false, keep(8));
    let got: Vec<usize> = [("r1", 1), ("r2", 1), ("r1", 2), ("r3", 1), ("r1", 3), ("r2", 2), ("r3", 2), ("r1", 4)]
        .iter()
        .map(|&(r, k)| reads_for(&w, &wire, &e, r, k))
        .collect();
    // 1 r1 miss; 2 r2 miss; 3 r1 hit (now the most recent); 4 r3 miss, drops r2; 5 r1 hit; 6 r2 miss, drops r3;
    // 7 r3 miss, drops r1; 8 r1 miss.
    assert_eq!(got, vec![1, 1, 0, 1, 0, 1, 1, 1]);
}

/// A cap of one list's worth keeps the last list only; a cap of 0 keeps nothing; answers are right throughout
/// (`reads_for` asserts them).
#[test]
fn a_small_cap_drops_lists_and_answers_stay_right() {
    let w = world();
    for region in ["r1", "r2", "r3", "r4", "r5", "r6"] {
        for (i, s) in ["a", "b", "c"].iter().enumerate() {
            w.publish(&temp(&w, region, s), &(i + 1).to_string(), &t(10, i as u32));
        }
    }
    let mut totals = Vec::new();
    for (ci, cap) in [0, 3, 9, BIG].into_iter().enumerate() {
        let wire = common::wire::Wire::start(&w.db().config);
        let e = counted(&w, &wire, true, keep(cap));
        let mut reads = 0;
        for round in 1..=3 {
            for region in ["r1", "r2", "r3", "r4", "r5", "r6"] {
                reads += reads_for(&w, &wire, &e, region, round * 10 + 100 * ci as i32);
            }
        }
        totals.push(reads);
    }
    // Round robin over six lists: a cap that holds fewer than six lists misses every time (LRU), a cap that holds
    // all of them reads each list once.
    assert_eq!(totals[3], 6, "all six kept: {totals:?}");
    assert!(totals[0] >= 18 && totals[1] >= 18, "kept_lists(0) and one list's worth miss every time: {totals:?}");
    assert!(totals[2] > totals[3] && totals[2] <= totals[0], "three lists of six: {totals:?}");
}

// ---- C: records and receipts ---------------------------------------------------------------------------------------

#[test]
fn receipts_and_records_present_and_verify_when_the_list_came_from_memory() {
    for (policy, stored) in [(ManifestPolicy::Store, true), (ManifestPolicy::MemberSetOnly, false)] {
        let (a, b) = (world(), world());
        let ea = engine(&a, true, false, |x| x.manifests(policy).kept_lists(BIG));
        let eb = engine(&b, true, false, |x| x.manifests(policy).kept_lists(0));
        records_run(&a, &ea, stored);
        records_run(&b, &eb, stored);
        assert_eq!(a.issued_receipts(), b.issued_receipts(), "{policy:?}: the same receipts, byte for byte");
        assert_eq!(
            (a.db().count("member_sets"), a.db().count("manifests")),
            (b.db().count("member_sets"), b.db().count("manifests")),
            "{policy:?}"
        );
    }
}

#[test]
fn a_second_store_handle_reads_and_verifies_what_the_first_wrote() {
    let w = world();
    let e = engine(&w, true, false, keep(BIG));
    records_run(&w, &e, true);
    // The second handle keeps its own lists: a cold read, then two from its memory.
    let e2 = handle_engine(&w, keep(BIG));
    let mut r = Run::new(&w, &e2, true);
    r.get(&totalk(&w, "north", 6), Some(&t20()), "41");
    r.get(&totalk(&w, "north", 7), Some(&t20()), "42");
    r.get(&total(&w, "north"), Some(&t20()), "35");
    assert_records(&w, true, "second handle");
    assert_eq!(verify_issued(&w, &e2, "second handle"), 9);
    // And the first engine, whose lists the second's writes did not touch, still answers right after a write
    // made through the second's world.
    w.publish(&temp(&w, "north", "d"), "1", &t(13, 0));
    let mut r = Run::new(&w, &e, true);
    r.get(&totalk(&w, "north", 8), Some(&t20()), "44");
}

/// The store emptied of the records (a restored database): answers right, receipts verify through the engine's
/// resolver for their asof, which rebuilds a manifest it does not find.
#[test]
fn an_emptied_store_still_answers_and_its_receipts_verify() {
    let w = world();
    let e = engine(&w, true, false, keep(BIG));
    records_run(&w, &e, true);
    empty_records(&w);
    let mut r = Run::new(&w, &e, true);
    r.get(&totalk(&w, "north", 11), Some(&t20()), "46");
    r.get(&totalk(&w, "north", 12), Some(&t20()), "47");
    assert_eq!(verify_issued(&w, &e, "emptied"), 8);
}

/// The strict reading of "a record already in the store is not written again": one that is NOT in the store is
/// written again. A design that remembers what it wrote (per process) and trusts the memory fails this. The owner
/// decides whether the strict reading is wanted; the implementation would then ask the store (one statement).
#[test]
#[ignore = "strict reading of 'already in the store': owner decides (see the report)"]
fn an_emptied_record_is_written_again() {
    let w = world();
    let e = engine(&w, true, false, keep(BIG));
    records_run(&w, &e, true);
    empty_records(&w);
    let mut r = Run::new(&w, &e, true);
    r.get(&totalk(&w, "north", 11), Some(&t20()), "46");
    assert_records(&w, true, "emptied, then read again");
}

// ---- D: threads ----------------------------------------------------------------------------------------------------

#[test]
fn two_readers_and_a_writer_see_only_answers_that_were_true() {
    for (told, memo0) in [(true, false), (true, true), (false, true)] {
        for cap in [BIG, 5] {
            let w = Arc::new(world());
            let e = engine(&w, told, memo0, keep(cap));
            threads_run(w, e, 40);
        }
    }
}
