//! The race behind the random walk's equal instants: a name's new binding is STAMPED before its transaction COMMITS. A second
//! connection opens a transaction and inserts the new binding of the middle function's name (the two rows the store's
//! `bind_name` writes: `name_bindings` and `binding_records` with `recorded` = the stamp, dated S) and does not commit; the clock
//! moves past S; an engine reads the top figure (a figure two steps above a stored cell, the middle one by that name) with no
//! as-of: it still sees the old binding (right, the new one is not committed) and stores its version and its lineage check; the
//! transaction commits; then a FRESH engine reads the top with no as-of, the clock a little later: the figure by the NEW
//! definition is right. The same with the long-lived engine, and with `memo_capacity(0)`. The control commits before the first
//! read.
//!
//! PostgreSQL only; public API of v0.7.1 and v0.8.1 (`World`, `descriptor`, `put_descriptor`, a native function registered by its
//! hash, `engine_with`/`builder`, `clock`) plus raw SQL through `TestDb::client`: `bind_name` itself cannot be held open between
//! its stamp and its commit (it is one call), so the two rows are inserted by hand as it inserts them. Every wrong answer is
//! collected and listed at the end, as in signed_ahead.rs.
//!
//! Kept as a GUARD: measured on 25 Dec 2026, on none of the four engines (fresh, long-lived, long-lived with `memo_capacity(0)`,
//! and the control) does the forced order give a wrong figure. The fault the implementer proved is not this race: it is a
//! definition dated before a figure was worked out and stored after it, with no open transaction at all; that is
//! tests/late_definition.rs.
//!
//! The random walk in kept_worked_out.rs keeps its clock half a second after each event so that no read and no event share an
//! instant: equal instants, and a binding committed after its stamp, are this test's subject.

mod common;

use common::*;

const S: &str = "rates.example.org/s";
const MID: &str = "calc.example.net/mid";
const TOP: &str = "calc.example.net/top";
/// The new binding's stamp: before the clock of the first read.
const STAMP: &str = "2026-01-01T00:00:10.000000Z";
const C1: &str = "2026-01-01T00:00:15.000000Z";
const C2: &str = "2026-01-01T00:00:25.000000Z";

/// s = 3; mid(name MID) = s + 0; top = mid + 0 (so the top is 3). The new definition of MID is s + 1000 (top 1003).
fn world() -> (World, String) {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.native_fn(MID, &[S], &[], |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("0"))));
    w.native_fn(TOP, &[MID], &[], |_, i, _| Ok(add(&i.read(MID, &args(&[]))?, &num("0"))));
    w.publish(&w.cell(S, &[]), "3", &t(10, 0));
    // The new definition: stored and registered, not bound yet.
    let d = descriptor("native_test", "mid-v2", &[S], &[]);
    let h2 = w.store.put_descriptor(&d).unwrap();
    w.native.write().unwrap().register(h2.clone(), |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("1000"))));
    w.clock.set("2026-01-01T00:00:00.000000Z");
    (w, h2)
}

/// Opens a transaction on a connection of its own and inserts the new binding's two rows, dated and recorded at STAMP.
fn insert_binding(w: &World, h2: &str) -> datumesh_store::pg_unstable::postgres::Client {
    let mut c = w.db().client();
    c.batch_execute("BEGIN").unwrap();
    c.execute(
        "INSERT INTO name_bindings (fn_name, tx, tx_at, fn_hash) VALUES ($1, $2, datumesh_instant($2), $3)",
        &[&MID, &STAMP, &h2],
    )
    .unwrap();
    c.execute("INSERT INTO binding_records (fn_name, tx, recorded) VALUES ($1, $2, $2)", &[&MID, &STAMP]).unwrap();
    c
}

fn figure(e: &datumesh_engine::Engine, w: &World) -> String {
    match e.get(&w.cellref(TOP, &[]), None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("error: {e}"),
    }
}

fn engine(w: &World, memo0: bool) -> std::sync::Arc<datumesh_engine::Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

/// One run: `commit_first` is the control; `kind` says who reads the second time.
fn run(wrong: &mut Vec<String>, commit_first: bool, kind: &str) {
    let memo0 = kind == "long-lived, memo 0";
    let (w, h2) = world();
    let mut c = insert_binding(&w, &h2);
    if commit_first {
        c.batch_execute("COMMIT").unwrap();
    }
    w.clock.set(C1);
    let first = engine(&w, memo0);
    let want_first = if commit_first { "1003" } else { "3" };
    let got = figure(&first, &w);
    let case = format!(
        "{} ({kind})",
        if commit_first { "control, committed before the first read" } else { "committed after" }
    );
    if got != want_first {
        wrong.push(format!("{case}: the first read gave {got}, not {want_first}"));
    }
    if !commit_first {
        c.batch_execute("COMMIT").unwrap();
    }
    w.clock.set(C2);
    let second = if kind == "fresh" { engine(&w, false) } else { first };
    let got = figure(&second, &w);
    if got != "1003" {
        wrong.push(format!("{case}: the second read gave {got}, not 1003 (the new definition, dated {STAMP})"));
    }
}

#[test]
fn a_binding_committed_after_its_stamp_is_seen_by_the_next_reads() {
    let mut wrong = Vec::new();
    for commit_first in [true, false] {
        for kind in ["fresh", "long-lived", "long-lived, memo 0"] {
            run(&mut wrong, commit_first, kind);
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
