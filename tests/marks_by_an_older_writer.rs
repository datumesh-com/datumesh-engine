//! A version written by a program older than store 0.7.4, or by any plain SQL, writes no row of `function_marks` by itself. A
//! question as of a named time is judged by that table: without the row, a figure held over a whole list is given for a time
//! at which a new cell already answered. No `where` here: a sum over a whole recorded list, and a figure above it.
//!
//! The sum is worked out now; then a NEW cell of the function is written with plain SQL, its tx between the first rows and
//! now, `seq` by default, `recorded` left out or equal to the tx, the order trigger on (it is a cell of its own, so nothing
//! refuses it). Asked as of a time between that and now the new cell is in the sum, and as of before it, it is not. Each kind
//! of engine is the first asked in a world of its own, and each figure alone: they share a store, and one would mend the next.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::Scalar;
use datumesh_engine::{Answer, Engine};

const ITEM: &str = "rates.example.org/item";
const SUM: &str = "calc.example.net/sum_all";
const UP: &str = "calc.example.net/above";

/// item(id) recorded: 1 from the 1st of March, 2 from the 2nd.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(ITEM, &[("id", number_arg())]);
    w.native_fn(SUM, &[ITEM], &[], |_, i, _| {
        let ms = i.read_slice(ITEM, &pattern(&[("id", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w.native_fn(UP, &[SUM], &[], |_, i, _| i.read(SUM, &args(&[])));
    w.publish(&w.cell(ITEM, &[("id", num("1"))]), "1", &t(1, 0));
    w.publish(&w.cell(ITEM, &[("id", num("2"))]), "2", &t(2, 0));
    w
}

fn value(e: &Engine, w: &World, f: &str, asof: Option<&str>) -> Result<Scalar, String> {
    match e.get(&w.cellref(f, &[]), asof) {
        Ok(a @ Answer::Receipt(_)) => Ok(receipt_of(&a).value().clone()),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn a_new_cell_written_by_an_older_program_is_in_the_sum_as_of_after_it() {
    let mut wrong = Vec::new();
    for figure in [UP, SUM] {
        for names_recorded in [false, true] {
            for first in 0..3 {
                let w = world();
                let (long, bare) = (w.engine(), w.engine_with(|b| b.memo_capacity(0)));
                let engines = || -> Vec<(&'static str, Arc<Engine>)> {
                    let mut all = vec![
                        ("the long-lived engine", long.clone()),
                        ("the engine with memory 0", bare.clone()),
                        ("a fresh engine", w.engine()),
                    ];
                    all.rotate_left(first);
                    all
                };
                for (who, e) in engines() {
                    assert_eq!(value(&e, &w, figure, None), Ok(num("3")), "setup: {who}, worked out now");
                }
                let cell = w.cell(ITEM, &[("id", num("3"))]);
                let (id, tx) = (cell.id(), t(10, 0));
                let hash = w.store.put_receipt(&w.sign_stored(&cell, num("100"), &tx, &tx)).unwrap();
                let statement = if names_recorded {
                    "INSERT INTO versions (cell_id, tx, tx_at, receipt_hash, recorded)
                     VALUES ($1, $2, $2::text::timestamptz, $3, $2)"
                } else {
                    "INSERT INTO versions (cell_id, tx, tx_at, receipt_hash) VALUES ($1, $2, $2::text::timestamptz, $3)"
                };
                w.db().client().execute(statement, &[&id, &tx, &hash]).unwrap();
                w.notify(&id);
                for (asof, want) in [
                    (Some(t(15, 0)), "103"),
                    (Some(t(10, 0)), "103"),
                    (Some("2024-03-09T23:59:59.999999Z".to_string()), "3"),
                    (Some(t(5, 0)), "3"),
                    (None, "103"),
                ] {
                    for (who, e) in engines() {
                        let got = value(&e, &w, figure, asof.as_deref());
                        if got != Ok(num(want)) {
                            wrong.push(format!(
                                "{figure} as of {asof:?}: {who} (order {first}, recorded named: {names_recorded}): {got:?}, not {want}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
