//! The random test of the what-if that reaches every list (row 15 of 28 December 2026; DESIGN-what-if-every-list.md, section 4;
//! provisional; SPEC 5.9). Written from the brief before the source, not compiled or run here.
//!
//! Random books and a fixed set of figures (`common/whatif_support.rs`). Each round makes a random change of 1 to 20 cells and
//! asks eight figures under it as a what-if; then THE SAME CHANGE IS REALLY RECORDED in a second world with the same books, a
//! removed cell as a withdrawal, and a fresh engine there is asked for the same figures as of the same instant. The value, the
//! fault or the stop must be the same: of a long-lived engine, of a fresh one, of one without memory, each figure alone and all of
//! them together in a random order, in half of the rounds with the real figures held first and in half cold. Then the change is
//! recorded in the first world too, whose engine must now say what its what-if said, and the next round goes on from there.
//!
//! How a change is written is random as well: each cell as a value, or under one of the lists it belongs to, or under two; a member
//! set for some list; the overrides in any order. Every fourth round also asks the change with something added that contradicts it.
//!
//! Not in it, because the two may differ (the design's section 4): reads of the past, a value given to a worked-out cell, licences,
//! the limit of steps; and receipts, hashes and times, which a what-if does not have.
//!
//! A failure prints its seed, the books, the change, the figure and both answers, after it has tried to do without each part of
//! the books and of the change in a world of its own; what does not fail there is printed as it was met.
//!
//! Four fixed seeds, one test each. `WHATIF_WORLDS` (default 1) is how many worlds of twelve rounds each seed has; the first are
//! the same whatever the number.

mod common;
#[path = "common/stop_support.rs"]
mod stop_support;
#[path = "common/whatif_support.rs"]
mod whatif_support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use common::*;
use datumesh_core::CellRef;
use datumesh_engine::{Engine, EngineError};
use whatif_support::*;

const ROUNDS: usize = 12;
const ASKED: usize = 8;
/// Of a sum of these for a day `gate` stops in some rounds and not in others.
const AMOUNTS: [i64; 5] = [1, 5, 20, 50, 90];
/// How often a failure is tried again, smaller.
const TRIES: usize = 60;

/// The cells added to a list and those removed from it.
type Listed = (Vec<(Key, i64)>, Vec<Key>);

struct Rng(u64);

impl Rng {
    fn new(seed: u64, world: usize) -> Rng {
        Rng((seed * 1000 + world as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        // The high bits: the low ones of a small seed are alike.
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

    fn shuffle<T>(&mut self, of: &mut [T]) {
        for i in (1..of.len()).rev() {
            of.swap(i, self.below(i + 1));
        }
    }

    // ---- cells

    fn key(&mut self) -> Key {
        match self.below(10) {
            0..=4 => amount(self.one_to(3), self.one_to(DAYS), self.one_to(3)),
            5 | 6 => date_of(self.one_to(8)),
            7 | 8 => fee(self.one_to(8), self.one_to(2)),
            _ => Key { f: RATE, a: vec![self.one_to(3)] },
        }
    }

    fn value_for(&mut self, k: &Key) -> i64 {
        match k.f {
            AMOUNT => *self.pick(&AMOUNTS),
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

    // ---- figures

    fn figure(&mut self, change: &Effect) -> Fig {
        // Now and then a changed cell itself.
        if self.one_in(10) {
            let keys: Vec<&Key> = change.keys().collect();
            let n = self.below(keys.len());
            return itself(keys[n]);
        }
        let (f, names) = *self.pick(&FIGURES);
        let mut a: Vec<i64> = Vec::new();
        for name in names {
            let v = match *name {
                "account" | "n" => self.one_to(3),
                "id" => self.one_to(8),
                "to" => DAYS.min(a[0] + self.below(4) as i64),
                _ => self.one_to(DAYS),
            };
            a.push(v);
        }
        fig(f, &a)
    }

    // ---- changes

    /// A change without a contradiction, of 1 to 20 cells, as somebody could write it.
    fn change(&mut self, books: &Books) -> Vec<Put> {
        // What it says first; how it is written then.
        let mut says = Effect::new();
        let held: Vec<Key> = books.keys().cloned().collect();
        for _ in 0..self.one_to(20) {
            let k = if self.one_in(2) && !held.is_empty() { self.pick(&held).clone() } else { self.key() };
            let gone = books.contains_key(&k) && self.one_in(3);
            let v = self.value_for(&k);
            says.insert(k, (!gone).then_some(v));
        }
        let mut change: Vec<Put> = Vec::new();
        let mut set = None;
        if self.one_in(3) {
            let k = self.key();
            let l = self.list_of(&k);
            for k in held.iter().filter(|k| l.holds(k)) {
                // Some rows stay as they are, the others are left out.
                let stays = self.one_in(2).then(|| books[k]);
                says.entry(k.clone()).or_insert(stays);
            }
            let mut rows: Vec<(Key, i64)> =
                says.iter().filter(|(k, _)| l.holds(k)).filter_map(|(k, v)| v.map(|v| (k.clone(), v))).collect();
            self.shuffle(&mut rows);
            change.push(members(l.clone(), &rows));
            set = Some(l);
        }
        let mut lists: BTreeMap<List, Listed> = BTreeMap::new();
        for (k, v) in &says {
            // The member set has said it; sometimes it is said again.
            if set.as_ref().is_some_and(|l| l.holds(k)) && !self.one_in(4) {
                continue;
            }
            let times = if self.one_in(5) { 2 } else { 1 };
            let mut under: BTreeSet<List> = (0..times).map(|_| self.list_of(k)).collect();
            under.retain(|l| set.as_ref() != Some(l));
            match v {
                // Only a cell that is not recorded can be added to a list.
                Some(v) if books.contains_key(k) || under.is_empty() || self.one_in(3) => {
                    change.push(value(k.clone(), *v));
                }
                Some(v) => {
                    for l in under {
                        lists.entry(l).or_default().0.push((k.clone(), *v));
                    }
                }
                None => {
                    // Every other list being taken, the member set says it alone.
                    for l in under {
                        lists.entry(l).or_default().1.push(k.clone());
                    }
                }
            }
        }
        for (l, (mut add, mut remove)) in lists {
            self.shuffle(&mut add);
            self.shuffle(&mut remove);
            change.push(Put::List { list: l, add, remove });
        }
        self.shuffle(&mut change);
        assert_eq!(effect(books, &change), Ok(says), "the test's own change: {change:?}");
        change
    }

    /// The change with one thing more, which contradicts it, and the code of the refusal.
    fn contradicted(&mut self, books: &Books, change: &[Put]) -> Option<(Vec<Put>, &'static str)> {
        let says = effect(books, change).unwrap();
        let (k, v) = *self.pick(&says.iter().collect::<Vec<_>>());
        let more = match v {
            None => value(k.clone(), 1),
            Some(_) if books.contains_key(k) && self.one_in(2) => removed(self.list_of(k), std::slice::from_ref(k)),
            Some(_) if self.one_in(2) => members(self.list_of(k), &[]),
            Some(v) => value(k.clone(), v + 1),
        };
        let mut all = change.to_vec();
        all.insert(self.below(all.len() + 1), more);
        // Not when a list stands in it twice, which is refused for another reason.
        let mut lists = BTreeSet::new();
        let once = all.iter().all(|p| match p {
            Put::Value(..) => true,
            Put::List { list, .. } | Put::Members { list, .. } => lists.insert(list.clone()),
        });
        match effect(books, &all) {
            Err(code) if once => Some((all, code)),
            _ => None,
        }
    }
}

// ---- one figure, both ways -------------------------------------------------------------------------------------------------------

/// Two answers that should be one: who said the first, and the what-if's and the recorded books' answer.
type Differs = (String, Said, Said);

/// The figure in two worlds of its own, cold and with the real figure held.
fn differs(books: &Books, change: &[Put], f: &Fig) -> Option<Differs> {
    let says = effect(books, change).ok()?;
    let mut copy = Ledger::new(books);
    copy.record(&says);
    let want = recorded(&copy.engine(), &f.cellref(&copy.w), None);
    let l = Ledger::new(books);
    let (cell, o) = (f.cellref(&l.w), overrides(&l.w, change));
    let e = l.engine();
    for who in ["a world of its own, cold", "a world of its own, the real figure held"] {
        let got = scenario(&e.whatif(&cell, None, &o, None));
        if got != want {
            return Some((who.into(), got, want));
        }
        recorded(&e, &cell, None);
    }
    None
}

/// The parts that can be left out of a change, each once.
fn smaller(change: &[Put]) -> Vec<Vec<Put>> {
    let mut out = Vec::new();
    for i in 0..change.len() {
        let mut without = change.to_vec();
        without.remove(i);
        if !without.is_empty() {
            out.push(without);
        }
        let mut with = |p: Put| {
            let mut c = change.to_vec();
            c[i] = p;
            out.push(c);
        };
        match &change[i] {
            Put::Value(..) => {}
            Put::List { list, add, remove } => {
                for j in 0..add.len() {
                    let mut add = add.clone();
                    add.remove(j);
                    with(Put::List { list: list.clone(), add, remove: remove.clone() });
                }
                for j in 0..remove.len() {
                    let mut remove = remove.clone();
                    remove.remove(j);
                    with(Put::List { list: list.clone(), add: add.clone(), remove });
                }
            }
            Put::Members { list, members } => {
                for j in 0..members.len() {
                    let mut members = members.clone();
                    members.remove(j);
                    with(Put::Members { list: list.clone(), members });
                }
            }
        }
    }
    out
}

/// The failure as it is told: as small as [`TRIES`] tries make it.
fn told(place: &str, books: &Books, change: &[Put], f: &Fig, met: Differs) -> String {
    let (mut books, mut change, mut met) = (books.clone(), change.to_vec(), met);
    let how = match differs(&books, &change, f) {
        None => "it does not fail in a world of its own: it needs what was asked before",
        Some(d) => {
            met = d;
            let mut tries = 0;
            // The change first: then few rows matter.
            'change: loop {
                for c in smaller(&change) {
                    tries += 1;
                    if tries > TRIES {
                        break 'change;
                    }
                    if let Some(d) = differs(&books, &c, f) {
                        (change, met) = (c, d);
                        continue 'change;
                    }
                }
                break;
            }
            for k in books.clone().keys() {
                tries += 1;
                if tries > 2 * TRIES {
                    break;
                }
                let mut b = books.clone();
                b.remove(k);
                if let Some(d) = differs(&b, &change, f) {
                    (books, met) = (b, d);
                }
            }
            "made as small as the tries allowed; it fails in a world of its own"
        }
    };
    let rows: Vec<String> = books.iter().map(|(k, v)| format!("    {k} = {v}")).collect();
    let puts: Vec<String> = change.iter().map(|p| format!("    {p}")).collect();
    let (who, got, want) = met;
    format!(
        "{place}\n  {how}\n  the books:\n{}\n  the change:\n{}\n  the figure: {f}\n  the what-if ({who}): {got:?}\n  the books \
         with the change recorded: {want:?}\n",
        rows.join("\n"),
        puts.join("\n")
    )
}

// ---- the walk ----------------------------------------------------------------------------------------------------------------------

/// What the walk met: a walk that meets nothing is no test.
#[derive(Default, Debug)]
struct Met {
    /// Figures that the change moved.
    moved: usize,
    no_value: usize,
    stops: usize,
    not_recorded: usize,
    removed: usize,
    refused: usize,
}

fn walk(seed: u64, world: usize, met: &mut Met) {
    let mut r = Rng::new(seed, world);
    let books = r.books();
    let (mut l, mut copy) = (Ledger::new(&books), Ledger::new(&books));
    let long = l.engine();
    for round in 0..ROUNDS {
        let place = format!("seed {seed}, world {world}, round {round}");
        let books = l.books.clone();
        let change = r.change(&books);
        let says = effect(&books, &change).unwrap();
        let figures: Vec<Fig> = (0..ASKED).map(|_| r.figure(&says)).collect();
        let cells: Vec<CellRef> = figures.iter().map(|f| f.cellref(&l.w)).collect();
        let real = |e: &Engine, w: &World, asof: Option<&str>| -> Vec<Said> {
            figures.iter().map(|f| recorded(e, &f.cellref(w), asof)).collect()
        };

        // The books as they are, and with the change recorded.
        let was = real(&copy.engine(), &copy.w, None);
        let at = copy.record(&says);
        let asof = r.one_in(2).then_some(at.as_str());
        let want = real(&copy.engine(), &copy.w, asof);
        for (was, want) in was.iter().zip(&want) {
            met.moved += usize::from(was != want);
            met.no_value += usize::from(matches!(want, Said::NoValue(_)));
            met.stops += usize::from(matches!(want, Said::Stop { .. }));
        }
        let new = new_in(&books, &change);
        met.not_recorded += new.len();
        met.removed += says.values().filter(|v| v.is_none()).count();

        // The scenario.
        let warm = r.one_in(2);
        if warm {
            assert_eq!(real(&long, &l.w, None), was, "{place}: the two worlds hold the same books");
        }
        let before = rows(&l.w);
        let o = overrides(&l.w, &change);
        let fail = |i: usize, who: &str, got: Said| {
            let who = format!("{who}, {}", if warm { "the real figures held" } else { "cold" });
            panic!("{}", told(&place, &books, &change, &figures[i], (who, got, want[i].clone())));
        };
        let mut engines: Vec<(&str, Arc<Engine>)> =
            vec![("the long-lived engine", long.clone()), ("a fresh engine", l.engine())];
        if r.one_in(3) {
            engines.push(("an engine without memory", l.bare()));
        }
        r.shuffle(&mut engines);
        for (who, e) in &engines {
            let mut order: Vec<usize> = (0..figures.len()).collect();
            r.shuffle(&mut order);
            let together: Vec<CellRef> = order.iter().map(|i| cells[*i].clone()).collect();
            let alone_first = r.one_in(2);
            for alone in [alone_first, !alone_first] {
                let answers = if alone {
                    together.iter().map(|c| e.whatif(c, asof, &o, None)).collect()
                } else {
                    let all = e.whatif_many(&together, asof, &o);
                    all.unwrap_or_else(|x| panic!("{place}: {who}: together: {x:?}\n{change:?}\n{books:?}"))
                };
                assert_eq!(answers.len(), order.len(), "{place}: {who}");
                for (i, a) in order.iter().zip(&answers) {
                    let got = scenario(a);
                    if got != want[*i] {
                        fail(*i, &format!("{who}, {}", if alone { "alone" } else { "together" }), got);
                    }
                    if let Ok(a) = a {
                        assert_eq!(not_recorded(a), new, "{place}: {who}: the new cells of {change:?}");
                    }
                }
            }
        }
        // Every fourth round, the change with a contradiction in it.
        if round % 4 == 3 {
            if let Some((bad, code)) = r.contradicted(&books, &change) {
                met.refused += 1;
                let o = overrides(&l.w, &bad);
                let one = e_code(long.whatif(&cells[0], asof, &o, None).map(|a| format!("{:?}", a.value)));
                let all = e_code(long.whatif_many(&cells, asof, &o).map(|a| format!("{} answers", a.len())));
                let puts: Vec<String> = bad.iter().map(|p| p.to_string()).collect();
                assert_eq!((one.as_str(), all.as_str()), (code, code), "{place}: {puts:#?}");
            }
        }
        // Nothing of it is in the books, nor in what is held of them.
        assert_eq!(rows(&l.w), before, "{place}: a scenario writes nothing");
        assert_eq!(real(&long, &l.w, None), was, "{place}: the real figures afterwards: {change:?}");
        // And then it comes true.
        assert_eq!(l.record(&says), at);
        assert_eq!(real(&long, &l.w, asof), want, "{place}: the change recorded here too: {change:?}");
        assert_eq!(l.books, copy.books);
    }
}

fn e_code(r: Result<String, EngineError>) -> String {
    match r {
        Err(EngineError::Override(code)) => code,
        Err(e) => format!("{e:?}"),
        Ok(a) => format!("answered: {a}"),
    }
}

fn run(seed: u64) {
    let worlds: usize = std::env::var("WHATIF_WORLDS").ok().and_then(|n| n.parse().ok()).unwrap_or(1).max(1);
    let mut met = Met::default();
    for world in 0..worlds {
        walk(seed, world, &mut met);
    }
    eprintln!(
        "whatif_every_list_walk: seed {seed}, {worlds} worlds of {ROUNDS} rounds, {ASKED} figures in each: {met:?}"
    );
    // Of 96 figures in a world.
    assert!(met.moved >= 20 * worlds, "the changes move too little: {met:?}");
    assert!(met.no_value >= worlds && met.stops >= 1, "no figure without a value, or none that stops: {met:?}");
    assert!(met.not_recorded >= 10 * worlds && met.removed >= 10 * worlds, "too few cells come or go: {met:?}");
    assert!(met.refused >= 1, "no contradiction was tried: {met:?}");
}

#[test]
fn seed_15() {
    run(15);
}

#[test]
fn seed_28() {
    run(28);
}

#[test]
fn seed_1200() {
    run(1200);
}

#[test]
fn seed_2026() {
    run(2026);
}
