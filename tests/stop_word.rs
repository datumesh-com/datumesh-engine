//! The word that stops (provisional; SPEC 15.12 "A formula that stops", 15.13, 8.2 rule 2, 5.9) in the engine.
//!
//! The contract is BRIEF-stop.md: a function's own `stop` is `EvalError::Stopped(text)`, a read of a cell that stopped is
//! `EvalError::Fault(Fault::Stop)`, the answer is `Answer::Stopped` (`EngineError::Stopped` in a scenario) with the cell
//! whose own formula stopped, and the engine itself makes sure that nothing catches it. A function can stop (`Runtime::stopping`,
//! the names it reads as of the asof or before, its pins); in a list of a function that can stop an ordinary member without
//! a value does not end the read.
//!
//! The runtime is the test runtime of `common/stop_support.rs`: a body with `#stop` is a function with a stop of its own, a
//! body with `pin=<hash>` one that reads that function by its pin. Members read only stored cells, so each is evaluated once
//! and `Log` says which were.
//!
//! The world: `s(k)` stored, k in 1..5. `line(k)` is 10 * s, no value (div zero) when s is 0, and stops "Line k is not in
//! order" when s is 2; `plain(k)` is the same and never stops. Each cell costs 2 steps (the call and the read of s).
//! PostgreSQL only, as the engine's other tests.

mod common;
#[path = "common/stop_support.rs"]
mod stop_support;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use common::*;
use datumesh_core::{CellRef, Fault, Scalar};
use datumesh_engine::{
    Answer, Engine, EngineError, EvalError, Inputs, Member, Outcome, Overrides, Solve, DEFAULT_FUEL,
};
use stop_support::*;

const S: &str = "rates.example.org/s";
const X: &str = "rates.example.org/x";
const LINE: &str = "calc.example.net/line";
const PLAIN: &str = "calc.example.net/plain";
const LIST: &str = "calc.example.net/list";
const LISTP: &str = "calc.example.net/listp";
const CAUGHT: &str = "calc.example.net/caught";
const CAUGHTP: &str = "calc.example.net/caughtp";
const CATCHALL: &str = "calc.example.net/catchall";
const CATCHONE: &str = "calc.example.net/catchone";
const ABOVEC: &str = "calc.example.net/abovec";
const MID: &str = "calc.example.net/mid";
const TOP2: &str = "calc.example.net/top2";
const MIDP: &str = "calc.example.net/midp";
const MID2: &str = "calc.example.net/mid2";
const MID2P: &str = "calc.example.net/mid2p";
const LIST2: &str = "calc.example.net/list2";
const LIST2P: &str = "calc.example.net/list2p";
const TOPF: &str = "calc.example.net/topf";
const ATLIST: &str = "calc.example.net/atlist";
const ATCAUGHT: &str = "calc.example.net/atcaught";
const GATE: &str = "calc.example.net/gate";
const ABOVE: &str = "calc.example.net/above";
const FUEL: u64 = DEFAULT_FUEL;

fn ext(n: usize) -> String {
    let all: Vec<String> = (1..=n).map(|k| format!(r#""{k}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn kpat() -> datumesh_engine::SlicePattern {
    pattern(&[("k", open())])
}

fn k_of(c: &datumesh_core::Cell) -> Scalar {
    c.args["k"].scalar().unwrap().clone()
}

fn line_text(k: i128) -> String {
    format!("Line {k} is not in order")
}

/// Line or plain: 10 * s; div zero for 0; a stop for 2 when it is the one that stops.
fn member(
    log: &Log,
    name: &'static str,
    stops: bool,
) -> impl Fn(&datumesh_core::Cell, &mut dyn Inputs, &mut datumesh_engine::Budget) -> Result<Scalar, EvalError>
       + Send
       + Sync
       + 'static {
    let log = log.clone();
    move |c, i, _| {
        let k = k_of(c);
        log.push(format!("{name}:{}", k.lexical()));
        let v = int(&i.read(S, &args(&[("k", k.clone())]))?);
        if v == 0 {
            return Err(EvalError::Fault(Fault::DivZero));
        }
        if v == 2 && stops {
            return Err(EvalError::Stopped(line_text(int(&k))));
        }
        Ok(num(&(v * 10).to_string()))
    }
}

fn total(ms: Vec<Member>) -> Scalar {
    sum(ms.iter().map(|m| &m.input.value))
}

/// `otherwise`: catches the absence and the empty (15.12), and nothing else.
fn otherwise(r: Result<Scalar, EvalError>, fallback: &str) -> Result<Scalar, EvalError> {
    match r {
        Err(EvalError::Fault(Fault::Absent | Fault::Empty)) => Ok(num(fallback)),
        other => other,
    }
}

/// The two a function has to catch everything: whatever the read gave, a seven.
fn anything(r: Result<Scalar, EvalError>) -> Result<Scalar, EvalError> {
    Ok(r.unwrap_or_else(|_| num("7")))
}

struct T {
    w: World,
    log: Log,
    /// The normative fuel a list reader (`list`, `listp`) had used when its last attempt ended.
    used: Arc<Mutex<Option<u64>>>,
}

fn world() -> T {
    let log = Log::default();
    let used = Arc::new(Mutex::new(None));
    let mut w = World::new();
    w.stored_fn(S, &[("k", number_arg())]);
    w.stored_fn(X, &[]);
    w.native_fn_body(LINE, "line #stop", &[S], &[("k", &ext(5))], member(&log, "line", true));
    w.native_fn_body(PLAIN, "plain", &[S], &[("k", &ext(5))], member(&log, "plain", false));
    for (name, body, of) in [(LIST, "list", LINE), (LISTP, "listp", PLAIN)] {
        let used = used.clone();
        w.native_fn_body(name, body, &[of], &[], move |_, i, b| {
            let r = i.read_slice(of, &kpat()).map(total);
            if !matches!(r, Err(EvalError::Suspended)) {
                *used.lock().unwrap() = Some(FUEL - b.remaining());
            }
            r
        });
    }
    for (name, body, of) in [(CAUGHT, "caught", LINE), (CAUGHTP, "caughtp", PLAIN)] {
        w.native_fn_body(name, body, &[of], &[], move |_, i, _| otherwise(i.read_slice(of, &kpat()).map(total), "7"));
    }
    w.native_fn_body(CATCHALL, "catchall", &[LINE], &[], |_, i, _| anything(i.read_slice(LINE, &kpat()).map(total)));
    w.native_fn_body(CATCHONE, "catchone", &[LINE], &[("k", number_arg())], |c, i, _| {
        anything(i.read_cell(LINE, &args(&[("k", k_of(c))])).map(|x| x.value))
    });
    w.native_fn_body(ABOVEC, "abovec", &[CATCHONE], &[("k", number_arg())], |c, i, _| {
        Ok(add(&i.read(CATCHONE, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    w.native_fn_body(MID, "mid", &[LINE], &[("k", number_arg())], |c, i, _| {
        Ok(add(&i.read(LINE, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    w.native_fn_body(TOP2, "top2", &[MID], &[("k", number_arg())], |c, i, _| {
        Ok(add(&i.read(MID, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    w.native_fn_body(MIDP, "midp", &[PLAIN], &[("k", number_arg())], |c, i, _| {
        Ok(add(&i.read(PLAIN, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    for (name, of, tag) in [(MID2, MID, "mid2"), (MID2P, MIDP, "mid2p")] {
        let log = log.clone();
        w.native_fn_body(name, tag, &[of], &[("k", &ext(5))], move |c, i, _| {
            log.push(format!("{tag}:{}", k_of(c).lexical()));
            Ok(add(&i.read(of, &args(&[("k", k_of(c))]))?, &num("1")))
        });
    }
    for (name, of) in [(LIST2, MID2), (LIST2P, MID2P)] {
        w.native_fn_body(name, name, &[of], &[], move |_, i, _| Ok(total(i.read_slice(of, &kpat())?)));
    }
    w.native_fn_body(TOPF, "topf", &[CAUGHT], &[], |_, i, _| Ok(add(&i.read(CAUGHT, &args(&[]))?, &num("1"))));
    // The lists given: at the cells `sel` says, in the order the runtime writes them.
    let cells = |sel: i64| -> Vec<i128> {
        match sel {
            1 => vec![1, 2, 3, 4, 5],
            2 => vec![4, 2],
            _ => vec![3, 5],
        }
    };
    w.native_fn_body(ATLIST, "atlist", &[LINE], &[("sel", number_arg())], move |c, i, _| {
        let ks: Vec<_> = cells(int(c.args["sel"].scalar().unwrap()) as i64).iter().map(|k| ka(*k)).collect();
        Ok(total(i.read_slice_at(LINE, &kpat(), &ks)?))
    });
    w.native_fn_body(ATCAUGHT, "atcaught", &[LINE], &[("sel", number_arg())], move |c, i, _| {
        let ks: Vec<_> = cells(int(c.args["sel"].scalar().unwrap()) as i64).iter().map(|k| ka(*k)).collect();
        otherwise(i.read_slice_at(LINE, &kpat(), &ks).map(total), "7")
    });
    T { w, log, used }
}

fn put(w: &World, k: i128, v: i64, at: &str) {
    w.publish(&w.cell(S, &[("k", num(&k.to_string()))]), &v.to_string(), at);
}

/// s(1..) published at 3 March 2024, one hour apart.
fn put_all(w: &World, vals: &[i64]) {
    for (n, v) in vals.iter().enumerate() {
        put(w, n as i128 + 1, *v, &t(3, n as u32 + 1));
    }
}

fn cref(w: &World, f: &str, k: Option<i128>) -> CellRef {
    match k {
        Some(k) => w.cellref(f, &[("k", num(&k.to_string()))]),
        None => w.cellref(f, &[]),
    }
}

fn get(e: &Engine, w: &World, f: &str, k: Option<i128>) -> Answer {
    e.get(&cref(w, f, k), None).unwrap()
}

fn sel(w: &World, f: &str, n: i64) -> CellRef {
    w.cellref(f, &[("sel", num(&n.to_string()))])
}

/// The answer is the stop of `line(k)` with its text.
fn is_line_stop(a: &Answer, w: &World, k: i128) {
    let (cell, text) = stopped_of(a);
    assert_eq!(cell, w.cell(LINE, &[("k", num(&k.to_string()))]), "the cell whose own formula stopped");
    assert_eq!(text, line_text(k));
}

fn is_value(a: &Answer, v: &str) {
    assert_eq!(receipt_of(a).value(), &num(v));
}

// ---- a cell, and the cells above it -----------------------------------------------------------------------------------

#[test]
fn a_cell_that_stops_is_a_stop_with_its_text_and_its_cell() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 1, 1]);
    let e = engine(&z.w);
    is_line_stop(&get(&e, &z.w, LINE, Some(2)), &z.w, 2);
    // Its neighbours have their values.
    is_value(&get(&e, &z.w, LINE, Some(1)), "10");
    is_value(&get(&e, &z.w, LINE, Some(3)), "10");
}

#[test]
fn two_levels_up_it_is_the_same_cell_and_the_same_text() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 1, 1]);
    let e = engine(&z.w);
    is_line_stop(&get(&e, &z.w, MID, Some(2)), &z.w, 2);
    is_line_stop(&get(&e, &z.w, TOP2, Some(2)), &z.w, 2);
    is_value(&get(&e, &z.w, TOP2, Some(1)), "12");
    // A fresh engine on the same store says the same.
    is_line_stop(&get(&engine(&z.w), &z.w, TOP2, Some(2)), &z.w, 2);
}

#[test]
fn a_runtime_that_catches_every_error_still_gives_the_stop() {
    let z = world();
    put_all(&z.w, &[0, 2, 1, 1, 1]);
    let e = engine(&z.w);
    // It returns a seven whatever the read gave, the stop included, and the cell has stopped all the same.
    is_line_stop(&get(&e, &z.w, CATCHONE, Some(2)), &z.w, 2);
    is_line_stop(&get(&e, &z.w, ABOVEC, Some(2)), &z.w, 2);
    // An ordinary fault it may catch: the language lets it.
    is_value(&get(&e, &z.w, CATCHONE, Some(1)), "7");
    is_value(&get(&e, &z.w, ABOVEC, Some(1)), "8");
    // The whole list, and the same on a new engine.
    is_line_stop(&get(&e, &z.w, CATCHALL, None), &z.w, 2);
    is_line_stop(&get(&engine(&z.w), &z.w, CATCHALL, None), &z.w, 2);
}

#[test]
fn an_otherwise_does_not_catch_it_either() {
    let z = world();
    put_all(&z.w, &[1, 1, 2, 1, 1]);
    let e = engine(&z.w);
    is_line_stop(&get(&e, &z.w, CAUGHT, None), &z.w, 3);
    is_line_stop(&get(&engine(&z.w), &z.w, CAUGHT, None), &z.w, 3);
}

// ---- a list ---------------------------------------------------------------------------------------------------------

#[test]
fn a_list_with_a_stop_after_and_before_an_ordinary_fault_is_the_stop() {
    for (vals, at) in [
        // a fault before the stop and a fault after it
        ([1, 0, 2, 0, 1], 3),
        // only before
        ([0, 1, 2, 1, 1], 3),
        // only after
        ([1, 2, 0, 1, 1], 2),
        // the stop first
        ([2, 0, 0, 0, 0], 1),
        // the stop last
        ([0, 0, 0, 0, 2], 5),
    ] {
        let z = world();
        put_all(&z.w, &vals);
        let e = engine(&z.w);
        is_line_stop(&get(&e, &z.w, LIST, None), &z.w, at);
        is_line_stop(&get(&engine(&z.w), &z.w, LIST, None), &z.w, at);
    }
}

#[test]
fn a_stop_ends_the_read_and_the_members_after_it_are_not_evaluated() {
    let z = world();
    put_all(&z.w, &[1, 0, 2, 0, 1]);
    let e = engine(&z.w);
    is_line_stop(&get(&e, &z.w, LIST, None), &z.w, 3);
    assert_eq!(z.log.seen(), keys_of("line", &[1, 2, 3]), "the ordinary fault at 2 did not end it, the stop at 3 did");
}

#[test]
fn without_a_stop_the_members_after_an_ordinary_fault_are_evaluated_and_the_read_is_absent() {
    let z = world();
    put_all(&z.w, &[1, 0, 1, 1, 1]);
    let e = engine(&z.w);
    assert_eq!(get(&e, &z.w, LIST, None), faulted(Fault::Absent));
    assert_eq!(z.log.seen(), keys_of("line", &[1, 2, 3, 4, 5]));
    // The fallback of an otherwise stands for it, as before.
    is_value(&get(&e, &z.w, CAUGHT, None), "7");
}

#[test]
fn in_a_function_that_cannot_stop_the_first_member_without_a_value_ends_the_read_as_before() {
    let z = world();
    // The same figures, `plain` never stops: its 2 is a value.
    put_all(&z.w, &[1, 0, 2, 0, 1]);
    let e = engine(&z.w);
    assert_eq!(get(&e, &z.w, LISTP, None), faulted(Fault::Absent));
    assert_eq!(z.log.seen(), keys_of("plain", &[1, 2]), "the members after the first fault are not evaluated");
}

fn used_by(list: &str, vals: &[i64]) -> (u64, Answer, BTreeSet<String>) {
    let z = world();
    put_all(&z.w, vals);
    let e = engine(&z.w);
    let a = get(&e, &z.w, list, None);
    let used = z.used.lock().unwrap().expect("the reader ended an attempt");
    (used, a, z.log.seen())
}

#[test]
fn the_fuel_of_a_function_that_cannot_stop_is_that_of_the_members_up_to_the_first_fault() {
    // What follows the fault at member 2 changes nothing in the fuel: it is not evaluated, not charged.
    let (a, ans, _) = used_by(LISTP, &[1, 0, 1, 1, 1]);
    assert_eq!(ans, faulted(Fault::Absent));
    for vals in [[1, 0, 0, 0, 0], [1, 0, 2, 2, 2], [1, 0, 7, 9, 3]] {
        let (b, ans, seen) = used_by(LISTP, &vals);
        assert_eq!(ans, faulted(Fault::Absent));
        assert_eq!(b, a, "{vals:?}");
        assert_eq!(seen, keys_of("plain", &[1, 2]));
    }
    // A fault at the first member costs less than one at the second: the member between is a step charged.
    let (first, _, _) = used_by(LISTP, &[0, 1, 1, 1, 1]);
    assert!(first < a, "{first} {a}");
}

#[test]
fn the_fuel_of_a_function_that_can_stop_is_that_of_the_whole_list() {
    let (cannot, _, _) = used_by(LISTP, &[1, 0, 1, 1, 1]);
    let (can, ans, _) = used_by(LIST, &[1, 0, 1, 1, 1]);
    assert_eq!(ans, faulted(Fault::Absent));
    assert!(can > cannot, "the members after the fault are charged as if it had a value: {can} against {cannot}");
    // Each member costs what it costs, whether it has a value or not, and where the fault stands does not matter.
    for vals in [[0, 1, 1, 1, 1], [1, 1, 1, 0, 1], [1, 1, 1, 1, 0], [0, 0, 0, 0, 0]] {
        let (n, ans, _) = used_by(LIST, &vals);
        assert_eq!(ans, faulted(Fault::Absent));
        assert_eq!(n, can, "{vals:?}");
    }
}

/// The answer of `f` with `fuel` steps, in a world of its own made from `vals`: nothing is kept from another try.
fn with_fuel(vals: &[i64], f: &str, fuel: u64) -> Result<Answer, EngineError> {
    let z = world();
    put_all(&z.w, vals);
    let e = engine_with(&z.w, |b| b.fuel(fuel));
    e.get(&cref(&z.w, f, None), None)
}

fn out_of_fuel(r: &Result<Answer, EngineError>) -> bool {
    matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. }))
}

/// The least fuel at which the question is answered at all.
fn least_fuel(vals: &[i64], f: &str) -> (u64, Answer) {
    for fuel in 1..=600 {
        match with_fuel(vals, f, fuel) {
            Ok(a) => return (fuel, a),
            r if out_of_fuel(&r) => {}
            other => panic!("fuel {fuel}: {other:?}"),
        }
    }
    panic!("not answered with 600 steps");
}

#[test]
fn when_the_fuel_runs_out_in_a_list_that_can_stop_the_answer_is_the_failure_and_not_the_fallback() {
    let vals = [1, 0, 1, 1, 1];
    let (cannot, a) = least_fuel(&vals, CAUGHTP);
    is_value(&a, "7");
    let (can, a) = least_fuel(&vals, CAUGHT);
    is_value(&a, "7");
    assert!(can > cannot, "the rest of the list is paid for: {can} against {cannot}");
    // With what the plain list needs, the list that can stop has not been looked through: no seven.
    for fuel in cannot..can {
        let r = with_fuel(&vals, CAUGHT, fuel);
        assert!(out_of_fuel(&r), "fuel {fuel}: {r:?}");
    }
}

// ---- the first stop, in key order -----------------------------------------------------------------------------------

#[test]
fn of_two_stops_the_first_in_key_order_is_the_answer() {
    for (vals, at) in [([1, 2, 1, 2, 1], 2), ([1, 0, 2, 2, 1], 3), ([2, 1, 1, 1, 2], 1), ([1, 1, 1, 2, 2], 4)] {
        let z = world();
        put_all(&z.w, &vals);
        is_line_stop(&get(&engine(&z.w), &z.w, LIST, None), &z.w, at);
    }
}

#[test]
fn the_first_stop_in_key_order_wins_also_when_the_earlier_member_was_not_evaluated_yet() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 2, 1]);
    let e = engine(&z.w);
    // The later stop is known first; the earlier member has never been evaluated.
    is_line_stop(&get(&e, &z.w, LINE, Some(4)), &z.w, 4);
    z.log.clear();
    is_line_stop(&get(&e, &z.w, LIST, None), &z.w, 2);
    assert!(z.log.seen().contains("line:2"));
    // And with a value between them that has not been evaluated either.
    let u = world();
    put_all(&u.w, &[1, 2, 1, 1, 2]);
    let e = engine(&u.w);
    is_line_stop(&get(&e, &u.w, LINE, Some(5)), &u.w, 5);
    is_line_stop(&get(&e, &u.w, LIST, None), &u.w, 2);
}

#[test]
fn a_list_at_given_cells_is_the_same() {
    let z = world();
    // 2 has a fault, 3 and 4 stop.
    put_all(&z.w, &[1, 0, 2, 2, 1]);
    let e = engine(&z.w);
    let stop_at = |sel_no: i64, k: i128| {
        let e = engine(&z.w);
        let a = e.get(&sel(&z.w, ATLIST, sel_no), None).unwrap();
        is_line_stop(&a, &z.w, k);
    };
    // all five: the fault at 2 does not end it, the stop at 3 does
    stop_at(1, 3);
    // 4 and 2 given in that order: 2 is a fault, 4 the stop
    stop_at(2, 4);
    // 3 and 5
    stop_at(3, 3);
    // The later stop known first, the earlier member not evaluated yet.
    is_line_stop(&get(&e, &z.w, LINE, Some(4)), &z.w, 4);
    is_line_stop(&e.get(&sel(&z.w, ATLIST, 1), None).unwrap(), &z.w, 3);
}

#[test]
fn at_given_cells_a_stop_ends_the_read_and_an_absence_is_caught_only_after_every_member() {
    let z = world();
    put_all(&z.w, &[1, 0, 1, 1, 1]);
    let e = engine(&z.w);
    assert_eq!(e.get(&sel(&z.w, ATLIST, 1), None).unwrap(), faulted(Fault::Absent));
    assert_eq!(z.log.seen(), keys_of("line", &[1, 2, 3, 4, 5]), "the cells after the fault are evaluated too");
    is_value(&e.get(&sel(&z.w, ATCAUGHT, 1), None).unwrap(), "7");
    // A stop among them is not caught.
    put(&z.w, 4, 2, &t(12, 0));
    is_line_stop(&e.get(&sel(&z.w, ATCAUGHT, 1), None).unwrap(), &z.w, 4);
    is_line_stop(&engine(&z.w).get(&sel(&z.w, ATCAUGHT, 2), None).unwrap(), &z.w, 4);
    // Cells that leave it out do not have it: 3 and 5 are 10 and 10.
    is_value(&engine(&z.w).get(&sel(&z.w, ATCAUGHT, 3), None).unwrap(), "20");
}

// ---- can stop -----------------------------------------------------------------------------------------------------------

/// A function `rd(k)` that reads `of(k)`, and a list over it, defined for the test.
fn reader_of(z: &T, of: &'static str, name: &'static str, tag: &'static str) -> (String, String) {
    let log = z.log.clone();
    let one = format!("calc.example.net/{name}");
    define(&z.w, &one, tag, &[of], &[("k", &ext(5))], BIND_TX, move |c, i, _| {
        log.push(format!("{tag}:{}", k_of(c).lexical()));
        i.read(of, &args(&[("k", k_of(c))]))
    });
    let list = format!("calc.example.net/{name}_list");
    let member = one.clone();
    define(&z.w, &list, &format!("{tag} list"), &[one.as_str()], &[], BIND_TX, move |_, i, _| {
        Ok(total(i.read_slice(&member, &kpat())?))
    });
    (one, list)
}

#[test]
fn it_can_stop_through_two_functions() {
    let z = world();
    put_all(&z.w, &[0, 1, 1, 1, 1]);
    let e = engine(&z.w);
    // list2 over mid2 over mid over line: the ordinary fault at 1 does not end the read of mid2.
    assert_eq!(get(&e, &z.w, LIST2, None), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("mid2:")).count(), 5);
    // The same over plain, which cannot stop: the first fault ends it.
    z.log.clear();
    assert_eq!(get(&e, &z.w, LIST2P, None), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("mid2p:")).count(), 1);
    // And with a stop below it is the stop.
    put(&z.w, 3, 2, &t(12, 0));
    is_line_stop(&get(&engine(&z.w), &z.w, LIST2, None), &z.w, 3);
}

#[test]
fn it_can_stop_through_a_name_bound_earlier_and_since_rebound() {
    let z = world();
    put_all(&z.w, &[0, 1, 1, 1, 1]);
    // `x` meant a function with a stop from the beginning of the test, and means one without from 5 March.
    let x = "calc.example.net/x";
    define(&z.w, x, "x1 #stop", &[S], &[("k", number_arg())], BIND_TX, member(&z.log, "x", true));
    define(&z.w, x, "x2", &[S], &[("k", number_arg())], &t(5, 0), member(&z.log, "x", false));
    // `y` never meant one.
    let y = "calc.example.net/y";
    define(&z.w, y, "y1", &[S], &[("k", number_arg())], BIND_TX, member(&z.log, "y", false));
    define(&z.w, y, "y2", &[S], &[("k", number_arg())], &t(5, 0), member(&z.log, "y", false));
    let (_, list_x) = reader_of(&z, x, "rdx", "rdx");
    let (_, list_y) = reader_of(&z, y, "rdy", "rdy");
    let e = engine(&z.w);
    let cell = |l: &str| z.w.cellref(l, &[]);
    // As of 10 March both bindings are at or before the asof: the earlier one has a stop.
    assert_eq!(e.get(&cell(&list_x), Some(&t(10, 0))).unwrap(), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("rdx:")).count(), 5, "{:?}", z.log.seen());
    z.log.clear();
    assert_eq!(e.get(&cell(&list_y), Some(&t(10, 0))).unwrap(), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("rdy:")).count(), 1, "{:?}", z.log.seen());
}

#[test]
fn a_binding_after_the_asof_does_not_make_it_able_to_stop() {
    let z = world();
    put_all(&z.w, &[0, 1, 1, 1, 1]);
    let zn = "calc.example.net/z";
    define(&z.w, zn, "z1", &[S], &[("k", number_arg())], BIND_TX, member(&z.log, "z", false));
    define(&z.w, zn, "z2 #stop", &[S], &[("k", number_arg())], &t(20, 0), member(&z.log, "z", true));
    let (_, list_z) = reader_of(&z, zn, "rdz", "rdz");
    let cell = z.w.cellref(&list_z, &[]);
    // As of 10 March the name means the function without a stop and has meant no other.
    let e = engine(&z.w);
    assert_eq!(e.get(&cell, Some(&t(10, 0))).unwrap(), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("rdz:")).count(), 1, "{:?}", z.log.seen());
    // As of 25 March it means one with a stop.
    z.log.clear();
    let e = engine(&z.w);
    assert_eq!(e.get(&cell, Some(&t(25, 0))).unwrap(), faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("rdz:")).count(), 5, "{:?}", z.log.seen());
}

#[test]
fn it_can_stop_through_a_pin() {
    let z = world();
    put_all(&z.w, &[0, 1, 2, 1, 1]);
    // Two functions reached by their pins only; the name `pinned` means one that cannot stop.
    let old_stops = define_unbound(
        &z.w,
        "oldstops",
        "oldstops #stop",
        &[S],
        &[("k", number_arg())],
        member(&z.log, "oldstops", true),
    );
    let old_plain =
        define_unbound(&z.w, "oldplain", "oldplain", &[S], &[("k", number_arg())], member(&z.log, "oldplain", false));
    let pinned = "calc.example.net/pinned";
    define(&z.w, pinned, "pinned", &[S], &[("k", number_arg())], BIND_TX, member(&z.log, "pinned", false));
    for (name, hash, tag) in [("pins_stop", old_stops.clone(), "ps"), ("pins_plain", old_plain.clone(), "pp")] {
        let fname = format!("calc.example.net/{name}");
        let log = z.log.clone();
        define(&z.w, &fname, &format!("{tag} pin={hash}"), &[pinned], &[("k", &ext(5))], BIND_TX, move |c, i, _| {
            log.push(format!("{tag}:{}", k_of(c).lexical()));
            Ok(i.read_pinned(pinned, &hash, &args(&[("k", k_of(c))]))?.value)
        });
        let list = format!("calc.example.net/{name}_list");
        let members = fname.clone();
        define(&z.w, &list, &format!("{tag} list"), &[fname.as_str()], &[], BIND_TX, move |_, i, _| {
            Ok(total(i.read_slice(&members, &kpat())?))
        });
    }
    let e = engine(&z.w);
    // By a pin to a function with a stop: the fault at 1 does not end the read, the stop at 3 does.
    let a = e.get(&z.w.cellref("calc.example.net/pins_stop_list", &[]), None).unwrap();
    let (cell, text) = stopped_of(&a);
    assert_eq!(text, line_text(3));
    assert_eq!(
        (cell.ns.as_str(), cell.fn_name.as_str(), cell.fn_hash.as_str()),
        ("calc.example.net", "pinned", old_stops.as_str()),
        "the pinned cell: the name and the hash it was read at"
    );
    assert_eq!(cell.args, ka(3));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("ps:")).count(), 3, "{:?}", z.log.seen());
    // By a pin to one without: the first fault ends the read.
    z.log.clear();
    let a = e.get(&z.w.cellref("calc.example.net/pins_plain_list", &[]), None).unwrap();
    assert_eq!(a, faulted(Fault::Absent));
    assert_eq!(z.log.seen().iter().filter(|s| s.starts_with("pp:")).count(), 1, "{:?}", z.log.seen());
}

#[test]
fn a_function_that_reads_itself_ends_the_question_of_whether_it_can_stop() {
    // The walk over the names must end: one thread with a time limit.
    let got = on_thread(120, || {
        let z = world();
        put_all(&z.w, &[0, 1, 1, 1, 1]);
        // rec(1) = 10 / s(1); rec(k) = rec(k - 1): it reads itself, and it has no stop.
        let rec = "calc.example.net/rec";
        let log = z.log.clone();
        define(&z.w, rec, "rec", &[rec, S], &[("k", &ext(3))], BIND_TX, move |c, i, _| {
            let k = int(&k_of(c));
            log.push(format!("rec:{k}"));
            if k == 1 {
                let v = int(&i.read(S, &args(&[("k", num("1"))]))?);
                if v == 0 {
                    return Err(EvalError::Fault(Fault::DivZero));
                }
                return Ok(num(&(10 / v).to_string()));
            }
            i.read(rec, &ka(k - 1))
        });
        // recs: the same with a stop of its own at the bottom, which it can reach by itself.
        let recs = "calc.example.net/recs";
        let log = z.log.clone();
        define(&z.w, recs, "recs #stop", &[recs, S], &[("k", &ext(3))], BIND_TX, move |c, i, _| {
            let k = int(&k_of(c));
            log.push(format!("recs:{k}"));
            if k == 1 {
                let v = int(&i.read(S, &args(&[("k", num("1"))]))?);
                if v == 0 {
                    return Err(EvalError::Fault(Fault::DivZero));
                }
                if v == 2 {
                    return Err(EvalError::Stopped("The chain ends in a stop".into()));
                }
                return Ok(num(&v.to_string()));
            }
            i.read(recs, &ka(k - 1))
        });
        for (name, of) in [("rec_list", rec), ("recs_list", recs)] {
            let n = format!("calc.example.net/{name}");
            define(&z.w, &n, name, &[of], &[], BIND_TX, move |_, i, _| Ok(total(i.read_slice(of, &kpat())?)));
        }
        let e = engine(&z.w);
        let a = e.get(&z.w.cellref("calc.example.net/rec_list", &[]), None).unwrap();
        let plain_ends = (a == faulted(Fault::Absent), z.log.seen());
        z.log.clear();
        let a = e.get(&z.w.cellref("calc.example.net/recs_list", &[]), None).unwrap();
        let all_faulted = (a == faulted(Fault::Absent), z.log.seen());
        // With the stop below the first member: a stop, with the cell that has it.
        put(&z.w, 1, 2, &t(12, 0));
        let (cell, text) =
            stopped_of(&engine(&z.w).get(&z.w.cellref("calc.example.net/recs_list", &[]), None).unwrap());
        (plain_ends, all_faulted, cell.fn_name, cell.args == ka(1), text)
    });
    let (plain_ends, all_faulted, name, first, text) = got;
    // No stop in rec: its first fault ends the list, rec(2) and rec(3) are never evaluated.
    assert_eq!(plain_ends, (true, keys_of("rec", &[1])));
    // A stop of its own: it can stop, so the fault at 1 does not end it.
    assert_eq!(all_faulted, (true, keys_of("recs", &[1, 2, 3])));
    assert_eq!((name.as_str(), first, text.as_str()), ("recs", true, "The chain ends in a stop"));
}

// ---- what rests on the members of a list ---------------------------------------------------------------------------------

#[test]
fn a_caught_absence_whose_later_member_becomes_a_stop_stops_and_then_mends() {
    let z = world();
    put_all(&z.w, &[1, 0, 1, 1, 1]);
    let e1 = engine(&z.w);
    is_value(&get(&e1, &z.w, CAUGHT, None), "7");
    is_value(&get(&e1, &z.w, TOPF, None), "8");
    // Member 4, after the fault, becomes a stop.
    put(&z.w, 4, 2, &t(12, 0));
    let e2 = engine(&z.w);
    // The engine that had answered, and a new one.
    for e in [&e1, &e2] {
        is_line_stop(&get(e, &z.w, CAUGHT, None), &z.w, 4);
        is_line_stop(&get(e, &z.w, TOPF, None), &z.w, 4);
    }
    // And back to a value.
    put(&z.w, 4, 1, &t(13, 0));
    let e3 = engine(&z.w);
    for e in [&e1, &e2, &e3] {
        is_value(&get(e, &z.w, CAUGHT, None), "7");
        is_value(&get(e, &z.w, TOPF, None), "8");
    }
}

#[test]
fn a_caught_absence_rests_on_every_member_of_the_list_and_not_only_on_the_one_that_failed() {
    let z = world();
    z.w.publish(&z.w.cell(S, &[("k", num("1"))]), "1", &t(10, 0));
    z.w.publish(&z.w.cell(S, &[("k", num("2"))]), "0", &t(11, 0));
    z.w.publish(&z.w.cell(S, &[("k", num("3"))]), "1", &t(12, 0));
    z.w.publish(&z.w.cell(S, &[("k", num("4"))]), "1", &t(12, 1));
    z.w.publish(&z.w.cell(S, &[("k", num("5"))]), "1", &t(12, 2));
    let e = engine(&z.w);
    let r = receipt_of(&get(&e, &z.w, CAUGHT, None));
    assert_eq!(r.value(), &num("7"));
    assert_eq!(r.asof(), t(12, 2), "the latest over every member, those after the fault too");
    // In a list that cannot stop the members after the first fault were not looked at.
    let p = receipt_of(&get(&e, &z.w, CAUGHTP, None));
    assert_eq!(p.value(), &num("7"));
    assert_eq!(p.asof(), t(11, 0));
}

#[test]
fn a_kept_receipt_from_before_the_stop_is_not_given_for_the_present_but_for_its_own_past() {
    let z = world();
    put_all(&z.w, &[1, 1, 1, 1, 1]);
    let e = engine(&z.w);
    let before = get(&e, &z.w, MID, Some(3));
    is_value(&before, "11");
    let kept = receipt_of(&before).hash().to_string();
    // The cell comes to stop.
    put(&z.w, 3, 2, &t(13, 0));
    for who in [e.clone(), engine(&z.w)] {
        let counts = rows(&z.w);
        is_line_stop(&get(&who, &z.w, MID, Some(3)), &z.w, 3);
        assert_eq!(rows(&z.w), counts, "asking stored nothing");
        // As of before the change it is what it was, the same receipt.
        let past = who.get(&cref(&z.w, MID, Some(3)), Some(&t(12, 0))).unwrap();
        assert_eq!(receipt_of(&past).hash(), kept);
    }
}

#[test]
fn a_stop_is_not_stored() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 1, 1]);
    let before = rows(&z.w);
    let e = engine(&z.w);
    for (f, k) in [(LINE, Some(2)), (MID, Some(2)), (TOP2, Some(2)), (CATCHONE, Some(2)), (ABOVEC, Some(2))] {
        is_line_stop(&get(&e, &z.w, f, k), &z.w, 2);
    }
    assert_eq!(rows(&z.w), before, "no receipt, no version, no manifest");
    // A fresh engine still has nothing to find.
    is_line_stop(&get(&engine(&z.w), &z.w, TOP2, Some(2)), &z.w, 2);
    assert_eq!(rows(&z.w), before);
}

#[test]
fn the_memo_answers_the_second_time_without_evaluating() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 1, 1]);
    let e = engine(&z.w);
    let first = get(&e, &z.w, LINE, Some(2));
    is_line_stop(&first, &z.w, 2);
    assert_eq!(z.w.calls(LINE), 1);
    assert_eq!(get(&e, &z.w, LINE, Some(2)), first);
    assert_eq!(z.w.calls(LINE), 1, "answered from the memo");
    // Read by others: line is not evaluated again, and what they answer is the same stop.
    let above = get(&e, &z.w, TOP2, Some(2));
    is_line_stop(&above, &z.w, 2);
    assert_eq!(z.w.calls(LINE), 1);
    let calls = (z.w.calls(MID), z.w.calls(TOP2));
    assert_eq!(get(&e, &z.w, TOP2, Some(2)), above);
    assert_eq!((z.w.calls(LINE), z.w.calls(MID), z.w.calls(TOP2)), (1, calls.0, calls.1));
}

// ---- a scenario -----------------------------------------------------------------------------------------------------

/// gate(x) = 3x + 1 and a stop "Over the limit" when x is over 4; above() = gate() + 1. x is stored.
fn gate_world() -> T {
    let z = world();
    define(&z.w, GATE, "gate #stop", &[X], &[], BIND_TX, |_, i, _| {
        let x = f(&i.read(X, &args(&[]))?);
        if x > 4.0 {
            return Err(EvalError::Stopped("Over the limit".into()));
        }
        Ok(fnum(3.0 * x + 1.0))
    });
    define(&z.w, ABOVE, "above", &[GATE], &[], BIND_TX, |_, i, _| Ok(fnum(f(&i.read(GATE, &args(&[]))?) + 1.0)));
    z
}

fn f(s: &Scalar) -> f64 {
    s.lexical().parse().unwrap()
}

fn fnum(v: f64) -> Scalar {
    num(&format!("{v}"))
}

fn xref(z: &T) -> CellRef {
    z.w.cellref(X, &[])
}

#[test]
fn a_what_if_that_makes_a_formula_stop_is_the_stop() {
    let z = gate_world();
    z.w.publish(&z.w.cell(X, &[]), "1", &t(10, 0));
    let e = engine(&z.w);
    assert_eq!(f(receipt_of(&e.get(&z.w.cellref(ABOVE, &[]), None).unwrap()).value()), 5.0);
    let before = rows(&z.w);
    let o = Overrides::new().value(xref(&z), num("5"));
    match e.whatif(&z.w.cellref(ABOVE, &[]), None, &o, None) {
        Err(EngineError::Stopped(s)) => {
            assert_eq!(s.cell, z.w.cell(GATE, &[]));
            assert_eq!(s.text, "Over the limit");
        }
        other => panic!("{other:?}"),
    }
    // Under another value it has its value, and the real cell was never moved.
    let ok = e.whatif(&z.w.cellref(ABOVE, &[]), None, &Overrides::new().value(xref(&z), num("3")), None).unwrap();
    assert_eq!(f(&ok.value), 11.0);
    assert_eq!(f(receipt_of(&e.get(&z.w.cellref(ABOVE, &[]), None).unwrap()).value()), 5.0);
    assert_eq!(rows(&z.w), before, "a scenario stores nothing");
}

#[test]
fn a_what_if_that_mends_the_check_gives_the_value_and_an_override_replaces_the_cell_that_stops() {
    let z = gate_world();
    z.w.publish(&z.w.cell(X, &[]), "5", &t(10, 0));
    let e = engine(&z.w);
    let (cell, text) = stopped_of(&e.get(&z.w.cellref(ABOVE, &[]), None).unwrap());
    assert_eq!((cell, text.as_str()), (z.w.cell(GATE, &[]), "Over the limit"));
    let mended = e.whatif(&z.w.cellref(ABOVE, &[]), None, &Overrides::new().value(xref(&z), num("1")), None).unwrap();
    assert_eq!(f(&mended.value), 5.0);
    // A value given to the cell that would stop replaces it, as any cell.
    let gate = z.w.cellref(GATE, &[]);
    let replaced = e.whatif(&z.w.cellref(ABOVE, &[]), None, &Overrides::new().value(gate, num("7")), None).unwrap();
    assert_eq!(f(&replaced.value), 8.0);
    // Without an override, nothing is changed: the stop.
    match e.whatif(&z.w.cellref(ABOVE, &[]), None, &Overrides::new(), None) {
        Err(EngineError::Stopped(s)) => assert_eq!(s.cell, z.w.cell(GATE, &[])),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_value_under_which_the_target_stops_is_no_solution() {
    let z = gate_world();
    z.w.publish(&z.w.cell(X, &[]), "1", &t(10, 0));
    let e = engine(&z.w);
    let target = z.w.cellref(GATE, &[]);
    let solve = |lo: &str, hi: &str| Solve::new(xref(&z), target.clone(), num("10"), num(lo), num(hi));
    // Within 0 to 4 the target never stops: 3x + 1 = 10 at x = 3.
    let ok = e.whatif(&target, None, &Overrides::new(), Some(&solve("0", "4"))).unwrap();
    let (vary, found) = ok.solved.clone().expect("solved");
    assert_eq!(vary, z.w.cell(X, &[]));
    assert!((f(&found) - 3.0).abs() < 1e-9, "{found:?}");
    // With 5 at the upper end the target stops there: no solution, as for any fault.
    match e.whatif(&target, None, &Overrides::new(), Some(&solve("0", "5"))) {
        Err(EngineError::WhatifNoSolution) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(rows(&z.w)[1], 0, "nothing computed was stored");
}

// ---- recheck -------------------------------------------------------------------------------------------------------------

#[test]
fn a_home_with_a_stop_is_rechecked_as_a_fault_in_both_ways_and_is_no_difference() {
    let z = world();
    put_all(&z.w, &[1, 2, 1, 1, 1]);
    let e = engine(&z.w);
    // Figures held, as a home has them.
    is_value(&get(&e, &z.w, TOP2, Some(1)), "12");
    is_line_stop(&get(&e, &z.w, TOP2, Some(2)), &z.w, 2);
    let cells = [
        z.w.cell(TOP2, &[("k", num("1"))]),
        z.w.cell(TOP2, &[("k", num("2"))]),
        z.w.cell(MID, &[("k", num("2"))]),
        z.w.cell(LINE, &[("k", num("2"))]),
    ];
    let before = rows(&z.w);
    let got = e.recheck(&cells, None).unwrap();
    assert_eq!(got.len(), 4);
    assert!(matches!(&got[0].today, Outcome::Value(v) if v == &num("12")), "{:?}", got[0].today);
    assert!(matches!(&got[0].recalculated, Outcome::Value(v) if v == &num("12")), "{:?}", got[0].recalculated);
    for r in &got[1..] {
        assert!(matches!(r.today, Outcome::None(Some(Fault::Stop))), "{:?}", r.today);
        assert!(matches!(r.recalculated, Outcome::None(Some(Fault::Stop))), "{:?}", r.recalculated);
    }
    for r in &got {
        assert!(!r.differs(), "{:?}", r.cell);
        assert!(r.starts_at.is_none());
    }
    assert_eq!(rows(&z.w), before, "it writes nothing");
    // A new engine, nothing held, gives the same.
    let again = engine(&z.w).recheck(&cells, None).unwrap();
    assert!(again.iter().all(|r| !r.differs()));
    assert!(matches!(again[1].today, Outcome::None(Some(Fault::Stop))));
}

// ---- a stop another mesh said ---------------------------------------------------------------------------------------------

const ELSE: &str = "calc.example.net/else";
const ELSE_MID: &str = "calc.example.net/else_mid";
const ELSE_TOP: &str = "calc.example.net/else_top";
const ELSE_CATCH: &str = "calc.example.net/else_catch";

/// `else(k)` reads another mesh: it says `said` while `said` is set, and 5 after. Above it: `else_mid`, `else_top` over that, and
/// `else_catch`, which returns a seven whatever it reads.
fn else_world(said: Arc<Mutex<Option<datumesh_core::Stopped>>>) -> T {
    let z = world();
    define(&z.w, ELSE, "else", &[], &[("k", number_arg())], BIND_TX, move |_, _, _| match &*said.lock().unwrap() {
        Some(s) => Err(EvalError::StoppedElsewhere(s.clone())),
        None => Ok(num("5")),
    });
    define(&z.w, ELSE_MID, "else_mid", &[ELSE], &[("k", number_arg())], BIND_TX, |c, i, _| {
        Ok(add(&i.read(ELSE, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    define(&z.w, ELSE_TOP, "else_top", &[ELSE_MID], &[("k", number_arg())], BIND_TX, |c, i, _| {
        Ok(add(&i.read(ELSE_MID, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    define(&z.w, ELSE_CATCH, "else_catch", &[ELSE], &[("k", number_arg())], BIND_TX, |c, i, _| {
        anything(i.read(ELSE, &args(&[("k", k_of(c))])))
    });
    z
}

#[test]
fn a_stop_another_mesh_said_is_the_stop_here_with_what_it_said_and_is_not_kept() {
    let book = "books.example.org/closed(k: 2)";
    for cell in [Some(book), None] {
        let mut said = datumesh_core::Stopped::new("The books of this period are open").unwrap();
        if let Some(c) = cell {
            said = said.with_cell(c).unwrap();
        }
        let shared = Arc::new(Mutex::new(Some(said.clone())));
        let z = else_world(shared.clone());
        let e = engine(&z.w);
        for f in [ELSE, ELSE_MID, ELSE_TOP, ELSE_CATCH] {
            let a = get(&e, &z.w, f, Some(2));
            let Answer::Stopped(s) = &a else { panic!("{f}: {a:?}") };
            assert_eq!(s.said.as_ref(), Some(&said), "{f}: what the other mesh said, as it said it");
            assert_eq!(s.cell, z.w.cell(ELSE, &[("k", num("2"))]), "{f}: the cell here that read it");
        }
        // Not kept: the runtime is asked again, and what it then gives is the answer.
        let before = z.w.calls(ELSE);
        *shared.lock().unwrap() = None;
        is_value(&get(&e, &z.w, ELSE, Some(2)), "5");
        assert!(z.w.calls(ELSE) > before, "asked again");
        is_value(&get(&e, &z.w, ELSE_TOP, Some(2)), "7");
    }
}
