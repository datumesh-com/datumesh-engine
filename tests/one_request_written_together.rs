//! Engine, one request written together (track 1, 25 Dec; test writer's): the engine writes a request's receipts through
//! `put_cells` (256 to a call) and, in a second step, its computed versions through `put_computed_many` (256 to a
//! transaction), in the order: slice definitions, member sets and manifests, all receipts with inputs, then all versions.
//! Nothing here needs new API: these are what must hold before and after the change. PostgreSQL only, as every engine
//! test (the `Store` trait is sealed and the engine's tests have no SQLite world; the store's own tests,
//! datumesh-store tests/store_083_computed_many.rs, run on both).
//!
//! a. one request that works out 1,000 cells stores what a request for each cell stores, and every receipt verifies;
//! b. a namespace suspended before the request: the same error, nothing stored; suspended while it writes: an error or a
//!    value, and never a version without its receipt;
//! c. a second reader watching all through the write: whenever it sees a computed version, its receipt and the receipts
//!    of its inputs are there;
//! d. exactly 256, 257 and 512 receipts in one request;
//! e. a receipt already stored among new ones: no error, the others stored.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::*;
use datumesh_core::{Cell, Receipt};
use datumesh_engine::EngineError;

const LEAF: &str = "rates.example.org/leaf";
const M: &str = "calc.example.net/member";
const TOP: &str = "calc.example.net/top";
const SUSPENDED_AT: &str = "2026-02-01T00:00:00.000000Z";

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

/// leaf(n) stored, n in 1..=rows; member(n) = 2 * leaf(n); top() = the sum of the slice member(n: *).
fn world(rows: usize) -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[("n", &ext(rows))]);
    w.native_fn(M, &[LEAF], &[("n", &ext(rows))], |c, i, _| {
        let v = i.read(LEAF, &args(&[("n", c.args["n"].scalar().unwrap().clone())]))?;
        Ok(add(&v, &v))
    });
    w.native_fn(TOP, &[M], &[], |_, i, _| {
        let ms = i.read_slice(M, &pattern(&[("n", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    for n in 1..=rows {
        let c = w.cell(LEAF, &[("n", num(&n.to_string()))]);
        w.publish(&c, &n.to_string(), &t(10, (n % 20) as u32));
    }
    w
}

fn member(w: &World, n: usize) -> datumesh_core::CellRef {
    w.cellref(M, &[("n", num(&n.to_string()))])
}

fn top(w: &World) -> datumesh_core::CellRef {
    w.cellref(TOP, &[])
}

fn asof() -> String {
    t(20, 0)
}

/// What a request left in the store: the receipts the mesh signed, its computed versions and checks, the member sets.
#[derive(Debug, PartialEq, Eq)]
struct Stored {
    receipts: Vec<Vec<u8>>,
    versions: Vec<String>,
    checks: Vec<String>,
    member_sets: i64,
}

fn rows_of(w: &World, sql: &str) -> Vec<String> {
    let mut out: Vec<String> = w.db().client().query(sql, &[]).unwrap().iter().map(|r| r.get::<_, String>(0)).collect();
    out.sort();
    out
}

fn stored(w: &World) -> Stored {
    let mut receipts = w.issued_receipts();
    receipts.sort();
    Stored {
        receipts,
        versions: rows_of(
            w,
            "SELECT cell_id || '|' || tx || '|' || asof || '|' || receipt_hash FROM computed_versions",
        ),
        checks: rows_of(w, "SELECT row_to_json(c)::text FROM computed_checks c"),
        member_sets: w.db().count("member_sets"),
    }
}

/// The versions whose receipt is not stored: must be none, always.
fn versions_without_receipts(w: &World) -> i64 {
    w.db()
        .client()
        .query_one(
            "SELECT count(*) FROM computed_versions cv LEFT JOIN receipts r ON r.hash = cv.receipt_hash WHERE r.hash IS NULL",
            &[],
        )
        .unwrap()
        .get(0)
}

/// Every non-slice input of every receipt the mesh signed is stored.
fn inputs_are_stored(w: &World) -> bool {
    w.issued_receipts().iter().all(|b| {
        Receipt::from_json(b)
            .unwrap()
            .inputs()
            .iter()
            .filter(|i| !i.starts_with("slice:"))
            .all(|i| w.store.receipt(i).is_some())
    })
}

/// a. One request that works out 1,000 cells (the 1,000 members and the top) stores the same receipts, versions and
///    checks as a request for each cell (members first, then the top), and every receipt verifies.
#[test]
fn a_request_of_a_thousand_cells_stores_what_a_request_for_each_stores() {
    const N: usize = 1000;
    let (one, each) = (world(N), world(N));
    let e1 = one.engine();
    assert_eq!(int(receipt_of(&e1.get(&top(&one), Some(&asof())).unwrap()).value()), (N * (N + 1)) as i128);
    let e2 = each.engine();
    for n in 1..=N {
        e2.get(&member(&each, n), Some(&asof())).unwrap();
    }
    assert_eq!(int(receipt_of(&e2.get(&top(&each), Some(&asof())).unwrap()).value()), (N * (N + 1)) as i128);
    let (s1, s2) = (stored(&one), stored(&each));
    assert_eq!(s1.receipts.len(), N + 1, "a receipt for each member and the top");
    assert_eq!(s1.versions.len(), N + 1);
    assert_eq!(s1.receipts, s2.receipts, "the same receipts, byte for byte");
    assert_eq!(s1.versions, s2.versions, "the same versions");
    assert_eq!(s1.checks.len(), s2.checks.len(), "a check for each version");
    assert_eq!(s1.member_sets, s2.member_sets);
    assert_eq!(versions_without_receipts(&one), 0);
    assert!(inputs_are_stored(&one));
    assert_eq!(one.verify_all_issued(&e1, "one_request_1000"), N + 1, "all verify");
}

/// b1. A namespace suspended before the request: the error is `NamespaceSuspended`, as today, and nothing is stored.
#[test]
fn b_a_namespace_suspended_before_the_request_stores_nothing() {
    let w = world(300);
    w.store.record_namespace_failure(MESH, SUSPENDED_AT, 1).unwrap().unwrap();
    let before = (stored(&w), rows(&w));
    let e = w.engine();
    match e.get(&top(&w), Some(&asof())) {
        Err(EngineError::NamespaceSuspended { host, suspended_at }) => {
            assert_eq!((host.as_str(), suspended_at.as_str()), (MESH, SUSPENDED_AT));
        }
        other => panic!("not NamespaceSuspended: {other:?}"),
    }
    assert_eq!((stored(&w), rows(&w)), before, "no receipt, no version, no check, no member set");
}

/// b2. Suspended while it writes (another thread suspends after a delay, several delays): the request ends in a value
/// or in `NamespaceSuspended`, and a version is never stored without its receipt or without its inputs' receipts.
#[test]
fn b_a_namespace_suspended_while_the_request_writes_leaves_no_version_without_its_receipt() {
    for delay_ms in [0u64, 2, 5, 10, 20, 40, 80, 160] {
        let w = Arc::new(world(250));
        let e = w.engine();
        let canceller = {
            let w = w.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                w.store.record_namespace_failure(MESH, SUSPENDED_AT, 1).unwrap();
            })
        };
        let r = e.get(&top(&w), Some(&asof()));
        canceller.join().unwrap();
        match r {
            Ok(_) | Err(EngineError::NamespaceSuspended { .. }) => {}
            other => panic!("delay {delay_ms} ms: neither a value nor NamespaceSuspended: {other:?}"),
        }
        assert_eq!(versions_without_receipts(&w), 0, "delay {delay_ms} ms: a version with no receipt");
        assert!(inputs_are_stored(&w), "delay {delay_ms} ms: a receipt whose input receipt is not stored");
    }
}

/// c. A second reader looking all through the write: whenever it sees a computed version, that receipt and the receipts
///    of its inputs are there. It polls the store from another thread while the request writes.
#[test]
fn c_a_second_reader_never_sees_a_version_without_its_receipts() {
    for _ in 0..3 {
        let w = Arc::new(world(600));
        let e = w.engine();
        let done = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (w, done) = (w.clone(), done.clone());
            std::thread::spawn(move || {
                let mut seen = 0usize;
                loop {
                    let finished = done.load(Ordering::SeqCst);
                    // Versions first, receipts after: a version seen was written after its receipts.
                    let hashes = rows_of(&w, "SELECT receipt_hash FROM computed_versions");
                    for h in &hashes {
                        let bytes =
                            w.store.receipt(h).unwrap_or_else(|| panic!("a version whose receipt is missing: {h}"));
                        for i in Receipt::from_json(&bytes).unwrap().inputs() {
                            if !i.starts_with("slice:") {
                                assert!(w.store.receipt(i).is_some(), "the input {i} of a seen version is not stored");
                            }
                        }
                    }
                    seen = seen.max(hashes.len());
                    if finished {
                        return seen;
                    }
                }
            })
        };
        e.get(&top(&w), Some(&asof())).unwrap();
        done.store(true, Ordering::SeqCst);
        assert_eq!(watcher.join().unwrap(), 601, "the watcher saw all the versions at the end");
    }
}

/// d. Exactly 256, 257 and 512 receipts in one request (members and the top): the same as a request for each cell, all
///    stored, all verify; the batch boundaries (256 to a call) are crossed or met exactly.
#[test]
fn d_exactly_256_257_and_512_receipts() {
    for total in [256usize, 257, 512] {
        let members = total - 1;
        let (one, each) = (world(members), world(members));
        let e1 = one.engine();
        e1.get(&top(&one), Some(&asof())).unwrap();
        let e2 = each.engine();
        for n in 1..=members {
            e2.get(&member(&each, n), Some(&asof())).unwrap();
        }
        e2.get(&top(&each), Some(&asof())).unwrap();
        let (s1, s2) = (stored(&one), stored(&each));
        assert_eq!((s1.receipts.len(), s1.versions.len()), (total, total), "{total}");
        assert_eq!(s1.receipts, s2.receipts, "{total}: the same receipts");
        assert_eq!(s1.versions, s2.versions, "{total}: the same versions");
        assert_eq!(versions_without_receipts(&one), 0);
        assert_eq!(one.verify_all_issued(&e1, "boundary"), total, "{total}: all verify");
    }
}

/// e. A receipt stored already among new ones (the versions and checks of some members are gone, their receipts
///    stay; a cold engine works them out again, to the very same receipts): no error, the others stored, the versions back.
#[test]
fn e_a_receipt_that_is_stored_already_among_new_ones_is_no_error() {
    let w = world(300);
    let e = w.engine();
    e.get(&top(&w), Some(&asof())).unwrap();
    let before = stored(&w);
    // Drop the versions and checks of the members 10, 20, ... and of the top, keeping every receipt.
    let ids: Vec<String> = (1..=30).map(|k| w.cell(M, &[("n", num(&(10 * k).to_string()))]).id()).collect();
    let mut c = w.db().client();
    c.batch_execute("SET session_replication_role = replica").unwrap();
    for id in &ids {
        c.execute("DELETE FROM computed_checks WHERE cell_id = $1", &[&id]).unwrap();
        c.execute("DELETE FROM computed_versions WHERE cell_id = $1", &[&id]).unwrap();
    }
    let topid: Cell = w.cell(TOP, &[]);
    c.execute("DELETE FROM computed_checks WHERE cell_id = $1", &[&topid.id()]).unwrap();
    c.execute("DELETE FROM computed_versions WHERE cell_id = $1", &[&topid.id()]).unwrap();
    c.batch_execute("SET session_replication_role = DEFAULT").unwrap();
    assert_eq!(stored(&w).versions.len(), 301 - 31, "setup: 31 versions are gone");
    let cold = w.engine();
    cold.get(&top(&w), Some(&asof())).expect("no error for a receipt stored already");
    let after = stored(&w);
    assert_eq!(after.receipts, before.receipts, "the same receipts, none twice, none lost");
    assert_eq!(after.versions, before.versions, "the versions are back");
    assert_eq!(versions_without_receipts(&w), 0);
    assert_eq!(w.verify_all_issued(&cold, "already_stored"), 301);
}
