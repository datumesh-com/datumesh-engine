//! A definition dated BEFORE a figure was worked out, stored AFTER it (provisional test names). A figure is worked out; then a
//! binding of a name it rests on, dated before that moment (a definition fetched from another host with its `since`, or stored
//! late with a past date), is stored; every later current read must give the new definition's figure. Not a race: no
//! transaction is held open (tests/binding_race.rs holds the guard for that). The implementer proved the fault in the released
//! engines 0.7.1 and 0.8.1: the figure stays the old definition's (3, not 1003). Public API of those tags only (`World`,
//! `descriptor`, `put_descriptor`, a native function registered by its hash, `bind_name`, `engine_with`, `clock`), so the same
//! file runs on both tags and on the present tree.
//!
//! A stored cell s = 3; mid, by a name, = s + 0; top = mid + 0 (3). The new definition of the name is s + 1000 (top 1003).
//! Cases (every wrong answer is collected and listed at the end, as in signed_ahead.rs):
//!   1. the binding of the past that arrives later: a FRESH engine and the SAME long-lived engine read after it (with a memo and
//!      with `memo_capacity(0)`), the clock moved past the read;
//!   2. the control: a definition dated AFTER the read's as-of changes nothing for that as-of (a read as of the first read's
//!      time still gives 3, also after the clock moved past the definition), while a current read after the clock gives 1003.
//!
//! NOT WRITTEN, and why: a class rebound with a past date. The engine resolves no class (classes are resolved by the formula
//! runtime and the mesh from the store's class bindings, `resolve_class_binding`), so an engine test cannot ask for one: that case
//! belongs to datumesh-formula (a class method read through the runtime) and to the mesh's tests. And no SQLite run: the engine's
//! fixtures have only a PostgreSQL world (`World` on `PgStore`).

mod common;

use common::*;

const S: &str = "rates.example.org/s";
const MID: &str = "calc.example.net/mid";
const TOP: &str = "calc.example.net/top";
/// The new definition's date: before the clock of the first read.
const SINCE: &str = "2026-01-01T00:00:10.000000Z";
const C1: &str = "2026-01-01T00:00:15.000000Z";
const C2: &str = "2026-01-01T00:00:25.000000Z";
/// A date after the first read's clock, for the control.
const LATER: &str = "2026-01-01T00:00:20.000000Z";

/// s = 3; mid = s + 0 (bound at BIND_TX); top = mid + 0. The new definition of MID (s + 1000) is stored and registered, not
/// bound yet; its hash comes back.
fn world() -> (World, String) {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.native_fn(MID, &[S], &[], |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("0"))));
    w.native_fn(TOP, &[MID], &[], |_, i, _| Ok(add(&i.read(MID, &args(&[]))?, &num("0"))));
    w.publish(&w.cell(S, &[]), "3", &t(10, 0));
    let d = descriptor("native_test", "mid-v2", &[S], &[]);
    let h2 = w.store.put_descriptor(&d).unwrap();
    w.native.write().unwrap().register(h2.clone(), |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("1000"))));
    w.clock.set("2026-01-01T00:00:00.000000Z");
    (w, h2)
}

fn figure(e: &datumesh_engine::Engine, w: &World, asof: Option<&str>) -> String {
    match e.get(&w.cellref(TOP, &[]), asof) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("error: {e}"),
    }
}

fn engine(w: &World, memo0: bool) -> std::sync::Arc<datumesh_engine::Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

/// 1. A binding of the past that arrives later (no open transaction: `bind_name` records it at its own date).
#[test]
fn a_binding_of_the_past_that_arrives_later_is_seen_by_every_later_current_read() {
    let mut wrong = Vec::new();
    for memo0 in [false, true] {
        for kind in ["fresh", "long-lived"] {
            let (w, h2) = world();
            w.clock.set(C1);
            let first = engine(&w, memo0);
            let case = format!("{kind}, memo0 {memo0}");
            let a = figure(&first, &w, None);
            if a != "3" {
                wrong.push(format!("{case}: the first read gave {a}, not 3"));
            }
            w.store.bind_name(MID, &h2, SINCE).unwrap();
            w.clock.set(C2);
            let second = if kind == "fresh" { engine(&w, memo0) } else { first };
            let b = figure(&second, &w, None);
            if b != "1003" {
                wrong.push(format!("{case}: the read after the binding gave {b}, not 1003"));
            }
            // And once more, later still: not a matter of the instant.
            w.clock.set("2026-01-01T00:01:00.000000Z");
            let c = figure(&second, &w, None);
            if c != "1003" {
                wrong.push(format!("{case}: a later read gave {c}, not 1003"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// 2. The control: a definition dated after the read's as-of changes nothing for that as-of.
#[test]
fn a_definition_dated_after_the_asof_changes_nothing_for_that_asof() {
    let mut wrong = Vec::new();
    for kind in ["fresh", "long-lived"] {
        let (w, h2) = world();
        w.clock.set(C1);
        let first = engine(&w, true);
        let a = figure(&first, &w, Some(C1));
        if a != "3" {
            wrong.push(format!("{kind}: the read as of {C1} gave {a}, not 3"));
        }
        // Dated after the first read's time, stored at once.
        w.store.bind_name(MID, &h2, LATER).unwrap();
        w.clock.set(C2);
        let second = if kind == "fresh" { engine(&w, true) } else { first };
        let b = figure(&second, &w, Some(C1));
        if b != "3" {
            wrong.push(format!("{kind}: as of {C1}, after the later definition: {b}, not 3"));
        }
        let c = figure(&second, &w, None);
        if c != "1003" {
            wrong.push(format!("{kind}: a current read after the definition's date: {c}, not 1003"));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
