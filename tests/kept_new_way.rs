//! The small probe of the fault of a figure kept because its new value was equal (PUSH-25-12/repro/kept-figure-new-input.py): `top = if a = 1
//! then b else c`, with a, b and c of DIFFERENT signatures (an argument name each: with one signature they share one hash and the fault
//! hides); a 1, b 10, c 10; ask; a 2; ask (10, kept because equal); c 99; ask: 99 wanted. A fresh engine for each question, and one long-lived
//! engine told of the changes (`World::publish` tells it); and the figure above it.
//!
//! Written for the old tags too: only `World::new`, `stored_fn`, `native_fn`, `publish`, `cell`, `cellref`, `engine`, `receipt_of`, `num`,
//! `args`, `int` and `number_arg` of tests/common (the same on v0.6.2, v0.7.0, v0.7.1, v0.8.1 and today's). Not compiled or run when written.
//! The outcome is the engine's: a wrong answer is listed at the end, with what each engine gave.

mod common;

use common::*;
use datumesh_engine::Engine;

const A: &str = "rates.example.org/a";
const B: &str = "rates.example.org/b";
const C: &str = "rates.example.org/c";
const TOP: &str = "calc.example.net/top";
const ABOVE: &str = "calc.example.net/above";

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(A, &[("ka", number_arg())]);
    w.stored_fn(B, &[("kb", number_arg())]);
    w.stored_fn(C, &[("kc", number_arg())]);
    w.native_fn(TOP, &[A, B, C], &[], |_, i, _| {
        if int(&i.read(A, &args(&[("ka", num("1"))]))?) == 1 {
            i.read(B, &args(&[("kb", num("1"))]))
        } else {
            i.read(C, &args(&[("kc", num("1"))]))
        }
    });
    w.native_fn(ABOVE, &[TOP], &[], |_, i, _| Ok(add(&i.read(TOP, &args(&[]))?, &num("0"))));
    w
}

fn put(w: &World, f: &str, k: &str, v: &str, n: u32) {
    w.publish(&w.cell(f, &[(k, num("1"))]), v, &t(10, n));
}

fn value(e: &Engine, w: &World, f: &str) -> String {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
        other => format!("{other:?}"),
    }
}

/// The steps of the repro; `top` is the figure asked (TOP, or ABOVE which reads it). Returns the wrong answers.
fn run(top: &str) -> Vec<String> {
    let w = world();
    let long = w.engine();
    let mut wrong = Vec::new();
    put(&w, A, "ka", "1", 1);
    put(&w, B, "kb", "10", 2);
    put(&w, C, "kc", "10", 3);
    let mut ask = |label: &str, want: &str, w: &World| {
        let (fresh, kept) = (value(&w.engine(), w, top), value(&long, w, top));
        eprintln!("kept_new_way: {top}: {label}: want {want}; a fresh engine {fresh}; the long-lived engine {kept}");
        if fresh != want {
            wrong.push(format!("{top}, {label}: a fresh engine gives {fresh}, want {want}"));
        }
        if kept != want {
            wrong.push(format!("{top}, {label}: the long-lived engine gives {kept}, want {want}"));
        }
    };
    ask("a=1", "10", &w);
    put(&w, A, "ka", "2", 4);
    ask("a=2 (equal: kept)", "10", &w);
    put(&w, C, "kc", "99", 5);
    ask("c=99", "99", &w);
    ask("c=99, again", "99", &w);
    wrong
}

fn finish(wrong: Vec<String>) {
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// 1. The figure kept because equal sees its new input.
#[test]
fn kn1_a_kept_figure_sees_its_new_input() {
    finish(run(TOP));
}

/// 2. The figure above it.
#[test]
fn kn2_the_figure_above_a_kept_figure() {
    finish(run(ABOVE));
}
