//! Engine, `whatif_many` (tests first; the test writer's; branch class-over; provisional). The signature is in src/whatif.rs
//! (not built yet when this was written):
//!
//! ```text
//! Engine::whatif_many(&self, cells: &[CellRef], asof: Option<&str>, overrides: &Overrides)
//!     -> Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError>
//! ```
//!
//! Rules pinned: (1) each answer equals what `whatif` gives for that cell alone at the same asof, in the order asked, also when a
//! cell stands twice, is itself overridden, is stored, is unbound (NotCovered) or faults; one's error leaves the others right.
//! (2) one asof for all (with None every answer carries the same asof, also if the clock moves between two evaluations); a cell
//! reference with an asof of its own is `Err(Invalid)` for that item only; a slice reference gives the error `whatif` gives, that
//! item only. (3) a bad set of overrides (over 64, duplicate, wrong type, not a member) is the outer `Err`, the same `whatif` gives;
//! no cells: an empty list; empty overrides: the values of `get`. (4) what they share is evaluated once (calls counted). (5) fuel
//! is for each: a limit each alone just meets, all answer; a first figure that needs more than the limit alone but less once the
//! others have finished what it shares is answered all the same (first and last: the same answers); one that alone needs more even
//! then is `BudgetExceeded` for it only; the same for `work_limit` (`WorkExceeded`). (6) nothing written (receipts, computed
//! versions, versions, manifests; `memo_stats` entries unchanged), and `get` of each cell afterwards gives the real figure, on a
//! fresh engine and a long-lived one. (7) the licence: a figure over a restricted input is refused as `whatif` refuses it; the
//! others answer.
//!
//! Does not compile until `whatif_many` exists. Costs are set with `Budget::charge` in the natives (fuel and work units), and the
//! limits are chosen with a wide margin around them (a native's own steps and reads count a few units each, never hundreds).

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::{Arg, CellRef, Fault};
use datumesh_engine::{Answer, Engine, EngineError, EvalError, Overrides};

const S: &str = "rates.example.org/s";
const L: &str = "rates.example.org/lic";
const NUMS: &str = "rates.example.org/nums";
const D: &str = "calc.example.net/d";
const E_: &str = "calc.example.net/e";
const R1: &str = "calc.example.net/r1";
const R2: &str = "calc.example.net/r2";
const RE: &str = "calc.example.net/re";
const BIG: &str = "calc.example.net/big";
const FF: &str = "calc.example.net/ff";
const HUGE: &str = "calc.example.net/huge";
const BAD: &str = "calc.example.net/bad";
const MOVER: &str = "calc.example.net/mover";
const LC: &str = "calc.example.net/lc";
const UNBOUND: &str = "calc.example.net/never_bound";
const RESTRICTED: &str = "https://rates.example.org/licences/restricted";

/// The cost of the expensive natives and the limits around them (units of fuel / work).
const COSTLY: u64 = 600;
const LIMIT: u64 = 900;

/// s = 3 stored; d = 10 s (costs 600); e = 100 s (600); r1 = d, r2 = d + 1, re = e (each 100 on its own); big = d + e (10);
/// ff = 7 s (2,000); huge = ff; bad = a fault (division by zero); mover = s, and it moves the clock when it runs; lic stored under
/// a restricted licence and lc = lic; `never_bound` is not bound.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.stored_fn(L, &[]);
    w.stored_fn(NUMS, &[("n", number_arg())]);
    let s = |i: &mut dyn datumesh_engine::Inputs| i.read(S, &args(&[]));
    w.native_fn(D, &[S], &[], move |_, i, b| {
        b.charge(COSTLY)?;
        Ok(num(&(10 * int(&s(i)?)).to_string()))
    });
    w.native_fn(E_, &[S], &[], move |_, i, b| {
        b.charge(COSTLY)?;
        Ok(num(&(100 * int(&s(i)?)).to_string()))
    });
    w.native_fn(R1, &[D], &[], |_, i, b| {
        b.charge(100)?;
        i.read(D, &args(&[]))
    });
    w.native_fn(R2, &[D], &[], |_, i, b| {
        b.charge(100)?;
        Ok(add(&i.read(D, &args(&[]))?, &num("1")))
    });
    w.native_fn(RE, &[E_], &[], |_, i, b| {
        b.charge(100)?;
        i.read(E_, &args(&[]))
    });
    w.native_fn(BIG, &[D, E_], &[], |_, i, b| {
        b.charge(10)?;
        Ok(add(&i.read(D, &args(&[]))?, &i.read(E_, &args(&[]))?))
    });
    w.native_fn(FF, &[S], &[], move |_, i, b| {
        b.charge(2_000)?;
        Ok(num(&(7 * int(&s(i)?)).to_string()))
    });
    w.native_fn(HUGE, &[FF], &[], |_, i, _| i.read(FF, &args(&[])));
    w.native_fn(BAD, &[S], &[], move |_, i, _| {
        let _ = s(i)?;
        Err(EvalError::Fault(Fault::DivZero))
    });
    let clock = w.clock.clone();
    w.native_fn(MOVER, &[S], &[], move |_, i, _| {
        let v = s(i)?;
        clock.set("2026-06-01T00:00:00.000000Z");
        Ok(v)
    });
    w.native_fn(LC, &[L], &[], |_, i, _| i.read(L, &args(&[])));
    w.publish(&w.cell(S, &[]), "3", &t(10, 0));
    w.publish_licensed(&w.cell(L, &[]), "5", &t(10, 1), RESTRICTED);
    w
}

fn asof() -> String {
    t(20, 0)
}

fn cref(w: &World, f: &str) -> CellRef {
    w.cellref(f, &[])
}

fn kind(e: &EngineError) -> String {
    format!("{e:?}").split(['{', '(']).next().unwrap_or("").trim().to_string()
}

/// What an answer is: the value and the asof, or the kind of the error.
type Fig = Result<String, String>;

fn fig(r: Result<datumesh_engine::ScenarioAnswer, EngineError>) -> Fig {
    match r {
        Ok(s) => Ok(format!("{}|{}", s.value.lexical(), s.asof)),
        Err(e) => Err(kind(&e)),
    }
}

fn alone(e: &Engine, w: &World, f: &str, o: &Overrides) -> Fig {
    fig(e.whatif(&cref(w, f), Some(&asof()), o, None))
}

fn many(e: &Engine, cells: &[CellRef], o: &Overrides) -> Vec<Fig> {
    e.whatif_many(cells, Some(&asof()), o).expect("no outer error").into_iter().map(fig).collect()
}

fn engine(
    w: &World,
    tweak: impl FnOnce(datumesh_engine::EngineBuilder) -> datumesh_engine::EngineBuilder,
) -> Arc<Engine> {
    w.engine_with(tweak)
}

/// (1) Each answer is the `whatif` of that cell alone, in order: a cell twice, a cell itself overridden, a stored cell, an unbound
/// cell, a faulting cell; one error leaves the others right.
#[test]
fn each_answer_is_what_whatif_gives_for_the_cell_alone() {
    let w = world();
    let e = engine(&w, |b| b);
    let cells = vec![
        cref(&w, R1),
        cref(&w, R2),
        cref(&w, R1),
        cref(&w, S),
        cref(&w, UNBOUND),
        cref(&w, BAD),
        cref(&w, D),
        cref(&w, BIG),
    ];
    // The change: s answers 4; and d is itself overridden to 1,000.
    let o = Overrides::new().value(cref(&w, S), num("4")).value(cref(&w, D), num("1000"));
    let got = many(&e, &cells, &o);
    assert_eq!(got.len(), cells.len());
    for (i, c) in cells.iter().enumerate() {
        assert_eq!(got[i], fig(e.whatif(c, Some(&asof()), &o, None)), "item {i}: {}/{}", c.ns, c.fn_name);
    }
    assert!(got[0].is_ok() && got[1].is_ok() && got[3].is_ok() && got[6].is_ok(), "{got:?}");
    assert!(got[4].is_err() && got[5].is_err(), "an unbound cell and a fault are errors of their own: {got:?}");
    assert_eq!(got[0], got[2], "a cell twice, the same answer twice");
}

/// (2) One asof for all, also when the clock moves between two evaluations; a reference with an asof of its own and a slice
/// reference are errors of their own items only.
#[test]
fn one_asof_for_all_and_the_bad_references_are_their_own_errors() {
    let w = world();
    let e = engine(&w, |b| b);
    w.clock.set("2026-01-01T00:00:00.000000Z");
    let cells = vec![cref(&w, MOVER), cref(&w, R1), cref(&w, RE)];
    let answers = e.whatif_many(&cells, None, &Overrides::new()).unwrap();
    let asofs: Vec<String> = answers.iter().map(|a| a.as_ref().unwrap().asof.clone()).collect();
    assert!(asofs.iter().all(|a| *a == asofs[0]), "one asof for all, though the clock moved: {asofs:?}");
    assert_eq!(asofs[0], "2026-01-01T00:00:00.000000Z", "the clock at the start of the request");
    // A reference with an asof of its own; a slice reference.
    let mut own = cref(&w, R1);
    own.asof = Some(t(15, 0));
    let mut slice = cref(&w, S);
    slice.args.insert("n".into(), Arg::Slice);
    let cells = vec![cref(&w, R1), own.clone(), slice.clone(), cref(&w, RE)];
    let got = e.whatif_many(&cells, Some(&asof()), &Overrides::new()).unwrap();
    assert!(got[0].is_ok() && got[3].is_ok(), "the others answer");
    assert!(
        matches!(got[1], Err(EngineError::Invalid(_))),
        "an asof of its own: Invalid for that item only: {:?}",
        got[1]
    );
    let single = e.whatif(&slice, Some(&asof()), &Overrides::new(), None);
    assert_eq!(fig(got[2].clone()), fig(single), "a slice reference: the error whatif gives");
}

/// (3) A bad set of overrides is the outer error, the code `whatif` gives; no cells: an empty list; empty overrides: the values
/// of `get`.
#[test]
fn a_bad_set_of_overrides_is_the_outer_error_and_the_edges() {
    let w = world();
    let e = engine(&w, |b| b);
    let cells = vec![cref(&w, R1), cref(&w, RE)];
    let mut many_o = Overrides::new();
    for i in 0..65 {
        many_o = many_o.value(w.cellref(NUMS, &[("n", num(&i.to_string()))]), num("1"));
    }
    let duplicate = Overrides::new().value(cref(&w, S), num("1")).value(cref(&w, S), num("2"));
    let wrong_type = Overrides::new().value(cref(&w, S), text("x"));
    let mut slice = w.cellref(NUMS, &[]);
    slice.args.insert("n".into(), Arg::Slice);
    let not_member = Overrides::new().slice_members(slice, vec![(cref(&w, R1), num("1"))]);
    for (what, o) in
        [("over 64", many_o), ("duplicate", duplicate), ("wrong type", wrong_type), ("not a member", not_member)]
    {
        let outer = e.whatif_many(&cells, Some(&asof()), &o).expect_err(what);
        let single = e.whatif(&cells[0], Some(&asof()), &o, None).expect_err(what);
        assert_eq!(format!("{outer:?}"), format!("{single:?}"), "{what}: the code whatif gives");
    }
    assert!(e.whatif_many(&[], Some(&asof()), &Overrides::new()).unwrap().is_empty(), "no cells: an empty list");
    // Empty overrides: the values of get.
    let got = many(&e, &cells, &Overrides::new());
    for (i, c) in cells.iter().enumerate() {
        let real = match e.get(c, Some(&asof())).unwrap() {
            a @ Answer::Receipt(_) => receipt_of(&a).value().lexical().to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(got[i].as_ref().unwrap().split('|').next().unwrap(), real, "item {i}");
    }
}

/// (4) What they share is evaluated once: two readers over one dependent cell evaluate it once; asked one at a time, twice.
#[test]
fn what_they_share_is_evaluated_once() {
    let w = world();
    let e = engine(&w, |b| b);
    let o = Overrides::new().value(cref(&w, S), num("4"));
    w.reset_calls();
    let got = many(&e, &[cref(&w, R1), cref(&w, R2)], &o);
    assert_eq!(
        (got[0].as_ref().unwrap().split('|').next().unwrap(), got[1].as_ref().unwrap().split('|').next().unwrap()),
        ("40", "41")
    );
    assert_eq!(w.calls(D), 1, "the shared dependent cell, once for the two readers");
    w.reset_calls();
    let _ = alone(&e, &w, R1, &o);
    let _ = alone(&e, &w, R2, &o);
    assert_eq!(w.calls(D), 2, "the control: one at a time, once each");
}

/// The orders of cells of (5), and the figures each gives alone on an engine with fuel to spare.
fn expected(w: &World, cells: &[&str]) -> Vec<Fig> {
    let rich = engine(w, |b| b);
    cells.iter().map(|f| alone(&rich, w, f, &Overrides::new())).collect()
}

/// (5) Fuel is for each: with a limit that each alone just meets all answer; a first figure that alone needs more than the limit
/// but less once the others have finished what it shares is answered all the same, first and last; one that alone needs more even
/// then is BudgetExceeded for it only. The same with `work_limit`.
#[test]
fn fuel_and_work_are_for_each_cell() {
    for (label, limited) in [("fuel", true), ("work", false)] {
        let w = world();
        let tight = |w: &World| engine(w, |b| if limited { b.fuel(LIMIT) } else { b.work_limit(LIMIT) });
        let want = |names: &[&str]| expected(&w, names);
        // Each alone just meets the limit.
        let e = tight(&w);
        let names = [R1, R2, RE];
        let cells: Vec<CellRef> = names.iter().map(|f| cref(&w, f)).collect();
        assert_eq!(
            many(&e, &cells, &Overrides::new()),
            want(&names),
            "{label}: each alone meets the limit, all answer"
        );
        // A first figure that needs more alone (big: d and e), the others finishing what it shares; first and last.
        for names in [[BIG, R1, R2, RE], [R1, R2, RE, BIG], [R1, BIG, R2, RE]] {
            let e = tight(&w);
            let cells: Vec<CellRef> = names.iter().map(|f| cref(&w, f)).collect();
            assert_eq!(
                many(&e, &cells, &Overrides::new()),
                want(&names),
                "{label}: {names:?}: answered wherever it stands"
            );
        }
        // One that alone needs more even then: its own error, the others right.
        let e = tight(&w);
        let names = [R1, HUGE, RE];
        let cells: Vec<CellRef> = names.iter().map(|f| cref(&w, f)).collect();
        let got = many(&e, &cells, &Overrides::new());
        let want_kind = if limited { "BudgetExceeded" } else { "WorkExceeded" };
        assert_eq!(got[1], Err(want_kind.to_string()), "{label}: only huge runs out");
        assert_eq!(got[0], want(&[R1])[0], "{label}: the others are right");
        assert_eq!(got[2], want(&[RE])[0], "{label}");
    }
}

/// (6) Nothing written; the memo's entries unchanged; `get` of each cell afterwards gives the real figure, fresh and long-lived.
#[test]
fn nothing_is_written_and_get_gives_the_real_figures() {
    let w = world();
    let long = engine(&w, |b| b);
    let names = [R1, R2, RE, BIG];
    let cells: Vec<CellRef> = names.iter().map(|f| cref(&w, f)).collect();
    let real: Vec<String> = cells
        .iter()
        .map(|c| match long.get(c, Some(&asof())).unwrap() {
            a @ Answer::Receipt(_) => receipt_of(&a).value().lexical().to_string(),
            other => panic!("{other:?}"),
        })
        .collect();
    let (before, entries) = (rows(&w), long.memo_stats().entries);
    let o = Overrides::new().value(cref(&w, S), num("4"));
    let _ = many(&long, &cells, &o);
    assert_eq!(rows(&w), before, "no receipt, computed version, version or manifest");
    assert_eq!(long.memo_stats().entries, entries, "the memo's entries unchanged by it");
    let fresh = engine(&w, |b| b);
    for (i, c) in cells.iter().enumerate() {
        for (who, e) in [("long-lived", &long), ("fresh", &fresh)] {
            match e.get(c, Some(&asof())).unwrap() {
                a @ Answer::Receipt(_) => assert_eq!(receipt_of(&a).value().lexical(), real[i], "{who}: item {i}"),
                other => panic!("{other:?}"),
            }
        }
    }
}

/// (7) A figure over a restricted input is refused as `whatif` refuses it; the others answer.
#[test]
fn a_restricted_input_is_refused_for_its_own_item_only() {
    let w = world();
    let e = engine(&w, |b| b);
    let cells = vec![cref(&w, R1), cref(&w, LC), cref(&w, RE)];
    let got = many(&e, &cells, &Overrides::new());
    let single = alone(&e, &w, LC, &Overrides::new());
    assert!(single.is_err(), "whatif refuses it: {single:?}");
    assert_eq!(got[1], single, "refused as whatif refuses it");
    assert!(got[0].is_ok() && got[2].is_ok(), "the others answer: {got:?}");
}
