//! The checks a question made anew are written also when it ends in an error (commit 54b514d; tests first, test writer's; not compiled or run).
//!
//! An engine WITHOUT `keep_at_limit`, as a mesh builds it. A total over many computed figures (40 balances, each of 800 steps; the total is the
//! min over them) is built in parts, each under a small fuel limit (10,000: about 12 balances fit in one question), and held. One recorded
//! cell is corrected so that no balance changes value (it is a row the balances read in the list and do not count). The parts are asked again,
//! so that all is held and checked; then the checks are made void as an update makes them (`mark = ''`, as `checks_moved_together.rs` p1c and
//! `keep_at_limit_held.rs` do): nothing but running the formulas again can prove a balance. Now the whole is asked again and again, each time by
//! a fresh engine.
//!
//! Before the change, a question that ended in `BudgetExceeded` threw the checks it had made away (the engine did not keep what a stop had
//! finished), so the count of good checks stayed the same for ever and the total was never answered. Now each stopped question leaves more good
//! checks than there were, the total is answered after a bounded number of asks with the right value, and no receipt and no version is written
//! for a figure whose value stood.

mod common;

use common::*;
use datumesh_engine::{Engine, EngineError};
use std::sync::Arc;

const ROW: &str = "rates.example.org/row";
const BAL: &str = "calc.example.net/bal";
const TOTAL: &str = "calc.example.net/total";
const ROWS: i64 = 20;
const DAYS: i64 = 40;
const FUEL: u64 = 10_000;
const COST: u64 = 800;

fn ext(rows: i64) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn n(v: i64) -> datumesh_core::Scalar {
    num(&v.to_string())
}

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(ROW, &[("id", &ext(ROWS))]);
    w.native_fn(BAL, &[ROW], &[("d", &ext(DAYS))], |c, i, b| {
        let d = int(c.args["d"].scalar().unwrap()) as i64;
        // The whole list is read; only rows 1 to 10 count, so a correction of a later row changes the list and not the value.
        let ms = i.read_slice(ROW, &pattern(&[("id", open())]))?;
        let total: i128 =
            ms.iter().filter(|m| int(m.args["id"].scalar().unwrap()) <= 10).map(|m| int(&m.input.value)).sum();
        b.charge(COST)?;
        Ok(num(&(total + d as i128).to_string()))
    });
    w.native_fn(TOTAL, &[BAL], &[], |_, i, _| {
        let mut lowest = i128::MAX;
        for d in 1..=DAYS {
            lowest = lowest.min(int(&i.read(BAL, &args(&[("d", n(d))]))?));
        }
        Ok(num(&lowest.to_string()))
    });
    for id in 1..=ROWS {
        w.publish(&w.cell(ROW, &[("id", n(id))]), &id.to_string(), &t(10, 0));
    }
    w
}

/// The total: the min over the balances, which is the first (rows 1 to 10 and a day of 1).
const ORACLE: i64 = 56;

/// An engine WITHOUT `keep_at_limit`, with the small fuel limit; a fresh one for each question.
fn small(w: &World) -> Arc<Engine> {
    w.engine_with(|b| b.fuel(FUEL))
}

fn stopped<T>(r: &Result<T, EngineError>) -> bool {
    matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. }))
}

/// The checks the store trusts (the mark a check is written with; an update makes it void).
fn good_checks(w: &World) -> i64 {
    w.db().client().query_one("SELECT count(*) FROM computed_checks WHERE mark ~ '^[2-9] '", &[]).unwrap().get(0)
}

fn rows_written(w: &World) -> (i64, i64) {
    (w.db().count("receipts"), w.db().count("computed_versions"))
}

/// The balances' receipts, as bytes, from an engine with plenty of fuel.
fn receipts(w: &World) -> Vec<Vec<u8>> {
    let e = w.engine();
    (1..=DAYS).map(|d| bytes_of(&e.get(&w.cellref(BAL, &[("d", n(d))]), None).unwrap())).collect()
}

fn value(a: &datumesh_engine::Answer) -> i64 {
    int(receipt_of(a).value()) as i64
}

#[test]
fn each_question_that_stops_leaves_more_checks_and_the_total_is_answered() {
    let w = world();
    // Built in parts, each part under the limit, then the total from the held parts, which are proved and not run.
    for d in 1..=DAYS {
        let r = small(&w).get(&w.cellref(BAL, &[("d", n(d))]), None);
        assert!(r.is_ok(), "part {d}: {r:?}");
    }
    let first = small(&w).get(&w.cellref(TOTAL, &[]), None).expect("the total from the held parts");
    assert_eq!(value(&first), ORACLE);

    // One recorded cell corrected, no balance changes value; the parts asked again, so that all is held and checked.
    w.publish(&w.cell(ROW, &[("id", n(15))]), "99", &t(11, 0));
    for d in 1..=DAYS {
        let r = small(&w).get(&w.cellref(BAL, &[("d", n(d))]), None);
        assert!(r.is_ok(), "part {d} again: {r:?}");
    }
    let again = small(&w).get(&w.cellref(TOTAL, &[]), None).expect("the total, every part held and checked");
    assert_eq!(value(&again), ORACLE);
    let held = receipts(&w);
    assert!(good_checks(&w) > 0, "the checks are there before the update spoils them");

    // The checks made void as an update makes them.
    w.db().client().batch_execute("UPDATE computed_checks SET mark = ''").unwrap();
    assert_eq!(good_checks(&w), 0, "every check is void");
    let written = rows_written(&w);

    // The whole asked again and again.
    let mut stops = 0;
    let mut answered = None;
    for ask in 1..=6 {
        let before = good_checks(&w);
        let r = small(&w).get(&w.cellref(TOTAL, &[]), None);
        if let Ok(a) = &r {
            answered = Some((ask, value(a)));
            break;
        }
        assert!(stopped(&r), "ask {ask}: {r:?}");
        stops += 1;
        let after = good_checks(&w);
        assert!(
            after > before,
            "ask {ask}: a question that ended in an error leaves more checks written ({before} before, {after} after)"
        );
    }
    assert!(stops >= 1, "the total does not fit under the limit: the test asks nothing otherwise");
    let (ask, got) = answered.expect("answered after a bounded number of asks (6)");
    assert_eq!(got, ORACLE, "the right value, at ask {ask}");
    assert_eq!(rows_written(&w), written, "no receipt and no version is written for a figure whose value stood");
    assert_eq!(receipts(&w), held, "the held receipts of the balances are unchanged");
}
