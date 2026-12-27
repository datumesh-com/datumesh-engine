//! Engine 0.8.1 speed repair, WORKED-OUT lists kept between requests (track 1, 25 Dec): a slice over a computed
//! function's results (or a map over one) is kept and trusted on one statement. It switches on only once
//! `memo_known_through` was called, so every engine here is told as datumesh-local tells it:
//!   - `Resolver::clear_caught_up` after a write by another process: `clear_memo`, then `memo_known_through(horizon)`;
//!   - `Resolver::own_writes_told`, after this process's own write: `stored_version_added(cell)` for each version
//!     (here: `World::publish` on a registered engine), then `memo_known_through(new horizon)`, WITHOUT a clear.
//!
//! Part H (first, written from a review by reading: they should FAIL on the tree they were written against) pins the
//! hole in the second way. Parts A to G follow (differential: a told engine against a fresh engine).
//!
//! No new API beyond `cache_bytes` (tests/kept_memory.rs) and `memo_capacity`.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use common::*;
use datumesh_core::{Cell, CellRef, Fault};
use datumesh_engine::{Answer, Engine, EngineBuilder, EngineError, EvalError};

pub const LEAFB: &str = "rates.example.org/leafb";
pub const LEAFA: &str = "rates.example.org/leafa";
pub const DIR: &str = "rates.example.org/dir";
pub const M3: &str = "calc.example.net/m3";
pub const M2: &str = "calc.example.net/m2";
pub const M1: &str = "calc.example.net/m1";
pub const ROLL3: &str = "calc.example.net/roll3";
pub const ROLL: &str = "calc.example.net/roll";
pub const SLOW: &str = "calc.example.net/slow";
pub const ROLL2: &str = "calc.example.net/roll2";
pub const ROLLR: &str = "calc.example.net/rollr";
pub const FAIL: &str = "calc.example.net/failing";
pub const LED: &str = "rates.example.org/led";
pub const DAYFIG: &str = "calc.example.net/dayfig";
pub const SPAN: &str = "calc.example.net/span";
pub const DAYS: [&str; 4] = ["2024-03-11", "2024-03-12", "2024-03-13", "2024-03-14"];
const DAY_EXT: &str = r#"{"extent":["2024-03-11","2024-03-12","2024-03-13","2024-03-14"],"type":"date","valid":false}"#;
const STR: &str = r#"{"type":"string","valid":false}"#;

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

/// A gate a slow list reader waits at: it says when it is in (after reading the list) and waits to be released.
#[derive(Default)]
pub struct Gate {
    state: Mutex<(bool, bool)>, // (in, released)
    cv: Condvar,
}

impl Gate {
    fn enter_and_wait(&self) {
        let mut s = self.state.lock().unwrap();
        s.0 = true;
        self.cv.notify_all();
        while !s.1 {
            s = self.cv.wait(s).unwrap();
        }
    }
    fn wait_in(&self) {
        let mut s = self.state.lock().unwrap();
        while !s.0 {
            s = self.cv.wait(s).unwrap();
        }
    }
    fn release(&self) {
        self.state.lock().unwrap().1 = true;
        self.cv.notify_all();
    }
}

/// leafb, leafa, dir stored over rows 1..=rows; m3(n) = leafb(n) (0 when it has no value); m2(n) = m3(n) + leafa(n);
/// m1(n) = 2 * m2(n) + dir(n); roll3(k) = the sum of the slice m3(n: *) + k;
/// roll(k) = the sum of the slice m1(n: *) + k;
/// slow(k) = roll3(k) read then held at `gate` until released.
pub fn world_of(rows: usize, gate: Option<Arc<Gate>>) -> World {
    let mut w = World::new();
    for f in [LEAFB, LEAFA, DIR] {
        w.stored_fn(f, &[("n", &ext(rows))]);
    }
    w.native_fn(M3, &[LEAFB], &[("n", &ext(rows))], |c, i, _| {
        match i.read(LEAFB, &args(&[("n", c.args["n"].scalar().unwrap().clone())])) {
            Err(EvalError::InputNotCovered { .. }) => Ok(num("0")),
            other => other,
        }
    });
    w.native_fn(M2, &[M3, LEAFA], &[("n", &ext(rows))], |c, i, _| {
        let n = c.args["n"].scalar().unwrap().clone();
        Ok(add(&i.read(M3, &args(&[("n", n.clone())]))?, &i.read(LEAFA, &args(&[("n", n)]))?))
    });
    w.native_fn(M1, &[M2, DIR], &[("n", &ext(rows))], |c, i, _| {
        let n = c.args["n"].scalar().unwrap().clone();
        let m2 = i.read(M2, &args(&[("n", n.clone())]))?;
        Ok(add(&add(&m2, &m2), &i.read(DIR, &args(&[("n", n)]))?))
    });
    w.native_fn(ROLL3, &[M3], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(M3, &pattern(&[("n", open())]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    w.native_fn(ROLL, &[M1], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(M1, &pattern(&[("n", open())]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    w.native_fn(ROLL2, &[M1], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(M1, &pattern(&[("n", open())]))?;
        let top = ms.iter().map(|m| int(&m.input.value)).max().unwrap_or(0);
        Ok(add(&num(&top.to_string()), c.args["k"].scalar().unwrap()))
    });
    w.native_fn(ROLLR, &[M1], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(M1, &pattern(&[("n", range(num("2"), num("3")))]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    w.native_fn(FAIL, &[M1], &[("k", number_arg())], |_, i, _| {
        let _ = i.read_slice(M1, &pattern(&[("n", open())]))?;
        Err(EvalError::Fault(Fault::Absent))
    });
    w.stored_fn(LED, &[("day", r#"{"type":"date","valid":false}"#), ("row", STR)]);
    w.native_fn(DAYFIG, &[LED], &[("d", DAY_EXT)], |c, i, _| {
        let d = c.args["d"].scalar().unwrap().clone();
        let ms = i.read_slice(LED, &pattern(&[("day", bound(d)), ("row", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w.native_fn(SPAN, &[DAYFIG], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(DAYFIG, &pattern(&[("d", range(date(DAYS[0]), date(DAYS[2])))]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    let g = gate;
    w.native_fn(SLOW, &[M3], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(M3, &pattern(&[("n", open())]))?;
        if let Some(g) = &g {
            g.enter_and_wait();
        }
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    w
}

/// The stored model of the rows the answers are checked against.
#[derive(Clone)]
pub struct Rows {
    pub leafb: Vec<i64>,
    pub leafa: Vec<i64>,
    pub dir: Vec<i64>,
    n: usize,
}

impl Rows {
    pub fn roll3(&self, k: i64) -> i64 {
        self.leafb.iter().sum::<i64>() + k
    }
    pub fn roll(&self, k: i64) -> i64 {
        (0..self.leafb.len()).map(|i| 2 * (self.leafb[i] + self.leafa[i]) + self.dir[i]).sum::<i64>() + k
    }
}

fn tx(n: usize) -> String {
    format!("2024-03-12T{:02}:{:02}:{:02}.000000Z", n / 3600, (n / 60) % 60, n % 60)
}

fn cell(w: &World, f: &str, n: usize) -> Cell {
    w.cell(f, &[("n", num(&n.to_string()))])
}

/// Rows 1..=have stored (the others have no value yet).
pub fn seed(w: &World, rows: usize, have: usize) -> Rows {
    let mut m = Rows { leafb: vec![0; rows], leafa: vec![0; rows], dir: vec![0; rows], n: 0 };
    for n in 1..=have {
        let (b, a, d) = (n as i64, 2 * n as i64, 10 * n as i64);
        m.leafb[n - 1] = b;
        m.leafa[n - 1] = a;
        m.dir[n - 1] = d;
        w.publish(&cell(w, LEAFB, n), &b.to_string(), &tx(m.n));
        w.publish(&cell(w, LEAFA, n), &a.to_string(), &tx(m.n));
        w.publish(&cell(w, DIR, n), &d.to_string(), &tx(m.n));
        m.n += 1;
    }
    m
}

impl Rows {
    /// A new version of leafb(n) (a correction, or the first value of a new row), published and told to the world's
    /// engines.
    pub fn put_leafb(&mut self, w: &World, n: usize, v: i64) {
        self.leafb[n - 1] = v;
        self.n += 1;
        w.publish(&cell(w, LEAFB, n), &v.to_string(), &tx(self.n + 100));
    }
    #[allow(dead_code)]
    pub fn put_leafa(&mut self, w: &World, n: usize, v: i64) {
        self.leafa[n - 1] = v;
        self.n += 1;
        w.publish(&cell(w, LEAFA, n), &v.to_string(), &tx(self.n + 100));
    }
    /// The rest of a new row: its other two inputs.
    pub fn put_rest(&mut self, w: &World, n: usize) {
        self.leafa[n - 1] = 2 * n as i64;
        self.dir[n - 1] = 10 * n as i64;
        self.n += 1;
        w.publish(&cell(w, LEAFA, n), &(2 * n).to_string(), &tx(self.n + 100));
        w.publish(&cell(w, DIR, n), &(10 * n).to_string(), &tx(self.n + 100));
    }
}

pub fn cref(w: &World, f: &str, k: i64) -> CellRef {
    w.cellref(f, &[("k", num(&k.to_string()))])
}

pub fn asof() -> String {
    t(20, 0)
}

pub fn value_of(r: Result<Answer, EngineError>) -> i64 {
    int(receipt_of(&r.unwrap()).value()) as i64
}

/// A told engine on a wire-counted store of `w`'s database, registered in the world (so `World::publish` calls its
/// `stored_version_added`, as the resolver's own writes do).
pub fn told_engine(
    w: &World,
    wire: &common::wire::Wire,
    tweak: impl FnOnce(EngineBuilder) -> EngineBuilder,
) -> Arc<Engine> {
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let b = Engine::builder(store, MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())));
    let e = Arc::new(tweak(b).build().unwrap());
    w.engines.lock().unwrap().push(Arc::downgrade(&e));
    e
}

/// `Resolver::clear_caught_up`: after another process wrote (or at the start): a clear, then the horizon told.
pub fn clear_caught_up(e: &Engine, w: &World) {
    let h = w.store.seq_horizon().unwrap();
    e.clear_memo();
    e.memo_known_through(h);
}

/// `Resolver::own_writes_told`: this process's own versions were each told (`stored_version_added`); the horizon moves,
/// no clear.
pub fn own_writes_told(e: &Engine, w: &World) {
    e.memo_known_through(w.store.seq_horizon().unwrap());
}

// ---- H: a correction told as an own write, without a clear ----------------------------------------------------

const ROWS: usize = 40;
/// The rows of the room-pressure tests (h2): a small list, so that the test stays short.
const SMALL_ROWS: usize = 12;

/// Which list: over m3 (members read a stored cell) or over m1 (a member two worked-out steps above the stored cell).
#[derive(Clone, Copy, Debug)]
enum Over {
    Direct,
    Chain,
}

fn ask(e: &Engine, w: &World, over: Over, k: i64) -> i64 {
    let f = match over {
        Over::Direct => ROLL3,
        Over::Chain => ROLL,
    };
    value_of(e.get(&cref(w, f, k), Some(&asof())))
}

fn expect(m: &Rows, over: Over, k: i64) -> i64 {
    match over {
        Over::Direct => m.roll3(k),
        Over::Chain => m.roll(k),
    }
}

/// h1. A1 reads the list (kept); a clear caught up; A2 (new) reads it from the kept copy (fewer statements than
/// members: the members were not asked); a correction of a member's stored input is stored and told as an own write
/// (no clear): A2 asked AGAIN is the new value.
///
/// Catches: a worked-out list's members' edges (member -> list -> A2) going with the clear, so that the told correction
/// reaches no answer above the list (memo.rs `insert`/`unindex`; eval.rs `list_stands` only judges a list, not the
/// answers that rest on it).
#[test]
fn h1_a_correction_told_as_an_own_write_reaches_an_answer_made_from_the_kept_list() {
    for over in [Over::Direct, Over::Chain] {
        let w = world_of(ROWS, None);
        let mut m = seed(&w, ROWS, ROWS);
        let wire = common::wire::Wire::start(&w.db().config);
        let e = told_engine(&w, &wire, |b| b);
        clear_caught_up(&e, &w);
        assert_eq!(ask(&e, &w, over, 1), expect(&m, over, 1), "{over:?}: A1");
        clear_caught_up(&e, &w);
        wire.take();
        assert_eq!(ask(&e, &w, over, 2), expect(&m, over, 2), "{over:?}: A2 from the kept list");
        let statements: usize = wire.take().values().sum();
        assert!(statements < ROWS, "{over:?}: A2 asked {statements} statements: the members were asked");
        // The correction: stored, told (stored_version_added by the world), the horizon told, no clear.
        m.put_leafb(&w, 3, 1000);
        own_writes_told(&e, &w);
        assert_eq!(ask(&e, &w, over, 2), expect(&m, over, 2), "{over:?}: A2 again, after the told correction");
        assert_eq!(ask(&e, &w, over, 3), expect(&m, over, 3), "{over:?}: a new A3");
        assert_eq!(ask(&e, &w, over, 1), expect(&m, over, 1), "{over:?}: A1 again");
    }
}

/// h2. The same, the members' and A1's answers dropped for room (an entry count, a byte bound) while the list is
/// still kept.
///
/// Catches: `drop_answers` / `unindex` cutting the way from a stored cell to the answers above a list when the answers
/// in between were dropped for room (memo.rs); the list kept without its edges.
#[test]
fn h2_the_same_when_the_members_and_a1_were_dropped_for_room() {
    type Tweak = Box<dyn Fn(EngineBuilder) -> EngineBuilder>;
    let tweaks: Vec<(&str, Tweak)> = vec![
        ("memo_capacity 6", Box::new(|b: EngineBuilder| b.memo_capacity(6))),
        ("cache_bytes 8 kB", Box::new(|b: EngineBuilder| b.cache_bytes(8 * 1024))),
        ("cache_bytes 128 kB", Box::new(|b: EngineBuilder| b.cache_bytes(128 * 1024))),
    ];
    for (name, tweak) in &tweaks {
        for over in [Over::Direct, Over::Chain] {
            let w = world_of(SMALL_ROWS, None);
            let mut m = seed(&w, SMALL_ROWS, SMALL_ROWS);
            let wire = common::wire::Wire::start(&w.db().config);
            let e = told_engine(&w, &wire, tweak);
            clear_caught_up(&e, &w);
            assert_eq!(ask(&e, &w, over, 1), expect(&m, over, 1), "{name} {over:?}: A1");
            // Room is taken by other cells (each asks the list or a chain): the members' answers and A1 go.
            for k in 10..14 {
                let _ = ask(&e, &w, over, k);
            }
            clear_caught_up(&e, &w);
            assert_eq!(ask(&e, &w, over, 2), expect(&m, over, 2), "{name} {over:?}: A2");
            for k in 40..44 {
                let _ = ask(&e, &w, over, k);
            }
            m.put_leafb(&w, 3, 1000);
            own_writes_told(&e, &w);
            assert_eq!(ask(&e, &w, over, 2), expect(&m, over, 2), "{name} {over:?}: A2 again");
            assert_eq!(ask(&e, &w, over, 1), expect(&m, over, 1), "{name} {over:?}: A1 again");
            assert_eq!(ask(&e, &w, over, 41), expect(&m, over, 41), "{name} {over:?}: an earlier one again");
        }
    }
}

/// h3. The correction told by another thread while A2 is being evaluated (A2 has read the list, and waits): what A2
/// answers may be either, but it keeps nothing stale: A2 asked again, and a new A3, are the new value.
///
/// Catches: a list or an answer built from a read that began before the told correction and put in the memo after it
/// (the clear counter and `put_list`'s `cleared` argument, `forget_list`; the dirty set of memo.rs).
#[test]
fn h3_a_correction_told_by_another_thread_while_a_list_is_being_read() {
    let gate = Arc::new(Gate::default());
    let w = Arc::new(world_of(ROWS, Some(gate.clone())));
    let mut m = seed(&w, ROWS, ROWS);
    let wire = common::wire::Wire::start(&w.db().config);
    let e = told_engine(&w, &wire, |b| b);
    clear_caught_up(&e, &w);
    let before = m.roll3(2);
    let reader = {
        let (e, w) = (e.clone(), w.clone());
        std::thread::spawn(move || value_of(e.get(&cref(&w, SLOW, 2), Some(&asof()))))
    };
    gate.wait_in();
    m.put_leafb(&w, 3, 1000);
    own_writes_told(&e, &w);
    gate.release();
    let got = reader.join().unwrap();
    assert!(got == before || got == m.roll3(2), "the answer in flight is one that was true: {got}");
    assert_eq!(value_of(e.get(&cref(&w, SLOW, 2), Some(&asof()))), m.roll3(2), "A2 again");
    assert_eq!(value_of(e.get(&cref(&w, SLOW, 3), Some(&asof()))), m.roll3(3), "a new A3");
    assert_eq!(ask(&e, &w, Over::Direct, 4), m.roll3(4), "a new list reader");
    assert_eq!(ask(&e, &w, Over::Direct, 2), m.roll3(2), "the plain list reader");
}

/// h4a. A new member (a new row: its first value) in place of the correction, told in the same way.
///
/// Catches: as h1, for a member that had no value when the list was read (m3 answers 0 then).
#[test]
fn h4a_a_new_row_told_as_an_own_write_reaches_an_answer_made_from_the_kept_list() {
    for over in [Over::Direct, Over::Chain] {
        let w = world_of(ROWS, None);
        let mut m = seed(&w, ROWS, ROWS - 1);
        let wire = common::wire::Wire::start(&w.db().config);
        let e = told_engine(&w, &wire, |b| b);
        clear_caught_up(&e, &w);
        // The last row has no value yet: as the engine reads it a member without a value is not covered, so the list is
        // absent (NotCovered); what it answers is not asserted here, only that it is not kept past the new row.
        let list = if matches!(over, Over::Direct) { ROLL3 } else { ROLL };
        let _ = e.get(&cref(&w, list, 1), Some(&asof()));
        clear_caught_up(&e, &w);
        let _ = e.get(&cref(&w, list, 2), Some(&asof()));
        m.put_leafb(&w, ROWS, ROWS as i64);
        m.put_rest(&w, ROWS);
        own_writes_told(&e, &w);
        assert_eq!(ask(&e, &w, over, 2), expect(&m, over, 2), "{over:?}: A2 again, after the new row");
        assert_eq!(ask(&e, &w, over, 5), expect(&m, over, 5), "{over:?}: A new one");
    }
}

// h4b: the withdrawal, over the spec vectors' world.

const FXM: &str = "calc.example.net/fxm";
const FXSUM: &str = "calc.example.net/fxsum";
const QEXT: &str = r#"{"extent":["GBP","JPY","USD"],"type":"string","valid":false}"#;

fn fx_with_list() -> (kept_support::Fx, ()) {
    let mut x = kept_support::fx_world();
    x.w.native_fn(FXM, &[kept_support::FXR], &[("q", QEXT)], |c, i, _| {
        let q = c.args["q"].scalar().unwrap().clone();
        let a = args(&[("base", text("EUR")), ("date", date(kept_support::D15)), ("quote", q)]);
        match i.read(kept_support::FXR, &a) {
            Err(EvalError::InputNotCovered { .. }) => Ok(num("0")),
            other => other,
        }
    });
    x.w.native_fn(FXSUM, &[FXM], &[("k", number_arg())], |c, i, _| {
        let ms = i.read_slice(FXM, &pattern(&[("q", open())]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    (x, ())
}

/// h4b. A withdrawal of a member's input (a withdrawn USD rate) told as an own write, then its return (a valued
/// version).
///
/// Catches: as h1, for a version that is a withdrawal: the list's member answers 0 once the input has no value.
#[test]
fn h4b_a_withdrawal_and_its_return_told_as_own_writes_reach_an_answer_made_from_the_kept_list() {
    let (x, _) = fx_with_list();
    let w = &x.w;
    let wire = common::wire::Wire::start(&w.db().config);
    let e = told_engine(w, &wire, |b| b);
    let at = kept_support::AFTER;
    let sumk = |k: i64| value_of(e.get(&cref(w, FXSUM, k), Some(at)));
    // What a fresh engine that keeps nothing answers: a withdrawn input is not covered, so the list is (the test does
    // not assume which; it compares).
    let truth = |k: i64, at: &str| {
        let fresh = w.engine_with(|b| b.kept_lists(0));
        out(fresh.get(&cref(w, FXSUM, k), Some(at)))
    };
    clear_caught_up(&e, w);
    assert_eq!(sumk(1), 100 + 85 + 16000 + 1);
    clear_caught_up(&e, w);
    assert_eq!(sumk(2), 100 + 85 + 16000 + 2, "A2 from the kept list");
    x.withdraw();
    own_writes_told(&e, w);
    let after = out(e.get(&cref(w, FXSUM, 2), Some(at)));
    assert_eq!(after, truth(2, at), "A2 again, after the withdrawal");
    assert_ne!(after, Ok(((100 + 85 + 16000 + 2).to_string(), vec![], String::new(), String::new(), String::new())));
    assert_eq!(out(e.get(&cref(w, FXSUM, 3), Some(at))), truth(3, at));
    x.publish(kept_support::D15, "USD", "110", kept_support::T2);
    own_writes_told(&e, w);
    let later = kept_support::LATER;
    assert_eq!(value_of(e.get(&cref(w, FXSUM, 4), Some(later))), 110 + 85 + 16000 + 4, "after its return");
    assert_eq!(value_of(e.get(&cref(w, FXSUM, 2), Some(later))), 110 + 85 + 16000 + 2);
}

/// The spec-vector world (stored fx_rate, the withdrawal) of tests/kept_lists_support, included as `kept_support`.
#[path = "kept_lists_support/mod.rs"]
mod kept_support;

// ======================================================================================================================
// A to G: a told engine against a fresh engine, the same questions, equal value AND equal lineage.
//
// Two worlds are built alike and given the same writes (A holds the long-lived engine, told as datumesh-local tells it;
// B is only read by a fresh engine that keeps nothing, built for each question). Every question is a cell never asked
// before (a new `k`). "Foreign" runs tell nothing of the writes: the engine is caught up before each question by
// `clear_caught_up` when the store's horizon moved (another process wrote). "Told" runs register the engine in the world,
// so each write is told (`stored_version_added`) and the horizon moved without a clear (`own_writes_told`).
// The removals named in each test's comment are by reading eval.rs (`stands`, `list_stands`) and memo.rs; none was run.
// ======================================================================================================================

const R: usize = 6;
const R1: &str = "https://rates.example.org/licences/restricted";

type Out = Result<(String, Vec<String>, String, String, String), String>;

fn out(r: Result<Answer, EngineError>) -> Out {
    match r {
        Ok(a @ Answer::Receipt(_)) => {
            let r = receipt_of(&a);
            Ok((
                r.value().lexical().to_string(),
                r.inputs().to_vec(),
                r.tx().to_string(),
                r.asof().to_string(),
                r.licence().to_string(),
            ))
        }
        Ok(other) => Err(format!("{other:?}")),
        // A refusal is compared by its reason (the code, e.g. not_declared), not by the cell it names.
        Err(EngineError::Unlicensed { reason, .. }) => Err(format!("Unlicensed {reason:?}")),
        Err(EngineError::NotAccepted { licences, .. }) => Err(format!("NotAccepted {licences:?}")),
        Err(e) => Err(e.to_string()),
    }
}

/// The engine of a world: told (registered) or not; on the mesh host, or on an unrooted host accepting licences.
fn mk(
    w: &World,
    told: bool,
    host: &str,
    accepted: &[String],
    tweak: impl FnOnce(EngineBuilder) -> EngineBuilder,
) -> Arc<Engine> {
    let b = Engine::builder(w.store.clone(), host)
        .signing_key(key_for(host))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())))
        .accepted_licences(accepted.to_vec());
    let e = Arc::new(tweak(b).build().unwrap());
    if told {
        w.engines.lock().unwrap().push(Arc::downgrade(&e));
    }
    e
}

pub struct Diff<'w> {
    a: &'w World,
    b: &'w World,
    e: Arc<Engine>,
    told: bool,
    host: &'static str,
    accepted: Vec<String>,
    seen: Option<i64>,
    n: usize,
    k: i64,
    log: Vec<String>,
    /// The fresh engine of each question stores nothing for a read with a named as-of (as the mesh and local build theirs).
    fresh_past_off: bool,
}

impl<'w> Diff<'w> {
    fn new(a: &'w World, b: &'w World, told: bool, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Diff<'w> {
        Diff::on(a, b, told, MESH, &[], tweak)
    }

    fn on(
        a: &'w World,
        b: &'w World,
        told: bool,
        host: &'static str,
        accepted: &[&str],
        tweak: impl FnOnce(EngineBuilder) -> EngineBuilder,
    ) -> Diff<'w> {
        let accepted: Vec<String> = accepted.iter().map(|s| s.to_string()).collect();
        let e = mk(a, told, host, &accepted, tweak);
        Diff { a, b, e, told, host, accepted, seen: None, n: 0, k: 100, log: Vec::new(), fresh_past_off: false }
    }

    /// The next transaction time of a write.
    fn tick(&mut self) -> String {
        self.n += 1;
        tx(self.n + 200)
    }

    fn next_k(&mut self) -> i64 {
        self.k += 1;
        self.k
    }

    /// Applies a write to both worlds (`f(world, side)`); a told engine is told by the world, then the horizon.
    fn write<T>(&mut self, what: &str, f: impl Fn(&World, usize) -> T) {
        self.log.push(what.to_string());
        let _ = f(self.a, 0);
        let _ = f(self.b, 1);
        if self.told {
            own_writes_told(&self.e, self.a);
        }
    }

    /// As the resolver before a request: another process's writes cleared the memo, the horizon told.
    fn catch_up(&mut self) {
        let h = self.a.store.seq_horizon().unwrap();
        // A horizon of 0 is "unknown": always clear, and forget what was seen.
        if h == 0 {
            self.e.clear_memo();
            self.seen = None;
            return;
        }
        if !self.told && self.seen != Some(h) {
            self.e.clear_memo();
        }
        self.seen = Some(h);
        self.e.memo_known_through(h);
    }

    /// The same question to the long-lived engine and to a fresh one: equal value AND equal lineage.
    fn ask(&mut self, r: impl Fn(&World) -> CellRef, asof: Option<&str>) -> Out {
        self.catch_up();
        let got = out(self.e.get(&r(self.a), asof));
        let past_off = self.fresh_past_off;
        let fresh = mk(self.b, false, self.host, &self.accepted, |x| {
            let x = x.kept_lists(0);
            if past_off {
                x.store_past_reads(false)
            } else {
                x
            }
        });
        let want = out(fresh.get(&r(self.b), asof));
        assert_eq!(got, want, "{} @{asof:?}\nafter: {:#?}", "question", self.log);
        got
    }

    /// A new question (a `k` never asked) of function `f`.
    fn fresh(&mut self, f: &'static str, asof: Option<&str>) -> Out {
        let k = self.next_k();
        self.ask(|w| cref(w, f, k), asof)
    }

    fn m1(&mut self, n: usize, asof: Option<&str>) -> Out {
        self.ask(|w| w.cellref(M1, &[("n", num(&n.to_string()))]), asof)
    }
}

fn pubv(w: &World, f: &str, n: usize, v: i64, tx: &str) {
    w.publish(&cell(w, f, n), &v.to_string(), tx);
}

fn seed_all(w: &World) {
    seed(w, R, R);
    w.stored_fn_seeded();
}

trait Seeded {
    fn stored_fn_seeded(&self);
}

impl Seeded for World {
    /// The ledger: row r at day r (r = 1..=3) with value 10 r.
    fn stored_fn_seeded(&self) {
        for r in 1..=3usize {
            let c = self.cell(LED, &[("day", date(DAYS[r - 1])), ("row", text(&r.to_string()))]);
            self.publish(&c, &(10 * r).to_string(), &tx(r));
        }
    }
}

const QUESTIONS: [&str; 5] = [ROLL, ROLL2, ROLLR, ROLL3, SPAN];

fn pair() -> (World, World) {
    let (a, b) = (world_of(R, None), world_of(R, None));
    seed_all(&a);
    seed_all(&b);
    (a, b)
}

fn ask_all(d: &mut Diff, asof: Option<&str>) {
    for f in QUESTIONS {
        let _ = d.fresh(f, asof);
    }
}

/// a. A member's stored input corrected by another writer; a new version of a stored function two (leafa) and three
///    (leafb) levels down. Every question new.
///
/// Catches: removing the `hw.fn_seq > st.born` check of `list_stands` (a version of a function the list rests on stored
/// since it was read), or the `lin.fns` walk of `stands` leaving a function out.
#[test]
fn a_corrections_two_and_three_levels_down_reach_every_new_question() {
    for told in [false, true] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, told, |b| b);
        ask_all(&mut d, Some(&asof()));
        for step in 0..8usize {
            let n = 1 + step % R;
            let t = d.tick();
            match step % 3 {
                0 => d.write("dir", |w, _| pubv(w, DIR, n, 500 + step as i64, &t)),
                1 => d.write("leafa", |w, _| pubv(w, LEAFA, n, 600 + step as i64, &t)),
                _ => d.write("leafb", |w, _| pubv(w, LEAFB, n, 700 + step as i64, &t)),
            }
            ask_all(&mut d, Some(&asof()));
            let _ = d.m1(n, Some(&asof()));
            ask_all(&mut d, None);
        }
    }
}

/// b. A version already stored that answers only later (late signed; dated in the future): read before and after its
///    time, the clock moved past it.
///
/// Catches: the `slice_changed_after` test in `stands` (a version answering after the asof makes the list depend on the
/// asof alone), and `kept_slice`'s `s.asof <= asof`.
#[test]
fn b_a_version_that_answers_only_later_is_read_before_and_after_its_time() {
    for told in [false, true] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, told, |b| b);
        ask_all(&mut d, Some(&t(15, 0)));
        let t1 = d.tick();
        // Recorded now, signed to answer from the 25th (late signed): after t(20) and before t(26).
        d.write("late dir", |w, _| w.publish_late(&cell(w, DIR, 2), "777", &t1, &t(25, 0)));
        for _ in 0..2 {
            ask_all(&mut d, Some(&t(20, 0)));
            ask_all(&mut d, Some(&t(26, 0)));
            ask_all(&mut d, Some(&t(20, 0)));
        }
        // Dated in the future of the clock: recorded now, answering from 2030; read at now, then the clock moves past it.
        let t2 = d.tick();
        d.write("future leafb", |w, _| w.publish_late(&cell(w, LEAFB, 3), "888", &t2, "2030-01-01T00:00:00.000000Z"));
        ask_all(&mut d, None);
        wa.clock.set("2031-01-01T00:00:00.000000Z");
        wb.clock.set("2031-01-01T00:00:00.000000Z");
        ask_all(&mut d, None);
        ask_all(&mut d, Some("2029-06-01T00:00:00.000000Z"));
        ask_all(&mut d, None);
    }
}

fn restricted_declaration(on: bool) -> String {
    if !on {
        // The store refuses an empty declarations member: "off" declares a function nothing here uses.
        return format!(
            r#"{{"calc.example.net/unused":[{{"licence":"{R1}","valid_from":"2020-01-01T00:00:00.000000Z"}}]}}"#
        );
    }
    let fns = [M2, M1, M3, ROLL, ROLL2, ROLLR, ROLL3, FAIL];
    let parts: Vec<String> = fns
        .iter()
        .map(|f| format!(r#""{f}":[{{"licence":"{R1}","valid_from":"2020-01-01T00:00:00.000000Z"}}]"#))
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// c1. A name used by a member bound again (m2 bound to another function, then again).
///
/// Catches: `names_hold` in `list_stands` (the names the list resolved), and `stands` refusing a list whose members
/// read a name as two functions.
#[test]
fn c1_a_name_used_by_a_member_bound_again() {
    for told in [false, true] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, told, |b| b);
        ask_all(&mut d, Some(&asof()));
        for count in 1..=3i64 {
            let t = d.tick();
            d.write("rebind m2", |w, _| {
                let body = format!("m2-{count}");
                let desc = descriptor("native_test", &body, &[M3, LEAFA], &[("n", &ext(R))]);
                let h = w.store.put_descriptor(&desc).unwrap();
                w.store.bind_name(M2, &h, &t).unwrap();
                w.native.write().unwrap().register(h, move |c, i, _| {
                    let n = c.args["n"].scalar().unwrap().clone();
                    let s = add(&i.read(M3, &args(&[("n", n.clone())]))?, &i.read(LEAFA, &args(&[("n", n)]))?);
                    Ok(num(&(int(&s) * (count as i128 + 2)).to_string()))
                });
            });
            ask_all(&mut d, Some(&asof()));
            ask_all(&mut d, None);
            let _ = d.m1(2, Some(&asof()));
        }
    }
}

/// c2. The publisher's key document (its declarations) changed: a restricted licence on an input is refused until the
/// computed functions are declared for it, and refused again when the declaration goes. Then a version under the
/// restricted licence is stored.
///
/// Catches: `hw.host_at <= s.asof` in `list_stands` (a key document stored after the list was read), and `stands`
/// leaving the hosts of `lin.hosts`/`names` out of the lineage.
#[test]
fn c2_the_publishers_declaration_changed() {
    for told in [false, true] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, told, |b| b);
        ask_all(&mut d, Some(&asof()));
        let t = d.tick();
        d.write("restricted leafa", |w, _| w.publish_licensed(&cell(w, LEAFA, 2), "9", &t, R1));
        ask_all(&mut d, Some(&asof()));
        for on in [true, false, true, false] {
            d.write("declare", |w, _| w.declare(CALC, &restricted_declaration(on)));
            ask_all(&mut d, Some(&asof()));
            ask_all(&mut d, None);
        }
        let t = d.tick();
        d.write("open again", |w, _| w.publish(&cell(w, LEAFA, 2), "10", &t));
        ask_all(&mut d, Some(&asof()));
    }
}

/// c3. Accepted licences changed (an unrooted host: the local acceptance policy).
///
/// Catches: a kept list or answer being served without the licence rule over its members' licences (`reusable`,
/// `slice_licences`): the same refusal as a fresh engine.
#[test]
fn c3_accepted_licences_changed() {
    for told in [false, true] {
        let (wa, wb) = pair();
        for w in [&wa, &wb] {
            w.store
                .put_namespace(
                    "local.invalid",
                    &key_doc("local.invalid", &key_for("local.invalid")),
                    "2020-01-01T00:00:00.000000Z",
                )
                .unwrap();
        }
        let mut d = Diff::on(&wa, &wb, told, "local.invalid", &[], |b| b);
        ask_all(&mut d, Some(&asof()));
        let t = d.tick();
        d.write("restricted leafa", |w, _| w.publish_licensed(&cell(w, LEAFA, 2), "9", &t, R1));
        for accepted in [vec![], vec![R1.to_string()], vec![], vec![R1.to_string()]] {
            d.accepted = accepted.clone();
            d.e.set_accepted_licences(accepted.iter().cloned().collect());
            ask_all(&mut d, Some(&asof()));
        }
    }
}

/// d. A request that reads the list and then fails, one that stores nothing (a past read, `store_past_reads(false)`):
///    nothing wrong is kept: after a foreign write the next questions are right.
///
/// Catches: `put_list` or a kept worked-out list taken from a request that did not finish or did not store
/// (`stores_nothing`; the `horizon_first` condition of `stands`).
#[test]
fn d_a_failed_request_and_a_past_read_keep_nothing_wrong() {
    for told in [false, true] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, told, |b| b.store_past_reads(false));
        for round in 0..4usize {
            for _ in 0..2 {
                let _ = d.fresh(FAIL, Some(&asof()));
                let _ = d.fresh(ROLL, Some(&t(15, 0)));
                let _ = d.fresh(SPAN, Some(&t(15, 0)));
            }
            let tk = d.tick();
            d.write("dir", |w, _| pubv(w, DIR, 1 + round % R, 300 + round as i64, &tk));
            ask_all(&mut d, Some(&asof()));
            ask_all(&mut d, Some(&t(15, 0)));
            ask_all(&mut d, None);
        }
    }
}

/// e. A reader and a writer at once over a worked-out list, as tests/stale_total.rs: 20 rounds; the engine is told as the
///    resolver does before each question; no answer is below what was stored before the question, and nothing stale stays.
///
/// Catches: a worked-out list kept from a read that began before a write and put in after it (`put_list`'s `cleared`,
/// `list_stands`' `hw.fn_seq > st.born`).
#[test]
fn e_a_reader_and_a_writer_over_a_worked_out_list() {
    const WRITES: i64 = 30;
    for _ in 0..20 {
        let w = Arc::new(world_of(R, None));
        // dir(1) is the one the writer corrects; the base without it is fixed.
        let mut m = seed(&w, R, R);
        m.dir[0] = 0;
        pubv(&w, DIR, 1, 0, &tx(500));
        let base = m.roll(0);
        let e = mk(&w, false, MESH, &[], |b| b);
        let seen = Arc::new(Mutex::new(None::<i64>));
        let (done, finished, kk) =
            (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(1000)));
        let catch_up = {
            let (e, w, seen) = (e.clone(), w.clone(), seen.clone());
            move || {
                let h = w.store.seq_horizon().unwrap();
                let mut s = seen.lock().unwrap();
                // A horizon of 0 is "unknown" (a writer is in flight on PostgreSQL): always clear, forget what was seen.
                if h == 0 {
                    e.clear_memo();
                    *s = None;
                    return;
                }
                if *s != Some(h) {
                    e.clear_memo();
                    *s = Some(h);
                }
                e.memo_known_through(h);
            }
        };
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let (e, w, done, finished, kk, catch_up) =
                    (e.clone(), w.clone(), done.clone(), finished.clone(), kk.clone(), catch_up.clone());
                std::thread::spawn(move || {
                    let mut reads = 0;
                    loop {
                        let stop = finished.load(Ordering::SeqCst);
                        let before = done.load(Ordering::SeqCst) as i64;
                        let k = kk.fetch_add(1, Ordering::SeqCst) as i64;
                        catch_up();
                        let v = value_of(e.get(&cref(&w, ROLL, k), Some(&asof()))) - base - k;
                        let after = done.load(Ordering::SeqCst) as i64;
                        assert!(
                            before <= v && v <= after + 1,
                            "an answer of {v}, stored before the question {before}..={after}"
                        );
                        reads += 1;
                        if stop {
                            return reads;
                        }
                    }
                })
            })
            .collect();
        for i in 1..=WRITES {
            pubv(&w, DIR, 1, i, &tx(500 + i as usize));
            done.fetch_add(1, Ordering::SeqCst);
            std::thread::yield_now();
        }
        finished.store(true, Ordering::SeqCst);
        for r in readers {
            assert!(r.join().unwrap() >= 1);
        }
        for _ in 0..10 {
            let k = kk.fetch_add(1, Ordering::SeqCst) as i64;
            catch_up();
            assert_eq!(value_of(e.get(&cref(&w, ROLL, k), Some(&asof()))) - base - k, WRITES, "it does not stay stale");
        }
    }
}

/// f. A small `cache_bytes`, chains of three cells (m1 -> m2 -> m3 -> a stored cell): an answer dropped for room must not
///    cut the way from a stored cell to the answers above it. The engine is told of each write (the dependents index), no
///    clear.
///
/// Catches: `Memo::unindex` / `drop_answers` removing an edge that an answer still above it needs (memo.rs).
#[test]
fn f_a_small_bound_does_not_cut_the_way_from_a_stored_cell_to_the_answers_above() {
    for bytes in [1_500usize, 3_000, 6_000, 12_000, 40_000] {
        let (wa, wb) = pair();
        let mut d = Diff::new(&wa, &wb, true, |b| b.cache_bytes(bytes));
        for round in 0..10usize {
            let n = 1 + round % R;
            for m in 1..=R {
                let _ = d.m1(m, Some(&asof()));
            }
            ask_all(&mut d, Some(&asof()));
            let t = d.tick();
            match round % 3 {
                0 => d.write("leafb", |w, _| pubv(w, LEAFB, n, 40 + round as i64, &t)),
                1 => d.write("leafa", |w, _| pubv(w, LEAFA, n, 50 + round as i64, &t)),
                _ => d.write("dir", |w, _| pubv(w, DIR, n, 60 + round as i64, &t)),
            }
            for m in 1..=R {
                let _ = d.m1(m, Some(&asof()));
            }
            ask_all(&mut d, Some(&asof()));
        }
    }
}

/// g1. A withdrawal of a member's input, then its return (the spec vectors' world, tests/kept_lists_support), foreign
/// and told.
///
/// Catches: `stands` ignoring a withdrawal as a version of the stored function (`hw.fn_seq`), and `withdrawn_at` of a
/// stored list.
#[test]
fn g1_a_withdrawal_and_its_return() {
    for told in [false, true] {
        let (mut xa, _) = fx_with_list();
        let (mut xb, _) = fx_with_list();
        let _ = (&mut xa, &mut xb);
        let (wa, wb) = (&xa.w, &xb.w);
        let mut d = Diff::new(wa, wb, told, |b| b);
        let ask = |d: &mut Diff, asof: &str| {
            let k = d.next_k();
            d.ask(|w| cref(w, FXSUM, k), Some(asof))
        };
        for at in [kept_support::AFTER, kept_support::LATER] {
            let _ = ask(&mut d, at);
        }
        d.write("withdraw", |_, side| {
            let _ = [&xa, &xb][side].withdraw();
        });
        for at in [kept_support::MIDDLE, kept_support::AFTER, kept_support::LATER, kept_support::AFTER] {
            let _ = ask(&mut d, at);
        }
        d.write("return", |_, side| {
            let _ = [&xa, &xb][side].publish(kept_support::D15, "USD", "110", kept_support::T2);
        });
        for at in [kept_support::AFTER, kept_support::LATER, kept_support::T2] {
            let _ = ask(&mut d, at);
        }
    }
}

/// g2. A new member (a row without a value at first), and g3. a member's date moved in and out of the slice's range.
///
/// Catches: g2: `hw.fn_seq > st.born` for a first version; g3: the same for the ledger's cells, and the range slice of
/// `span` (a range over dates) kept while a member left or entered it.
#[test]
fn g2_a_new_member_and_g3_a_date_moved_in_and_out_of_the_range() {
    for told in [false, true] {
        let (wa, wb) = (world_of(R, None), world_of(R, None));
        seed(&wa, R, R - 2);
        seed(&wb, R, R - 2);
        wa.stored_fn_seeded();
        wb.stored_fn_seeded();
        let mut d = Diff::new(&wa, &wb, told, |b| b);
        ask_all(&mut d, Some(&asof()));
        // g2: rows R-1 and R arrive, one input at a time.
        for n in [R - 1, R] {
            for f in [LEAFB, LEAFA, DIR] {
                let t = d.tick();
                d.write("new member", |w, _| pubv(w, f, n, 11 * n as i64, &t));
                ask_all(&mut d, Some(&asof()));
            }
        }
        // g3: row 2 (day 2, in range) moves to day 4 (out of range), back to day 3, to day 4 again.
        let mut at = 1usize;
        for to in [3usize, 2, 3, 0, 1] {
            let t = d.tick();
            let from = at;
            d.write("move row 2", |w, _| {
                let old = w.cell(LED, &[("day", date(DAYS[from])), ("row", text("2"))]);
                let new = w.cell(LED, &[("day", date(DAYS[to])), ("row", text("2"))]);
                w.publish(&old, "0", &t);
                w.publish(&new, "20", &t);
            });
            at = to;
            for _ in 0..2 {
                let _ = d.fresh(SPAN, Some(&asof()));
                let _ = d.fresh(SPAN, None);
            }
        }
    }
}

// ---- the random walk -------------------------------------------------------------------------------------------------

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// A random walk over the events of a to g (corrections at each level, late and future versions, rebinding, a
/// declaration, a restricted licence, a moved ledger row) with questions of every kind, as of several times; fixed seeds.
/// Each step is checked against a fresh engine; a failure prints the events so far.
#[test]
fn random_walk_over_the_events() {
    for seed_n in 1..=6u64 {
        for told in [false, true] {
            let mut g = Lcg(seed_n * 7919 + told as u64);
            let (wa, wb) = pair();
            // Both engines are built as the mesh and local build theirs: `store_past_reads(false)`, so that a read with a named
            // as-of (the walk asks as of days after its own clock) stores nothing, and writes no lineage check "as of" a time a
            // later binding dated earlier would look already seen at.
            let mut d = Diff::new(&wa, &wb, told, |b| b.store_past_reads(false));
            d.fresh_past_off = true;
            let (mut rebinds, mut at) = (0i64, [1usize, 1, 2]);
            // As in life: the clock stands a little after the last event (half a second after it, between it and the next
            // one), so a read with no as-of is as of then, and a binding is later than every read made before it. Equal
            // instants, and a binding committed after its stamp, are the subject of a test on the branch store-upgrade; here
            // the instants differ, as in life.
            let set_clock = |d: &Diff| {
                let now = tx(d.n + 200).replace(".000000Z", ".500000Z");
                wa.clock.set(&now);
                wb.clock.set(&now);
            };
            set_clock(&d);
            let asofs = [Some(asof()), Some(t(15, 0)), Some(t(26, 0)), None];
            for _ in 0..25 {
                let n = 1 + g.next(R as u64) as usize;
                let t = d.tick();
                let v = 1 + g.next(900) as i64;
                match g.next(9) {
                    0 => d.write("dir", |w, _| pubv(w, DIR, n, v, &t)),
                    1 => d.write("leafa", |w, _| pubv(w, LEAFA, n, v, &t)),
                    2 => d.write("leafb", |w, _| pubv(w, LEAFB, n, v, &t)),
                    3 => d.write("late dir", |w, _| w.publish_late(&cell(w, DIR, n), &v.to_string(), &t, &tx(5000))),
                    4 => {
                        rebinds += 1;
                        let c = rebinds;
                        d.write("rebind m2", |w, _| {
                            let desc = descriptor("native_test", &format!("m2-{c}"), &[M3, LEAFA], &[("n", &ext(R))]);
                            let h = w.store.put_descriptor(&desc).unwrap();
                            w.store.bind_name(M2, &h, &t).unwrap();
                            w.native.write().unwrap().register(h, move |cl, i, _| {
                                let n = cl.args["n"].scalar().unwrap().clone();
                                let s =
                                    add(&i.read(M3, &args(&[("n", n.clone())]))?, &i.read(LEAFA, &args(&[("n", n)]))?);
                                Ok(num(&(int(&s) * (c as i128 + 2)).to_string()))
                            });
                        });
                    }
                    5 => {
                        let on = g.next(2) == 0;
                        d.write("declare", |w, _| w.declare(CALC, &restricted_declaration(on)));
                    }
                    6 => d.write("restricted leafa", |w, _| {
                        w.publish_licensed(&cell(w, LEAFA, n), &v.to_string(), &t, R1)
                    }),
                    7 => {
                        let row = 1 + g.next(3) as usize;
                        let from = at[row - 1];
                        let mut to = g.next(4) as usize;
                        if to == from {
                            to = (to + 1) % 4; // a move to the same day would write one cell twice at one time
                        }
                        d.write("move", |w, _| {
                            let old = w.cell(LED, &[("day", date(DAYS[from])), ("row", text(&row.to_string()))]);
                            let new = w.cell(LED, &[("day", date(DAYS[to])), ("row", text(&row.to_string()))]);
                            w.publish(&old, "0", &t);
                            w.publish(&new, &(10 * row).to_string(), &t);
                        });
                        at[row - 1] = to;
                    }
                    _ => {}
                }
                set_clock(&d);
                for _ in 0..1 + g.next(3) {
                    let f = QUESTIONS[g.next(QUESTIONS.len() as u64) as usize];
                    let a = &asofs[g.next(4) as usize];
                    let _ = d.fresh(f, a.as_deref());
                }
                if g.next(4) == 0 {
                    let _ = d.m1(n, Some(&asof()));
                }
            }
        }
    }
}
