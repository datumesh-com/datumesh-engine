//! A random walk made SHARP for one fault: a figure kept because its new value was equal goes on citing its OLD inputs (see
//! kept_figure_new_input.rs; the walk there passed on the unrepaired engine, so it was no guard). Written second (track 1, 25 Dec; test
//! writer's); not compiled or run when written.
//!
//! Each world has three figures `t_k = if c_k = 1 then a_k else (b_k, or the sum of the list l_k)` over stored cells of DIFFERENT
//! signatures with values from a set of two (the list members 0 or 1), and two readers above each (`u_k = t_k`, `v_k = u_k`). The moves are
//! biased to the shape of the fault: flip a condition (and ask at once, usually); change the cell only the branch NOW taken reads (and ask
//! again); change the other branch's (asked rarely); or ask. Every ask is made by a fresh engine and by a long-lived told engine and compared
//! with what the recorded values say (an oracle in Rust, no second engine).
//!
//! The shape is COUNTED in the walk itself: a figure's branch moved while its value stayed equal AND it was asked at that moment, and
//! later a cell only the new branch reads was changed, and it was asked again. The count is printed and must be above a floor, so a walk
//! that has gone blunt fails (a guard of the guard). Three fixed seeds, one test each (a seed settable by RF_SEED, the worlds by
//! RF_WORLDS, the steps of each by RF_STEPS: default 14 worlds of 60 steps). Expected RED on the unrepaired engine with each seed.

mod common;

use common::*;
use datumesh_engine::{Answer, Engine, EngineError, EvalError, Inputs};

const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;
const K: usize = 3;
/// The floor of the shape's count in one test (the walk has gone blunt below it).
const FLOOR: usize = 20;

fn karg(f: &str) -> String {
    format!("k_{}", f.rsplit('/').next().unwrap())
}

fn rd(i: &mut dyn Inputs, f: &str) -> Result<datumesh_core::Scalar, EvalError> {
    i.read(f, &args(&[(karg(f).as_str(), num("1"))]))
}

fn ls(i: &mut dyn Inputs, f: &str) -> Result<datumesh_core::Scalar, EvalError> {
    let ms = i.read_slice(f, &pattern(&[(karg(f).as_str(), open())]))?;
    Ok(sum(ms.iter().map(|m| &m.input.value)))
}

fn cname(k: usize) -> String {
    format!("rates.example.org/c{k}")
}
fn aname(k: usize) -> String {
    format!("rates.example.org/a{k}")
}
fn bname(k: usize) -> String {
    format!("rates.example.org/b{k}")
}
fn lname(k: usize) -> String {
    format!("rates.example.org/l{k}")
}
fn tname(k: usize) -> String {
    format!("calc.example.net/t{k}")
}
fn uname(k: usize) -> String {
    format!("calc.example.net/u{k}")
}
fn vname(k: usize) -> String {
    format!("calc.example.net/v{k}")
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

/// What the recorded values say.
struct Truth {
    c: [i64; K],
    a: [i64; K],
    b: [i64; K],
    l: [[i64; 3]; K],
    uses_list: [bool; K],
}

impl Truth {
    /// The branch taken (true: the `a` branch) and the value of t_k.
    fn t(&self, k: usize) -> (bool, i64) {
        if self.c[k] == 1 {
            (true, self.a[k])
        } else if self.uses_list[k] {
            (false, self.l[k].iter().sum())
        } else {
            (false, self.b[k])
        }
    }
}

/// The shape's count for one figure: 0 nothing; 1 the branch moved with the value equal, and it was asked; 2 then a cell only the new
/// branch reads changed.
#[derive(Clone, Copy, Default)]
struct Shape {
    last: Option<(bool, i64)>,
    stage: u8,
}

fn world(uses_list: [bool; K]) -> World {
    let mut w = World::new();
    for k in 0..K {
        for f in [cname(k), aname(k), bname(k)] {
            let a = karg(&f);
            w.stored_fn(&f, &[(a.as_str(), ONE)]);
        }
        let (l, a) = (lname(k), karg(&lname(k)));
        w.stored_fn(&l, &[(a.as_str(), r#"{"extent":["1","2","3"],"type":"number","unit":"1","valid":false}"#)]);
    }
    for k in 0..K {
        let list = uses_list[k];
        w.native_fn(
            &tname(k),
            &[cname(k).as_str(), aname(k).as_str(), bname(k).as_str(), lname(k).as_str()],
            &[],
            move |_, i, _| {
                if int(&rd(i, &cname(k))?) == 1 {
                    rd(i, &aname(k))
                } else if list {
                    ls(i, &lname(k))
                } else {
                    rd(i, &bname(k))
                }
            },
        );
        w.native_fn(&uname(k), &[tname(k).as_str()], &[], move |_, i, _| i.read(&tname(k), &args(&[])));
        w.native_fn(&vname(k), &[uname(k).as_str()], &[], move |_, i, _| i.read(&uname(k), &args(&[])));
    }
    w
}

fn value(e: &Engine, w: &World, f: &str) -> Option<i64> {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(a @ Answer::Receipt(_)) => Some(int(receipt_of(&a).value()) as i64),
        Ok(_) | Err(EngineError::NotCovered { .. }) => None,
        Err(e) => panic!("{f}: {e}"),
    }
}

/// One seed: `worlds` worlds of `steps` steps. Returns (the wrong answers, the count of the shape).
fn walk(seed: u64, worlds: usize, steps: usize) -> (Vec<String>, usize) {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut wrong, mut count) = (Vec::new(), 0usize);
    for world_no in 0..worlds {
        let uses_list = [r.below(2) == 0, r.below(2) == 0, r.below(2) == 0];
        let w = world(uses_list);
        let mut tick = 0usize;
        let mut tx = move || {
            tick += 1;
            format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", tick / 3600, (tick / 60) % 60, tick % 60)
        };
        let mut truth = Truth { c: [1; K], a: [1; K], b: [1; K], l: [[1; 3]; K], uses_list };
        let publish = |w: &World, f: &str, key: &str, v: i64, tx: &str| {
            w.publish(&w.cell(f, &[(karg(f).as_str(), num(key))]), &v.to_string(), tx);
        };
        for k in 0..K {
            truth.c[k] = 1 + r.below(2) as i64;
            truth.a[k] = 1 + r.below(2) as i64;
            truth.b[k] = 1 + r.below(2) as i64;
            publish(&w, &cname(k), "1", truth.c[k], &tx());
            publish(&w, &aname(k), "1", truth.a[k], &tx());
            publish(&w, &bname(k), "1", truth.b[k], &tx());
            for n in 0..3 {
                truth.l[k][n] = r.below(2) as i64;
                publish(&w, &lname(k), &(n + 1).to_string(), truth.l[k][n], &tx());
            }
        }
        let long = w.engine();
        let mut shape = [Shape::default(); K];
        // Asks figure `k` at a level; counts the shape; compares both engines with the recorded values.
        let ask = |w: &World,
                   r: &mut Rng,
                   truth: &Truth,
                   shape: &mut [Shape; K],
                   k: usize,
                   wrong: &mut Vec<String>,
                   count: &mut usize,
                   step: usize| {
            let (name, level) = match r.below(3) {
                0 => (tname(k), "t"),
                1 => (uname(k), "u"),
                _ => (vname(k), "v"),
            };
            let (branch, want) = truth.t(k);
            let s = &mut shape[k];
            match s.stage {
                2 => {
                    *count += 1;
                    s.stage = 0;
                }
                0 => {
                    if let Some((b, v)) = s.last {
                        if b != branch && v == want {
                            s.stage = 1;
                        }
                    }
                }
                _ => {}
            }
            s.last = Some((branch, want));
            for (who, got) in
                [("a fresh engine", value(&w.engine(), w, &name)), ("the long-lived engine", value(&long, w, &name))]
            {
                if got != Some(want) {
                    wrong.push(format!(
                        "seed {seed}, world {world_no}, step {step}: {level}{k}: {who} gives {got:?}, the recorded values give {want} (c {}, a {}, b {}, l {:?}, list {})",
                        truth.c[k], truth.a[k], truth.b[k], truth.l[k], truth.uses_list[k]
                    ));
                }
            }
        };
        for k in 0..K {
            ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, 0);
        }
        for step in 1..=steps {
            let k = r.below(K);
            let roll = r.below(100);
            if roll < 30 {
                // Flip the condition; ask at once, usually.
                truth.c[k] = 3 - truth.c[k];
                publish(&w, &cname(k), "1", truth.c[k], &tx());
                if r.below(10) < 9 {
                    ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, step);
                }
            } else if roll < 60 {
                // Change the cell only the branch NOW taken reads; ask again, usually.
                if truth.c[k] == 1 {
                    truth.a[k] = 1 + r.below(2) as i64;
                    publish(&w, &aname(k), "1", truth.a[k], &tx());
                } else if truth.uses_list[k] {
                    let n = r.below(3);
                    truth.l[k][n] = r.below(2) as i64;
                    publish(&w, &lname(k), &(n + 1).to_string(), truth.l[k][n], &tx());
                } else {
                    truth.b[k] = 1 + r.below(2) as i64;
                    publish(&w, &bname(k), "1", truth.b[k], &tx());
                }
                if shape[k].stage == 1 {
                    shape[k].stage = 2;
                }
                if r.below(10) < 9 {
                    ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, step);
                }
            } else if roll < 75 {
                // The other branch's cell; asked rarely.
                if truth.c[k] == 1 {
                    if truth.uses_list[k] {
                        let n = r.below(3);
                        truth.l[k][n] = r.below(2) as i64;
                        publish(&w, &lname(k), &(n + 1).to_string(), truth.l[k][n], &tx());
                    } else {
                        truth.b[k] = 1 + r.below(2) as i64;
                        publish(&w, &bname(k), "1", truth.b[k], &tx());
                    }
                } else {
                    truth.a[k] = 1 + r.below(2) as i64;
                    publish(&w, &aname(k), "1", truth.a[k], &tx());
                }
                if r.below(10) < 3 {
                    ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, step);
                }
            } else {
                ask(&w, &mut r, &truth, &mut shape, k, &mut wrong, &mut count, step);
            }
        }
    }
    (wrong, count)
}

fn run_seed(default: u64) {
    let seed: u64 = std::env::var("RF_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(default);
    let worlds: usize = std::env::var("RF_WORLDS").ok().and_then(|s| s.parse().ok()).unwrap_or(14);
    let steps: usize = std::env::var("RF_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let (wrong, count) = walk(seed, worlds, steps);
    eprintln!("random_formulas: seed {seed}: {worlds} worlds of {steps} steps: the shape of the fault was visited {count} times (floor {FLOOR})");
    for w in &wrong {
        eprintln!("random_formulas: WRONG: {w}");
    }
    assert!(count >= FLOOR, "the walk has gone blunt: the shape was visited {count} times, floor {FLOOR}");
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
}

#[test]
fn rf1_seed_11() {
    run_seed(11);
}

#[test]
fn rf2_seed_22() {
    run_seed(22);
}

#[test]
fn rf3_seed_33() {
    run_seed(33);
}
