//! A held figure is judged by its OWN publisher's declaration when it is answered from the store; the implementer suspects that the
//! declarations of the figures BELOW it are not looked at (a standing-go test; provisional; written with no machine: not compiled
//! or run). THE OUTCOME IS NOT KNOWN: it is for the test service to decide.
//!
//! An input `leaf` under a restricted licence R1; figure A over it, B over A, C over B (all of host calc.example.net), the key document
//! of that host declaring them for R1; C asked once, so A, B and C are held (stored computed versions and memo). Then the declaration
//! changes, and a CURRENT read of A, B and C is made. The MEASURE is what a NEW engine on an EMPTY store answers in the same world
//! (the same inputs, bindings and declarations as they now stand, nothing held): each held read of A, B and C must equal that, case
//! by case. "B is refused when only A's declaration goes" is itself a question of the rule: it is not asserted here; what each gives
//! is printed (`--nocapture`), and if the empty store allows B where A is refused the output shows it. Variants:
//!   - withdrawn: the key document comes back with no declaration for them;
//!   - narrowed: the declaration of A alone goes, B and C keep their own (whether B and C are then answered is the rule's question:
//!     what a new engine on an empty store gives is the measure);
//!   - healed: given again, all three answer again (the control);
//!   - another licence: a declaration of ANOTHER licence withdrawn changes nothing (the control).
//!
//! Each on a fresh engine, a long-lived engine (told), and a long-lived engine with `memo_capacity(0)`. Every wrong answer is collected
//! and listed at the end, as in withdrawn_declaration.rs. Public API only (`World`, `publish_licensed`, `declare`, engines).

mod common;

use common::*;
use datumesh_engine::{Clock, Engine, EngineError};

const LEAF: &str = "rates.example.org/leaf";
const A: &str = "calc.example.net/fa";
const B: &str = "calc.example.net/fb";
const C: &str = "calc.example.net/fc";
const R1: &str = "https://rates.example.org/licences/restricted";
const R2: &str = "https://rates.example.org/licences/other-restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";

/// leaf = 7 under R1; fa = leaf, fb = fa + 1, fc = fb + 1.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    w.native_fn(A, &[LEAF], &[], |_, i, _| i.read(LEAF, &args(&[])));
    w.native_fn(B, &[A], &[], |_, i, _| Ok(add(&i.read(A, &args(&[]))?, &num("1"))));
    w.native_fn(C, &[B], &[], |_, i, _| Ok(add(&i.read(B, &args(&[]))?, &num("1"))));
    w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(10, 0), R1);
    w
}

/// The declarations member: each function declared for the licences given.
fn declaring(fns: &[&str], licences: &[&str]) -> String {
    let parts: Vec<String> = fns
        .iter()
        .map(|f| {
            let entries: Vec<String> =
                licences.iter().map(|l| format!(r#"{{"licence":"{l}","valid_from":"{FROM}"}}"#)).collect();
            format!(r#""{f}":[{}]"#, entries.join(","))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

fn unrelated() -> String {
    declaring(&["calc.example.net/unused"], &[R1])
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

#[derive(Clone, Copy, Debug)]
enum Kind {
    Fresh,
    LongLived,
    LongLivedMemo0,
}

fn engine(w: &World, memo0: bool) -> std::sync::Arc<Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

fn state(e: &Engine, w: &World, f: &str) -> String {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => format!("answered {}", receipt_of(&a).value().lexical()),
        Ok(other) => format!("{other:?}"),
        Err(EngineError::Unlicensed { reason, .. }) => format!("refused {reason:?}"),
        Err(e) => format!("error: {e}"),
    }
}

/// The three states, in the order A, B, C.
fn states(e: &Engine, w: &World) -> [String; 3] {
    [state(e, w, A), state(e, w, B), state(e, w, C)]
}

/// Builds the world with every declaration given and C asked once (A, B, C held); returns it with the long-lived engine, which
/// has answered C.
fn held(memo0: bool, declared_for: &str) -> (World, std::sync::Arc<Engine>) {
    let w = world();
    w.declare(CALC, &declaring(&[A, B, C], &[R1, R2]));
    let e = engine(&w, memo0);
    assert_eq!(state(&e, &w, C), "answered 9", "setup: C answered ({declared_for})");
    (w, e)
}

/// After the key document changed: the engine that kind names reads A, B and C now.
fn after(w: &World, e: &std::sync::Arc<Engine>, kind: Kind) -> [String; 3] {
    match kind {
        Kind::Fresh => states(&engine(w, false), w),
        Kind::LongLived | Kind::LongLivedMemo0 => states(e, w),
    }
}

const KINDS: [Kind; 3] = [Kind::Fresh, Kind::LongLived, Kind::LongLivedMemo0];

/// The measure: what a NEW engine on an EMPTY store answers in the same world (the same inputs, bindings and declarations as they now
/// stand, nothing held): the leaf under R1, the host's declarations as given, no computed version, a fresh engine.
fn reference(declarations: &str) -> [String; 3] {
    let w = world();
    w.declare(CALC, declarations);
    states(&engine(&w, false), &w)
}

/// Each held read of A, B and C must equal the reference, case by case; what each gives is printed (`--nocapture`), so that if the
/// empty store itself allows B where A is refused the output shows it (and the rule is the question, not this test).
fn same_as_the_empty_store(label: &str, declarations: &str, got: &[String; 3], wrong: &mut Vec<String>) {
    let want = reference(declarations);
    eprintln!("deep: {label}: held {got:?}; a new engine on an empty store {want:?}");
    for (i, name) in ["A", "B", "C"].iter().enumerate() {
        if got[i] != want[i] {
            wrong.push(format!("{label}: {name}: the held read gives {}, the empty store gives {}", got[i], want[i]));
        }
    }
}

#[test]
fn a_held_figure_answers_as_a_new_engine_on_an_empty_store_does() {
    let mut wrong = Vec::new();
    let all = declaring(&[A, B, C], &[R1, R2]);
    for kind in KINDS {
        let memo0 = matches!(kind, Kind::LongLivedMemo0);
        // Withdrawn: no declaration for any of them.
        let (w, e) = held(memo0, "withdrawn");
        record(&w, CALC, &unrelated());
        same_as_the_empty_store(&format!("withdrawn, {kind:?}"), &unrelated(), &after(&w, &e, kind), &mut wrong);
        // Healed: given again.
        record(&w, CALC, &all);
        same_as_the_empty_store(&format!("healed, {kind:?}"), &all, &after(&w, &e, kind), &mut wrong);
        // Narrowed: A's declaration goes, B's and C's stay.
        let narrowed = declaring(&[B, C], &[R1, R2]);
        let (w, e) = held(memo0, "narrowed");
        record(&w, CALC, &narrowed);
        same_as_the_empty_store(&format!("narrowed (A's goes), {kind:?}"), &narrowed, &after(&w, &e, kind), &mut wrong);
        // The control: a declaration of ANOTHER licence withdrawn.
        let one = declaring(&[A, B, C], &[R1]);
        let (w, e) = held(memo0, "another licence");
        record(&w, CALC, &one);
        same_as_the_empty_store(
            &format!("another licence withdrawn, {kind:?}"),
            &one,
            &after(&w, &e, kind),
            &mut wrong,
        );
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
