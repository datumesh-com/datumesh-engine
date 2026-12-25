//! A held figure rests on the declarations of every restricted figure below it (SPEC 8.5; engine repair of 25 Dec 2026: the publisher of
//! every computed cell whose licence is not open counts in the lineage's hosts, so a key document of theirs recorded since a check has the
//! figure walked). A standing-go test; provisional; written, not compiled or run. THE OUTCOME IS NOT KNOWN. Public API only
//! (`World`, `publish_licensed`, `declare`, engines, `read_pinned`, `read_slice`, `read_slice_at`, `memo_known_through`).
//!
//! The measure is, as in withdrawn_declaration_deep.rs, a NEW engine on an EMPTY store in the same world (the same inputs, bindings and
//! declarations as they now stand, nothing held). Each case is run on a fresh engine (on the store that holds the figures), a long-lived
//! one (told), one with `memo_capacity(0)`, and two long-lived engines told as datumesh-local tells them (`memo_known_through`, as
//! kept_worked_out.rs: after an own write without a clear, and after a clear). Every wrong answer is collected and listed at the end; what
//! each gives is printed (`--nocapture`).
//!
//! a. A MIDDLE host of its own: leaf (rates, R1), A (calc), B (prices), C (calc), each host with its key document. B's entry vanishes: the
//!    empty store refuses B and C and answers A; healed: all answer; another licence's entry withdrawn: no change.
//! b. A PINNED read: B (calc) reads A (prices, unbound) through `read_pinned`, so no name of A is recorded. A's entry vanishes.
//! c. A LIST: `roll` (calc) sums the slice of about 20 computed members `m(n)` (prices), all restricted; `rollat` reads the same members
//!    with `read_slice_at`. The members' declaration vanishes; through the kept lists too.
//! d. The key document recorded again UNCHANGED, later: the next read of a fresh engine walks once (more statements on the wire), the one
//!    after not at all (the count of a quiet read); the answers and receipts stay the same. A chain under an OPEN licence only: re-recording
//!    its publisher's document causes no walk at all.
//! e. A proper close (`valid_to`, later than the figures were issued, the clock moved past it) changes none of the held figures in a, b
//!    and c: each reads as it did before (9.2, 10.3).

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use common::*;
use datumesh_core::{Args, Cell};
use datumesh_engine::{Budget, Clock, Engine, EngineBuilder, EngineError, EvalError, Inputs};

const LEAF: &str = "rates.example.org/leaf";
const A: &str = "calc.example.net/fa";
const B_MID: &str = "prices.example.net/fb";
const C: &str = "calc.example.net/fc";
const PA: &str = "prices.example.net/pa";
const B_PIN: &str = "calc.example.net/fbp";
const LEAFS: &str = "rates.example.org/leafs";
const M: &str = "prices.example.net/m";
const ROLL: &str = "calc.example.net/roll";
const ROLLAT: &str = "calc.example.net/rollat";
const R1: &str = "https://rates.example.org/licences/restricted";
const R2: &str = "https://rates.example.org/licences/other-restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";
/// The close: later than the clock when the figures are held, and the clock after it.
const T_CLOSE: &str = "2026-01-01T00:10:00.000000Z";
const AFTER_CLOSE: &str = "2026-01-01T00:20:00.000000Z";
const ROWS: usize = 20;

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

/// The declarations member: each function for each licence, open from FROM, ending at `to` when given.
fn declaring(fns: &[&str], licences: &[&str], to: Option<&str>) -> String {
    let parts: Vec<String> = fns
        .iter()
        .map(|f| {
            let entries: Vec<String> = licences
                .iter()
                .map(|l| match to {
                    Some(t) => format!(r#"{{"licence":"{l}","valid_from":"{FROM}","valid_to":"{t}"}}"#),
                    None => format!(r#"{{"licence":"{l}","valid_from":"{FROM}"}}"#),
                })
                .collect();
            format!(r#""{f}":[{}]"#, entries.join(","))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

fn unrelated(host: &str) -> String {
    declaring(&[&format!("{host}/unused")], &[R1], None)
}

type Decls = BTreeMap<&'static str, String>;

fn apply(w: &World, d: &Decls) {
    for (host, json) in d {
        w.declare(host, json);
    }
}

/// One minute on from the world's clock (the instants of these tests are all in 2026-01-01T00:00 to 00:59).
fn tick(w: &World) -> String {
    let now = w.clock.now();
    let minute: u32 = now[14..16].parse().unwrap();
    format!("{}{:02}{}", &now[..14], minute + 1, &now[16..])
}

/// A key document recorded AFTER the figures are held, as mesh and local record one: at their clock's now (`World::declare` records in
/// 2021, always before the checks, so it would never be seen as recorded since a check). The clock moves a minute on, the document is
/// recorded at that instant, and the clock moves on again before the reads.
fn record(w: &World, host: &str, declarations: &str) {
    let at = tick(w);
    w.clock.set(&at);
    w.store.put_namespace(host, &key_doc_with(host, &key_for(host), declarations), &at).unwrap();
    w.clock.set(&tick(w));
}

fn args_for(f: &str) -> Vec<(&'static str, datumesh_core::Scalar)> {
    if f.contains("roll") {
        vec![("k", num("1"))]
    } else {
        vec![]
    }
}

fn state(e: &Engine, w: &World, f: &str) -> String {
    match e.get(&w.cellref(f, &args_for(f)), None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => format!("answered {}", receipt_of(&a).value().lexical()),
        Ok(other) => format!("{other:?}"),
        Err(EngineError::Unlicensed { reason, .. }) => format!("refused {reason:?}"),
        Err(e) => format!("error: {e}"),
    }
}

fn states(e: &Engine, w: &World, ask: &[&str]) -> Vec<String> {
    ask.iter().map(|f| state(e, w, f)).collect()
}

fn engine(w: &World, memo0: bool) -> Arc<Engine> {
    w.engine_with(|b: EngineBuilder| if memo0 { b.memo_capacity(0) } else { b })
}

/// `Resolver::clear_caught_up`: after another process wrote: a clear, then the horizon told.
fn clear_caught_up(e: &Engine, w: &World) {
    let h = w.store.seq_horizon().unwrap();
    e.clear_memo();
    e.memo_known_through(h);
}

/// `Resolver::own_writes_told`: the horizon moves, no clear.
fn own_writes_told(e: &Engine, w: &World) {
    e.memo_known_through(w.store.seq_horizon().unwrap());
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Fresh,
    LongLived,
    Memo0,
    /// Told as local tells it after an own write: the horizon moves, no clear.
    Kept,
    /// Told as local tells it after another process wrote: a clear, then the horizon.
    KeptCleared,
}

const KINDS: [Kind; 5] = [Kind::Fresh, Kind::LongLived, Kind::Memo0, Kind::Kept, Kind::KeptCleared];

#[derive(Clone)]
enum Expect {
    /// What a new engine on an empty store answers in the same world.
    EmptyStore,
    /// What each read gave before the first change (a proper close).
    Held,
}

struct Step {
    label: &'static str,
    /// The key documents recorded in this step (host, declarations).
    decls: Vec<(&'static str, String)>,
    clock: Option<&'static str>,
    expect: Expect,
}

struct Case<'a> {
    name: &'static str,
    build: &'a dyn Fn() -> World,
    /// The key documents the figures are held under.
    before: Decls,
    steps: Vec<Step>,
    /// The functions read after each step; the last is read first, to hold the figures.
    ask: &'a [&'a str],
}

fn reference(case: &Case, current: &Decls, clock: Option<&str>) -> Vec<String> {
    let w = (case.build)();
    apply(&w, current);
    if let Some(c) = clock {
        w.clock.set(c);
    }
    states(&engine(&w, false), &w, case.ask)
}

fn run(case: &Case, wrong: &mut Vec<String>) {
    for kind in KINDS {
        let w = (case.build)();
        apply(&w, &case.before);
        let e = engine(&w, kind == Kind::Memo0);
        if matches!(kind, Kind::Kept | Kind::KeptCleared) {
            clear_caught_up(&e, &w);
        }
        let top = case.ask.last().unwrap();
        let first = state(&e, &w, top);
        if !first.starts_with("answered") {
            wrong.push(format!(
                "{} / {kind:?}: setup: {top} is {first} under the declarations the figures are held under",
                case.name
            ));
            continue;
        }
        let held = states(&e, &w, case.ask);
        let mut current = case.before.clone();
        let mut clock = None;
        for step in &case.steps {
            for (host, json) in &step.decls {
                current.insert(host, json.clone());
            }
            for (host, json) in &step.decls {
                record(&w, host, json);
            }
            if let Some(c) = step.clock {
                w.clock.set(c);
                clock = Some(c);
            }
            match kind {
                Kind::Kept => own_writes_told(&e, &w),
                Kind::KeptCleared => clear_caught_up(&e, &w),
                _ => {}
            }
            let got =
                if kind == Kind::Fresh { states(&engine(&w, false), &w, case.ask) } else { states(&e, &w, case.ask) };
            let want = match step.expect {
                Expect::EmptyStore => reference(case, &current, clock),
                Expect::Held => held.clone(),
            };
            eprintln!("lineage: {} / {} / {kind:?}: held reads {got:?}; measure {want:?}", case.name, step.label);
            for (i, f) in case.ask.iter().enumerate() {
                if got[i] != want[i] {
                    wrong.push(format!(
                        "{} / {} / {kind:?}: {f}: the held read gives {}, the measure gives {}",
                        case.name, step.label, got[i], want[i]
                    ));
                }
            }
        }
    }
}

fn finish(wrong: Vec<String>) {
    for w in &wrong {
        eprintln!("lineage: WRONG: {w}");
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

fn decls(list: &[(&'static str, String)]) -> Decls {
    Decls::from_iter(list.iter().cloned())
}

// ---------------------------------------------------------------------------------------------------- a. a middle host

/// leaf = 7 under R1 (rates); fa = leaf (calc); fb = fa + 1 (prices); fc = fb + 1 (calc).
fn world_a() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    w.native_fn(A, &[LEAF], &[], |_, i, _| i.read(LEAF, &args(&[])));
    w.native_fn(B_MID, &[A], &[], |_, i, _| Ok(add(&i.read(A, &args(&[]))?, &num("1"))));
    w.native_fn(C, &[B_MID], &[], |_, i, _| Ok(add(&i.read(B_MID, &args(&[]))?, &num("1"))));
    w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(10, 0), R1);
    w
}

fn all_a() -> Vec<(&'static str, String)> {
    vec![(CALC, declaring(&[A, C], &[R1, R2], None)), (PRICES, declaring(&[B_MID], &[R1, R2], None))]
}

#[test]
fn a_a_middle_host_whose_entry_vanishes_takes_the_figures_above_it() {
    let mut wrong = Vec::new();
    let build = world_a;
    let case = Case {
        name: "a",
        build: &build,
        before: decls(&all_a()),
        steps: vec![
            Step {
                label: "B's entry vanishes",
                decls: vec![(PRICES, unrelated(PRICES))],
                clock: None,
                expect: Expect::EmptyStore,
            },
            Step {
                label: "healed",
                decls: vec![(PRICES, declaring(&[B_MID], &[R1, R2], None))],
                clock: None,
                expect: Expect::EmptyStore,
            },
            Step {
                label: "another licence's entry withdrawn",
                decls: vec![(PRICES, declaring(&[B_MID], &[R1], None))],
                clock: None,
                expect: Expect::EmptyStore,
            },
        ],
        ask: &[A, B_MID, C],
    };
    run(&case, &mut wrong);
    finish(wrong);
}

// ---------------------------------------------------------------------------------------------------- b. a pinned read

/// A function's descriptor put in the store and its closure registered, no name bound (as pinned.rs). Returns its hash.
fn unbound(
    w: &World,
    body: &str,
    inputs: &[&str],
    f: impl Fn(&Cell, &mut dyn Inputs, &mut Budget) -> Result<datumesh_core::Scalar, EvalError> + Send + Sync + 'static,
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

/// pa (prices, unbound) = leaf + 100, read by fbp (calc) through `read_pinned`: no name of pa is recorded.
fn world_b() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    let hash = unbound(&w, "pa-pinned", &[LEAF], |_, i, _| Ok(add(&i.read(LEAF, &args(&[]))?, &num("100"))));
    w.native_fn(B_PIN, &[PA], &[], move |_, i, _| Ok(add(&i.read_pinned(PA, &hash, &args(&[]))?.value, &num("1"))));
    w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(10, 0), R1);
    w
}

#[test]
fn b_a_pinned_readers_figure_follows_the_entry_of_the_pinned_function() {
    let mut wrong = Vec::new();
    let build = world_b;
    let case = Case {
        name: "b",
        build: &build,
        before: decls(&[(CALC, declaring(&[B_PIN], &[R1], None)), (PRICES, declaring(&[PA], &[R1], None))]),
        steps: vec![
            Step {
                label: "A's entry vanishes",
                decls: vec![(PRICES, unrelated(PRICES))],
                clock: None,
                expect: Expect::EmptyStore,
            },
            Step {
                label: "healed",
                decls: vec![(PRICES, declaring(&[PA], &[R1], None))],
                clock: None,
                expect: Expect::EmptyStore,
            },
        ],
        ask: &[B_PIN],
    };
    run(&case, &mut wrong);
    finish(wrong);
}

// ---------------------------------------------------------------------------------------------------- c. a list

/// leafs(n) = 5 under R1 for n in 1..=ROWS (rates); m(n) = leafs(n) + n (prices); roll(k) = the sum of the slice m(n: *) + k;
/// rollat(k) = the sum of m at the keys 1..=10, read with `read_slice_at`, + k (calc).
fn world_c() -> World {
    let mut w = World::new();
    w.stored_fn(LEAFS, &[("n", &ext(ROWS))]);
    w.native_fn(M, &[LEAFS], &[("n", &ext(ROWS))], |c, i, _| {
        let n = c.args["n"].scalar().unwrap().clone();
        Ok(add(&i.read(LEAFS, &args(&[("n", n.clone())]))?, &n))
    });
    w.native_fn(ROLL, &[M], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(M, &pattern(&[("n", open())]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    w.native_fn(ROLLAT, &[M], &[("k", number_arg())], |c, i, _| {
        let cells: Vec<Args> = (1..=10).map(|n| args(&[("n", num(&n.to_string()))])).collect();
        let ms = i.read_slice_at(M, &pattern(&[("n", open())]), &cells)?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    for n in 1..=ROWS {
        w.publish_licensed(&w.cell(LEAFS, &[("n", num(&n.to_string()))]), "5", &t(10, 0), R1);
    }
    w
}

fn all_c() -> Vec<(&'static str, String)> {
    vec![(CALC, declaring(&[ROLL, ROLLAT], &[R1], None)), (PRICES, declaring(&[M], &[R1], None))]
}

#[test]
fn c_a_list_of_restricted_members_follows_the_members_declaration() {
    let mut wrong = Vec::new();
    let build = world_c;
    let case = Case {
        name: "c",
        build: &build,
        before: decls(&all_c()),
        steps: vec![
            Step {
                label: "the members' declaration vanishes",
                decls: vec![(PRICES, unrelated(PRICES))],
                clock: None,
                expect: Expect::EmptyStore,
            },
            Step {
                label: "healed",
                decls: vec![(PRICES, declaring(&[M], &[R1], None))],
                clock: None,
                expect: Expect::EmptyStore,
            },
        ],
        ask: &[ROLLAT, ROLL],
    };
    run(&case, &mut wrong);
    finish(wrong);
}

// ---------------------------------------------------------------------------------------------------- e. a proper close

/// The close of every entry of `fns` at T_CLOSE, the clock moved past it: the held figures read as before (9.2, 10.3).
fn closing(host: &'static str, fns: &[&str], licences: &[&str]) -> Step {
    Step {
        label: "closed with valid_to",
        decls: vec![(host, declaring(fns, licences, Some(T_CLOSE)))],
        clock: Some(AFTER_CLOSE),
        expect: Expect::Held,
    }
}

#[test]
fn e_a_proper_close_changes_none_of_the_held_figures() {
    let mut wrong = Vec::new();
    let (ba, bb, bc) = (world_a, world_b, world_c);
    let cases = [
        Case {
            name: "a, closed",
            build: &ba,
            before: decls(&all_a()),
            steps: vec![closing(PRICES, &[B_MID], &[R1, R2])],
            ask: &[A, B_MID, C],
        },
        Case {
            name: "a, the leaf's host side: closed at the top",
            build: &ba,
            before: decls(&all_a()),
            steps: vec![closing(CALC, &[A, C], &[R1, R2])],
            ask: &[A, B_MID, C],
        },
        Case {
            name: "b, closed",
            build: &bb,
            before: decls(&[(CALC, declaring(&[B_PIN], &[R1], None)), (PRICES, declaring(&[PA], &[R1], None))]),
            steps: vec![closing(PRICES, &[PA], &[R1])],
            ask: &[B_PIN],
        },
        Case {
            name: "c, closed",
            build: &bc,
            before: decls(&all_c()),
            steps: vec![closing(PRICES, &[M], &[R1])],
            ask: &[ROLLAT, ROLL],
        },
    ];
    for case in &cases {
        run(case, &mut wrong);
    }
    finish(wrong);
}

// ---------------------------------------------------------------------------------------------------- d. recorded again, unchanged

fn total(sql: &BTreeMap<String, usize>) -> usize {
    sql.values().sum()
}

/// A fresh engine on a wire-counted store of `w`'s database: reads `f`; the receipt's bytes and the statements it took.
fn wired_read(w: &World, wire: &common::wire::Wire, f: &str) -> (Vec<u8>, usize) {
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let e = Arc::new(
        Engine::builder(store, MESH)
            .signing_key(key_for(MESH))
            .clock(Arc::new(w.clock.clone()))
            .runtime(Arc::new(SharedNative(w.native.clone())))
            .build()
            .unwrap(),
    );
    wire.take();
    let a = e.get(&w.cellref(f, &[]), None).unwrap();
    (bytes_of(&a), total(&wire.take()))
}

/// The three reads of d on a world whose figures are held: before the key documents are recorded again, right after, and once more.
fn recorded_again(w: &World, rerecord: impl Fn(&World)) -> [(Vec<u8>, usize); 3] {
    let wire = common::wire::Wire::start(&w.db().config);
    // Hold the figures first (a separate engine, not counted).
    assert!(state(&w.engine(), w, C).starts_with("answered"), "setup: C answered");
    let quiet = wired_read(w, &wire, C);
    rerecord(w);
    let first = wired_read(w, &wire, C);
    let second = wired_read(w, &wire, C);
    [quiet, first, second]
}

/// The restricted chain's documents, as they are (each host's own: a document names only its own host's functions).
fn both_again(w: &World) {
    record(w, CALC, &declaring(&[A, C], &[R1, R2], None));
    record(w, PRICES, &declaring(&[B_MID], &[R1, R2], None));
}

#[test]
fn d_a_key_document_recorded_again_is_walked_once_and_then_not_at_all() {
    let mut wrong = Vec::new();
    // Restricted: the declarations as they are, recorded again later, unchanged.
    let w = world_a();
    apply(&w, &decls(&all_a()));
    let [quiet, first, second] = recorded_again(&w, both_again);
    eprintln!(
        "lineage: d, restricted chain: statements on the wire: a quiet read {}, right after {}, once more {}",
        quiet.1, first.1, second.1
    );
    if first.0 != quiet.0 || second.0 != quiet.0 {
        wrong.push("d, restricted: the receipt changed after the document was recorded again".into());
    }
    if first.1 <= quiet.1 {
        wrong.push(format!(
            "d, restricted: the read right after took {} statements, a quiet read {}: no walk",
            first.1, quiet.1
        ));
    }
    if second.1 != quiet.1 {
        wrong.push(format!(
            "d, restricted: the read after that took {} statements, a quiet read {}: walked again",
            second.1, quiet.1
        ));
    }
    // Printed, not asserted: a document recorded again at the very instant of the checks (the same now).
    let w = world_a();
    apply(&w, &decls(&all_a()));
    let [quiet, same_instant, after] = recorded_again(&w, |w| {
        let now = w.clock.now();
        for (host, json) in all_a() {
            w.store.put_namespace(host, &key_doc_with(host, &key_for(host), &json), &now).unwrap();
        }
    });
    eprintln!(
        "lineage: d, recorded again at the checks' own instant (not asserted): a quiet read {}, right after {}, once more {}",
        quiet.1, same_instant.1, after.1
    );
    // Open: a chain whose licences are open; recording its publisher's documents again causes no walk at all.
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    w.native_fn(A, &[LEAF], &[], |_, i, _| i.read(LEAF, &args(&[])));
    w.native_fn(B_MID, &[A], &[], |_, i, _| Ok(add(&i.read(A, &args(&[]))?, &num("1"))));
    w.native_fn(C, &[B_MID], &[], |_, i, _| Ok(add(&i.read(B_MID, &args(&[]))?, &num("1"))));
    w.publish(&w.cell(LEAF, &[]), "7", &t(10, 0));
    apply(&w, &decls(&all_a()));
    let [quiet, first, second] = recorded_again(&w, both_again);
    eprintln!(
        "lineage: d, open chain: statements on the wire: a quiet read {}, right after {}, once more {}",
        quiet.1, first.1, second.1
    );
    if first.0 != quiet.0 || second.0 != quiet.0 {
        wrong.push("d, open: the receipt changed after the documents were recorded again".into());
    }
    if first.1 != quiet.1 || second.1 != quiet.1 {
        wrong.push(format!(
            "d, open: {} and {} statements after recording again, a quiet read {}: a walk",
            first.1, second.1, quiet.1
        ));
    }
    finish(wrong);
}
