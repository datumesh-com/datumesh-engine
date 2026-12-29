//! A what-if as of now keeps the recorded lists it reads, for the next question or what-if (BRIEF-whatif-lists.md, piece b, 29
//! December 2026; provisional). Written against the source by reading; not compiled or run here.
//!
//! The question: can anything of a what-if ever be met by an ordinary question or by another what-if, and does an untouched list
//! really stay unread?
//!
//! 1. A walk with fixed seeds: engines that live on over what-ifs, questions, writes, late recordings and withdrawals, each answer
//!    beside that of a fresh engine that keeps no list, each what-if as of now beside books in which its change was recorded.
//!    `WHATIF_KEPT_STEPS` (default 30) is the number of steps of each seed.
//! 2. The list is read from the store once, whoever reads it first (statements counted on the wire); the records and receipts an
//!    ordinary question makes over a list that a what-if kept; a solve; several threads.
//! 3. What keeps nothing: a named asof, also the present instant; a list with a version after the arrival.
//! 4. Licences.  5. A writer in flight.  6. The order of a list.  7. The limit of the kept lists.
//!
//! Not measured: that the members' licences are not read again. The engine's cache of parsed receipts hides it.

mod common;
#[path = "common/stop_support.rs"]
mod stop_support;
#[path = "kept_lists_support/mod.rs"]
mod support;
#[path = "common/whatif_support.rs"]
mod whatif_support;

use std::collections::BTreeSet;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use common::wire::Wire;
use common::*;
use datumesh_core::{Arg, Args, CellRef, ReceiptBuilder, Scalar};
use datumesh_engine::{
    Answer, Engine, EngineBuilder, EngineError, KeySet, ManifestPolicy, Member, Overrides, ScenarioAnswer, Solve,
};
use datumesh_store::{PgStore, PoolOptions};
use support::{assert_records, count, counted, member_reads, slice_ref, temp, temp_ref, total, totalk, verify_issued};
use whatif_support::{
    added, amount, date_of, effect, fee, list, members, overrides, recorded, removed, scenario, value, Books, Effect,
    Fig, Key, Ledger, List, Put, Said, AMOUNT, DATE, DAYS, FEE, FIGURES, RATE,
};

// ---- helpers over temp(region, station) and its totals (tests/kept_lists_support) ----------------------------------------------

/// north: a = 10, b = 20, c = 30.
fn north(w: &World) {
    for (i, (s, v)) in [("a", "10"), ("b", "20"), ("c", "30")].iter().enumerate() {
        w.publish(&temp(w, "north", s), v, &t(10 + i as u32, 0));
    }
}

fn north_world() -> World {
    let w = support::world();
    north(&w);
    w
}

/// The what-if that gives one cell of `region` a value.
fn gives(w: &World, region: &str, station: &str, v: &str) -> Overrides {
    Overrides::new().value(temp_ref(w, region, station), num(v))
}

fn figure(r: Result<ScenarioAnswer, EngineError>) -> String {
    r.unwrap().value.lexical().to_string()
}

fn figures(r: Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError>) -> Vec<String> {
    r.unwrap().into_iter().map(figure).collect()
}

fn real(e: &Engine, c: &CellRef) -> String {
    receipt_of(&e.get(c, None).unwrap()).value().lexical().to_string()
}

// ---- 1. the walk -------------------------------------------------------------------------------------------------------------------

/// Figures whose value depends on the order in which a list is given, beside those of [`FIGURES`]: a list read whole, by the value of
/// its rows, and at keys.
const ORDER: &str = "calc.example.net/order";
const ORDER_WHERE: &str = "calc.example.net/order_where";
const ORDER_AT: &str = "calc.example.net/order_at";

/// A number that depends on the members, their values and their order.
fn in_order(ms: &[Member]) -> Scalar {
    let mut h: u64 = 7;
    for m in ms {
        for (k, a) in &m.args {
            for b in format!("{k}={};", a.scalar().map_or("*", |v| v.lexical())).bytes() {
                h = (h * 31 + u64::from(b)) % 1_000_000_007;
            }
        }
        for b in m.input.value.lexical().bytes() {
            h = (h * 31 + u64::from(b)) % 1_000_000_007;
        }
    }
    num(&h.to_string())
}

fn arg(args: &Args, k: &str) -> Scalar {
    args[k].scalar().unwrap().clone()
}

/// A ledger with the figures that depend on order as well.
fn ledger(books: &Books) -> Ledger {
    let l = Ledger::new(books);
    let n = number_arg();
    stop_support::define(&l.w, ORDER, "order", &[AMOUNT], &[("account", n)], BIND_TX, |c, i, _| {
        let p = pattern(&[("account", bound(arg(&c.args, "account"))), ("day", open()), ("n", open())]);
        Ok(in_order(&i.read_slice(AMOUNT, &p)?))
    });
    stop_support::define(&l.w, ORDER_WHERE, "order where", &[DATE], &[("day", n)], BIND_TX, |c, i, _| {
        Ok(in_order(&i.read_where(DATE, &pattern(&[("id", open())]), &arg(&c.args, "day"))?))
    });
    stop_support::define(&l.w, ORDER_AT, "order at", &[DATE, FEE], &[("day", n)], BIND_TX, |c, i, _| {
        let rows = i.read_where(DATE, &pattern(&[("id", open())]), &arg(&c.args, "day"))?;
        let keys = KeySet::new(["id"], rows.iter().map(|m| vec![arg(&m.args, "id")])).unwrap();
        Ok(in_order(&i.read_slice_at_keys(FEE, &pattern(&[("id", open()), ("no", open())]), &keys)?))
    });
    l
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % n as u64) as usize
    }

    fn one_to(&mut self, n: i64) -> i64 {
        1 + self.below(n as usize) as i64
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }

    fn key(&mut self) -> Key {
        match self.below(10) {
            0..=4 => amount(self.one_to(3), self.one_to(DAYS), self.one_to(3)),
            5 | 6 => date_of(self.one_to(8)),
            7 | 8 => fee(self.one_to(8), self.one_to(2)),
            _ => Key { f: RATE, a: vec![self.one_to(3)] },
        }
    }

    /// A key that `key` never gives: only a late recording makes it.
    fn late_key(&mut self) -> Key {
        match self.below(3) {
            0 => amount(self.one_to(3), self.one_to(DAYS), 3 + self.one_to(9)),
            1 => date_of(8 + self.one_to(20)),
            _ => fee(self.one_to(8), 2 + self.one_to(9)),
        }
    }

    fn value_for(&mut self, k: &Key) -> i64 {
        match k.f {
            AMOUNT => *self.pick(&[1, 5, 20, 50, 90]),
            DATE => self.one_to(DAYS),
            _ => self.one_to(9),
        }
    }

    fn books(&mut self) -> Books {
        let mut b = Books::new();
        for _ in 0..45 {
            let k = self.key();
            let v = self.value_for(&k);
            b.insert(k, v);
        }
        b
    }

    /// A list that `k` belongs to.
    fn list_of(&mut self, k: &Key) -> List {
        let mut at: Vec<Option<i64>> = k.a.iter().map(|v| (!self.one_in(2)).then_some(*v)).collect();
        if !at.contains(&None) {
            let open = self.below(at.len());
            at[open] = None;
        }
        list(k.f, &at)
    }

    fn held(&mut self, books: &Books) -> Key {
        let held: Vec<&Key> = books.keys().collect();
        (*self.pick(&held)).clone()
    }

    /// One override: a value changed, a row added, removed, or the whole set replaced.
    fn put(&mut self, books: &Books) -> Put {
        match self.below(5) {
            0 | 1 => {
                let k = if self.one_in(3) { self.key() } else { self.held(books) };
                let v = self.value_for(&k);
                value(k, v)
            }
            2 => {
                let k = self.key();
                let v = self.value_for(&k);
                added(self.list_of(&k), &[(k, v)])
            }
            3 => {
                let k = self.held(books);
                removed(self.list_of(&k), &[k])
            }
            _ => {
                let k = self.held(books);
                let l = self.list_of(&k);
                let mut rows: Vec<(Key, i64)> = Vec::new();
                for (k, v) in books.iter().filter(|(k, _)| l.holds(k)) {
                    match self.below(4) {
                        0 => {}
                        1 => rows.push((k.clone(), self.value_for(k))),
                        _ => rows.push((k.clone(), *v)),
                    }
                }
                rows.reverse();
                members(l, &rows)
            }
        }
    }

    /// A change of one to three overrides that do not contradict each other.
    fn change(&mut self, books: &Books) -> Vec<Put> {
        loop {
            let change: Vec<Put> = (0..self.one_to(3)).map(|_| self.put(books)).collect();
            if effect(books, &change).is_ok_and(|says| !says.is_empty()) {
                return change;
            }
        }
    }

    fn figure(&mut self) -> Fig {
        const ORDERED: [(&str, &[&str]); 3] = [(ORDER, &["account"]), (ORDER_WHERE, &["day"]), (ORDER_AT, &["day"])];
        let (f, names) = if self.one_in(3) { *self.pick(&ORDERED) } else { *self.pick(&FIGURES) };
        let mut a: Vec<(&'static str, i64)> = Vec::new();
        for name in names {
            let v = match *name {
                "account" | "n" => self.one_to(3),
                "id" => self.one_to(8),
                "to" => DAYS.min(a[0].1 + self.below(4) as i64),
                _ => self.one_to(DAYS),
            };
            a.push((*name, v));
        }
        Fig { f, a }
    }

    /// Two figures and `more`.
    fn asked(&mut self, more: Fig) -> Vec<Fig> {
        vec![self.figure(), more, self.figure()]
    }
}

/// How a what-if is asked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Now,
    Arrival,
    ManyNow,
    ManyArrival,
    /// With an asof that is the present instant.
    Named,
    Past,
}

const FORMS: [Form; 6] = [Form::Now, Form::Arrival, Form::ManyNow, Form::ManyArrival, Form::Named, Form::Past];

fn ask(e: &Engine, form: Form, cells: &[CellRef], past: &str, o: &Overrides) -> Vec<Said> {
    let each =
        |f: &dyn Fn(&CellRef) -> Result<ScenarioAnswer, EngineError>| cells.iter().map(|c| scenario(&f(c))).collect();
    let all =
        |r: Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError>| r.unwrap().iter().map(scenario).collect();
    match form {
        Form::Now => each(&|c| e.whatif(c, None, o, None)),
        Form::Arrival => each(&|c| e.whatif_current(c, NOW, o, None)),
        Form::ManyNow => all(e.whatif_many(cells, None, o)),
        Form::ManyArrival => all(e.whatif_many_current(cells, NOW, o)),
        Form::Named => each(&|c| e.whatif(c, Some(NOW), o, None)),
        Form::Past => each(&|c| e.whatif(c, Some(past), o, None)),
    }
}

/// A fresh engine that keeps no list.
fn fresh(l: &Ledger) -> Arc<Engine> {
    stop_support::engine_with(&l.w, |b| b.kept_lists(0))
}

#[derive(Clone, Copy, Debug)]
enum Step {
    WhatIf,
    Ask,
    Write,
    Late,
    Withdraw,
}

/// The steps, in turn: what each is about is drawn.
const STEPS: [Step; 10] = [
    Step::WhatIf,
    Step::Ask,
    Step::WhatIf,
    Step::Write,
    Step::WhatIf,
    Step::Late,
    Step::WhatIf,
    Step::Withdraw,
    Step::WhatIf,
    Step::Ask,
];

fn walk(seed: u64) {
    let steps: usize = std::env::var("WHATIF_KEPT_STEPS").ok().and_then(|n| n.parse().ok()).unwrap_or(30).max(12);
    let mut r = Rng::new(seed);
    let books = r.books();
    let (mut l, mut copy) = (ledger(&books), ledger(&books));
    // Every one lives through the whole walk: as it is by default, with no memo (so that every question reads its lists), and
    // with room for a few rows only.
    let engines = [
        ("the default", l.engine()),
        ("no memo", stop_support::engine_with(&l.w, |b| b.memo_capacity(0))),
        ("room for 12 rows", stop_support::engine_with(&l.w, |b| b.memo_capacity(0).kept_lists(12))),
    ];
    let mut ever: BTreeSet<Key> = books.keys().cloned().collect();
    // When only late rows answer, not yet all of them; when the first rows were recorded; then each write's own time.
    let mut past: Vec<String> = vec!["2025-05-15T00:00:00.000000Z".into(), "2025-06-01T00:00:01.000000Z".into()];
    let (mut whatifs, mut late, mut moved) = (0, 0, 0);
    for step in 0..steps {
        let kind = STEPS[step % STEPS.len()];
        let (name, e) = r.pick(&engines).clone();
        let place = format!("seed {seed}, step {step}, {kind:?}, {name}");
        let books = l.books.clone();
        // What is asked afterwards as an ordinary question.
        let mut then: Vec<Fig> = Vec::new();
        match kind {
            Step::WhatIf => {
                let form = FORMS[whatifs % FORMS.len()];
                whatifs += 1;
                let change = r.change(&books);
                let says = effect(&books, &change).unwrap();
                let told: Vec<String> = change.iter().map(Put::to_string).collect();
                let changed = whatif_support::itself(says.keys().next().unwrap());
                let figs = r.asked(changed);
                let cells: Vec<CellRef> = figs.iter().map(|f| f.cellref(&l.w)).collect();
                let at = r.pick(&past).clone();
                let o = overrides(&l.w, &change);
                let before = rows(&l.w);
                let got = ask(&e, form, &cells, &at, &o);
                assert_eq!(rows(&l.w), before, "{place}, {form:?}: a scenario writes nothing");
                let said: Vec<String> = figs.iter().zip(&got).map(|(f, s)| format!("{f}: {s:?}")).collect();
                let bare = ask(&fresh(&l), form, &cells, &at, &o);
                assert_eq!(got, bare, "{place}, {form:?}: a fresh engine that keeps no list\n{told:#?}\n{said:#?}");
                if form != Form::Past {
                    // The change recorded in the copy, asked, and taken back.
                    copy.record(&says);
                    let c = fresh(&copy);
                    let want: Vec<Said> = figs.iter().map(|f| recorded(&c, &f.cellref(&copy.w), None)).collect();
                    let back: Effect = says.keys().map(|k| (k.clone(), books.get(k).copied())).collect();
                    copy.record(&back);
                    assert_eq!(copy.books, l.books, "{place}: the copy is as it was");
                    assert_eq!(got, want, "{place}, {form:?}: the books with it recorded\n{told:#?}\n{said:#?}");
                }
                // The figures without the change, of the same engine and of the others, half of the times.
                if !r.one_in(2) {
                    let real: Vec<Said> = cells.iter().map(|c| recorded(&e, c, None)).collect();
                    moved += real.iter().zip(&got).filter(|(a, b)| a != b).count();
                    then = figs;
                }
            }
            Step::Ask => {
                let k = r.held(&books);
                then = r.asked(whatif_support::itself(&k));
            }
            Step::Write => {
                let mut what = Effect::new();
                for _ in 0..r.one_to(2) {
                    let k = r.key();
                    let v = r.value_for(&k);
                    what.insert(k, Some(v));
                }
                ever.extend(what.keys().cloned());
                past.push(l.record(&what));
                copy.record(&what);
                then = r.asked(whatif_support::itself(what.keys().next().unwrap()));
            }
            Step::Late => {
                // A row signed before every other and recorded only now; every second one answers from later than it was signed.
                let k = r.late_key();
                if !ever.insert(k.clone()) {
                    continue;
                }
                let v = r.value_for(&k);
                late += 1;
                let tx = format!("2025-05-10T{:02}:{:02}:00.000000Z", late / 60, late % 60);
                let asof = if late % 2 == 0 { "2025-05-20T00:00:00.000000Z" } else { tx.as_str() };
                l.w.publish_late(&k.cell(&l.w), &v.to_string(), &tx, asof);
                l.books.insert(k.clone(), v);
                copy.record(&Effect::from([(k.clone(), Some(v))]));
                then = r.asked(whatif_support::itself(&k));
            }
            Step::Withdraw => {
                let k = r.held(&books);
                let what = Effect::from([(k.clone(), None)]);
                past.push(l.record(&what));
                copy.record(&what);
                then = r.asked(whatif_support::itself(&k));
            }
        }
        // Every engine first: what a fresh one works out is stored, and would be found.
        let cells: Vec<CellRef> = then.iter().map(|f| f.cellref(&l.w)).collect();
        let said: Vec<Vec<Said>> =
            engines.iter().map(|(_, e)| cells.iter().map(|c| recorded(e, c, None)).collect()).collect();
        let c = fresh(&copy);
        let want: Vec<Said> = then.iter().map(|f| recorded(&c, &f.cellref(&copy.w), None)).collect();
        for ((who, _), got) in engines.iter().zip(&said) {
            let asked: Vec<String> = then.iter().map(Fig::to_string).collect();
            assert_eq!(got, &want, "{place}: the real figures afterwards, {who}: {asked:?}");
        }
        assert_eq!(l.books, copy.books, "{place}");
    }
    eprintln!(
        "whatif_kept_lists: seed {seed}, {steps} steps, {whatifs} what-ifs, {late} late rows, {moved} figures moved"
    );
    assert!(moved >= 1 && late >= 1, "the walk met nothing: {moved} moved, {late} late");
}

#[test]
fn walk_seed_29() {
    walk(29);
}

#[test]
fn walk_seed_512() {
    walk(512);
}

#[test]
fn walk_seed_1229() {
    walk(1229);
}

// ---- 2. read once ------------------------------------------------------------------------------------------------------------------

/// A cold list first read by a what-if; then the real figure, a change that touches nothing of the list, and others that do.
#[test]
fn a_list_first_read_by_a_what_if_is_read_from_the_store_once() {
    for memo0 in [false, true] {
        let w = north_world();
        let wire = Wire::start(&w.db().config);
        let e = counted(&w, &wire, memo0, |b| b);
        let n = total(&w, "north");
        let reads = |what: &str, want: usize| assert_eq!(member_reads(&wire.take()), want, "memo0 {memo0}: {what}");
        wire.take();
        assert_eq!(figure(e.whatif(&totalk(&w, "north", 1), None, &gives(&w, "north", "a", "100"), None)), "151");
        reads("the first what-if reads it", 1);
        assert_eq!(real(&e, &n), "60");
        reads("the real figure", 0);
        assert_eq!(figure(e.whatif(&totalk(&w, "north", 2), None, &gives(&w, "south", "x", "5"), None)), "62");
        reads("a change of another list", 0);
        assert_eq!(figure(e.whatif_current(&n, NOW, &gives(&w, "north", "b", "0"), None)), "40");
        reads("another value", 0);
        let more = gives(&w, "north", "d", "5");
        let cells = [n.clone(), count(&w, "north"), totalk(&w, "north", 3)];
        assert_eq!(figures(e.whatif_many(&cells, None, &more)), ["65", "4", "68"]);
        assert_eq!(figures(e.whatif_many_current(&cells, NOW, &more)), ["65", "4", "68"]);
        // A named asof keeps nothing, and uses what is held.
        assert_eq!(figure(e.whatif(&n, Some(NOW), &more, None)), "65");
        reads("a row more", 0);
        assert_eq!(real(&e, &totalk(&w, "north", 4)), "64");
        assert_eq!(real(&e, &count(&w, "north")), "3");
        reads("real figures not asked before", 0);
        // Another writer: read again, once.
        w.publish(&temp(&w, "north", "e"), "1", &t(15, 0));
        wire.take();
        assert_eq!(figure(e.whatif(&totalk(&w, "north", 5), None, &gives(&w, "north", "a", "100"), None)), "156");
        assert_eq!(real(&e, &totalk(&w, "north", 6)), "67");
        reads("after another writer stored", 1);
    }
}

/// The rows of a list by their value are kept as a list of their own: a what-if that moves a row out and one in leaves it as it is.
#[test]
fn a_list_by_value_first_read_by_a_what_if_is_read_once_and_stays_as_recorded() {
    let w = with_readers(support::world());
    for (s, v) in [("a", "1"), ("b", "2"), ("c", "1")] {
        w.publish(&temp(&w, "north", s), v, &t(10, 0));
    }
    let wire = Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b);
    let ones = w.cellref(ONES, &[("region", text("north"))]);
    wire.take();
    for (station, v, want) in [("a", "2", "1"), ("b", "1", "3"), ("d", "1", "3"), ("d", "7", "2"), ("c", "1", "2")] {
        assert_eq!(figure(e.whatif(&ones, None, &gives(&w, "north", station, v), None)), want, "{station} = {v}");
        assert_eq!(real(&e, &ones), "2", "after {station} = {v}");
    }
    assert_eq!(member_reads(&wire.take()), 1);
}

/// A list that a what-if kept has no record in the store: the first ordinary question over it writes the row and the manifest, and
/// the receipts are, byte for byte, those of a world without a what-if.
#[test]
fn receipts_and_records_over_a_list_that_a_what_if_kept() {
    for (policy, stored) in [(ManifestPolicy::Store, true), (ManifestPolicy::MemberSetOnly, false)] {
        let (a, b) = (north_world(), north_world());
        let engine = |w: &World| support::engine(w, true, false, |x| x.manifests(policy));
        let (ea, eb) = (engine(&a), engine(&b));
        let before = rows(&a);
        for v in ["1", "2"] {
            ea.whatif(&total(&a, "north"), None, &gives(&a, "north", "a", v), None).unwrap();
            ea.whatif(&total(&a, "north"), None, &gives(&a, "south", "a", v), None).unwrap();
        }
        assert_eq!(rows(&a), before, "{policy:?}: a what-if writes nothing");
        for (w, e) in [(&a, &ea), (&b, &eb)] {
            assert_eq!(real(e, &total(w, "north")), "60");
            assert_eq!(real(e, &totalk(w, "north", 1)), "61");
        }
        assert_records(&a, stored, "over a list a what-if kept");
        assert_eq!(verify_issued(&a, &ea, "over a list a what-if kept"), 2);
        assert_eq!(a.issued_receipts(), b.issued_receipts(), "{policy:?}: the same receipts");
        assert_eq!(rows(&a), rows(&b), "{policy:?}");
        assert_eq!(a.db().count("member_sets"), b.db().count("member_sets"), "{policy:?}");
    }
}

/// Every value a solve tries is laid over the one list.
#[test]
fn a_solve_reads_the_list_once_and_leaves_it_as_it_is() {
    let w = north_world();
    let wire = Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b);
    let n = total(&w, "north");
    wire.take();
    // a + 50 = 100; the first middle of 0 and 100 is it.
    let solve = Solve::new(temp_ref(&w, "north", "a"), n.clone(), num("100"), num("0"), num("100"));
    let a = e.whatif(&n, None, &Overrides::new(), Some(&solve)).unwrap();
    assert_eq!(a.value, num("100"));
    assert_eq!(a.solved.map(|(_, v)| v), Some(num("50")));
    assert_eq!(real(&e, &n), "60");
    assert_eq!(member_reads(&wire.take()), 1);
}

/// Several threads, each with its own change, over one cold list, with real questions between.
#[test]
fn what_ifs_side_by_side_over_one_cold_list() {
    let w = north_world();
    for memo0 in [false, true] {
        let e = support::engine(&w, true, memo0, |b| b);
        let start = Arc::new(Barrier::new(4));
        let threads: Vec<_> = (0..4i64)
            .map(|k| {
                let (e, start, n, a) = (e.clone(), start.clone(), total(&w, "north"), temp_ref(&w, "north", "a"));
                std::thread::spawn(move || {
                    start.wait();
                    for round in 0..10 {
                        let v = 1000 * (k + 1) + round;
                        let o = Overrides::new().value(a.clone(), num(&v.to_string()));
                        assert_eq!(figure(e.whatif(&n, None, &o, None)), (v + 50).to_string(), "thread {k}");
                        assert_eq!(real(&e, &n), "60", "thread {k}");
                    }
                })
            })
            .collect();
        for h in threads {
            h.join().unwrap();
        }
    }
}

// ---- 3. what keeps nothing -----------------------------------------------------------------------------------------------------------

#[test]
fn a_named_asof_keeps_nothing_even_when_it_is_the_present_instant() {
    let w = north_world();
    let wire = Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b);
    let (n, o) = (total(&w, "north"), gives(&w, "north", "a", "100"));
    let mut pinned = n.clone();
    pinned.asof = Some(NOW.into());
    wire.take();
    for turn in ["first", "again"] {
        let reads = |what: &str, want: usize| {
            assert_eq!(member_reads(&wire.take()), want, "{turn}: {what}");
            assert_eq!(e.memo_stats().bytes, 0, "{turn}: {what}: nothing held");
        };
        assert_eq!(figure(e.whatif(&n, Some(NOW), &o, None)), "150");
        reads("the present instant, named", 1);
        assert_eq!(figure(e.whatif(&pinned, None, &o, None)), "150");
        reads("named in the cell", 1);
        assert_eq!(figures(e.whatif_many(std::slice::from_ref(&n), Some(NOW), &o)), ["150"]);
        reads("several, the present instant named", 1);
        assert_eq!(figure(e.whatif(&n, Some(&t(11, 12)), &o, None)), "120");
        reads("a past one", 1);
    }
    // The same instant, as the caller's now.
    assert_eq!(figure(e.whatif_current(&n, NOW, &o, None)), "150");
    assert_eq!(member_reads(&wire.take()), 1);
    assert!(e.memo_stats().bytes > 0, "kept");
    assert_eq!(figure(e.whatif_current(&n, NOW, &o, None)), "150");
    assert_eq!(real(&e, &n), "60");
    assert_eq!(member_reads(&wire.take()), 0);
    // One of before the list was read cannot use it.
    assert_eq!(figure(e.whatif(&n, Some(&t(11, 12)), &o, None)), "120");
    assert_eq!(member_reads(&wire.take()), 1);
}

/// A version recorded after the arrival and before the read: the list as of the arrival is not the one of now, and is not kept.
#[test]
fn a_version_recorded_between_the_arrival_and_the_read() {
    let w = north_world();
    w.publish(&temp(&w, "north", "d"), "7", &t(21, 0));
    let wire = Wire::start(&w.db().config);
    let e = counted(&w, &wire, true, |b| b);
    let (n, o) = (total(&w, "north"), gives(&w, "north", "a", "100"));
    wire.take();
    for turn in ["first", "again"] {
        assert_eq!(figure(e.whatif_current(&n, &t(20, 0), &o, None)), "150", "{turn}: without the row");
        assert_eq!(member_reads(&wire.take()), 1, "{turn}: read");
        assert_eq!(e.memo_stats().bytes, 0, "{turn}: not kept");
    }
    // A request that arrived after it.
    assert_eq!(figure(e.whatif_current(&n, &t(22, 0), &o, None)), "157");
    assert_eq!(real(&e, &n), "67");
    assert_eq!(member_reads(&wire.take()), 1);
    // And the earlier one again, with the later list held.
    assert_eq!(figures(e.whatif_many_current(std::slice::from_ref(&n), &t(20, 0), &o)), ["150"]);
    assert_eq!(real(&e, &n), "67");
}

#[test]
fn a_current_what_if_refuses_an_asof_and_an_arrival_that_is_no_instant() {
    let w = north_world();
    let e = w.engine();
    let (n, o) = (total(&w, "north"), gives(&w, "north", "a", "100"));
    let mut pinned = n.clone();
    pinned.asof = Some(NOW.into());
    assert!(matches!(e.whatif_current(&pinned, NOW, &o, None), Err(EngineError::Invalid(_))));
    assert!(matches!(e.whatif_current(&n, "yesterday", &o, None), Err(EngineError::Invalid(_))));
    assert!(matches!(e.whatif_many_current(&[n], "yesterday", &o), Err(EngineError::Invalid(_))));
    let each = e.whatif_many_current(&[pinned], NOW, &o).unwrap();
    assert!(matches!(each[..], [Err(EngineError::Invalid(_))]), "{each:?}");
}

// ---- 4. licences ---------------------------------------------------------------------------------------------------------------------

/// How many rows of a region have the value 1, read by the value.
const ONES: &str = "calc.example.net/ones";
/// The sum of the rows a and b of a region, read at those keys.
const PICK: &str = "calc.example.net/pick";
/// The row a of a region, read alone.
const FIRST: &str = "calc.example.net/first";

fn with_readers(mut w: World) -> World {
    let region = |args: &Args| arg(args, "region");
    let decls = [("region", support::STR)];
    w.native_fn(ONES, &[support::TEMP], &decls, move |c, i, _| {
        let p = pattern(&[("region", bound(region(&c.args))), ("station", open())]);
        Ok(num(&i.read_where(support::TEMP, &p, &num("1"))?.len().to_string()))
    });
    w.native_fn(PICK, &[support::TEMP], &decls, move |c, i, _| {
        let p = pattern(&[("region", bound(region(&c.args))), ("station", open())]);
        let keys = KeySet::new(["station"], [vec![text("a")], vec![text("b")]]).unwrap();
        Ok(sum(i.read_slice_at_keys(support::TEMP, &p, &keys)?.iter().map(|m| &m.input.value)))
    });
    w.native_fn(FIRST, &[support::TEMP], &decls, move |c, i, _| {
        i.read(support::TEMP, &args(&[("region", region(&c.args)), ("station", text("a"))]))
    });
    w
}

/// Refused for the restricted licence: by its name on a host that may accept it, by the rule on another.
fn refused(e: &EngineError) -> bool {
    match e {
        EngineError::NotAccepted { licences, .. } => licences[..] == [support::R1],
        EngineError::Unlicensed { .. } => true,
        _ => false,
    }
}

/// Row a is restricted. A what-if without it answers; whatever a what-if said, and whether the list was cold or held, an ordinary
/// question and another what-if see the restriction, by every reader, and by the licences accepted when they ask.
#[test]
fn a_restricted_row_taken_out_of_a_what_if_still_restricts_afterwards() {
    const READERS: [&str; 4] = [support::TOTAL, ONES, PICK, FIRST];
    for rooted in [false, true] {
        let w = with_readers(support::licensed_world());
        w.publish_licensed(&temp(&w, "north", "a"), "1", &t(10, 0), support::R1);
        w.publish(&temp(&w, "north", "b"), "2", &t(10, 0));
        w.publish(&temp(&w, "north", "c"), "1", &t(10, 0));
        let cells: Vec<CellRef> = READERS.iter().map(|f| w.cellref(f, &[("region", text("north"))])).collect();
        // What each reader says: a figure, none, or a refusal.
        let took_out = Overrides::new().slice(slice_ref(&w, "north"), vec![], vec![temp_ref(&w, "north", "a")]);
        let whole = vec![(temp_ref(&w, "north", "b"), num("2")), (temp_ref(&w, "north", "c"), num("1"))];
        let replaced = Overrides::new().slice_members(slice_ref(&w, "north"), whole);
        let changes = [
            ("a taken out", took_out, [Some("3"), Some("1"), None, None], true),
            ("a not among the members", replaced, [Some("3"), Some("1"), None, None], true),
            ("a given a value", gives(&w, "north", "a", "10"), [Some("13"), Some("1"), Some("12"), Some("10")], true),
            ("a left alone", gives(&w, "north", "b", "5"), [None; 4], false),
            ("nothing of it touched", gives(&w, "south", "a", "5"), [None; 4], false),
        ];
        for memo0 in [false, true] {
            for held in [false, true] {
                for (what, o, want, open) in &changes {
                    let place = format!("rooted {rooted}, memo0 {memo0}, held {held}, {what}");
                    let tweak = |b: EngineBuilder| if memo0 { b.memo_capacity(0) } else { b };
                    let e = if rooted { w.engine_with(tweak) } else { support::local_engine(&w, true, &[], tweak) };
                    let accept = |yes: bool| {
                        e.set_accepted_licences(if yes {
                            BTreeSet::from([support::R1.to_string()])
                        } else {
                            BTreeSet::new()
                        });
                    };
                    let all_refused = |when: &str| {
                        for (f, c) in READERS.iter().zip(&cells) {
                            let got = e.get(c, None);
                            assert!(got.as_ref().is_err_and(refused), "{place}: {when}: {f}: {got:?}");
                        }
                    };
                    let all_answer = |when: &str| {
                        for ((f, c), want) in READERS.iter().zip(&cells).zip(["4", "2", "3", "1"]) {
                            let r = receipt_of(&e.get(c, None).unwrap_or_else(|x| panic!("{place}: {when}: {f}: {x}")));
                            assert_eq!((r.value().lexical(), r.licence()), (want, support::R1), "{place}: {when}: {f}");
                        }
                    };
                    if held {
                        all_refused("before");
                        if !rooted {
                            accept(true);
                            all_answer("before");
                            accept(false);
                        }
                    }
                    for turn in ["first", "again"] {
                        for ((f, c), want) in READERS.iter().zip(&cells).zip(want) {
                            let got = e.whatif(c, None, o, None);
                            let right = match (&got, want) {
                                (Ok(a), Some(v)) => a.value == num(v),
                                (Err(EngineError::NotCovered { .. }), None) => *open,
                                (Err(x), None) => !open && refused(x),
                                _ => false,
                            };
                            assert!(right, "{place}: the what-if, {turn}: {f}: {got:?}, not {want:?}");
                        }
                        all_refused("afterwards");
                    }
                    if !rooted {
                        accept(true);
                        all_answer("accepted");
                        accept(false);
                        all_refused("no longer accepted");
                    }
                }
            }
        }
    }
}

// ---- 5. a writer in flight -------------------------------------------------------------------------------------------------------------

/// The store's lock that a writer of a version holds until it has committed (tests/engine_062_review.rs).
const LOCK_KEY: i64 = 7412030007;

/// How many wait for a lock of that kind in the world's database.
fn waiting(w: &World) -> i64 {
    let sql = "SELECT count(*) FROM pg_locks l JOIN pg_database d ON d.oid = l.database \
               WHERE d.datname = current_database() AND l.locktype = 'advisory' AND NOT l.granted";
    w.db().client().query_one(sql, &[]).unwrap().get(0)
}

fn until_waiting(w: &World, n: i64) {
    let start = Instant::now();
    while waiting(w) < n {
        assert!(start.elapsed() < Duration::from_secs(4), "{n} should wait, {} do", waiting(w));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// With a short time to wait: every form as of now ends in the error of an ordinary question, every one with a named asof answers.
#[test]
fn a_what_if_as_of_now_waits_for_a_writer_and_one_with_a_named_asof_does_not() {
    let w = north_world();
    let options = PoolOptions::new().barrier_timeout(Duration::from_millis(200));
    let store: Arc<dyn datumesh_store::Store + Send + Sync> =
        Arc::new(PgStore::connect_with(&w.db().url(), options).unwrap());
    let e = Engine::builder(store, MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())))
        .build()
        .unwrap();
    let (n, o) = (total(&w, "north"), gives(&w, "north", "a", "100"));
    let cells = [n.clone()];
    let late = |r: Option<EngineError>, what: &str| {
        assert!(matches!(r, Some(EngineError::InputUnavailable { .. })), "{what}: {r:?}");
    };
    let mut holder = w.db().client();
    let mut writing = holder.transaction().unwrap();
    writing.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK_KEY]).unwrap();
    late(e.get(&n, None).err(), "an ordinary question");
    late(e.whatif(&n, None, &o, None).err(), "whatif");
    late(e.whatif_current(&n, NOW, &o, None).err(), "whatif_current");
    late(e.whatif_many(&cells, None, &o).err(), "whatif_many");
    late(e.whatif_many_current(&cells, NOW, &o).err(), "whatif_many_current");
    assert_eq!(e.memo_stats().bytes, 0, "nothing kept");
    assert_eq!(figure(e.whatif(&n, Some(NOW), &o, None)), "150");
    assert_eq!(figure(e.whatif(&n, Some(&t(11, 12)), &o, None)), "120");
    assert_eq!(figures(e.whatif_many(&cells, Some(NOW), &o)), ["150"]);
    assert_eq!(e.memo_stats().bytes, 0, "nothing kept");
    writing.commit().unwrap();
    assert_eq!(figure(e.whatif(&n, None, &o, None)), "150");
    assert_eq!(real(&e, &n), "60");
}

/// The row of the writer it waited for is in the what-if and in the list it keeps.
#[test]
fn the_list_kept_by_a_what_if_that_waited_has_the_writers_row() {
    let w = north_world();
    let e = support::engine(&w, false, true, |b| b);
    let (n, o) = (total(&w, "north"), gives(&w, "north", "a", "100"));
    let mut holder = w.db().client();
    let mut writing = holder.transaction().unwrap();
    writing.execute("SELECT pg_advisory_xact_lock($1)", &[&LOCK_KEY]).unwrap();
    // The writer waits first, the what-if behind it.
    let d = temp(&w, "north", "d");
    let bytes = w.sign_stored(&d, num("7"), &t(14, 0), &t(14, 0));
    let store = w.store.clone();
    let writer = std::thread::spawn(move || {
        let h = store.put_receipt(&bytes).unwrap();
        store.put_version(&d.id(), &t(14, 0), &h).unwrap();
    });
    until_waiting(&w, 1);
    let asker = {
        let (e, n, o) = (e.clone(), n.clone(), o.clone());
        std::thread::spawn(move || figure(e.whatif(&n, None, &o, None)))
    };
    until_waiting(&w, 2);
    assert!(!asker.is_finished(), "it waits");
    writing.commit().unwrap();
    writer.join().unwrap();
    assert_eq!(asker.join().unwrap(), "157");
    assert_eq!(real(&e, &n), "67");
}

// ---- 6. the order of a list --------------------------------------------------------------------------------------------------------------

const LINE: &str = "rates.example.org/line";
const WHOLE: &str = "calc.example.net/whole";
const RANGED: &str = "calc.example.net/ranged";
const VALUED: &str = "calc.example.net/valued";
const KEYED: &str = "calc.example.net/keyed";
const NS: [&str; 5] = ["-10", "-1.5", "0.25", "9", "10"];
const SS: [&str; 4] = ["B", "a", "a b", "\u{e9}"];

/// A row of region 1: n and s.
type Line = (&'static str, &'static str);
/// What a change says that rows of region 1 hold: a value, or nothing.
type Says = Vec<(Line, Option<&'static str>)>;

fn line_args(r: &str, (n, s): Line) -> [(&'static str, Scalar); 3] {
    [("n", num(n)), ("r", num(r)), ("s", text(s))]
}

/// line(r, n, s) is recorded: ten rows of region 1, the two open arguments a number and a text, and one of region 2. The figures
/// are numbers that depend on the order of the rows of a region: all, those in a range of n, those with the value 1, those at two n.
fn lines_world() -> World {
    let mut w = World::new();
    let n = number_arg();
    w.stored_fn(LINE, &[("n", n), ("r", n), ("s", support::STR)]);
    let of = |args: &Args, p| pattern(&[("n", p), ("r", bound(arg(args, "r"))), ("s", open())]);
    w.native_fn(WHOLE, &[LINE], &[("r", n)], move |c, i, _| Ok(in_order(&i.read_slice(LINE, &of(&c.args, open()))?)));
    w.native_fn(RANGED, &[LINE], &[("r", n)], move |c, i, _| {
        Ok(in_order(&i.read_slice(LINE, &of(&c.args, range(num("-2"), num("9"))))?))
    });
    w.native_fn(VALUED, &[LINE], &[("r", n)], move |c, i, _| {
        Ok(in_order(&i.read_where(LINE, &of(&c.args, open()), &num("1"))?))
    });
    w.native_fn(KEYED, &[LINE], &[("r", n)], move |c, i, _| {
        let keys = KeySet::new(["n"], [vec![num("9")], vec![num("-10")]]).unwrap();
        Ok(in_order(&i.read_slice_at_keys(LINE, &of(&c.args, open()), &keys)?))
    });
    for (k, (l, v)) in lines().into_iter().enumerate() {
        w.publish(&w.cell(LINE, &line_args("1", l)), v, &t(10, k as u32));
    }
    w.publish(&w.cell(LINE, &line_args("2", ("9", "a"))), "1", &t(10, 0));
    w
}

/// The rows of region 1 in key order, with their values.
fn lines() -> Vec<(Line, &'static str)> {
    let mut out = Vec::new();
    for (i, n) in NS.iter().enumerate() {
        for (j, s) in SS.iter().enumerate() {
            if (i + j) % 2 == 0 {
                out.push(((*n, *s), ["1", "2", "3"][(i + j) / 2 % 3]));
            }
        }
    }
    out
}

fn withdraw(w: &World, l: Line, tx: &str) {
    let cell = w.cell(LINE, &line_args("1", l));
    let r = ReceiptBuilder::new()
        .cell(cell.clone())
        .valid(Args::new())
        .asof(tx)
        .tx(tx)
        .issued(tx)
        .publisher(cell.ns.clone())
        .signer_host(RATES)
        .licence("CC-BY-4.0")
        .summary("withdrawn")
        .withdrawn("recorded in error")
        .sign_withdrawal(&key_for(RATES))
        .unwrap();
    let hash = w.store.put_receipt(r.canonical()).unwrap();
    w.store.put_version(&cell.id(), tx, &hash).unwrap();
    w.notify(&cell.id());
}

#[test]
fn a_list_in_a_what_if_is_in_the_order_the_books_give() {
    const ORDERED: [&str; 4] = [WHOLE, RANGED, VALUED, KEYED];
    let w = lines_world();
    let ids: Vec<String> = lines().iter().map(|(l, _)| w.cell(LINE, &line_args("1", *l)).id()).collect();
    assert!(!ids.is_sorted(), "the order of the ids is another: else this test says nothing");
    let line = |l: Line| w.cellref(LINE, &line_args("1", l));
    let mut region = w.cellref(LINE, &[("r", num("1"))]);
    region.args.insert("n".into(), Arg::Slice);
    region.args.insert("s".into(), Arg::Slice);
    let given = |rows: &[(Line, &str)]| rows.iter().map(|(l, v)| (line(*l), num(v))).collect::<Vec<_>>();

    let elsewhere = Overrides::new().value(w.cellref(LINE, &line_args("2", ("9", "a"))), num("5"));
    // Not in key order, and with a member for each of the two keys.
    let whole = [(("10", "a b"), "1"), (("9", "\u{e9}"), "1"), (("-10", "B"), "1"), (("0.25", "a"), "3")];
    let left_out = |l: &Line| !whole.iter().any(|(m, _)| m == l);
    let mut replaced: Says = whole.iter().map(|(l, v)| (*l, Some(*v))).collect();
    replaced.extend(lines().iter().filter(|(l, _)| left_out(l)).map(|(l, _)| (*l, None)));
    let more = [(("0.25", "a"), "1"), (("-1.5", "B"), "1")];
    let cases: Vec<(&str, Overrides, Says)> = vec![
        ("another region's row", elsewhere, vec![]),
        ("a value", Overrides::new().value(line(("9", "a")), num("8")), vec![(("9", "a"), Some("8"))]),
        (
            "two rows more",
            Overrides::new().slice(region.clone(), given(&more), vec![]),
            more.iter().map(|(l, v)| (*l, Some(*v))).collect(),
        ),
        (
            "a row less",
            Overrides::new().slice(region.clone(), vec![], vec![line(("-10", "B"))]),
            vec![(("-10", "B"), None)],
        ),
        ("the whole set", Overrides::new().slice_members(region.clone(), given(&whole)), replaced),
    ];
    let cells: Vec<CellRef> = ORDERED.iter().map(|f| w.cellref(f, &[("r", num("1"))])).collect();
    let plain: Vec<String> = cells.iter().map(|c| real(&w.engine_with(|b| b.kept_lists(0)), c)).collect();
    for (what, o, says) in &cases {
        let twin = lines_world();
        for (k, (l, v)) in says.iter().enumerate() {
            let tx = t(12, k as u32);
            match v {
                Some(v) => drop(twin.publish(&twin.cell(LINE, &line_args("1", *l)), v, &tx)),
                None => withdraw(&twin, *l, &tx),
            }
        }
        let e = twin.engine_with(|b| b.kept_lists(0));
        let want: Vec<String> = ORDERED.iter().map(|f| real(&e, &twin.cellref(f, &[("r", num("1"))]))).collect();
        if says.is_empty() {
            assert_eq!(want, plain, "{what}: the two worlds are alike");
        } else {
            assert_ne!(want, plain, "{what}: it touches something");
        }
        for (who, cap, warm) in [("cold", 1_000, false), ("held", 1_000, true), ("keeps no list", 0, false)] {
            let e = w.engine_with(|b| b.memo_capacity(0).kept_lists(cap));
            for ((f, c), (want, plain)) in ORDERED.iter().zip(&cells).zip(want.iter().zip(&plain)) {
                if warm {
                    assert_eq!(&real(&e, c), plain);
                }
                for asof in [None, Some(NOW), None] {
                    assert_eq!(&figure(e.whatif(c, asof, o, None)), want, "{what}, {who}, asof {asof:?}: {f}");
                }
                assert_eq!(&real(&e, c), plain, "{what}, {who}: {f} afterwards");
            }
        }
    }
}

// ---- 7. the limit ------------------------------------------------------------------------------------------------------------------------

#[test]
fn with_room_for_no_list_or_for_one() {
    let w = north_world();
    for (s, v) in [("a", "1"), ("b", "2"), ("c", "3")] {
        w.publish(&temp(&w, "south", s), v, &t(10, 0));
    }
    let wire = Wire::start(&w.db().config);
    // The member reads of what-ifs over north, north, south, north, and of the real figures of north and south.
    for (cap, want) in
        [(0, [1, 1, 1, 1, 1, 1]), (2, [1, 1, 1, 1, 1, 1]), (3, [1, 0, 1, 1, 0, 1]), (6, [1, 0, 1, 0, 0, 0])]
    {
        let e = counted(&w, &wire, true, |b| b.kept_lists(cap));
        // Cells of its own: a figure that an engine before it stored would be found, and its list not read.
        let k = cap as i32;
        let cell = |region: &str| totalk(&w, region, k);
        wire.take();
        let mut got = Vec::new();
        for region in ["north", "north", "south", "north"] {
            let sum = if region == "north" { 150 + k } else { 105 + k };
            let said = figure(e.whatif(&cell(region), None, &gives(&w, region, "a", "100"), None));
            assert_eq!(said, sum.to_string(), "room for {cap}");
            got.push(member_reads(&wire.take()));
        }
        for (region, sum) in [("north", 60 + k), ("south", 6 + k)] {
            assert_eq!(real(&e, &cell(region)), sum.to_string(), "room for {cap}");
            got.push(member_reads(&wire.take()));
        }
        assert_eq!(got, want, "room for {cap} rows");
        if cap == 0 {
            assert_eq!(e.memo_stats().bytes, 0, "nothing held");
        }
    }
}

/// A list with no member left in a what-if is a list too, and never the one kept.
#[test]
fn a_list_emptied_by_a_what_if_is_empty_there_alone() {
    let w = north_world();
    let e = support::engine(&w, true, true, |b| b);
    let empty = Overrides::new().slice_members(slice_ref(&w, "north"), vec![]);
    let cells = [total(&w, "north"), count(&w, "north")];
    for _ in 0..2 {
        assert_eq!(figures(e.whatif_many(&cells, None, &empty)), ["0", "0"]);
        assert_eq!([real(&e, &cells[0]), real(&e, &cells[1])], ["60", "3"]);
        let alone = e.whatif(&temp_ref(&w, "north", "a"), None, &empty, None);
        assert!(matches!(alone, Err(EngineError::NotCovered { .. })), "{alone:?}");
        assert!(matches!(e.get(&temp_ref(&w, "north", "a"), None), Ok(Answer::Receipt(_))));
    }
}
