//! A figure kept because its new value was equal goes on citing its OLD inputs, and its check goes on naming the OLD functions, though it
//! was worked out from new ones: a change of the new input is then not seen, and a fresh engine gives the OLD figure (a wrong figure, in the
//! released 0.7.1; PUSH-25-12/repro/kept-figure-new-input.py). Written first (track 1, 25 Dec; test writer's); not compiled or run when
//! written; uses only the API the older test files use, so it also compiles on the released line.
//!
//! `top = if a = 1 then b else c`; a 1, b 10, c 10; ask; a 2; ask (10, kept because equal); c 99; ask from a FRESH engine: 99 wanted, 10 given.
//! a, b and c have DIFFERENT signatures (their argument names differ), or they share one hash and the fault hides.
//!
//! Every ask is made by four engines on the one store, compared with an engine on an EMPTY store that replays the same publishes: a fresh
//! engine, a long-lived (told) engine, a long-lived engine with `memo_capacity(0)`, and three engines asking in turn (case 9: several engines
//! on one store; 10: a long-running engine as well as a fresh one at every step; 11: memory 0). Every wrong answer is collected and listed at
//! the end; what each gives is printed (`--nocapture`).
//!
//! Expected RED today (by reading, not run): 1 (the repro itself), 2 and 3 (the figures above it rest on the kept one), 4 (a list whose
//! definition changes with the branch), 6 (switching back), 8 (a pinned function), 9, 10 and 11 (each ask above is made by these engines too),
//! 13 (a past as-of: probably), 14 and 14b (another publisher; a licence closed later: the kept receipt is open, the new way is restricted).
//! Expected GREEN today: 5 (the new way reads fewer inputs: the old ones can only make it prove too much), the signed-ahead half of 13. 7 (an
//! `otherwise` that reads another function after an absent one, and the absent one recorded later): not known, an absent read may leave no
//! trace in a receipt (the SIZE document, 3.2); the random walk: red once any of the above is, with the seed printed.
//! 12 (both databases) cannot be made in the engine's tests (PostgreSQL only): the store's and local's tests are the place.

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use common::*;
use datumesh_core::{Cell, Fault, Scalar};
use datumesh_engine::{Answer, Budget, Clock, Engine, EngineError, EvalError, Inputs};

const SA: &str = "rates.example.org/sa";
const SB: &str = "rates.example.org/sb";
const SC: &str = "rates.example.org/sc";
const SD: &str = "rates.example.org/sd";
const SE: &str = "rates.example.org/se";
const SX: &str = "prices.example.net/sx";
const LB: &str = "rates.example.org/lb";
const LC: &str = "rates.example.org/lc";
const T1: &str = "calc.example.net/t1";
const R2: &str = "calc.example.net/r2";
const R3: &str = "calc.example.net/r3";
const T4: &str = "calc.example.net/t4";
const T5: &str = "calc.example.net/t5";
const T7: &str = "calc.example.net/t7";
const T8: &str = "calc.example.net/t8";
const T14: &str = "calc.example.net/t14";
const E1: &str = "calc.example.net/e1";
const D1: &str = "calc.example.net/d1";
const P1: &str = "calc.example.net/p1";
const Q1: &str = "calc.example.net/q1";
const E2: &str = "calc.example.net/e2";
const D2: &str = "calc.example.net/d2";
const P2: &str = "calc.example.net/p2";
const Q2: &str = "calc.example.net/q2";
const ME: &str = "calc.example.net/me";
const LSUM: &str = "calc.example.net/lsum";
const D3: &str = "calc.example.net/d3";
const P3: &str = "calc.example.net/p3";
const Q3: &str = "calc.example.net/q3";
const PX: &str = "calc.example.net/px";
const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;
const R1: &str = "https://rates.example.org/licences/restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";
const T_CLOSE: &str = "2026-01-01T00:10:00.000000Z";
const AFTER_CLOSE: &str = "2026-01-01T00:20:00.000000Z";

/// The argument name of a stored function: different for every function, so that no two share a descriptor hash.
fn karg(f: &str) -> String {
    format!("k_{}", f.rsplit('/').next().unwrap())
}

fn ext3() -> String {
    r#"{"extent":["1","2","3"],"type":"number","unit":"1","valid":false}"#.to_string()
}

fn rd(i: &mut dyn Inputs, f: &str) -> Result<Scalar, EvalError> {
    i.read(f, &args(&[(karg(f).as_str(), num("1"))]))
}

/// `otherwise(x, b)`: the value of x, and b where x faults or is not covered (a fault is caught; what the engine reports for a figure with no
/// value is either).
fn otherwise(x: Result<Scalar, EvalError>, i: &mut dyn Inputs) -> Result<Scalar, EvalError> {
    match x {
        Err(EvalError::Fault(_)) | Err(EvalError::InputNotCovered { .. }) => rd(i, SB),
        other => other,
    }
}

fn ls(i: &mut dyn Inputs, f: &str) -> Result<Scalar, EvalError> {
    let ms = i.read_slice(f, &pattern(&[(karg(f).as_str(), open())]))?;
    Ok(sum(ms.iter().map(|m| &m.input.value)))
}

/// A function's descriptor put in the store and its closure registered, no name bound (as pinned.rs). Returns its hash.
fn unbound(
    w: &World,
    body: &str,
    inputs: &[&str],
    f: impl Fn(&Cell, &mut dyn Inputs, &mut Budget) -> Result<Scalar, EvalError> + Send + Sync + 'static,
) -> String {
    let d = descriptor("native_test", body, inputs, &[]);
    let h = w.store.put_descriptor(&d).unwrap();
    let counter = w.calls.lock().unwrap().entry(body.to_string()).or_default().clone();
    w.native.write().unwrap().register(h.clone(), move |c, i, b| {
        counter.fetch_add(1, Ordering::SeqCst);
        f(c, i, b)
    });
    h
}

fn world() -> World {
    let mut w = World::new();
    for f in [SA, SB, SC, SD, SE, SX] {
        let k = karg(f);
        w.stored_fn(f, &[(k.as_str(), ONE)]);
    }
    for f in [LB, LC] {
        let k = karg(f);
        w.stored_fn(f, &[(k.as_str(), &ext3())]);
    }
    w.native_fn(T1, &[SA, SB, SC], &[], |_, i, _| if int(&rd(i, SA)?) == 1 { rd(i, SB) } else { rd(i, SC) });
    w.native_fn(R2, &[T1], &[], |_, i, _| i.read(T1, &args(&[])));
    w.native_fn(R3, &[R2], &[], |_, i, _| i.read(R2, &args(&[])));
    w.native_fn(T4, &[SA, LB, LC], &[], |_, i, _| if int(&rd(i, SA)?) == 1 { ls(i, LB) } else { ls(i, LC) });
    w.native_fn(T5, &[SA, SB, SC], &[], |_, i, _| {
        if int(&rd(i, SA)?) == 1 {
            Ok(add(&rd(i, SB)?, &rd(i, SC)?))
        } else {
            rd(i, SB)
        }
    });
    w.native_fn(T7, &[SD, SE], &[], |_, i, _| match rd(i, SD) {
        Err(EvalError::InputNotCovered { .. }) => rd(i, SE),
        other => other,
    });
    // k15: e1 FAULTS while a = 0 ("bad"), else 5; d = otherwise(e, b); p = d; q = p. Two levels above d is q.
    w.native_fn(E1, &[SA], &[], |_, i, _| {
        if int(&rd(i, SA)?) == 0 {
            Err(EvalError::Fault(Fault::Absent))
        } else {
            Ok(num("5"))
        }
    });
    w.native_fn(D1, &[E1, SB], &[], |_, i, _| otherwise(i.read(E1, &args(&[])), i));
    w.native_fn(P1, &[D1], &[], |_, i, _| i.read(D1, &args(&[])));
    w.native_fn(Q1, &[P1], &[], |_, i, _| i.read(P1, &args(&[])));
    // The fault two levels below d: e2 reads e1.
    w.native_fn(E2, &[E1], &[], |_, i, _| i.read(E1, &args(&[])));
    w.native_fn(D2, &[E2, SB], &[], |_, i, _| otherwise(i.read(E2, &args(&[])), i));
    w.native_fn(P2, &[D2], &[], |_, i, _| i.read(D2, &args(&[])));
    w.native_fn(Q2, &[P2], &[], |_, i, _| i.read(P2, &args(&[])));
    // A list member that faults: me(n) = n, but me(2) faults while a = 0; d3 = otherwise(sum(list of computed cells), b).
    let kme = karg(ME);
    w.native_fn(ME, &[SA], &[(kme.as_str(), &ext3())], |c, i, _| {
        let n = int(c.args[karg(ME).as_str()].scalar().unwrap());
        if n == 2 && int(&rd(i, SA)?) == 0 {
            return Err(EvalError::Fault(Fault::Absent));
        }
        Ok(num(&n.to_string()))
    });
    w.native_fn(LSUM, &[ME], &[], |_, i, _| ls(i, ME));
    w.native_fn(D3, &[LSUM, SB], &[], |_, i, _| otherwise(i.read(LSUM, &args(&[])), i));
    w.native_fn(P3, &[D3], &[], |_, i, _| i.read(D3, &args(&[])));
    w.native_fn(Q3, &[P3], &[], |_, i, _| i.read(P3, &args(&[])));
    let (h1, h2) = (unbound(&w, "p1", &[SB], |_, i, _| rd(i, SB)), unbound(&w, "p2", &[SC], |_, i, _| rd(i, SC)));
    w.native_fn(T8, &[SA, PX], &[], move |_, i, _| {
        let h = if int(&rd(i, SA)?) == 1 { &h1 } else { &h2 };
        Ok(i.read_pinned(PX, h, &args(&[]))?.value)
    });
    w.native_fn(T14, &[SA, SB, SX], &[], |_, i, _| if int(&rd(i, SA)?) == 1 { rd(i, SB) } else { rd(i, SX) });
    w
}

fn declaring(f: &str) -> String {
    format!(r#"{{"{f}":[{{"licence":"{R1}","valid_from":"{FROM}"}}]}}"#)
}

fn closed(f: &str) -> String {
    format!(r#"{{"{f}":[{{"licence":"{R1}","valid_from":"{FROM}","valid_to":"{T_CLOSE}"}}]}}"#)
}

/// One minute on from the world's clock, and a key document recorded then (as mesh and local record one).
fn record(w: &World, host: &str, declarations: &str) {
    let tick = |w: &World| {
        let now = w.clock.now();
        let minute: u32 = now[14..16].parse().unwrap();
        format!("{}{:02}{}", &now[..14], minute + 1, &now[16..])
    };
    let at = tick(w);
    w.clock.set(&at);
    w.store.put_namespace(host, &key_doc_with(host, &key_for(host), declarations), &at).unwrap();
    w.clock.set(&tick(w));
}

// ------------------------------------------------------------------------------------------------------------- the harness

#[allow(dead_code)]
#[derive(Clone, Debug)]
enum Ev {
    /// (function, key, value, tx)
    Put(&'static str, &'static str, &'static str, String),
    /// A version signed ahead: (function, key, value, tx, as-of).
    PutLate(&'static str, &'static str, &'static str, String, &'static str),
    /// The clock moved.
    Clock(&'static str),
    /// The same under the restricted licence.
    PutLicensed(&'static str, &'static str, &'static str, String),
    /// The declaration of `T14` is closed (recorded now, the clock moved past the close).
    Close,
}

fn apply(w: &World, ev: &Ev) {
    let cell = |f: &str, key: &str| w.cell(f, &[(karg(f).as_str(), num(key))]);
    match ev {
        Ev::Put(f, k, v, tx) => {
            w.publish(&cell(f, k), v, tx);
        }
        Ev::PutLate(f, k, v, tx, asof) => {
            w.publish_late(&cell(f, k), v, tx, asof);
        }
        Ev::Clock(at) => w.clock.set(at),
        Ev::PutLicensed(f, k, v, tx) => {
            w.publish_licensed(&cell(f, k), v, tx, R1);
        }
        Ev::Close => {
            record(w, CALC, &closed(T14));
            w.clock.set(AFTER_CLOSE);
        }
    }
}

#[allow(dead_code)]
enum Step {
    Put(&'static str, &'static str, &'static str),
    /// A version signed ahead: its tx in order, its as-of ahead (the store wants a tx later than the cell's last).
    PutLate(&'static str, &'static str, &'static str, &'static str),
    /// The clock moved to an instant.
    Clock(&'static str),
    PutLicensed(&'static str, &'static str, &'static str),
    Close,
    Ask,
}

fn state(e: &Engine, w: &World, top: &str, asof: Option<&str>) -> String {
    match e.get(&w.cellref(top, &[]), asof) {
        Ok(a @ Answer::Receipt(_)) => format!("answered {}", receipt_of(&a).value().lexical()),
        Ok(other) => format!("{other:?}"),
        Err(EngineError::Unlicensed { reason, .. }) => format!("refused {reason:?}"),
        Err(e) => format!("error: {e}"),
    }
}

fn tx_of(k: usize) -> String {
    format!("2025-06-01T00:{:02}:{:02}.000000Z", k / 60, k % 60)
}

/// What an engine on an EMPTY store gives: the same world, the same events, nothing held.
fn reference(top: &str, log: &[Ev], asof: Option<&str>, setup: &dyn Fn(&World)) -> String {
    let w = world();
    setup(&w);
    for ev in log {
        apply(&w, ev);
    }
    state(&w.engine(), &w, top, asof)
}

/// Runs the steps; at every Ask four kinds of engine ask and each is compared with the reference. Returns the wrong answers.
fn run_case(label: &str, top: &str, steps: &[Step], asof: Option<&str>, setup: &dyn Fn(&World)) -> Vec<String> {
    let w = world();
    setup(&w);
    let long = w.engine();
    let memo0 = w.engine_with(|b| b.memo_capacity(0));
    let turn: Vec<Arc<Engine>> = (0..3).map(|_| w.engine()).collect();
    let mut log: Vec<Ev> = Vec::new();
    let (mut k, mut asks, mut wrong) = (0usize, 0usize, Vec::new());
    for step in steps {
        let ev = match step {
            Step::Put(f, key, v) => {
                k += 1;
                Some(Ev::Put(f, key, v, tx_of(k)))
            }
            Step::PutLate(f, key, v, asof) => {
                k += 1;
                Some(Ev::PutLate(f, key, v, tx_of(k), asof))
            }
            Step::Clock(at) => Some(Ev::Clock(at)),
            Step::PutLicensed(f, key, v) => {
                k += 1;
                Some(Ev::PutLicensed(f, key, v, tx_of(k)))
            }
            Step::Close => Some(Ev::Close),
            Step::Ask => None,
        };
        if let Some(ev) = ev {
            apply(&w, &ev);
            log.push(ev);
            continue;
        }
        asks += 1;
        let want = reference(top, &log, asof, setup);
        let gots = [
            ("a fresh engine", state(&w.engine(), &w, top, asof)),
            ("the long-lived engine", state(&long, &w, top, asof)),
            ("the memo-0 engine", state(&memo0, &w, top, asof)),
            ("the engines in turn", state(&turn[asks % 3], &w, top, asof)),
        ];
        eprintln!("kept_new_input: {label}: ask {asks}: an empty store gives {want}; {gots:?}");
        for (who, got) in gots {
            if got != want {
                wrong.push(format!("{label}: ask {asks}: {who} gives {got}, an empty store gives {want}"));
            }
        }
    }
    wrong
}

fn finish(wrong: Vec<String>) {
    for w in &wrong {
        eprintln!("kept_new_input: WRONG: {w}");
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

fn nothing(_: &World) {}

/// The repro's steps over `top`: a 1, b 10, c 10; ask; a 2; ask; c 99; ask; ask.
fn repro() -> Vec<Step> {
    use Step::*;
    vec![
        Put(SA, "1", "1"),
        Put(SB, "1", "10"),
        Put(SC, "1", "10"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(SC, "1", "99"),
        Ask,
        Ask,
    ]
}

// ------------------------------------------------------------------------------------------------------------- the cases

/// 1. Kept because equal.
#[test]
fn k1_a_figure_kept_because_equal_sees_its_new_input() {
    finish(run_case("1", T1, &repro(), None, &nothing));
}

/// 2. Proved again without being kept: a reader above, whose own input keeps its receipt.
#[test]
fn k2_a_reader_above_a_kept_figure() {
    finish(run_case("2", R2, &repro(), None, &nothing));
}

/// 3. Two levels above.
#[test]
fn k3_two_levels_above_a_kept_figure() {
    finish(run_case("3", R3, &repro(), None, &nothing));
}

/// 4. A sum over a list whose DEFINITION changes with the branch (lb: 1 2 3; lc: 1 2 3; then lc's third member changes).
#[test]
fn k4_a_sum_over_a_list_whose_definition_changes_with_the_branch() {
    use Step::*;
    let steps = vec![
        Put(SA, "1", "1"),
        Put(LB, "1", "1"),
        Put(LB, "2", "2"),
        Put(LB, "3", "3"),
        Put(LC, "1", "1"),
        Put(LC, "2", "2"),
        Put(LC, "3", "3"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(LC, "3", "10"),
        Ask,
        Ask,
        Put(SA, "1", "1"),
        Ask,
    ];
    finish(run_case("4", T4, &steps, None, &nothing));
}

/// 5. The new way reads fewer inputs (green today: the old inputs can only make it prove too much).
#[test]
fn k5_the_new_way_reads_fewer_inputs() {
    use Step::*;
    let steps = vec![
        Put(SA, "1", "1"),
        Put(SB, "1", "10"),
        Put(SC, "1", "0"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(SC, "1", "5"),
        Ask,
        Put(SB, "1", "20"),
        Ask,
        Put(SA, "1", "1"),
        Ask,
    ];
    finish(run_case("5", T5, &steps, None, &nothing));
}

/// 6. Switches back: a 1, 2, 1, 2 with c changing between.
#[test]
fn k6_the_branch_switches_back_and_forth() {
    use Step::*;
    let steps = vec![
        Put(SA, "1", "1"),
        Put(SB, "1", "10"),
        Put(SC, "1", "10"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(SC, "1", "99"),
        Ask,
        Put(SA, "1", "1"),
        Ask,
        Put(SB, "1", "11"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(SC, "1", "7"),
        Ask,
    ];
    finish(run_case("6", T1, &steps, None, &nothing));
}

/// 7. `otherwise` that reads another function after an absent one, AND the absent one recorded later.
#[test]
fn k7_otherwise_after_an_absent_read_and_the_absent_one_recorded_later() {
    use Step::*;
    let steps =
        vec![Put(SE, "1", "5"), Ask, Put(SE, "1", "6"), Ask, Put(SD, "1", "9"), Ask, Ask, Put(SD, "1", "4"), Ask];
    finish(run_case("7", T7, &steps, None, &nothing));
}

/// 8. A pinned (@) function: the figure reads one pinned function on one branch and another on the other.
#[test]
fn k8_a_pinned_function_on_each_branch() {
    finish(run_case("8", T8, &repro(), None, &nothing));
}

/// 13. A past as-of (every ask is a read of the past, after all the puts), and a version signed ahead (the clock stands at 2026).
#[test]
fn k13_a_past_asof_and_a_version_signed_ahead() {
    let past = "2025-07-01T00:00:00.000000Z";
    finish(run_case("13, a past as-of", T1, &repro(), Some(past), &nothing));
    use Step::*;
    let steps = vec![
        Put(SA, "1", "1"),
        Put(SB, "1", "10"),
        Put(SC, "1", "10"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        PutLate(SC, "1", "777", "2027-03-01T00:00:00.000000Z"),
        Ask,
        Put(SC, "1", "99"),
        Ask,
        // The clock past the as-of it was signed for: the answer again equals an empty store's.
        Clock("2027-06-01T00:00:00.000000Z"),
        Ask,
    ];
    finish(run_case("13, signed ahead", T1, &steps, None, &nothing));
}

/// 14. The new input from another publisher.
#[test]
fn k14_the_new_input_from_another_publisher() {
    use Step::*;
    let steps = vec![
        Put(SA, "1", "1"),
        Put(SB, "1", "10"),
        Put(SX, "1", "10"),
        Ask,
        Put(SA, "1", "2"),
        Ask,
        Put(SX, "1", "99"),
        Ask,
        Ask,
    ];
    finish(run_case("14", T14, &steps, None, &nothing));
}

/// 14b. A restricted input on the new way, the licence closed later. When the branch moves the inputs' licence changes (open to
/// restricted), so the old receipt is NOT kept: a new one is signed under R1 while the entry is open, and closing changes nothing for what was
/// issued while it was open (SPEC 8.5, 9.2). An empty store signs only after the close and refuses. Asserted on the receipt itself: after the
/// move its licence is R1, it cites a and x, its `issued` is before the close, its hash is not the first one's; after the close all four engines
/// answer that same receipt; the control (moved to x before anything was asked, asked before the close) also answers; a figure first asked after
/// the close is refused; and x given another value after the close is refused, never 10.
#[test]
fn k14b_a_restricted_input_on_the_new_way_with_the_licence_closed_later() {
    let cell = |w: &World, f: &str| w.cell(f, &[(karg(f).as_str(), num("1"))]);
    let build = || {
        let w = world();
        w.declare(CALC, &declaring(T14));
        w
    };
    let engines = |w: &World| {
        [
            ("a fresh engine", w.engine()),
            ("a long-lived engine", w.engine()),
            ("the memo-0 engine", w.engine_with(|b| b.memo_capacity(0))),
        ]
    };
    let mut wrong = Vec::new();
    // The main world: asked on the old way, moved, closed.
    let w = build();
    let long = w.engine();
    w.publish(&cell(&w, SA), "1", &tx_of(1));
    w.publish(&cell(&w, SB), "10", &tx_of(2));
    let hx = w.publish_licensed(&cell(&w, SX), "10", &tx_of(3), R1);
    let first = long.get(&w.cellref(T14, &[]), None).unwrap();
    let h1 = receipt_of(&first).hash().to_string();
    let ha = w.publish(&cell(&w, SA), "2", &tx_of(4));
    let moved = long.get(&w.cellref(T14, &[]), None).unwrap();
    let r = receipt_of(&moved);
    eprintln!(
        "kept_new_input: 14b: after the move: licence {}, inputs {:?}, issued {}",
        r.licence(),
        r.inputs(),
        r.issued()
    );
    if r.licence() != R1 {
        wrong.push(format!("after the move the receipt's licence is {}, want {R1}", r.licence()));
    }
    if !(r.inputs().contains(&ha) && r.inputs().contains(&hx)) {
        wrong.push(format!("after the move the receipt cites {:?}, want a ({ha}) and x ({hx})", r.inputs()));
    }
    if r.issued() >= T_CLOSE {
        wrong.push(format!("issued {} is not before the close {T_CLOSE}", r.issued()));
    }
    if r.hash() == h1 {
        wrong.push("after the move the receipt is the first one's: the old receipt was kept".into());
    }
    let moved_bytes = bytes_of(&moved);
    apply(&w, &Ev::Close);
    let mut all: Vec<(&str, Arc<Engine>)> = engines(&w).into_iter().collect();
    all.push(("the first engine", long.clone()));
    for (who, e) in &all {
        match e.get(&w.cellref(T14, &[]), None) {
            Ok(a @ Answer::Receipt(_)) if bytes_of(&a) == moved_bytes => {}
            other => wrong.push(format!(
                "after the close {who} gives {other:?}, want the receipt issued while the entry was open"
            )),
        }
    }
    // x gets another value after the close: refused, never 10.
    w.publish_licensed(&cell(&w, SX), "99", &tx_of(5), R1);
    for (who, e) in engines(&w) {
        match e.get(&w.cellref(T14, &[]), None) {
            Err(EngineError::Unlicensed { .. }) => {}
            other => wrong.push(format!("after x changed {who} gives {other:?}, want refused, never 10")),
        }
    }
    // The control: moved to x before anything was asked, asked before the close: answers; first asked after the close: refused.
    let c = build();
    c.publish(&cell(&c, SA), "2", &tx_of(1));
    c.publish(&cell(&c, SB), "10", &tx_of(2));
    c.publish_licensed(&cell(&c, SX), "10", &tx_of(3), R1);
    let before = state(&c.engine(), &c, T14, None);
    if before != "answered 10" {
        wrong.push(format!("the control, asked before the close, gives {before}"));
    }
    let d = build();
    d.publish(&cell(&d, SA), "2", &tx_of(1));
    d.publish(&cell(&d, SB), "10", &tx_of(2));
    d.publish_licensed(&cell(&d, SX), "10", &tx_of(3), R1);
    apply(&d, &Ev::Close);
    let after = state(&d.engine(), &d, T14, None);
    if !after.starts_with("refused") {
        wrong.push(format!("a figure first asked after the close gives {after}, want refused"));
    }
    finish(wrong);
}

/// 15. A second fault of the same family: e faults while a = bad; d = otherwise(e, b); p = d; q = p. a bad (0), b 10: q = 10; then a good:
///     q must be 5, and it stays 10 for good when only q is asked (d and p asked directly are right: it needs the TWO levels above d). The same
///     with the fault two levels below d (q2), and with a list member that faults: otherwise(sum(list of computed cells), b) (q3: 10, then 1 + 2 + 3).
///     Left out: "the function name of what e reads bound anew" (the world's helpers cannot rebind a stored function's name with its cells).
#[test]
fn k15_a_figure_over_an_otherwise_that_caught_a_fault() {
    use Step::*;
    let steps = vec![
        Put(SA, "1", "0"),
        Put(SB, "1", "10"),
        Ask,
        Put(SA, "1", "1"),
        Ask,
        Ask,
        Put(SA, "1", "0"),
        Ask,
        Put(SB, "1", "11"),
        Ask,
        Put(SA, "1", "1"),
        Ask,
    ];
    let mut wrong = Vec::new();
    for (label, top) in
        [("15, a fault below d", Q1), ("15, two levels below d", Q2), ("15, a list member that faults", Q3)]
    {
        wrong.extend(run_case(label, top, &steps, None, &nothing));
    }
    finish(wrong);
}

// ------------------------------------------------------------------------------------------------------------- the random walk

#[derive(Clone, Debug)]
enum Expr {
    Lit(i64),
    Rd(usize),
    Lst(usize),
    Fig(usize),
    /// Faults while the stored cell is 0 (an empty first, a division by 0), else 1.
    Faulty(usize),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    Oth(Box<Expr>, Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
}

const NS: usize = 7;
const NL: usize = 2;
const NF: usize = 7;

fn sname(k: usize) -> String {
    format!("rates.example.org/r{k}")
}
fn lname(k: usize) -> String {
    format!("rates.example.org/l{k}")
}
fn fname(k: usize) -> String {
    format!("calc.example.net/g{k}")
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn gen(r: &mut Rng, depth: usize, figs_below: usize) -> Expr {
    let leaf = depth == 0 || r.below(4) == 0;
    if leaf {
        return match r.below(5 + usize::from(figs_below > 0)) {
            4 => Expr::Faulty(r.below(NS)),
            0 => Expr::Lit(r.below(3) as i64),
            1 | 2 => Expr::Rd(r.below(NS)),
            3 => Expr::Lst(r.below(NL)),
            _ => Expr::Fig(r.below(figs_below)),
        };
    }
    match r.below(3) {
        0 => Expr::If(
            Box::new(gen(r, depth - 1, figs_below)),
            Box::new(gen(r, depth - 1, figs_below)),
            Box::new(gen(r, depth - 1, figs_below)),
        ),
        1 => Expr::Oth(Box::new(gen(r, depth - 1, figs_below)), Box::new(gen(r, depth - 1, figs_below))),
        _ => Expr::Add(Box::new(gen(r, depth - 1, figs_below)), Box::new(gen(r, depth - 1, figs_below))),
    }
}

fn run_expr(e: &Expr, i: &mut dyn Inputs) -> Result<Scalar, EvalError> {
    match e {
        Expr::Lit(n) => Ok(num(&n.to_string())),
        Expr::Rd(k) => rd(i, &sname(*k)),
        Expr::Lst(k) => ls(i, &lname(*k)),
        Expr::Fig(k) => i.read(&fname(*k), &args(&[])),
        Expr::Faulty(k) => {
            if int(&rd(i, &sname(*k))?) == 0 {
                Err(EvalError::Fault(Fault::Absent))
            } else {
                Ok(num("1"))
            }
        }
        Expr::If(c, t, f) => {
            if int(&run_expr(c, i)?) == 1 {
                run_expr(t, i)
            } else {
                run_expr(f, i)
            }
        }
        Expr::Oth(x, y) => match run_expr(x, i) {
            Err(EvalError::Fault(_)) => run_expr(y, i),
            other => other,
        },
        Expr::Add(x, y) => Ok(add(&run_expr(x, i)?, &run_expr(y, i)?)),
    }
}

struct Truth {
    s: Vec<Option<i64>>,
    l: Vec<[i64; 3]>,
}

/// Why an expression has no value: a FAULT (an `otherwise` catches it) or a stored cell never recorded (the whole question is not covered:
/// no `otherwise` catches it).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Bad {
    Fault,
    NotCovered,
}

/// The value an expression has, from the recorded values alone: the oracle.
fn oracle(e: &Expr, t: &Truth, figs: &[Expr]) -> Result<i64, Bad> {
    match e {
        Expr::Lit(n) => Ok(*n),
        Expr::Rd(k) => t.s[*k].ok_or(Bad::NotCovered),
        Expr::Lst(k) => Ok(t.l[*k].iter().sum()),
        Expr::Fig(k) => oracle(&figs[*k], t, figs),
        Expr::Faulty(k) => match t.s[*k] {
            None => Err(Bad::NotCovered),
            Some(0) => Err(Bad::Fault),
            Some(_) => Ok(1),
        },
        Expr::If(c, a, b) => {
            if oracle(c, t, figs)? == 1 {
                oracle(a, t, figs)
            } else {
                oracle(b, t, figs)
            }
        }
        Expr::Oth(x, y) => match oracle(x, t, figs) {
            Err(Bad::Fault) => oracle(y, t, figs),
            other => other,
        },
        Expr::Add(x, y) => Ok(oracle(x, t, figs)? + oracle(y, t, figs)?),
    }
}

fn outcome(e: &Engine, w: &World, f: usize) -> Option<i64> {
    match e.get(&w.cellref(&fname(f), &[]), None) {
        Ok(a @ Answer::Receipt(_)) => Some(int(receipt_of(&a).value()) as i64),
        Ok(_) | Err(EngineError::NotCovered { .. }) => None,
        Err(e) => panic!("g{f}: {e}"),
    }
}

/// Random trees of `if`, `otherwise`, list and sum over 7 recorded functions and 2 lists, each with its own signature, few distinct values
/// (0 to 2), some recorded only later; a question after a random part of the changes, every answer against what the recorded values say.
/// The seed is printed and settable (KFNI_SEED), the number of steps too (KFNI_STEPS, default 80).
#[test]
fn k_random_walk_against_the_recorded_values() {
    let seed: u64 = std::env::var("KFNI_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let steps: usize = std::env::var("KFNI_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(80);
    eprintln!("kept_new_input: random walk: seed {seed}, {steps} steps");
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    // g0 to g2 random; g3 is a figure that itself faults (while a stored cell is 0); g4 = otherwise(g3, a stored value), so a fault crosses
    // from one figure to another; g5 = g4 and g6 = g5 sit two levels above it.
    let mut figs: Vec<Expr> = (0..3).map(|k| gen(&mut r, 3, k)).collect();
    figs.push(Expr::Faulty(r.below(NS)));
    figs.push(Expr::Oth(Box::new(Expr::Fig(3)), Box::new(Expr::Rd(r.below(NS)))));
    figs.push(Expr::Fig(4));
    figs.push(Expr::Fig(5));
    let mut w = World::new();
    for k in 0..NS {
        let (n, a) = (sname(k), karg(&sname(k)));
        w.stored_fn(&n, &[(a.as_str(), ONE)]);
    }
    for k in 0..NL {
        let (n, a) = (lname(k), karg(&lname(k)));
        w.stored_fn(&n, &[(a.as_str(), &ext3())]);
    }
    let mut inputs: Vec<String> = (0..NS).map(sname).chain((0..NL).map(lname)).collect();
    for (k, e) in figs.iter().enumerate() {
        let refs: Vec<&str> = inputs.iter().map(String::as_str).collect();
        let body = e.clone();
        w.native_fn(&fname(k), &refs, &[], move |_, i, _| run_expr(&body, i));
        inputs.push(fname(k));
    }
    let mut truth = Truth { s: vec![None; NS], l: vec![[1, 2, 3]; NL] };
    let mut tick = 0usize;
    let mut next_tx = move || {
        tick += 1;
        format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", tick / 3600, (tick / 60) % 60, tick % 60)
    };
    for k in 0..NL {
        for n in 1..=3 {
            let c = w.cell(&lname(k), &[(karg(&lname(k)).as_str(), num(&n.to_string()))]);
            w.publish(&c, &n.to_string(), &next_tx());
        }
    }
    for k in 0..NS {
        if r.below(10) < 6 {
            let v = r.below(3) as i64;
            w.publish(&w.cell(&sname(k), &[(karg(&sname(k)).as_str(), num("1"))]), &v.to_string(), &next_tx());
            truth.s[k] = Some(v);
        }
    }
    let long = w.engine();
    let memo0 = w.engine_with(|b| b.memo_capacity(0));
    let mut wrong = Vec::new();
    for step in 0..steps {
        if r.below(100) < 50 {
            if r.below(5) == 0 {
                let (k, n, v) = (r.below(NL), 1 + r.below(3), r.below(3) as i64);
                let c = w.cell(&lname(k), &[(karg(&lname(k)).as_str(), num(&n.to_string()))]);
                w.publish(&c, &v.to_string(), &next_tx());
                truth.l[k][n - 1] = v;
            } else {
                let (k, v) = (r.below(NS), r.below(3) as i64);
                w.publish(&w.cell(&sname(k), &[(karg(&sname(k)).as_str(), num("1"))]), &v.to_string(), &next_tx());
                truth.s[k] = Some(v);
            }
        } else {
            // Some rounds ask only the top of the three above the one that can fault.
            let f = if r.below(3) == 0 { NF - 1 } else { r.below(NF) };
            let want = oracle(&figs[f], &truth, &figs).ok();
            let gots = [
                ("fresh", outcome(&w.engine(), &w, f)),
                ("long-lived", outcome(&long, &w, f)),
                ("memo 0", outcome(&memo0, &w, f)),
            ];
            for (who, got) in gots {
                if got != want {
                    wrong.push(format!("seed {seed} step {step}: g{f} on the {who} engine gives {got:?}, the recorded values give {want:?}: {:?}", figs[f]));
                }
            }
        }
    }
    finish(wrong);
}
