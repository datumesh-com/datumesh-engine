//! Engine 0.8.1 speed repair, "kept lists" (track 1, 25 Dec): the GUARD half, on the default engine, using no new
//! API. The repair must change no answer, no receipt hash and no error, so these scenarios (new, corrected, withdrawn,
//! back-filled members; reads at earlier and later times; what-if over a list; clear; licences changed; receipts and
//! records; threads) must pass today and after. The kept list is always on, so the default engine is the engine
//! under test after the repair. Written by the test writer; the scenarios are in tests/kept_lists_support.
//!
//! Failing today (by design): `the_default_engine_reads_a_list_once_for_many_requests` and
//! `the_default_engine_writes_a_list_record_once`: the repair's two counted claims.
//!
//! Modes: "told" = the engine is told of writes through the world (`stored_version_added`); "untold" = another
//! writer (the engine is not told). With a memo an untold engine serves what its memo knows (0.8.1's stale-memo
//! tests), so untold runs use a memo of capacity 0, where every request goes through the store.

mod common;
#[path = "kept_lists_support/mod.rs"]
mod support;

use std::sync::Arc;

use common::*;
use support::*;

fn run_one(sc: fn(&mut Run), told: bool, memo0: bool) {
    let w = world();
    let e = engine(&w, told, memo0, |b| b);
    sc(&mut Run::new(&w, &e, true));
}

macro_rules! tests_for {
    ($fnname:ident, $sc:path) => {
        #[test]
        fn $fnname() {
            run_one($sc, true, false);
            run_one($sc, true, true);
            run_one($sc, false, true);
        }
    };
}

tests_for!(a_new_member_is_in_the_next_answer, sc_new_member);
tests_for!(a_corrected_member_is_in_the_next_answer, sc_corrected_member);
tests_for!(a_backfilled_member_is_in_the_next_answer_and_in_the_earlier_asofs, sc_backfill);
tests_for!(a_version_after_the_asof_and_reads_at_earlier_and_later_times, sc_after_the_asof);
tests_for!(an_empty_list_and_its_first_member, sc_empty_list);
tests_for!(a_write_to_another_slice_of_the_function_is_harmless, sc_other_slice);
tests_for!(different_computed_cells_over_one_list_are_right_after_a_write, sc_shared_list);
tests_for!(after_clear_memo_nothing_stale_is_served, sc_clear);
tests_for!(a_whatif_over_a_list_never_leaks_into_it_and_is_right_when_it_is_kept, sc_whatif);
tests_for!(reads_at_now_and_at_explicit_times, sc_now_and_then);

/// An untold engine with a memo: only that it answers without error (the values it serves are the memo's).
#[test]
fn an_untold_engine_with_a_memo_runs_every_scenario() {
    for (name, sc) in scenarios() {
        let w = world();
        let e = engine(&w, false, false, |b| b);
        let mut r = Run::new(&w, &e, false);
        sc(&mut r);
        assert!(!r.seen.is_empty(), "{name}");
    }
}

fn withdrawal_with(sc: fn(&Fx, &mut Run), told: bool, memo0: bool) {
    let x = fx_world();
    let e = engine(&x.w, told, memo0, |b| b);
    sc(&x, &mut Run::new(&x.w, &e, true));
}

#[test]
fn a_withdrawn_member_counts_in_the_answer_time() {
    for (told, memo0) in [(true, false), (true, true), (false, true)] {
        withdrawal_with(sc_withdrawal, told, memo0);
    }
}

#[test]
fn a_withdrawal_stored_after_the_list_was_kept_at_a_later_time() {
    for (told, memo0) in [(true, false), (true, true), (false, true)] {
        withdrawal_with(sc_withdrawal_after_kept_later, told, memo0);
    }
}

#[test]
fn accepted_licences_changed_between_requests_refuse_as_before() {
    for (told, memo0) in [(true, false), (true, true), (false, true)] {
        let w = licensed_world();
        let e = local_engine(&w, told, &[], |b| if memo0 { b.memo_capacity(0) } else { b });
        sc_licences(&mut Run::new(&w, &e, true));
    }
}

// ---- receipts and records ----------------------------------------------------------------------------------------

#[test]
fn receipts_and_records_verify_under_both_manifest_policies() {
    for (policy, stored) in [
        (datumesh_engine::ManifestPolicy::Store, true),
        (datumesh_engine::ManifestPolicy::MemberSetOnly, false),
    ] {
        let w = world();
        let e = engine(&w, true, false, |b| b.manifests(policy));
        records_run(&w, &e, stored);
    }
}

#[test]
fn a_second_store_handle_reads_and_verifies_what_the_first_wrote() {
    let w = world();
    let e = engine(&w, true, false, |b| b);
    records_run(&w, &e, true);
    let e2 = handle_engine(&w, |b| b);
    let mut r = Run::new(&w, &e2, true);
    r.get(&totalk(&w, "north", 6), Some(&t20()), "41");
    r.get(&totalk(&w, "north", 7), Some(&t20()), "42");
    r.get(&total(&w, "north"), Some(&t20()), "35");
    assert_records(&w, true, "second handle");
    assert_eq!(verify_issued(&w, &e2, "second handle"), 9);
}

/// The store was emptied of the records (a restored database): a request over the same list still answers right and
/// every receipt verifies through the engine's resolver for its asof (it rebuilds a manifest it does not find).
#[test]
fn an_emptied_store_still_answers_and_its_receipts_verify() {
    let w = world();
    let e = engine(&w, true, false, |b| b);
    records_run(&w, &e, true);
    empty_records(&w);
    let mut r = Run::new(&w, &e, true);
    r.get(&totalk(&w, "north", 11), Some(&t20()), "46");
    r.get(&totalk(&w, "north", 12), Some(&t20()), "47");
    assert_eq!(verify_issued(&w, &e, "emptied"), 8);
}

/// The strict reading of "a record already in the store is not written again": a record that is NOT in the store is
/// written again. A design that remembers what it wrote (per process) and trusts the memory fails this; it is for
/// the owner to say whether the strict reading is wanted (then the implementation checks the store, one statement).
#[test]
#[ignore = "strict reading of 'already in the store': owner decides (see the report)"]
fn an_emptied_record_is_written_again() {
    let w = world();
    let e = engine(&w, true, false, |b| b);
    records_run(&w, &e, true);
    empty_records(&w);
    let mut r = Run::new(&w, &e, true);
    r.get(&totalk(&w, "north", 11), Some(&t20()), "46");
    assert_records(&w, true, "emptied, then read again");
}

// ---- counted claims of the repair (fail today) -------------------------------------------------------------------

#[test]
fn the_default_engine_reads_a_list_once_for_many_requests() {
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, false, |b| b);
    let c = count_run(&w, &wire, &e);
    assert!(c.cold >= 1, "the cold read reads the members: {}", c.cold);
    assert_eq!(c.after, 0, "15 other computed cells over the same list read no member again");
    assert_eq!(c.after_write, 1, "a member stored by another writer: the list is read once, then kept");
}

#[test]
fn the_default_engine_reads_a_list_once_with_no_memo_too() {
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b);
    let c = count_run(&w, &wire, &e);
    assert_eq!(c.after, 0);
    assert_eq!(c.after_write, 1);
}

#[test]
fn the_default_engine_writes_a_list_record_once() {
    let w = world();
    let wire = common::wire::Wire::start(&w.db().config);
    let e = counted(&w, &wire, false, |b| b);
    let c = count_run(&w, &wire, &e);
    assert_eq!(c.records_after, 0, "the member-set row and the manifest are written at the first request only");
}

// ---- threads -----------------------------------------------------------------------------------------------------

#[test]
fn two_readers_and_a_writer_see_only_answers_that_were_true() {
    for (told, memo0) in [(true, false), (true, true), (false, true)] {
        let w = Arc::new(world());
        let e = engine(&w, told, memo0, |b| b);
        threads_run(w, e, 40);
    }
}
