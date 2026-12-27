//! The word that stops (provisional; SPEC 15.12) against a plain oracle, in the manner of the specification's
//! tests/test_stop_word.py: random small worlds, several questions and changes in the life of one engine.
//!
//! A world is up to three layers of functions over a stored `s(k)`, k in 1..3 (a value, or not recorded):
//!
//! * layer 0: `plain` (`10 / s`) or `stopper` (`if s = 2 then stop("stop 0") else 10 / s`);
//! * a layer above reads the one below: `add` (below + 1), `stopper` (`if s = 5 then stop("stop i") else below`) or `wide`
//!   (`otherwise(sum(below(k: *)), 3)`);
//! * the question `q` is one of five forms: `sum(f(k: *))`, `otherwise(sum(f(k: *)), 7)`, `otherwise(sum(f(k: *)) + g(k: 1), 7)`,
//!   `g(k: 1) + otherwise(sum(f(k: *)), 7)` and `otherwise(g(k: 2), 7)`.
//!
//! The oracle below is written here from the text of 15.12 and nothing else: a stop is caught by nothing; `otherwise` catches
//! the absence and the empty; a list of a function that cannot stop ends at its first member without a value (absent), one of a
//! function that can stop goes on (and a stop in it is the answer, the first in key order); evaluation is strict and in order.
//! The same functions are native closures of the test runtime; each question is asked of a fresh engine and of the one
//! that has lived through the world's questions and changes, and both must give what the oracle gives.
//!
//! 300 worlds, a fixed seed, and floors that say the walk met what it is about: stops, stops after an ordinary fault in the
//! same list, values, and ordinary faults.

mod common;
#[path = "common/stop_support.rs"]
mod stop_support;

use std::collections::BTreeSet;

use common::*;
use datumesh_core::{Cell, Fault, Scalar};
use datumesh_engine::{Answer, Budget, Engine, EvalError, Inputs, Member};
use stop_support::*;

const WORLDS: usize = 300;
const SEED: u64 = 1225;
const STEPS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    PlainBase,
    StopperBase,
    Add,
    StopperUp,
    Wide,
}

#[derive(Clone, Copy, Debug)]
enum Form {
    List,
    Caught,
    Inside,
    Outside,
    Cell,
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

fn sname(n: usize) -> String {
    format!("rates.example.org/ws{n}")
}

fn fname(n: usize, i: usize) -> String {
    format!("calc.example.net/w{n}f{i}")
}

fn qname(n: usize) -> String {
    format!("calc.example.net/w{n}q")
}

fn ext() -> String {
    r#"{"extent":["1","2","3"],"type":"number","unit":"1","valid":false}"#.to_string()
}

fn kpat() -> datumesh_engine::SlicePattern {
    pattern(&[("k", open())])
}

fn k_of(c: &Cell) -> Scalar {
    c.args["k"].scalar().unwrap().clone()
}

fn total(ms: Vec<Member>) -> Scalar {
    sum(ms.iter().map(|m| &m.input.value))
}

fn otherwise(r: Result<Scalar, EvalError>, fallback: &str) -> Result<Scalar, EvalError> {
    match r {
        Err(EvalError::Fault(Fault::Absent | Fault::Empty)) => Ok(num(fallback)),
        other => other,
    }
}

type Body = Box<dyn Fn(&Cell, &mut dyn Inputs, &mut Budget) -> Result<Scalar, EvalError> + Send + Sync>;

fn layer_body(kind: Kind, idx: usize, s: String, below: Option<String>) -> Body {
    let below = move || below.clone().expect("a layer above reads the one below");
    match kind {
        Kind::PlainBase | Kind::StopperBase => Box::new(move |c, i, _| {
            let v = int(&i.read(&s, &args(&[("k", k_of(c))]))?);
            if kind == Kind::StopperBase && v == 2 {
                return Err(EvalError::Stopped(format!("stop {idx}")));
            }
            if v == 0 {
                return Err(EvalError::Fault(Fault::DivZero));
            }
            Ok(num(&(10 / v).to_string()))
        }),
        Kind::Add => {
            let below = below();
            Box::new(move |c, i, _| Ok(add(&i.read(&below, &args(&[("k", k_of(c))]))?, &num("1"))))
        }
        Kind::StopperUp => {
            let below = below();
            Box::new(move |c, i, _| {
                let v = int(&i.read(&s, &args(&[("k", k_of(c))]))?);
                if v == 5 {
                    return Err(EvalError::Stopped(format!("stop {idx}")));
                }
                i.read(&below, &args(&[("k", k_of(c))]))
            })
        }
        Kind::Wide => {
            let below = below();
            Box::new(move |_, i, _| otherwise(i.read_slice(&below, &kpat()).map(total), "3"))
        }
    }
}

fn inside(i: &mut dyn Inputs, ff: &str, fg: &str) -> Result<Scalar, EvalError> {
    let a = total(i.read_slice(ff, &kpat())?);
    let b = i.read(fg, &ka(1))?;
    Ok(add(&a, &b))
}

fn question_body(form: Form, ff: String, fg: String) -> Body {
    match form {
        Form::List => Box::new(move |_, i, _| Ok(total(i.read_slice(&ff, &kpat())?))),
        Form::Caught => Box::new(move |_, i, _| otherwise(i.read_slice(&ff, &kpat()).map(total), "7")),
        Form::Inside => Box::new(move |_, i, _| otherwise(inside(i, &ff, &fg), "7")),
        Form::Outside => Box::new(move |_, i, _| {
            let b = i.read(&fg, &ka(1))?;
            let a = otherwise(i.read_slice(&ff, &kpat()).map(total), "7")?;
            Ok(add(&b, &a))
        }),
        Form::Cell => Box::new(move |_, i, _| otherwise(i.read(&fg, &ka(2)), "7")),
    }
}

struct Spec {
    kinds: Vec<Kind>,
    f: usize,
    g: usize,
    form: Form,
}

fn define_world(w: &World, n: usize, spec: &Spec) {
    let s = sname(n);
    w.stored_fn(&s, &[("k", number_arg())]);
    for (i, kind) in spec.kinds.iter().enumerate() {
        let name = fname(n, i);
        let below = (i > 0).then(|| fname(n, i - 1));
        let own = matches!(kind, Kind::StopperBase | Kind::StopperUp);
        let body = format!("{name}{}", if own { " #stop" } else { "" });
        let mut inputs: Vec<&str> = vec![s.as_str()];
        if let Some(b) = &below {
            inputs.push(b.as_str());
        }
        define(w, &name, &body, &inputs, &[("k", &ext())], BIND_TX, layer_body(*kind, i, s.clone(), below.clone()));
    }
    let (ff, fg) = (fname(n, spec.f), fname(n, spec.g));
    let q = qname(n);
    define(w, &q, &q, &[ff.as_str(), fg.as_str()], &[], BIND_TX, question_body(spec.form, ff.clone(), fg.clone()));
}

// ---- the oracle ------------------------------------------------------------------------------------------------------------

/// What a cell gives: a value, an ordinary fault (`div`, `nc`: not covered, `absent`) or a stop (its text, the layer and the key).
#[derive(Clone, Debug, PartialEq, Eq)]
enum R {
    V(i128),
    Fault(&'static str),
    Stop(String, usize, i128),
}

struct Oracle<'a> {
    state: &'a [Option<i64>; 3],
    kinds: &'a [Kind],
    /// The layers whose list had a stop after an ordinary fault.
    fault_then_stop: BTreeSet<usize>,
}

impl Oracle<'_> {
    fn can_stop(&self, i: usize) -> bool {
        matches!(self.kinds[i], Kind::StopperBase | Kind::StopperUp) || (i > 0 && self.can_stop(i - 1))
    }

    fn cell(&mut self, i: usize, k: i128) -> R {
        let s = self.state[k as usize - 1];
        if i == 0 {
            return match s {
                None => R::Fault("nc"),
                Some(2) if self.kinds[0] == Kind::StopperBase => R::Stop("stop 0".into(), 0, k),
                Some(0) => R::Fault("div"),
                Some(v) => R::V(10 / v as i128),
            };
        }
        match self.kinds[i] {
            Kind::Wide => match self.listing(i - 1) {
                R::Fault("absent") => R::V(3),
                r => r,
            },
            Kind::StopperUp => match s {
                None => R::Fault("nc"),
                Some(5) => R::Stop(format!("stop {i}"), i, k),
                Some(_) => self.cell(i - 1, k),
            },
            _ => match self.cell(i - 1, k) {
                R::V(v) => R::V(v + 1),
                r => r,
            },
        }
    }

    /// `sum(f_i(k: *))`: the members in key order.
    fn listing(&mut self, i: usize) -> R {
        let (mut seen_fault, mut total) = (false, 0);
        for k in 1..=3 {
            match self.cell(i, k) {
                r @ R::Stop(..) => {
                    if seen_fault {
                        self.fault_then_stop.insert(i);
                    }
                    return r;
                }
                R::Fault(_) => {
                    if !self.can_stop(i) {
                        return R::Fault("absent");
                    }
                    seen_fault = true;
                }
                R::V(v) => total += v,
            }
        }
        if seen_fault {
            R::Fault("absent")
        } else {
            R::V(total)
        }
    }
}

fn caught(r: R, fallback: i128) -> R {
    if r == R::Fault("absent") {
        R::V(fallback)
    } else {
        r
    }
}

/// `a + b`, strict and in order: a result that is no value ends it, and the second is not looked at.
fn plus(a: R, b: impl FnOnce() -> R) -> R {
    match a {
        R::V(x) => match b() {
            R::V(y) => R::V(x + y),
            r => r,
        },
        other => other,
    }
}

fn ask_oracle(o: &mut Oracle, form: Form, f: usize, g: usize) -> R {
    match form {
        Form::List => o.listing(f),
        Form::Caught => {
            let r = o.listing(f);
            caught(r, 7)
        }
        Form::Inside => {
            let a = o.listing(f);
            let r = plus(a, || o.cell(g, 1));
            caught(r, 7)
        }
        Form::Outside => {
            let b = o.cell(g, 1);
            plus(b, || {
                let r = o.listing(f);
                caught(r, 7)
            })
        }
        Form::Cell => {
            let r = o.cell(g, 2);
            caught(r, 7)
        }
    }
}

// ---- the walk --------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ans {
    V(i128),
    Fault(&'static str),
    Stop(String, Cell),
}

fn of_engine(a: &Answer) -> Ans {
    match a {
        Answer::Receipt(_) => Ans::V(int(receipt_of(a).value())),
        Answer::NotCovered { fault: None } => Ans::Fault("nc"),
        Answer::NotCovered { fault: Some(Fault::DivZero) } => Ans::Fault("div"),
        Answer::NotCovered { fault: Some(Fault::Absent) } => Ans::Fault("absent"),
        Answer::Stopped(_) => {
            let (cell, text) = stopped_of(a);
            Ans::Stop(text, cell)
        }
        other => panic!("{other:?}"),
    }
}

fn of_oracle(w: &World, n: usize, r: &R) -> Ans {
    match r {
        R::V(v) => Ans::V(*v),
        R::Fault(f) => Ans::Fault(f),
        R::Stop(text, layer, k) => Ans::Stop(text.clone(), w.cell(&fname(n, *layer), &[("k", num(&k.to_string()))])),
    }
}

#[derive(Default, Debug)]
struct Counts {
    stops: usize,
    values: usize,
    faults: usize,
    fault_then_stop: usize,
    questions: usize,
}

fn ask(
    w: &World,
    n: usize,
    spec: &Spec,
    state: &[Option<i64>; 3],
    long: &Engine,
    wrong: &mut Vec<String>,
    c: &mut Counts,
) {
    let mut o = Oracle { state, kinds: &spec.kinds, fault_then_stop: BTreeSet::new() };
    let want = ask_oracle(&mut o, spec.form, spec.f, spec.g);
    c.questions += 1;
    c.fault_then_stop += o.fault_then_stop.len();
    match want {
        R::Stop(..) => c.stops += 1,
        R::V(_) => c.values += 1,
        R::Fault(_) => c.faults += 1,
    }
    let expected = of_oracle(w, n, &want);
    let q = w.cellref(&qname(n), &[]);
    for (who, e) in [("the engine of the world", long), ("a new engine", &*engine(w))] {
        let got = of_engine(&e.get(&q, None).unwrap());
        if got != expected {
            wrong.push(format!(
                "world {n}: {who} gives {got:?}, the oracle gives {expected:?}: layers {:?}, form {:?} over {} and {}, state {state:?}",
                spec.kinds, spec.form, spec.f, spec.g
            ));
        }
    }
}

#[test]
fn a_stop_that_is_reached_is_the_answer_and_nothing_else_is_changed() {
    let mut rnd = Rng(SEED.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let w = World::new();
    let mut tick = 0usize;
    let mut tx = move || {
        tick += 1;
        format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", tick / 3600, (tick / 60) % 60, tick % 60)
    };
    let (mut wrong, mut counts) = (Vec::new(), Counts::default());
    for n in 0..WORLDS {
        let layers = rnd.below(3) + 1;
        let mut kinds = vec![if rnd.below(2) == 0 { Kind::PlainBase } else { Kind::StopperBase }];
        for _ in 1..layers {
            kinds.push([Kind::Add, Kind::StopperUp, Kind::Wide][rnd.below(3)]);
        }
        let form = [Form::List, Form::Caught, Form::Inside, Form::Outside, Form::Cell][rnd.below(5)];
        let spec = Spec { kinds, f: rnd.below(layers), g: rnd.below(layers), form };
        define_world(&w, n, &spec);
        let first = [None, Some(0), Some(0), Some(1), Some(2), Some(2), Some(5), Some(5)];
        let mut state: [Option<i64>; 3] = [0; 3].map(|_| first[rnd.below(first.len())]);
        let put = |k: usize, v: i64, at: &str| {
            w.publish(&w.cell(&sname(n), &[("k", num(&(k + 1).to_string()))]), &v.to_string(), at)
        };
        for (k, v) in state.iter().enumerate() {
            if let Some(v) = v {
                put(k, *v, &tx());
            }
        }
        let long = engine(&w);
        for step in 0..STEPS {
            // The first thing is a question; then questions and changes as they fall.
            if step == 0 || rnd.below(2) == 0 {
                ask(&w, n, &spec, &state, &long, &mut wrong, &mut counts);
            } else {
                let k = rnd.below(3);
                let v = [0, 1, 2, 5][rnd.below(4)];
                state[k] = Some(v);
                put(k, v, &tx());
            }
        }
        // Whatever the last move was, the world ends with a question.
        ask(&w, n, &spec, &state, &long, &mut wrong, &mut counts);
    }
    eprintln!("stop_word_random: {WORLDS} worlds: {counts:?}");
    for x in wrong.iter().take(10) {
        eprintln!("stop_word_random: WRONG: {x}");
    }
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
    // The walk has met what it is about.
    assert!(counts.stops >= 40, "stops: {counts:?}");
    assert!(counts.fault_then_stop >= 15, "a stop after an ordinary fault in one list: {counts:?}");
    assert!(counts.values >= 30, "values: {counts:?}");
    assert!(counts.faults >= 10, "ordinary faults: {counts:?}");
}
