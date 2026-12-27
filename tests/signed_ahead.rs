//! A stored cell s; one() reads s, two() reads one, three() reads two. Does a computed answer made while a version of s
//! was signed ahead (recorded now, answering after the clock) or read in the past still serve the old value once that
//! version answers? Uses only what engine 0.7.1 and 0.8.1 have (no kept_lists, cache_bytes, clear_kept,
//! memo_known_through): the same file runs on both tags and on the present tree.
//!
//! Every case is checked on its own and all wrong ones are collected before the test fails, so one run tells which are
//! wrong. Cases: 1 SIGNED AHEAD (a fresh engine / the same long-lived engine for the second read; with a memo and with
//! `memo_capacity(0)`), 2 READ IN THE PAST (two fresh engines), 3 the control: the same reads of one(), a single step
//! above s. Levels one, two, three are asked in each case.

mod common;

use common::*;

const S: &str = "rates.example.org/s";
const ONE: &str = "calc.example.net/one";
const TWO: &str = "calc.example.net/two";
const THREE: &str = "calc.example.net/three";
const C0: &str = "2026-01-01T00:00:00.000000Z";
const C1: &str = "2026-07-01T00:00:00.000000Z";
const AHEAD: &str = "2026-06-01T00:00:00.000000Z";

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(S, &[]);
    w.native_fn(ONE, &[S], &[], |_, i, _| Ok(add(&i.read(S, &args(&[]))?, &num("0"))));
    w.native_fn(TWO, &[ONE], &[], |_, i, _| Ok(add(&i.read(ONE, &args(&[]))?, &num("0"))));
    w.native_fn(THREE, &[TWO], &[], |_, i, _| Ok(add(&i.read(TWO, &args(&[]))?, &num("0"))));
    w.clock.set(C0);
    w
}

const LEVELS: [(&str, &str); 3] = [("one", ONE), ("two", TWO), ("three", THREE)];

/// Asks `f` (no as-of when `asof` is None); the value as text, or the error.
fn ask(e: &datumesh_engine::Engine, w: &World, f: &str, asof: Option<&str>) -> String {
    match e.get(&w.cellref(f, &[]), asof) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
        Ok(other) => format!("{other:?}"),
        Err(e) => format!("error: {e}"),
    }
}

fn check_level(
    wrong: &mut Vec<String>,
    case: &str,
    level: (&str, &str),
    e: &datumesh_engine::Engine,
    w: &World,
    asof: Option<&str>,
    want: &str,
) {
    let got = ask(e, w, level.1, asof);
    if got != want {
        wrong.push(format!("{case}, {}(): {got}, not {want}", level.0));
    }
}

fn engine(w: &World, memo0: bool) -> std::sync::Arc<datumesh_engine::Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

/// 1. s = 3 now; 888 recorded now but answering from after the clock. Read with no as-of; move the clock past; read again.
///    Each second read is a world of its own and asks ONE level only (the first question of its engine), so that a level
///    worked out again on the way cannot hide a stale one above it.
fn signed_ahead(wrong: &mut Vec<String>, memo0: bool, same_engine: bool, first: &str, second: (&str, &str)) {
    let w = world();
    let s = w.cell(S, &[]);
    w.publish(&s, "3", &t(10, 0));
    w.publish_late(&s, "888", &t(11, 0), AHEAD);
    let first_name = LEVELS.iter().find(|l| l.1 == first).unwrap().0;
    let case = format!(
        "1 signed ahead (memo0 {memo0}, {}, first read {first_name}, then {} only)",
        if same_engine { "same engine" } else { "fresh engine" },
        second.0
    );
    let e = engine(&w, memo0);
    let got = ask(&e, &w, first, None);
    if got != "3" {
        wrong.push(format!("{case}: first read: {got}, not 3"));
    }
    w.clock.set(C1);
    let e2 = if same_engine { e } else { engine(&w, memo0) };
    check_level(wrong, &case, second, &e2, &w, None, "888");
}

/// 2. s = 3 at T1, corrected to 888 at T2: a fresh engine reads one level at an as-of between, another (in the same
///    world, as the first question of that engine) the same level with no as-of.
fn read_in_the_past(wrong: &mut Vec<String>, memo0: bool, level: (&str, &str)) {
    let w = world();
    let s = w.cell(S, &[]);
    w.publish(&s, "3", &t(10, 0));
    w.publish(&s, "888", &t(12, 0));
    let case = format!("2 read in the past (memo0 {memo0}, {} only)", level.0);
    check_level(wrong, &format!("{case}, between"), level, &engine(&w, memo0), &w, Some(&t(11, 0)), "3");
    check_level(wrong, &format!("{case}, then now"), level, &engine(&w, memo0), &w, None, "888");
}

/// The cases, by the level they read first (the first read stores the answers of that level and those below it).
#[test]
fn a_version_signed_ahead_or_read_in_the_past_does_not_leave_a_stale_answer() {
    let mut wrong = Vec::new();
    for memo0 in [false, true] {
        for same in [false, true] {
            // The first read at each level (it stores the answers of that level and those below it); then each level
            // alone, in a world of its own.
            for (_, first) in LEVELS {
                for second in LEVELS {
                    signed_ahead(&mut wrong, memo0, same, first, second);
                }
            }
        }
        for level in LEVELS {
            read_in_the_past(&mut wrong, memo0, level);
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
