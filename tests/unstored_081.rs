//! Engine 0.8.1, `keep_unstored` (datumesh-local 0.7.1, item 4): a read as of a past time stores nothing when the
//! engine does not store past reads, so the receipts it made (and the manifests of the slices it read) are lost, and a
//! computed receipt carries its issue time, so evaluating again gives another hash. A caller that shows the lineage
//! of such an answer gets them from `keep_unstored`, in memory: every input the answer cites, down to the stored
//! cells, is in it or held in the store. Nothing more is stored, and a read that stores keeps nothing.

mod common;

use std::collections::BTreeSet;

use common::*;
use datumesh_core::{Cell, Manifest, Receipt};
use datumesh_engine::{keep_unstored, ManifestPolicy};

const LEVEL: &str = "rates.example.org/station_level";
const TOTAL: &str = "calc.example.net/total";
const DOUBLE: &str = "calc.example.net/double";
const BOTH: &str = "calc.example.net/both";
const DAY: &str = "2016-11-20";
const STR: &str = r#"{"type":"string","valid":false}"#;
const DATE: &str = r#"{"type":"date","valid":false}"#;

/// total(d) = the sum of the levels of day d; double(d) = total(d) + total(d); both(d) = total(d) + double(d).
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(LEVEL, &[("d", DATE), ("station", STR)]);
    w.native_fn(TOTAL, &[LEVEL], &[("d", DATE)], |c, i, _| {
        let d = c.args["d"].scalar().unwrap().clone();
        let members = i.read_slice(LEVEL, &pattern(&[("d", bound(d)), ("station", open())]))?;
        Ok(sum(members.iter().map(|m| &m.input.value)))
    });
    w.native_fn(DOUBLE, &[TOTAL], &[("d", DATE)], |c, i, _| {
        let t = i.read(TOTAL, &args(&[("d", c.args["d"].scalar().unwrap().clone())]))?;
        Ok(add(&t, &t))
    });
    w.native_fn(BOTH, &[TOTAL, DOUBLE], &[("d", DATE)], |c, i, _| {
        let d = c.args["d"].scalar().unwrap().clone();
        let t = i.read(TOTAL, &args(&[("d", d.clone())]))?;
        let x = i.read(DOUBLE, &args(&[("d", d)]))?;
        Ok(add(&t, &x))
    });
    w
}

fn level(w: &World, station: &str) -> Cell {
    w.cell(LEVEL, &[("d", date(DAY)), ("station", text(station))])
}

/// [receipts, computed versions, member-set rows, manifests].
fn stored_rows(w: &World) -> [i64; 4] {
    [
        w.db().count("receipts"),
        w.db().count("computed_versions"),
        w.db().count("member_sets"),
        w.db().count("manifests"),
    ]
}

/// Levels a = 100 and b = 200 at the 10th, a corrected to 150 at the 12th; the clock at the 14th.
fn published(w: &World) {
    w.clock.set(&t(10, 0));
    w.publish(&level(w, "a"), "100", &t(10, 0));
    w.publish(&level(w, "b"), "200", &t(10, 0));
    w.clock.set(&t(12, 0));
    w.publish(&level(w, "a"), "150", &t(12, 0));
    w.clock.set(&t(14, 0));
}

#[test]
fn a_past_read_hands_over_its_whole_lineage_and_stores_nothing() {
    let w = world();
    published(&w);
    let e = w.engine_with(|b| b.manifests(ManifestPolicy::MemberSetOnly).store_past_reads(false));
    let both = w.cellref(BOTH, &[("d", date(DAY))]);
    let before = stored_rows(&w);
    let (answer, kept) = keep_unstored(|| e.get(&both, Some(&t(11, 0))).unwrap());
    let r = receipt_of(&answer);
    assert_eq!(r.value(), &num("900"), "300 + 600 as of the 11th");
    assert_eq!(stored_rows(&w), before, "a past read stores nothing");
    assert_eq!(kept.receipts.get(r.hash()), Some(&bytes_of(&answer)), "the answer's own receipt");
    // Every input, down to the stored levels: kept here or held in the store.
    let mut seen = BTreeSet::new();
    let mut todo = vec![r.clone()];
    let mut slices = 0;
    while let Some(r) = todo.pop() {
        for input in r.inputs() {
            if !seen.insert(input.clone()) {
                continue;
            }
            if input.starts_with("slice:") {
                let m = Manifest::from_json(kept.manifests.get(input).expect("the slice's manifest, kept")).unwrap();
                assert_eq!(m.members().len(), 2);
                for member in m.members() {
                    assert!(w.store.receipt(member).is_some(), "a stored member is held");
                }
                slices += 1;
                continue;
            }
            let bytes = match kept.receipts.get(input) {
                Some(b) => b.clone(),
                None => w.store.receipt(input).expect("an input not kept is held").into_owned(),
            };
            let inner = Receipt::from_json(&bytes).unwrap();
            assert_eq!(inner.hash(), input);
            todo.push(inner);
        }
    }
    assert_eq!(slices, 1, "the one slice total read");
    assert_eq!(r.inputs().len(), 2);
    for input in r.inputs() {
        assert!(kept.receipts.contains_key(input), "both computed inputs kept: {input}");
        assert!(w.store.receipt(input).is_none(), "and not stored: {input}");
    }

    // Asked again with nothing keeping: nothing kept, nothing stored, the same value.
    let again = e.get(&both, Some(&t(11, 0))).unwrap();
    assert_eq!(receipt_of(&again).value(), &num("900"));
    assert_eq!(stored_rows(&w), before);
    let ((), empty) = keep_unstored(|| {});
    assert!(empty.is_empty());
}

#[test]
fn a_current_read_keeps_nothing_and_nested_calls_both_get_it() {
    let w = world();
    published(&w);
    let e = w.engine_with(|b| b.manifests(ManifestPolicy::MemberSetOnly).store_past_reads(false));
    let both = w.cellref(BOTH, &[("d", date(DAY))]);
    let (now, kept) = keep_unstored(|| e.get(&both, None).unwrap());
    assert_eq!(receipt_of(&now).value(), &num("1050"));
    assert!(kept.is_empty(), "a current read stores what it made: nothing is handed over");
    assert!(w.store.receipt(receipt_of(&now).hash()).is_some());

    let total = w.cellref(TOTAL, &[("d", date(DAY))]);
    let ((inner, inner_kept), outer_kept) = keep_unstored(|| {
        let _ = e.get(&total, Some(&t(11, 0))).unwrap();
        keep_unstored(|| e.get(&both, Some(&t(11, 0))).unwrap())
    });
    let r = receipt_of(&inner);
    assert!(inner_kept.receipts.contains_key(r.hash()));
    assert!(outer_kept.receipts.contains_key(r.hash()), "the outer call gets the inner one's too");
    assert!(outer_kept.receipts.len() >= inner_kept.receipts.len());
    // Kept by the outer call only: on its own, total's past read made one receipt and read one slice.
    assert!(!outer_kept.manifests.is_empty());
}

#[test]
fn a_scenario_keeps_nothing() {
    let w = world();
    published(&w);
    let e = w.engine_with(|b| b.manifests(ManifestPolicy::MemberSetOnly).store_past_reads(false));
    let both = w.cellref(BOTH, &[("d", date(DAY))]);
    let o = datumesh_engine::Overrides::new()
        .value(w.cellref(LEVEL, &[("d", date(DAY)), ("station", text("b"))]), num("1"));
    let (_, kept) = keep_unstored(|| e.whatif(&both, Some(&t(11, 0)), &o, None));
    assert!(kept.is_empty(), "a scenario's values are its own: {kept:?}");
}
