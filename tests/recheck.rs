//! Engine, `Engine::recheck(&self, cells: &[Cell], asof: Option<&str>) -> Result<Vec<Rechecked>, EngineError>` (BRIEF-check-figures.md,
//! call 8 and the engine's side of cases 1 to 5; track 1, 25 Dec; test writer's; written before the source; names provisional; not compiled or
//! run). One `Rechecked { cell, today, recalculated, starts_at: Option<Box<Rechecked>> }` for each cell in the order given. `today` is what a new
//! process would give (held figures, checks and all, writing nothing), `recalculated` what is worked out from the recorded cells and definitions alone: no
//! held figure, check, mark or memory at any depth. `Outcome` is `Value(Scalar)`, `None(Option<Fault>)` or `Refused(EngineError)`; `differs()`
//! says whether both are known and unequal; a `Refused` on either side is never a difference.
//!
//! 1. a good home (many shapes) after the figures were held, and after inputs changed with nobody asking again: no difference;
//! 2. a home spoiled by hand (a receipt signed with a wrong value for a computed cell, put in with a good check): `get` gives the wrong value;
//!    the call names it with both values, and a figure made from it is named too, with `starts_at` the spoiled one;
//! 3. the fault of 0.7.1, its store state written by hand: a figure kept over the move of `a` whose check names only the old functions
//!    (a home made by 0.7.1: its check has the old mark and is not trusted: `get` is right, no difference); the same row with a good mark: `get`
//!    is wrong and the call names it. (The home really made by the published 0.7.1 is the local file's;)
//! 4. it writes nothing (every table's rows, and the checks' own columns, before and after, also after a difference), and two calls give the
//!    same;
//! 5. not comparable, never a difference: over the limit of steps when worked out in one go, a permission gone, a function that reads its own
//!    as-of;
//! 8. an engine whose memo holds old values (an input changed beneath it, the engine not told): both halves give the new value.
//!
//! Left out, said plainly: the recalculated half's statements ("no statement on `computed_versions` or `computed_checks`") cannot be counted through the
//! call as given, since the `today` half reads those tables in the same call; a way to ask the recalculated half alone would let a wire count show it.
//! The two levels above an `otherwise` (case 3) is not repeated here; k15 of kept_figure_new_input.rs holds the shape.

mod common;

use common::*;
use datumesh_core::{Cell, ReceiptBuilder};
use datumesh_engine::{Clock, Engine, EngineError, Outcome, Rechecked};
use datumesh_store::Lineage;

const ROW: &str = "rates.example.org/row";
const F: &str = "calc.example.net/f";
const G: &str = "calc.example.net/g";
const SA: &str = "rates.example.org/sa";
const SB: &str = "rates.example.org/sb";
const SC: &str = "rates.example.org/sc";
const TOP: &str = "calc.example.net/top";
const SUMF: &str = "calc.example.net/sumf";
const FAULTY: &str = "calc.example.net/faulty";
const SAFE: &str = "calc.example.net/safe";
const ABOVE: &str = "calc.example.net/above";
const ABOVE2: &str = "calc.example.net/above2";
const ABOVE3: &str = "calc.example.net/above3";
const LK: &str = "calc.example.net/lk";
const MV: &str = "calc.example.net/mv";
const CHAINB: &str = "calc.example.net/chainb";
const BIGF: &str = "calc.example.net/bigf";
const OWN: &str = "calc.example.net/own";
const HEAVY: &str = "calc.example.net/heavy";
const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;
const R1: &str = "https://rates.example.org/licences/restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";
const N: usize = 6;
const LINKS: usize = 40;
/// The small fuel of c11: a link's movement charges a tenth of it.
const SMALL_FUEL: u64 = 1_000;

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(ROW, &[("a", &ext(N))]);
    for (f, k) in [(SA, "ka"), (SB, "kb"), (SC, "kc")] {
        w.stored_fn(f, &[(k, ONE)]);
    }
    w.native_fn(F, &[ROW], &[("a", &ext(N))], |c, i, _| {
        let v = i.read(ROW, &args(&[("a", c.args["a"].scalar().unwrap().clone())]))?;
        Ok(add(&v, &v))
    });
    w.native_fn(G, &[F], &[("a", &ext(N))], |c, i, _| {
        Ok(add(&i.read(F, &args(&[("a", c.args["a"].scalar().unwrap().clone())]))?, &num("1")))
    });
    // if sa = 1 then sb else sc
    w.native_fn(TOP, &[SA, SB, SC], &[], |_, i, _| {
        if int(&i.read(SA, &args(&[("ka", num("1"))]))?) == 1 {
            i.read(SB, &args(&[("kb", num("1"))]))
        } else {
            i.read(SC, &args(&[("kc", num("1"))]))
        }
    });
    // a list of worked-out cells, summed; a chain above
    w.native_fn(SUMF, &[F], &[], |_, i, _| {
        let ms = i.read_slice(F, &pattern(&[("a", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    // otherwise over a figure that faults, and two levels above
    w.native_fn(FAULTY, &[SA], &[], |_, i, _| {
        if int(&i.read(SA, &args(&[("ka", num("1"))]))?) == 0 {
            Err(datumesh_engine::EvalError::Fault(datumesh_core::Fault::Absent))
        } else {
            Ok(num("5"))
        }
    });
    w.native_fn(SAFE, &[FAULTY, SB], &[], |_, i, _| match i.read(FAULTY, &args(&[])) {
        Err(datumesh_engine::EvalError::Fault(_)) => i.read(SB, &args(&[("kb", num("1"))])),
        other => other,
    });
    w.native_fn(ABOVE, &[SAFE], &[], |_, i, _| i.read(SAFE, &args(&[])));
    w.native_fn(ABOVE2, &[ABOVE], &[], |_, i, _| i.read(ABOVE, &args(&[])));
    w.native_fn(ABOVE3, &[ABOVE2], &[], |_, i, _| i.read(ABOVE2, &args(&[])));
    // a function that reads its own as-of, and a heavy one
    let h = w.native_fn(OWN, &[SB], &[], |_, i, _| {
        let v = i.read(SB, &args(&[("kb", num("1"))]))?;
        Ok(if i.asof() > t(15, 0) { add(&v, &num("1000")) } else { v })
    });
    w.native.write().unwrap().set_asof_dependent(h);
    w.native_fn(HEAVY, &[SB], &[], |_, i, b| {
        let v = i.read(SB, &args(&[("kb", num("1"))]))?;
        b.charge(500)?;
        Ok(v)
    });
    // c11: a chain of links that reads the link below FIRST, each with a movement of its own charging 100 (a tenth of the small fuel).
    w.native_fn(MV, &[SB], &[("n", &ext(LINKS))], |c, i, b| {
        let v = i.read(SB, &args(&[("kb", num("1"))]))?;
        b.charge(100)?;
        Ok(add(&v, c.args["n"].scalar().unwrap()))
    });
    w.native_fn(LK, &[LK, MV], &[("n", &ext(LINKS))], |c, i, _| {
        let n = int(c.args["n"].scalar().unwrap());
        let below = if n == 1 { num("0") } else { i.read(LK, &args(&[("n", num(&(n - 1).to_string()))]))? };
        Ok(add(&below, &i.read(MV, &args(&[("n", num(&n.to_string()))]))?))
    });
    // A chain charged BEFORE its read, and one figure that alone needs more than the small fuel.
    w.native_fn(CHAINB, &[CHAINB, SB], &[("n", &ext(LINKS))], |c, i, b| {
        b.charge(100)?;
        let n = int(c.args["n"].scalar().unwrap());
        let below = if n == 1 {
            i.read(SB, &args(&[("kb", num("1"))]))?
        } else {
            i.read(CHAINB, &args(&[("n", num(&(n - 1).to_string()))]))?
        };
        Ok(add(&below, &num("1")))
    });
    w.native_fn(BIGF, &[SB], &[], |_, i, b| {
        let v = i.read(SB, &args(&[("kb", num("1"))]))?;
        b.charge(3 * SMALL_FUEL)?;
        Ok(v)
    });
    w
}

fn fig(w: &World, f: &str, a: Option<usize>) -> Cell {
    match a {
        Some(a) => w.cell(f, &[("a", num(&a.to_string()))]),
        None => w.cell(f, &[]),
    }
}

fn put(w: &World, f: &str, k: &str, v: &str, tx: &str) -> String {
    w.publish(&w.cell(f, &[(k, num("1"))]), v, tx)
}

/// Everything the good home has: rows, f(a), g(a), the `if`, the list sum, the otherwise chain.
fn good_home(w: &World) -> Vec<Cell> {
    for a in 1..=N {
        w.publish(&w.cell(ROW, &[("a", num(&a.to_string()))]), &a.to_string(), &t(10, 0));
    }
    put(w, SA, "ka", "1", &t(10, 1));
    put(w, SB, "kb", "10", &t(10, 2));
    put(w, SC, "kc", "10", &t(10, 3));
    let mut cells: Vec<Cell> = Vec::new();
    for a in 1..=N {
        cells.push(fig(w, F, Some(a)));
        cells.push(fig(w, G, Some(a)));
    }
    cells.extend([fig(w, TOP, None), fig(w, SUMF, None), fig(w, SAFE, None), fig(w, ABOVE, None)]);
    cells
}

fn hold(w: &World, cells: &[Cell]) {
    let e = w.engine();
    for c in cells {
        let r =
            datumesh_core::CellRef { ns: c.ns.clone(), fn_name: c.fn_name.clone(), args: c.args.clone(), asof: None };
        e.get(&r, None).unwrap();
    }
}

fn value_of(w: &World, c: &Cell) -> String {
    let r = datumesh_core::CellRef { ns: c.ns.clone(), fn_name: c.fn_name.clone(), args: c.args.clone(), asof: None };
    match w.engine().get(&r, None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
        other => format!("{other:?}"),
    }
}

fn differs(figs: &[Rechecked]) -> Vec<String> {
    figs.iter()
        .filter(|f| f.differs())
        .map(|f| format!("{}: today {:?}, recalculated {:?}", f.cell.id(), f.today, f.recalculated))
        .collect()
}

fn text(o: &Outcome) -> String {
    match o {
        Outcome::Value(v) => v.lexical().to_string(),
        other => format!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------------------------------------------------------- 1

/// 1. A good home: no difference, right after holding, and after inputs changed with nobody asking again (the held figure is old, today's
///    answer is worked out again: not a difference).
#[test]
fn c1_a_good_home_has_no_difference() {
    let w = world();
    let cells = good_home(&w);
    hold(&w, &cells);
    let e = w.engine();
    let figs = e.recheck(&cells, None).unwrap();
    assert_eq!(figs.len(), cells.len(), "one for each cell, in the order given");
    for (f, c) in figs.iter().zip(&cells) {
        assert_eq!(&f.cell, c, "in the order given");
    }
    assert_eq!(differs(&figs), Vec::<String>::new(), "right after holding");
    // Inputs change and nobody asks again.
    w.publish(&w.cell(ROW, &[("a", num("2"))]), "50", &t(11, 0));
    put(&w, SC, "kc", "99", &t(11, 1));
    put(&w, SA, "ka", "2", &t(11, 2));
    let figs = w.engine().recheck(&cells, None).unwrap();
    assert_eq!(differs(&figs), Vec::<String>::new(), "after inputs changed and nobody asked again");
    let top = figs.iter().find(|f| f.cell == fig(&w, TOP, None)).unwrap();
    assert_eq!(
        (text(&top.today), text(&top.recalculated)),
        ("99".to_string(), "99".to_string()),
        "today is worked out again, not the held 10"
    );
}

// ---------------------------------------------------------------------------------------------------------------------------- 2

/// A home with f(5) spoiled by hand (a receipt with 999 put in with a good check) and g(5) made from it. Returns the world and the two cells.
fn spoiled_home() -> (World, Cell, Cell) {
    let w = world();
    let mut hashes = Vec::new();
    for a in 1..=N {
        hashes.push(w.publish(&w.cell(ROW, &[("a", num(&a.to_string()))]), &a.to_string(), &t(10, 0)));
    }
    // f(6), made honestly, shows the receipt's shape; f(5) is signed with a wrong value and put in with a good check.
    let good = w
        .engine()
        .get(
            &datumesh_core::CellRef {
                ns: CALC.into(),
                fn_name: "f".into(),
                args: args(&[("a", num("6"))]),
                asof: None,
            },
            None,
        )
        .unwrap();
    let r6 = receipt_of(&good);
    let c5 = fig(&w, F, Some(5));
    let spoiled = ReceiptBuilder::new()
        .cell(c5.clone())
        .value(num("999"))
        .valid(r6.valid().clone())
        .asof(r6.asof())
        .tx(r6.tx())
        .issued(r6.issued())
        .publisher(r6.publisher())
        .signer_host(r6.signer_host())
        .inputs([hashes[4].clone()])
        .licence(r6.licence())
        .summary("f(5).")
        .sign(&key_for(MESH))
        .unwrap();
    let h = w.store.put_receipt(&receipt_json(&spoiled)).unwrap();
    let fn_row = c5_row_fn(&w);
    let lineage = Lineage {
        fns: vec![fn_row.clone()],
        names: vec![ROW.to_string()],
        name_fns: vec![fn_row],
        hosts: vec![RATES.to_string()],
        input_licences: vec!["CC-BY-4.0".to_string()],
    };
    let horizon = w.store.seq_horizon().unwrap();
    w.store.put_computed_checked(&c5.id(), r6.tx(), &h, &lineage, (horizon, &w.clock.now())).unwrap();
    assert_eq!(value_of(&w, &c5), "999", "setup: get gives the wrong value");
    // g(5), made from the spoiled figure by an honest engine, holds 1000.
    let g5 = fig(&w, G, Some(5));
    assert_eq!(value_of(&w, &g5), "1000", "setup: the figure above it is made from the spoiled one");
    (w, c5, g5)
}

/// 2. Spoiled by hand: a receipt with a wrong value for f(5) put in with a good check. `get` is wrong; the call names it, and g(5), made from
///    it, with `starts_at` the spoiled one.
#[test]
fn c2_a_home_spoiled_by_hand_is_named_with_starts_at() {
    let (w, c5, g5) = spoiled_home();
    let figs = w.engine().recheck(&[c5.clone(), g5.clone(), fig(&w, F, Some(1))], None).unwrap();
    let (f5, g5f, f1) = (&figs[0], &figs[1], &figs[2]);
    assert!(f5.differs(), "the spoiled figure is named: {f5:?}");
    assert_eq!((text(&f5.today), text(&f5.recalculated)), ("999".to_string(), "10".to_string()), "both values");
    assert!(g5f.differs(), "the figure made from it is named too: {g5f:?}");
    assert_eq!((text(&g5f.today), text(&g5f.recalculated)), ("1000".to_string(), "11".to_string()));
    assert_eq!(g5f.starts_at.as_ref().map(|l| l.cell.clone()), Some(c5), "`starts_at` is the spoiled one");
    assert!(!f1.differs(), "and an untouched figure is not named");
}

/// The function hash of `row`.
fn c5_row_fn(w: &World) -> String {
    w.cell(ROW, &[("a", num("1"))]).fn_hash
}

// ---------------------------------------------------------------------------------------------------------------------------- 3

/// The store state of the fault of 0.7.1 written by hand: `top = if sa = 1 then sb else sc`; a 1, b 10, c 10; then a 2 (the figure kept: its
/// receipt still cites the old a and b, its check names only sa and sb, born after a 2); then c 99. Returns the cell.
fn kept_over_the_move(w: &World) -> Cell {
    let ha1 = put(w, SA, "ka", "1", &t(10, 1));
    let hb = put(w, SB, "kb", "10", &t(10, 2));
    put(w, SC, "kc", "10", &t(10, 3));
    let top = fig(w, TOP, None);
    let kept = ReceiptBuilder::new()
        .cell(top.clone())
        .value(num("10"))
        .valid(datumesh_core::Args::new())
        .asof(t(10, 3))
        .tx(t(10, 3))
        .issued(t(10, 3))
        .publisher(CALC)
        .signer_host(MESH)
        .inputs([ha1, hb])
        .licence("CC-BY-4.0")
        .summary("top.")
        .sign(&key_for(MESH))
        .unwrap();
    let h = w.store.put_receipt(&receipt_json(&kept)).unwrap();
    let (fa, fb) = (w.cell(SA, &[("ka", num("1"))]).fn_hash, w.cell(SB, &[("kb", num("1"))]).fn_hash);
    let mut fns = vec![fa.clone(), fb.clone()];
    fns.sort();
    let lineage = Lineage {
        fns,
        names: vec![SA.to_string(), SB.to_string()],
        name_fns: vec![fa, fb],
        hosts: vec![RATES.to_string()],
        input_licences: vec!["CC-BY-4.0".to_string(); 2],
    };
    // The figure was first worked out BEFORE a became 2 (born at the horizon then), and only its check moved afterwards (the store's own
    // move keeps the mark good): planted born after a = 2 the engine would see that the cited a has another value and work it out anew.
    let h1 = w.store.seq_horizon().unwrap();
    w.store.put_computed_checked(&top.id(), &t(10, 3), &h, &lineage, (h1, &t(10, 4))).unwrap();
    put(w, SA, "ka", "2", &t(11, 0));
    let h2 = w.store.seq_horizon().unwrap();
    w.store.record_checked(&top.id(), &t(10, 3), &t(10, 3), h2, &w.clock.now()).unwrap();
    put(w, SC, "kc", "99", &t(11, 1));
    top
}

/// 3a. A home made by 0.7.1 (its check has the old mark, and is not trusted): `get` is right, the call names nothing.
#[test]
fn c3a_the_check_of_an_old_home_is_not_trusted_and_nothing_differs() {
    let w = world();
    let top = kept_over_the_move(&w);
    w.db().client().batch_execute("UPDATE computed_checks SET mark = ''").unwrap();
    assert_eq!(value_of(&w, &top), "99", "get walks the version and works it out again");
    let figs = w.engine().recheck(&[top], None).unwrap();
    assert_eq!(differs(&figs), Vec::<String>::new());
}

/// 3b. The same row with a good mark: `get` is wrong (10) and the call names it.
#[test]
fn c3b_a_good_mark_on_the_old_row_is_named() {
    let w = world();
    let top = kept_over_the_move(&w);
    assert_eq!(value_of(&w, &top), "10", "setup: with a good mark get is wrong, as 0.7.1's was");
    let figs = w.engine().recheck(&[top], None).unwrap();
    assert!(figs[0].differs(), "{:?}", figs[0]);
    assert_eq!((text(&figs[0].today), text(&figs[0].recalculated)), ("10".to_string(), "99".to_string()));
}

// ---------------------------------------------------------------------------------------------------------------------------- 4

fn snapshot(w: &World) -> Vec<String> {
    let mut out: Vec<String> =
        ["receipts", "versions", "computed_versions", "computed_checks", "manifests", "function_marks", "cells"]
            .iter()
            .map(|t| format!("{t}: {}", w.db().count(t)))
            .collect();
    let checks = w
        .db()
        .client()
        .query("SELECT cell_id || '|' || tx || '|' || checked_seq || '|' || checked_recorded || '|' || mark FROM computed_checks ORDER BY 1", &[])
        .unwrap();
    out.extend(checks.iter().map(|r| r.get::<_, String>(0)));
    out
}

/// 4. It writes nothing, also after a difference, and two calls give the same.
#[test]
fn c4_it_writes_nothing_and_two_calls_agree() {
    let w = world();
    let top = kept_over_the_move(&w);
    for a in 1..=N {
        w.publish(&w.cell(ROW, &[("a", num(&a.to_string()))]), &a.to_string(), &t(10, 0));
    }
    let mut cells: Vec<Cell> = (1..=N).flat_map(|a| [fig(&w, F, Some(a)), fig(&w, G, Some(a))]).collect();
    hold(&w, &cells);
    cells.push(top);
    let before = snapshot(&w);
    let first = w.engine().recheck(&cells, None).unwrap();
    assert!(!differs(&first).is_empty(), "setup: a difference is there");
    let after = snapshot(&w);
    assert_eq!(before, after, "every table's rows and the checks' columns, before and after, with a difference");
    let second = w.engine().recheck(&cells, None).unwrap();
    assert_eq!(format!("{first:?}"), format!("{second:?}"), "two calls give the same");
    assert_eq!(snapshot(&w), before);
}

// ---------------------------------------------------------------------------------------------------------------------------- 5

/// 5. Not comparable, never a difference: over the limit when worked out in one go; a permission gone; a function that reads its own as-of.
#[test]
fn c5_what_cannot_be_compared_is_not_a_difference() {
    let w = world();
    let cells = good_home(&w);
    hold(&w, &cells);
    let heavy = fig(&w, HEAVY, None);
    let own = fig(&w, OWN, None);
    hold(&w, &[heavy.clone(), own.clone()]);
    // Over the limit: an engine with a small fuel works the heavy figure out anew and cannot; today it is held.
    let small = w.engine_with(|b| b.fuel(100));
    let figs = small.recheck(std::slice::from_ref(&heavy), None).unwrap();
    eprintln!("recheck: over the limit: {:?}", figs[0]);
    assert!(!figs[0].differs(), "over the limit is not a difference");
    // A function that reads its own as-of.
    let figs = w.engine().recheck(std::slice::from_ref(&own), None).unwrap();
    eprintln!("recheck: own as-of: {:?}", figs[0]);
    assert!(!figs[0].differs(), "a function that reads its own as-of is not a difference");
    // A permission gone: f(1) over a restricted leaf, declared, then the declaration vanishes.
    let v = world();
    v.publish_licensed(&v.cell(ROW, &[("a", num("1"))]), "7", &t(10, 0), R1);
    v.declare(CALC, &format!(r#"{{"{F}":[{{"licence":"{R1}","valid_from":"{FROM}"}}]}}"#));
    let f1 = fig(&v, F, Some(1));
    hold(&v, std::slice::from_ref(&f1));
    v.declare(CALC, r#"{"calc.example.net/unused":[{"licence":"https://rates.example.org/licences/restricted","valid_from":"2020-01-01T00:00:00.000000Z"}]}"#);
    let figs = v.engine().recheck(&[f1], None).unwrap();
    eprintln!("recheck: permission gone: {:?}", figs[0]);
    assert!(!figs[0].differs(), "a permission gone is not a difference");
    assert!(
        matches!(figs[0].recalculated, Outcome::Refused(EngineError::Unlicensed { .. }))
            || matches!(figs[0].today, Outcome::Refused(_)),
        "{:?}",
        figs[0]
    );
}

// ---------------------------------------------------------------------------------------------------------------------------- 8

/// 8. An engine whose memo holds old values (an input changed beneath it and the engine not told): both halves give the new value.
#[test]
fn c8_a_memo_filled_with_old_values_changes_nothing() {
    let w = world();
    let cells = good_home(&w);
    let store: std::sync::Arc<dyn datumesh_store::Store + Send + Sync> = w.store.clone();
    // An engine that is NOT registered in the world, so `publish` does not tell it.
    let e = std::sync::Arc::new(
        Engine::builder(store, MESH)
            .signing_key(key_for(MESH))
            .clock(std::sync::Arc::new(w.clock.clone()))
            .runtime(std::sync::Arc::new(SharedNative(w.native.clone())))
            .build()
            .unwrap(),
    );
    for c in &cells {
        let r =
            datumesh_core::CellRef { ns: c.ns.clone(), fn_name: c.fn_name.clone(), args: c.args.clone(), asof: None };
        e.get(&r, None).unwrap();
    }
    put(&w, SC, "kc", "99", &t(11, 1));
    put(&w, SA, "ka", "2", &t(11, 2));
    w.publish(&w.cell(ROW, &[("a", num("3"))]), "70", &t(11, 3));
    let figs = e.recheck(&cells, None).unwrap();
    assert_eq!(differs(&figs), Vec::<String>::new(), "the old memo is not what either half gives");
    let top = figs.iter().find(|f| f.cell == fig(&w, TOP, None)).unwrap();
    assert_eq!((text(&top.today), text(&top.recalculated)), ("99".to_string(), "99".to_string()));
    let f3 = figs.iter().find(|f| f.cell == fig(&w, F, Some(3))).unwrap();
    assert_eq!((text(&f3.today), text(&f3.recalculated)), ("140".to_string(), "140".to_string()));
}

// ---------------------------------------------------------------------------------------------------------------------------- the recalculated half alone

/// `Engine::recheck_recalculated_only(&Cell, asof: &str) -> Result<Outcome, EngineError>` (native-test): the second way asked alone. With every
/// figure held at every depth (an `if`, a list of worked-out cells, a chain), no statement of the call names `computed_versions`,
/// `computed_checks`, `member_sets`, `manifest`, `edges` or `slice_edges`: the promise the whole command rests on.
#[test]
fn c9_the_recalculated_half_alone_never_touches_what_is_held() {
    let w = world();
    let cells = good_home(&w);
    hold(&w, &cells);
    let wire = common::wire::Wire::start(&w.db().config);
    let store: std::sync::Arc<dyn datumesh_store::Store + Send + Sync> = std::sync::Arc::new(wire.store());
    let e = std::sync::Arc::new(
        Engine::builder(store, MESH)
            .signing_key(key_for(MESH))
            .clock(std::sync::Arc::new(w.clock.clone()))
            .runtime(std::sync::Arc::new(SharedNative(w.native.clone())))
            .build()
            .unwrap(),
    );
    let asof = w.clock.now();
    wire.take();
    for c in &cells {
        let o = e.recheck_recalculated_only(c, &asof).unwrap_or_else(|err| panic!("{}: {err:?}", c.id()));
        assert!(matches!(o, Outcome::Value(_)), "{} recalculated: {o:?}", c.id());
    }
    let sql = wire.take();
    for table in ["computed_versions", "computed_checks", "member_sets", "manifest", "edges", "slice_edges"] {
        assert_eq!(
            common::wire::matching(&sql, table),
            0,
            "a statement names {table}: {:#?}",
            sql.keys().filter(|s| s.contains(table)).collect::<Vec<_>>()
        );
    }
    assert!(!sql.is_empty(), "the call reads the recorded cells");
}

/// The same call on the spoiled f(5) and on g(5): 10 and 11.
#[test]
fn c9b_the_recalculated_half_alone_on_a_spoiled_home_gives_the_right_values() {
    let (w, c5, g5) = spoiled_home();
    let asof = w.clock.now();
    let e = w.engine();
    assert_eq!(text(&e.recheck_recalculated_only(&c5, &asof).unwrap()), "10");
    assert_eq!(text(&e.recheck_recalculated_only(&g5, &asof).unwrap()), "11");
}

// ---------------------------------------------------------------------------------------------------------------------------- the fault two above an otherwise

/// Hand-writes a computed version of `cell` with `value`, citing `inputs`, and a check that names `lineage` (the mark is good: it is the
/// store's own write).
fn plant(
    w: &World,
    cell: &Cell,
    value: &str,
    inputs: Vec<String>,
    like: &datumesh_core::Receipt,
    lineage: &Lineage,
) -> String {
    let receipt = ReceiptBuilder::new()
        .cell(cell.clone())
        .value(num(value))
        .valid(like.valid().clone())
        .asof(like.asof())
        .tx(like.tx())
        .issued(like.issued())
        .publisher(like.publisher())
        .signer_host(like.signer_host())
        .inputs(inputs)
        .licence(like.licence())
        .summary("planted")
        .sign(&key_for(MESH))
        .unwrap();
    let h = w.store.put_receipt(&receipt_json(&receipt)).unwrap();
    let horizon = w.store.seq_horizon().unwrap();
    w.store.put_computed_checked(&cell.id(), like.tx(), &h, lineage, (horizon, &w.clock.now())).unwrap();
    h
}

/// q over p over d = otherwise(e, b); e faults while sa = 0. a bad (0), b 10: d, p, q are 10; then a good (1): they must be 5. The store state of
/// the fault written by hand: the checks of p and q name only b (e faulted when p was made, and a fault leaves no trace), their marks are good.
/// What the real programs did (0.7.1 and the second build): d and p asked directly are RIGHT (p's held version is trusted only if its input d
/// is held too, and a figure that caught a fault is never held, so p is worked out again); only q stays wrong (its input p is held with a
/// check that looks good). So the call names q (today 10, recalculated 5) and not p or d, and `starts_at` of q is None: nothing below q is served wrong,
/// the fault is in q's own held version. To keep "the lowest is not the top one" for this kind of fault, r above q is planted the same way:
/// r differs and `r.starts_at` is q.
#[test]
fn c10_a_fault_two_levels_above_an_otherwise_is_named_with_the_starts_at_that_differs() {
    let w = world();
    put(&w, SA, "ka", "0", &t(10, 1));
    put(&w, SB, "kb", "10", &t(10, 2));
    let d = fig(&w, SAFE, None);
    assert_eq!(value_of(&w, &d), "10", "setup: d, made while e faulted");
    let rd = datumesh_core::Receipt::from_json(
        &w.store
            .receipt(
                &w.engine()
                    .get(
                        &datumesh_core::CellRef {
                            ns: d.ns.clone(),
                            fn_name: d.fn_name.clone(),
                            args: d.args.clone(),
                            asof: None,
                        },
                        None,
                    )
                    .map(|a| receipt_of(&a).hash().to_string())
                    .unwrap(),
            )
            .unwrap(),
    )
    .unwrap();
    put(&w, SA, "ka", "1", &t(11, 0));
    let fn_b = w.cell(SB, &[("kb", num("1"))]).fn_hash;
    let b_only = Lineage {
        fns: vec![fn_b.clone()],
        names: vec![SB.to_string()],
        name_fns: vec![fn_b],
        hosts: vec![RATES.to_string()],
        input_licences: vec!["CC-BY-4.0".to_string()],
    };
    let (p, q, r) = (fig(&w, ABOVE, None), fig(&w, ABOVE2, None), fig(&w, ABOVE3, None));
    let hp = plant(&w, &p, "10", vec![rd.hash().to_string()], &rd, &b_only);
    let hq = plant(&w, &q, "10", vec![hp], &rd, &b_only);
    plant(&w, &r, "10", vec![hq], &rd, &b_only);
    assert_eq!(value_of(&w, &q), "10", "setup: with a good mark get of q is wrong");
    let figs = w.engine().recheck(&[r.clone(), q.clone(), p.clone(), d.clone()], None).unwrap();
    assert!(figs[0].differs(), "r is named: {:?}", figs[0]);
    assert!(figs[1].differs(), "q is named: {:?}", figs[1]);
    assert_eq!((text(&figs[1].today), text(&figs[1].recalculated)), ("10".to_string(), "5".to_string()));
    assert!(!figs[2].differs(), "p is not: {:?}", figs[2]);
    assert!(!figs[3].differs(), "d is not: {:?}", figs[3]);
    assert!(figs[1].starts_at.is_none(), "nothing below q is served wrong: {:?}", figs[1].starts_at);
    assert_eq!(figs[0].starts_at.as_ref().map(|l| l.cell.clone()), Some(q.clone()), "`starts_at` of r is q");
    // The story's end. These two WRITE (p is worked out again and its new version is stored), so they come after the call, which writes
    // nothing: p, asked directly, is right (its input d is not held), and so is d.
    assert_eq!(value_of(&w, &p), "5", "p, asked directly, is right: its input d is not held");
    assert_eq!(value_of(&w, &d), "5", "and so is d");
    // By the engine's author's reading, not asserted: q asked directly is now 5, since p was asked.
    eprintln!("recheck: c10: q asked directly after p: {}", value_of(&w, &q));
}

// ---------------------------------------------------------------------------------------------------------------------------- 11

fn link(w: &World, n: usize) -> Cell {
    w.cell(LK, &[("n", num(&n.to_string()))])
}

/// 11. Worked out anew over the limit. A chain of 40 links (each a movement of 100 steps, the small fuel 1,000) that reads the link below first,
///     made in several questions with `keep_at_limit(true)`. (a) the last link alone: compared, no difference, not refused; (b) the figure checker
///     over all links from the last to the first: every one compared, none refused, and the natives are called about once for each link in the anew
///     way, not once for each link and reader; (c) a chain charged BEFORE its read, and one figure that alone needs more than the fuel: refused as
///     over the limit after at most two tries, no endless loop; (d) a chain that needs more than ten times the fuel: refused, not endless.
#[test]
fn c11_a_figure_worked_out_anew_over_the_limit_is_asked_again_and_then_refused() {
    let w = world();
    put(&w, SB, "kb", "10", &t(10, 1));
    // Made in several questions: each stops at the small fuel and keeps what it finished.
    let maker = || w.engine_with(|b| b.fuel(SMALL_FUEL).keep_at_limit(true));
    let last = link(&w, LINKS);
    let mut made = false;
    for _ in 0..10 {
        let r = datumesh_core::CellRef {
            ns: last.ns.clone(),
            fn_name: last.fn_name.clone(),
            args: last.args.clone(),
            asof: None,
        };
        if maker().get(&r, None).is_ok() {
            made = true;
            break;
        }
    }
    assert!(made, "setup: the chain is made in a few questions");
    let checker_engine = || w.engine_with(|b| b.fuel(SMALL_FUEL));
    // (a) the last link alone.
    let figs = checker_engine().recheck(std::slice::from_ref(&last), None).unwrap();
    eprintln!("recheck: c11a: {:?}", figs[0]);
    assert!(!figs[0].differs(), "(a) no difference: {:?}", figs[0]);
    assert!(matches!(figs[0].recalculated, Outcome::Value(_)), "(a) compared, not refused: {:?}", figs[0].recalculated);
    // (b) the checker over all links, from the last to the first.
    w.reset_calls();
    let ce = checker_engine();
    let mut fc = ce.rechecker(None).unwrap();
    for n in (1..=LINKS).rev() {
        let f = fc.check(&link(&w, n)).unwrap_or_else(|e| panic!("link {n}: {e:?}"));
        assert!(!f.differs(), "(b) link {n}: {f:?}");
        assert!(
            matches!(f.recalculated, Outcome::Value(_)),
            "(b) link {n} compared, not refused: {:?}",
            f.recalculated
        );
    }
    let (links, movements) = (w.calls(LK), w.calls(MV));
    eprintln!("recheck: c11b: calls: links {links}, movements {movements}");
    // Three runs for each link (it waits for the link below and for its movement: 120), and after each stop the chain is walked down again to
    // the last finished link (about 70 in all): 193 calls were seen for 40 links. The movements (44 for 40) show nothing is worked out twice.
    assert!(
        links <= 6 * LINKS,
        "(b) {links} calls of the link, more than three runs each and the walks down again after stops"
    );
    assert!(movements <= LINKS + 10, "(b) {movements} calls of the movement");
    // (c) a chain charged BEFORE its read, and one figure that alone needs more than the fuel.
    let big_engine = w.engine();
    let chainb = w.cell(CHAINB, &[("n", num(&LINKS.to_string()))]);
    let bigf = fig(&w, BIGF, None);
    for c in [&chainb, &bigf] {
        let r =
            datumesh_core::CellRef { ns: c.ns.clone(), fn_name: c.fn_name.clone(), args: c.args.clone(), asof: None };
        big_engine.get(&r, None).unwrap();
    }
    w.reset_calls();
    let figs = checker_engine().recheck(&[chainb, bigf], None).unwrap();
    for f in &figs {
        eprintln!("recheck: c11c: {f:?}");
        assert!(!f.differs(), "(c) never a difference: {f:?}");
        assert!(matches!(f.recalculated, Outcome::Refused(_)), "(c) refused as over the limit: {:?}", f.recalculated);
    }
    assert!(w.calls(BIGF) <= 4, "(c) one figure over the fuel alone: at most two tries: {} calls", w.calls(BIGF));
    assert!(w.calls(CHAINB) <= 2 * (LINKS + 5), "(c) no endless loop: {} calls of the chain", w.calls(CHAINB));
    // (d) a chain that needs more than ten times the fuel: refused, not endless.
    let tiny = w.engine_with(|b| b.fuel(300));
    let figs = tiny.recheck(&[last], None).unwrap();
    eprintln!("recheck: c11d: {:?}", figs[0]);
    assert!(!figs[0].differs(), "(d) {:?}", figs[0]);
    assert!(
        matches!(figs[0].recalculated, Outcome::Refused(_)),
        "(d) refused, not endless: {:?}",
        figs[0].recalculated
    );
}
