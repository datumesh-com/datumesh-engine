//! A name bound again to a function that gives the SAME value, and then once more to one that does not: what a long-lived
//! engine holds in memory of the figures above it.
//!
//! The way in: `top` reads `mid` by name, `mid` means A. `mid` is bound to B, whose value is A's: `top` keeps its receipt by
//! early cutoff, so its receipt names `mid@A` while it rests on `mid@B`. Then `mid` is bound to C, or back to A, and a row it
//! reads is recorded again. An engine that looks the name up by what the receipt says, or takes the first proof for the last,
//! goes on answering by B.
//!
//! The world, once for each case under names of its own: `r(n)` recorded for n in 1..3, all 5 at the start. `mid(n)` means in
//! turn A = r + 1, B = 2 * r - 4 (equal to A while r is 5 and only then), C = r + 1000, D = r + 5000. Figures: `top` = mid(1);
//! `up` = top, two above mid; `list` = the sum of mid(n: *); `listup` = list; `pin` = mid@A(1) read by its hash, which stays
//! at A whatever the name means; `mixed` = 100000 * that pinned read + mid(1), both in one body; `rows` = the sum of the
//! recorded r(n: *) and `uprows` = rows, which read no name of a worked-out function.
//!
//! Every engine here is built with `store_past_reads(false)`, as the mesh and the `datumesh` program build theirs, so that what
//! fails is this fault and not the known one of the other setting (CHANGELOG, 0.8.3), where a question as of a past time
//! leaves a check that claims too much. With this setting such a question stores no figure and harms no later one: p1 to p4 say
//! that, and hold before the repair as after it; p0 is the fault of this file by hand.
//!
//! The engine is told as the mesh tells it: `stored_version_added` for a version; for a binding there is no call, and before a
//! question the order number it may trust its memory to (`memo_known_through`), or nothing at all: both ways are run. The clock
//! stands half a second after the last event. Values come from the bindings and rows, worked out in the test; the long-lived
//! engine, one with memory 0 and a fresh one are asked, and every wrong answer is listed at the end.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::{Cell, CellRef, Scalar};
use datumesh_engine::{Answer, Budget, Engine, EngineBuilder, EvalError, Inputs};

const FIGURES: [&str; 6] = ["top", "up", "list", "listup", "pin", "mixed"];
const EXT: &str = r#"{"extent":["1","2","3"],"type":"number","unit":"1","valid":false}"#;

/// What `mid` may mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fun {
    A,
    B,
    C,
    D,
}
use Fun::{A, B, C, D};

impl Fun {
    fn of(self, r: i64) -> i64 {
        match self {
            A => r + 1,
            B => 2 * r - 4,
            C => r + 1000,
            D => r + 5000,
        }
    }
}

/// The instant `s` seconds into the test's day, and half a second later.
fn at(s: usize) -> String {
    format!("2026-01-02T{:02}:{:02}:{:02}.000000Z", s / 3600, (s / 60) % 60, s % 60)
}

fn after(s: usize) -> String {
    at(s).replace(".000000Z", ".500000Z")
}

/// The world, its engines and its clock; the cases share them, each under names of its own.
struct Home {
    w: World,
    long: Arc<Engine>,
    bare: Arc<Engine>,
    /// Whether the engines are told the order number before a question.
    horizon: bool,
    now: usize,
    cases: usize,
    wrong: Vec<String>,
}

/// One set of names: when `mid` was bound to what, and the rows' versions (the second, the row, the value).
struct Case {
    k: usize,
    hashes: [String; 4],
    bound: Vec<(usize, Fun)>,
    rows: Vec<(usize, i64, i64)>,
}

fn n1() -> datumesh_core::Args {
    args(&[("n", num("1"))])
}

impl Case {
    fn name(&self, f: &str) -> String {
        name(f, self.k)
    }

    /// The value of row `n` as of the half second after `s`; none: it is not recorded yet.
    fn row(&self, n: i64, s: usize) -> Option<i64> {
        self.rows.iter().filter(|(t, m, _)| *t <= s && *m == n).max_by_key(|(t, _, _)| *t).map(|x| x.2)
    }

    fn means(&self, s: usize) -> Fun {
        self.bound.iter().filter(|(t, _)| *t <= s).max_by_key(|(t, _)| *t).unwrap().1
    }

    /// What figure `f` is as of the half second after `s`; none: no value, for a row it needs is not recorded yet.
    fn want(&self, f: &str, s: usize) -> Option<i64> {
        let mid = |n: i64| self.row(n, s).map(|v| self.means(s).of(v));
        let pinned = self.row(1, s).map(|v| A.of(v));
        match f {
            "mid" | "top" | "up" => mid(1),
            "list" | "listup" => (1..=3).map(mid).sum(),
            "pin" => pinned,
            "mixed" => Some(100_000 * pinned? + mid(1)?),
            // A recorded list has the rows there are.
            "rows" | "uprows" => Some((1..=3).filter_map(|n| self.row(n, s)).sum()),
            _ => panic!("{f}"),
        }
    }
}

fn name(f: &str, k: usize) -> String {
    if f == "r" {
        format!("rates.example.org/r{k}")
    } else {
        format!("calc.example.net/{f}{k}")
    }
}

fn whole(i: &mut dyn Inputs, mid: &str) -> Result<Scalar, EvalError> {
    let ms = i.read_slice(mid, &pattern(&[("n", open())]))?;
    Ok(sum(ms.iter().map(|m| &m.input.value)))
}

/// An engine of the world, told of every version, that stores no figure it reads as of a past time, as the mesh's.
fn engine(w: &World, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    w.engine_with(|b| tweak(b.store_past_reads(false)))
}

impl Home {
    fn new(horizon: bool) -> Home {
        let w = World::new();
        let (long, bare) = (engine(&w, |b| b), engine(&w, |b| b.memo_capacity(0)));
        Home { w, long, bare, horizon, now: 0, cases: 0, wrong: Vec::new() }
    }

    fn tick(&mut self) -> usize {
        self.now += 1;
        self.w.clock.set(&after(self.now));
        self.now
    }

    /// The functions under names of their own; `mid` means A, every row is 5.
    fn case(&mut self) -> Case {
        self.case_of([Some(5); 3])
    }

    /// The same with these rows, recorded in their order; none: not recorded.
    fn case_of(&mut self, rows: [Option<i64>; 3]) -> Case {
        self.cases += 1;
        let k = self.cases;
        let r = name("r", k);
        // An argument name of its own, so that the recorded function of each case has a hash of its own.
        self.w.stored_fn(&r, &[("n", EXT), (format!("c{k}").as_str(), EXT)]);
        let mid = name("mid", k);
        let hashes = [A, B, C, D].map(|f| {
            let d = descriptor("native_test", &format!("mid{k} {f:?}"), &[&r], &[("n", EXT)]);
            let h = self.w.store.put_descriptor(&d).unwrap();
            let (r, tag) = (r.clone(), format!("c{k}"));
            self.w.native.write().unwrap().register(h.clone(), move |c: &Cell, i: &mut dyn Inputs, _: &mut Budget| {
                let v = i.read(&r, &args(&[("n", c.args["n"].scalar().unwrap().clone()), (tag.as_str(), num("1"))]))?;
                Ok(num(&f.of(int(&v) as i64).to_string()))
            });
            h
        });
        let m = mid.clone();
        self.w.native_fn(&name("top", k), &[&mid], &[], move |_, i, _| i.read(&m, &n1()));
        let t = name("top", k);
        self.w.native_fn(&name("up", k), &[&t.clone()], &[], move |_, i, _| i.read(&t, &args(&[])));
        let m = mid.clone();
        self.w.native_fn(&name("list", k), &[&mid], &[], move |_, i, _| whole(i, &m));
        let l = name("list", k);
        self.w.native_fn(&name("listup", k), &[&l.clone()], &[], move |_, i, _| i.read(&l, &args(&[])));
        let (m, h) = (mid.clone(), hashes[0].clone());
        self.w.native_fn(&name("pin", k), &[&mid], &[], move |_, i, _| Ok(i.read_pinned(&m, &h, &n1())?.value));
        let (m, h) = (mid.clone(), hashes[0].clone());
        self.w.native_fn(&name("mixed", k), &[&mid], &[], move |_, i, _| {
            let pinned = int(&i.read_pinned(&m, &h, &n1())?.value);
            Ok(num(&(100_000 * pinned + int(&i.read(&m, &n1())?)).to_string()))
        });
        let (r, tag) = (name("r", k), format!("c{k}"));
        self.w.native_fn(&name("rows", k), &[&r.clone()], &[], move |_, i, _| {
            let ms = i.read_slice(&r, &pattern(&[("n", open()), (tag.as_str(), bound(num("1")))]))?;
            Ok(sum(ms.iter().map(|m| &m.input.value)))
        });
        let l = name("rows", k);
        self.w.native_fn(&name("uprows", k), &[&l.clone()], &[], move |_, i, _| i.read(&l, &args(&[])));
        let mut c = Case { k, hashes, bound: Vec::new(), rows: Vec::new() };
        self.bind(&mut c, A);
        for (n, v) in (1..=3).zip(rows) {
            if let Some(v) = v {
                self.record(&mut c, n, v);
            }
        }
        c
    }

    fn bind(&mut self, c: &mut Case, f: Fun) {
        let s = self.tick();
        self.w.store.bind_name(&c.name("mid"), &c.hashes[f as usize], &at(s)).unwrap();
        c.bound.push((s, f));
    }

    fn record(&mut self, c: &mut Case, n: i64, v: i64) {
        let s = self.tick();
        let tag = format!("c{}", c.k);
        let cell = self.w.cell(&c.name("r"), &[("n", num(&n.to_string())), (tag.as_str(), num("1"))]);
        // Told to every engine of the world, as the mesh does.
        self.w.publish(&cell, &v.to_string(), &at(s));
        c.rows.push((s, n, v));
    }

    fn cell(&self, c: &Case, f: &str) -> CellRef {
        let a = if f == "mid" { vec![("n", num("1"))] } else { vec![] };
        self.w.cellref(&c.name(f), &a)
    }

    /// Asks one engine, now or as of the half second after `s`, and notes a wrong answer.
    fn ask_one(&mut self, who: &str, e: &Engine, c: &Case, f: &str, s: Option<usize>, how: &str) {
        if self.horizon {
            e.memo_known_through(self.w.store.seq_horizon().unwrap());
        }
        let want = c.want(f, s.unwrap_or(self.now)).map_or("no value".to_string(), |v| v.to_string());
        let asof = s.map(after);
        let got = match e.get(&self.cell(c, f), asof.as_deref()) {
            Ok(a @ Answer::Receipt(_)) => receipt_of(&a).value().lexical().to_string(),
            Ok(Answer::NotCovered { .. }) => "no value".to_string(),
            other => format!("{other:?}"),
        };
        if got != want {
            let when = s.map_or("now".to_string(), |s| format!("as of second {s}"));
            let bound: Vec<String> = c.bound.iter().map(|(t, f)| format!("{f:?} at {t}")).collect();
            self.wrong.push(format!(
                "{who}, {f} {when}: {got}, not {want} ({how}; horizon told: {}; mid: {}; rows {:?})",
                self.horizon,
                bound.join(", "),
                c.rows
            ));
        }
    }

    /// The engine that has lived through it all.
    fn ask_long(&mut self, c: &Case, f: &str, s: Option<usize>, how: &str) {
        let e = self.long.clone();
        self.ask_one("the long-lived engine", &e, c, f, s, how);
    }

    /// An engine that knows nothing but the store.
    fn ask_fresh(&mut self, c: &Case, f: &str, s: Option<usize>, how: &str) {
        let e = engine(&self.w, |b| b);
        self.ask_one("a fresh engine", &e, c, f, s, how);
    }

    /// All three; `first` says which begins, for they share a store and one may mend a figure for the next.
    fn ask_all(&mut self, c: &Case, f: &str, s: Option<usize>, first: usize, how: &str) {
        let mut all = [
            ("the long-lived engine", self.long.clone()),
            ("the engine with memory 0", self.bare.clone()),
            ("a fresh engine", engine(&self.w, |b| b)),
        ];
        all.rotate_left(first % 3);
        for (who, e) in all {
            self.ask_one(who, &e, c, f, s, how);
        }
    }

    fn finish(self) {
        let n = self.wrong.len();
        for w in self.wrong.iter().take(25) {
            eprintln!("rebound_in_memory: WRONG: {w}");
        }
        assert!(n == 0, "{n} wrong in {} cases, the first: {}", self.cases, self.wrong[0]);
    }
}

/// The way in, for one figure: held at A; B, the same value; asked; then the end, with the row recorded again before the
/// last binding, after it, or not at all, with the same value or another; and one more change of the row afterwards.
fn the_way_in(f: &str, horizon: bool, first: usize) {
    let mut h = Home::new(horizon);
    for mid_first in [false, true] {
        for end in [&[C][..], &[C, D][..], &[A][..]] {
            for row in [None, Some(5), Some(7)] {
                for row_before in [true, false] {
                    if row.is_none() && !row_before {
                        continue;
                    }
                    let how =
                        format!("mid asked first: {mid_first}, row {row:?} before the last binding: {row_before}");
                    let mut c = h.case();
                    let ask = |h: &mut Home, c: &Case| {
                        if mid_first {
                            h.ask_long(c, "mid", None, &how);
                        }
                        h.ask_all(c, f, None, first, &how);
                    };
                    ask(&mut h, &c);
                    h.bind(&mut c, B);
                    ask(&mut h, &c);
                    for g in end {
                        if let (Some(v), true) = (row, row_before) {
                            h.record(&mut c, 1, v);
                        }
                        h.bind(&mut c, *g);
                        if let (Some(v), false) = (row, row_before) {
                            h.record(&mut c, 1, v);
                        }
                        ask(&mut h, &c);
                    }
                    // What it rests on now is what the name means now.
                    h.record(&mut c, 1, 9);
                    ask(&mut h, &c);
                    // As of the past between the bindings, and between the rows.
                    let times: Vec<usize> = c.bound.iter().map(|b| b.0).chain(c.rows.iter().map(|r| r.0)).collect();
                    for s in times.into_iter().filter(|s| *s >= c.rows[2].0) {
                        h.ask_all(&c, f, Some(s), first, &how);
                    }
                    ask(&mut h, &c);
                }
            }
        }
    }
    h.finish();
}

macro_rules! ways {
    ($($name:ident: $figure:expr),* $(,)?) => {
        $(#[test]
        fn $name() {
            for horizon in [false, true] {
                the_way_in($figure, horizon, 0);
            }
        })*
    };
}

ways!(
    w1_the_figure_above_a_name_bound_again: "top",
    w2_two_levels_above: "up",
    w3_a_list_of_the_name: "list",
    w4_above_a_list_of_the_name: "listup",
    w5_a_pinned_read_stays_whatever_the_name_means: "pin",
    w6_a_pinned_read_and_one_by_name_in_one_body: "mixed",
);

/// The engines with no memory of it are asked first: what they find in the store must be judged right too.
#[test]
fn w7_the_store_is_judged_right_by_the_engines_without_a_memory() {
    for first in [1, 2] {
        for f in ["top", "listup"] {
            the_way_in(f, false, first);
        }
    }
}

// ---- short histories by hand -------------------------------------------------------------------------------------------

/// The first fault: `mid` bound to A, asked; to B with the same value, asked; to C; the row again with the same value. The
/// long-lived engine must give C's.
#[test]
fn p0_bound_to_an_equal_value_and_then_to_another_with_the_row_again() {
    for horizon in [false, true] {
        let mut h = Home::new(horizon);
        for f in ["top", "up", "list", "listup"] {
            let mut c = h.case();
            h.ask_long(&c, f, None, "bound to A");
            h.bind(&mut c, B);
            h.ask_long(&c, f, None, "bound to B, the same value");
            h.bind(&mut c, C);
            h.record(&mut c, 1, 5);
            h.ask_long(&c, f, None, "bound to C, the row again");
            h.ask_all(&c, f, None, 0, "bound to C, the row again");
        }
        h.finish();
    }
}

/// A change after some rows were there: one figure asked now or not at all before it, one asked as of before it by a fresh
/// engine after it, and then one as of now by each kind of engine first. No binding but the first. As of the past again at
/// the end: what it was.
fn past_then_now(rows: [Option<i64>; 3], change: (i64, i64), past: &[&str], now: &[&str]) {
    let mut h = Home::new(false);
    for held in [None, Some(true), Some(false)] {
        for p in past {
            for f in now {
                for first in 0..3 {
                    let who = held.map_or("nobody", |long| if long { "the long-lived engine" } else { "a fresh one" });
                    let how =
                        format!("asked before the change by {who}; then {p} as of before it; then {f}; order {first}");
                    let mut c = h.case_of(rows);
                    let before = h.now;
                    match held {
                        Some(true) => h.ask_long(&c, past[0], None, &how),
                        Some(false) => h.ask_fresh(&c, past[0], None, &how),
                        None => {}
                    }
                    h.record(&mut c, change.0, change.1);
                    h.ask_fresh(&c, p, Some(before), &how);
                    h.ask_all(&c, f, None, first, &how);
                    h.ask_all(&c, f, Some(before), first, &how);
                    h.ask_all(&c, f, None, first, &how);
                }
            }
        }
    }
    h.finish();
}

/// r(1) = 7, then 5: `mid`, `top` and `up` were 8 and are 6. Each asked as of the past, each as of now.
#[test]
fn p1_a_question_as_of_before_a_correction_and_then_as_of_now() {
    let figures = ["mid", "top", "up"];
    past_then_now([Some(7), None, None], (1, 5), &figures, &figures);
}

/// The same through a list of worked-out cells, and through one of recorded rows.
#[test]
fn p2_the_same_through_a_list() {
    past_then_now([Some(7), Some(5), Some(5)], (1, 5), &["mid", "list", "listup"], &["list", "listup"]);
    past_then_now([Some(7), Some(5), Some(5)], (1, 5), &["rows", "uprows"], &["rows", "uprows"]);
}

/// The change is a row that was not there: before it a figure that needs it has no value, and a recorded list one row less.
#[test]
fn p3_the_same_with_a_new_row() {
    past_then_now([None; 3], (1, 5), &["mid", "top", "up"], &["mid", "top", "up"]);
    past_then_now([Some(7), Some(5), None], (3, 5), &["mid", "list", "listup"], &["list", "listup"]);
    past_then_now([Some(7), Some(5), None], (3, 5), &["rows", "uprows"], &["rows", "uprows"]);
}

/// Two corrections and two questions as of the past, in both orders, then now, and then the past again.
#[test]
fn p4_two_questions_as_of_the_past_then_now_then_the_past_again() {
    let mut h = Home::new(false);
    for f in ["mid", "top", "up", "listup", "uprows"] {
        for later_first in [false, true] {
            for first in 0..3 {
                let how = format!("the later past first: {later_first}, order {first}");
                let mut c = h.case_of([Some(7), Some(5), Some(5)]);
                let mut times = [h.now, 0];
                h.record(&mut c, 1, 5);
                times[1] = h.now;
                h.record(&mut c, 1, 9);
                if later_first {
                    times.reverse();
                }
                for s in times {
                    h.ask_fresh(&c, f, Some(s), &how);
                }
                h.ask_all(&c, f, None, first, &how);
                for s in times {
                    h.ask_all(&c, f, Some(s), first, &how);
                }
                h.ask_all(&c, f, None, first, &how);
            }
        }
    }
    h.finish();
}

/// Every history of three events (a binding to A, B or C, the row again with the same value or another) with every choice
/// of asking in between; `top` alone is asked, by the long-lived engine, and at the end by all.
fn every_short_history(horizon: bool) {
    #[derive(Clone, Copy, Debug)]
    enum Event {
        Bind(Fun),
        Same,
        Other,
    }
    use Event::{Bind, Other, Same};
    let events = [Bind(A), Bind(B), Bind(C), Same, Other];
    let mut h = Home::new(horizon);
    for i in 0..events.len().pow(3) {
        let history = [events[i % 5], events[i / 5 % 5], events[i / 25]];
        for asked in 0..4 {
            let how = format!("{history:?}, asked after the first: {}, the second: {}", asked & 1 > 0, asked & 2 > 0);
            let mut c = h.case();
            h.ask_long(&c, "top", None, &how);
            for (k, e) in history.into_iter().enumerate() {
                let now = c.row(1, h.now).unwrap();
                match e {
                    Bind(f) => h.bind(&mut c, f),
                    Same => h.record(&mut c, 1, now),
                    Other => h.record(&mut c, 1, 12 - now),
                }
                if k < 2 && (asked >> k) & 1 > 0 {
                    h.ask_long(&c, "top", None, &how);
                }
            }
            h.ask_all(&c, "top", None, 0, &how);
        }
    }
    h.finish();
}

#[test]
fn e1_every_short_history_with_nothing_told_of_bindings() {
    every_short_history(false);
}

#[test]
fn e2_every_short_history_with_the_order_number_told() {
    every_short_history(true);
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// A small walk: A, B and C bound in turn while rows change between 5 (A and B equal) and others; one figure asked at a
/// time, now or as of the past. REBOUND_SEED sets another seed.
fn walk(default: u64) {
    let seed = std::env::var("REBOUND_SEED").ok().and_then(|x| x.parse().ok()).unwrap_or(default);
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut rebound_equal = 0;
    for world in 0..4 {
        let mut h = Home::new(world % 2 == 1);
        for _ in 0..3 {
            let mut c = h.case();
            let begin = h.now;
            for step in 1..=60 {
                match r.below(10) {
                    0..=3 => {
                        let f = [A, B, C][r.below(3)];
                        let (was, now) = (c.want("top", h.now), h.now);
                        let meant = c.means(now);
                        h.bind(&mut c, f);
                        rebound_equal += usize::from(f != meant && c.want("top", h.now) == was);
                    }
                    4..=6 => {
                        let (n, v) = (1 + r.below(3) as i64, [5, 5, 7][r.below(3)]);
                        h.record(&mut c, n, v);
                    }
                    _ => {}
                }
                let how = format!("seed {seed}, world {world}, step {step}");
                // More often than not one figure alone, so that no lower one is mended before it.
                for _ in 0..1 + r.below(3) / 2 {
                    let f = FIGURES[r.below(FIGURES.len())];
                    let s = (r.below(5) == 0).then(|| begin + r.below(h.now - begin + 1));
                    let first = [0, 0, 1, 2][r.below(4)];
                    h.ask_all(&c, f, s, first, &how);
                }
            }
        }
        h.finish();
    }
    assert!(rebound_equal >= 20, "the walk has gone blunt: {rebound_equal} bindings that kept the value");
}

#[test]
fn r1_seed_11() {
    walk(11);
}

#[test]
fn r2_seed_22() {
    walk(22);
}

#[test]
fn r3_seed_33() {
    walk(33);
}
