//! A random walk made SHARP for the SECOND form of the fault of a kept figure: a figure two (or more) levels above an `otherwise` that caught a
//! fault stays at the value it had while the fault was caught (see kept_figure_new_input.rs, k15, and random_formulas.rs for the first form).
//! Written third (track 1, 25 Dec; test writer's; not compiled or run when written); only the API v0.7.1 and v0.8.1 have, so it runs on the old
//! engines too (`World::new`, `stored_fn`, `native_fn`, `publish`, `engine`, `EvalError::Fault`).
//!
//! Three groups k: `e_k` is a worked-out cell that FAULTS while `a_k` = 0 and otherwise is 5 (or the stored `s_k`); `d_k = otherwise(e_k, b_k)`;
//! `p_k = d_k`; `q_k = p_k`; `r_k = q_k`. Stored functions have signatures of their own; values are from {0, 1, 2}. The moves: `a_k` from 0 to 1
//! and back (40 %), `b_k` (20 %), questions (40 %), mostly of `q_k` or `r_k` ALONE (asking `p_k` or `d_k` in between heals the fault). Every ask is
//! made by a fresh engine and by a long-lived told one and compared with what the recorded values say (an oracle in Rust).
//!
//! The shape is COUNTED in the walk: `q_k` or `r_k` asked while `e_k` faulted, then `a_k` changed so that `e_k` has a value (or `b_k` changed while
//! it faulted), then `q_k` or `r_k` asked again with neither `p_k` nor `d_k` asked in between. Printed, with a floor of 20 a seed (a walk that has
//! gone blunt fails). Three fixed seeds, one test each; RO_SEED, RO_WORLDS and RO_STEPS override them (default 14 worlds of 60 steps).
//! Expected red on every old engine, green on one-line.

mod common;

use common::*;
use datumesh_core::Fault;
use datumesh_engine::{Answer, Engine, EngineError, EvalError};

const K: usize = 3;
const FLOOR: usize = 20;
const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;

fn a(k: usize) -> String {
    format!("rates.example.org/a{k}")
}
fn b(k: usize) -> String {
    format!("rates.example.org/b{k}")
}
fn s(k: usize) -> String {
    format!("rates.example.org/s{k}")
}
fn fig(letter: &str, k: usize) -> String {
    format!("calc.example.net/{letter}{k}")
}
fn karg(f: &str) -> String {
    format!("k_{}", f.rsplit('/').next().unwrap())
}

fn rd(i: &mut dyn datumesh_engine::Inputs, f: &str) -> Result<datumesh_core::Scalar, EvalError> {
    i.read(f, &args(&[(karg(f).as_str(), num("1"))]))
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

#[derive(Clone, Copy)]
struct Truth {
    a: [i64; K],
    b: [i64; K],
    s: [i64; K],
    /// Whether e_k reads s_k (else it is 5) when it has a value.
    uses_s: [bool; K],
}

impl Truth {
    /// The value of d_k, p_k, q_k and r_k alike.
    fn d(&self, k: usize) -> i64 {
        if self.a[k] == 0 {
            self.b[k]
        } else if self.uses_s[k] {
            self.s[k]
        } else {
            5
        }
    }
    fn e_faults(&self, k: usize) -> bool {
        self.a[k] == 0
    }
}

fn world(uses_s: [bool; K]) -> World {
    let mut w = World::new();
    for k in 0..K {
        for f in [a(k), b(k), s(k)] {
            let arg = karg(&f);
            w.stored_fn(&f, &[(arg.as_str(), ONE)]);
        }
    }
    for (k, use_s) in uses_s.into_iter().enumerate() {
        w.native_fn(&fig("e", k), &[a(k).as_str(), s(k).as_str()], &[], move |_, i, _| {
            if int(&rd(i, &a(k))?) == 0 {
                Err(EvalError::Fault(Fault::Absent))
            } else if use_s {
                rd(i, &s(k))
            } else {
                Ok(num("5"))
            }
        });
        w.native_fn(&fig("d", k), &[fig("e", k).as_str(), b(k).as_str()], &[], move |_, i, _| {
            match i.read(&fig("e", k), &args(&[])) {
                Err(EvalError::Fault(_)) => rd(i, &b(k)),
                other => other,
            }
        });
        for (from, to) in [("d", "p"), ("p", "q"), ("q", "r")] {
            w.native_fn(&fig(to, k), &[fig(from, k).as_str()], &[], move |_, i, _| i.read(&fig(from, k), &args(&[])));
        }
    }
    w
}

fn value(e: &Engine, w: &World, f: &str) -> Option<i64> {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(x @ Answer::Receipt(_)) => Some(int(receipt_of(&x).value()) as i64),
        Ok(_) | Err(EngineError::NotCovered { .. }) => None,
        Err(err) => panic!("{f}: {err}"),
    }
}

/// The shape's state for one group: 0 nothing; 1 q or r asked while e faulted; 2 then a or b changed so that it can matter.
#[derive(Clone, Copy, Default)]
struct Shape {
    stage: u8,
}

fn walk(seed: u64, worlds: usize, steps: usize) -> (Vec<String>, usize) {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut wrong, mut count) = (Vec::new(), 0usize);
    for world_no in 0..worlds {
        let uses_s = [r.below(2) == 0, r.below(2) == 0, r.below(2) == 0];
        let w = world(uses_s);
        let mut tick = 0usize;
        let mut tx = move || {
            tick += 1;
            format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", tick / 3600, (tick / 60) % 60, tick % 60)
        };
        let put = |w: &World, f: &str, v: i64, at: &str| {
            w.publish(&w.cell(f, &[(karg(f).as_str(), num("1"))]), &v.to_string(), at);
        };
        let mut truth = Truth { a: [0; K], b: [0; K], s: [0; K], uses_s };
        for k in 0..K {
            truth.a[k] = 0;
            truth.b[k] = r.below(3) as i64;
            truth.s[k] = r.below(3) as i64;
            put(&w, &a(k), truth.a[k], &tx());
            put(&w, &b(k), truth.b[k], &tx());
            put(&w, &s(k), truth.s[k], &tx());
        }
        let long = w.engine();
        let mut shape = [Shape::default(); K];
        let ask = |w: &World,
                   r: &mut Rng,
                   truth: &Truth,
                   shape: &mut [Shape; K],
                   k: usize,
                   wrong: &mut Vec<String>,
                   count: &mut usize,
                   step: usize| {
            // Mostly q or r alone; now and then p or d (which heals the fault).
            let (letter, deep) = match r.below(20) {
                0 => ("d", false),
                1 => ("p", false),
                x if x < 11 => ("q", true),
                _ => ("r", true),
            };
            let f = fig(letter, k);
            let st = &mut shape[k];
            if deep {
                if st.stage == 2 {
                    *count += 1;
                    st.stage = 0;
                }
                if truth.e_faults(k) {
                    st.stage = 1;
                }
            } else {
                st.stage = 0;
            }
            let want = truth.d(k);
            for (who, got) in
                [("a fresh engine", value(&w.engine(), w, &f)), ("the long-lived engine", value(&long, w, &f))]
            {
                if got != Some(want) {
                    wrong.push(format!(
                        "seed {seed}, world {world_no}, step {step}: {f}: {who} gives {got:?}, the recorded values give {want} (a {}, b {}, s {}, reads s: {})",
                        truth.a[k], truth.b[k], truth.s[k], truth.uses_s[k]
                    ));
                }
            }
        };
        for step in 1..=steps {
            let k = r.below(K);
            let roll = r.below(100);
            if roll < 40 {
                // a_k from 0 to 1 and back.
                let was_faulting = truth.e_faults(k);
                truth.a[k] = if truth.a[k] == 0 { 1 } else { 0 };
                put(&w, &a(k), truth.a[k], &tx());
                if shape[k].stage == 1 && was_faulting && !truth.e_faults(k) {
                    shape[k].stage = 2;
                }
            } else if roll < 60 {
                let was_faulting = truth.e_faults(k);
                truth.b[k] = r.below(3) as i64;
                put(&w, &b(k), truth.b[k], &tx());
                if shape[k].stage == 1 && was_faulting {
                    shape[k].stage = 2;
                }
            } else {
                ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, step);
            }
        }
    }
    (wrong, count)
}

fn run_seed(default: u64) {
    let seed: u64 = std::env::var("RO_SEED").ok().and_then(|x| x.parse().ok()).unwrap_or(default);
    let worlds: usize = std::env::var("RO_WORLDS").ok().and_then(|x| x.parse().ok()).unwrap_or(14);
    let steps: usize = std::env::var("RO_STEPS").ok().and_then(|x| x.parse().ok()).unwrap_or(60);
    let (wrong, count) = walk(seed, worlds, steps);
    eprintln!("random_otherwise: seed {seed}: {worlds} worlds of {steps} steps: the shape of the fault was visited {count} times (floor {FLOOR})");
    for w in &wrong {
        eprintln!("random_otherwise: WRONG: {w}");
    }
    assert!(count >= FLOOR, "the walk has gone blunt: the shape was visited {count} times, floor {FLOOR}");
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
}

#[test]
fn ro1_seed_11() {
    run_seed(11);
}

#[test]
fn ro2_seed_22() {
    run_seed(22);
}

#[test]
fn ro3_seed_33() {
    run_seed(33);
}
