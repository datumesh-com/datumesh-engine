//! The random walk for "the rows whose value is this" (BRIEF-rows-by-value-walk.md, corrected as the last section of
//! CONTRACT-where-engine.md says). The world, the figures and the oracle are `common/where_support.rs`; its single cases are
//! `where_rows.rs`.
//!
//! The world: twelve rows with a date (five days; the fifth is kept empty but for the moments a row is put there), an account
//! and amounts, several to a row, so that a listed row can get a new cell (contract case 8); amounts of rows that have no date,
//! which only the whole sum has. Figures: how many rows, the sum of their amounts read at their keys only, through two lists,
//! a running balance, one and two above, a missing amount caught in the body and one above, the whole sum, and the whole
//! list beside the keyed read in one body in both orders.
//!
//! The steps: a row moves (the most frequent); the same value again; an amount corrected, new, withdrawn; a new row, sometimes
//! without an amount; a row withdrawn and recorded again; an account changed; a move recorded LATE (a tx earlier than other
//! cells'); a move signed ahead, and the clock passes it half way; questions as of now and as of the past. Every question is
//! asked of a fresh engine, a long-lived one, one with memory 0 and two in turn, in an order that changes: they share a store,
//! and the first asked would mend a figure for the rest. Each is compared with the recorded versions, worked out in Rust.
//!
//! Every fifth step is a scene, one of the eleven of [`SCENES`] in turn: the thing a careless engine gets wrong, set up, held,
//! changed and asked again. Each is COUNTED and has a floor for each seed, or the walk has gone blunt. A figure is asked right
//! after the change and alone, so that no lower figure is mended before it.
//!
//! At the end of each world its versions are put into a world where nobody asked anything, and the receipts of all days are
//! held against the oracle: what they rest on, `tx` and `asof` (early cutoff keeps older receipts where figures were held).
//!
//! Seeds printed and settable: RV_SEED, RV_WORLDS, RV_STEPS. Not in the walk: a restricted licence and a name bound again;
//! they are single cases.

mod common;
#[path = "common/where_support.rs"]
mod where_support;

use std::sync::Arc;

use common::*;
use datumesh_engine::Engine;
use where_support::*;

const ROWS: i64 = 12;
const DAYS: i64 = 5;
const ACCS: i64 = 3;
const AHEAD: &str = "2027-03-01T00:00:00.000000Z";
const JUST_BEFORE: &str = "2027-02-28T23:59:59.999999Z";
const AFTER_AHEAD: &str = "2027-06-01T00:00:00.000000Z";

/// The scenes, with the floor of each in a run of six worlds of 110 steps: each comes twice in a world.
const SCENES: [(&str, usize); 11] = [
    ("a row left a held day and that day was asked", 10),
    ("a row came into a day held EMPTY", 10),
    ("two rows changed places with an equal sum and a later change followed", 10),
    ("a figure two above asked alone after a move", 10),
    ("moved and moved back before anyone asked, and asked as of between", 10),
    // Only once the clock has passed the time they are signed for: once in a world.
    ("one departure in the place of another", 6),
    ("two versions before the engines were told, asked as of between", 10),
    ("a day whose rows are all rows, beside the whole list, and an amount elsewhere", 10),
    ("a new cell at a listed key", 10),
    ("a fault caught and later filled", 10),
    ("a row changed its account, through two lists", 10),
];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// A number from 1 to `n`.
    fn one_to(&mut self, n: i64) -> i64 {
        1 + self.below(n as usize) as i64
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

fn tx_of(k: usize) -> String {
    format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", k / 3600, (k / 60) % 60, k % 60)
}

struct Walk {
    h: Home,
    r: Rng,
    turn: Vec<Arc<Engine>>,
    /// Seconds: the tx of the last version.
    k: usize,
    asks: usize,
    /// The next number of a line, and the next id of an amount without a date.
    line: i64,
    orphan: i64,
    at: String,
    wrong: Vec<String>,
}

impl Walk {
    fn new(seed: u64, world_no: usize) -> Walk {
        let h = Home::new(0);
        let turn = (0..2).map(|_| h.w.engine()).collect();
        let r = Rng((seed * 1000 + world_no as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        Walk { h, r, turn, k: 0, asks: 0, line: 3, orphan: 100, at: String::new(), wrong: Vec::new() }
    }

    // ---- writing

    fn tick(&mut self) -> String {
        self.k += 1;
        tx_of(self.k)
    }

    fn date(&mut self, id: i64, day: Option<i64>) -> String {
        let tx = self.tick();
        self.h.date(id, day, &tx);
        tx
    }

    fn quiet_date(&mut self, id: i64, day: i64) -> String {
        let tx = self.tick();
        self.h.quiet(DATE, id, 0, Some(day), &tx, &tx, OPEN);
        tx
    }

    fn date_ahead(&mut self, id: i64, day: i64) {
        let tx = self.tick();
        self.h.date_ahead(id, Some(day), &tx, AHEAD);
    }

    fn account(&mut self, id: i64, acc: i64) {
        let tx = self.tick();
        self.h.quiet(ACCOUNT, id, 0, Some(acc), &tx, &tx, OPEN);
        self.h.tell(ACCOUNT, id, 0);
    }

    fn amount(&mut self, id: i64, no: i64, v: Option<i64>) {
        let tx = self.tick();
        self.h.amount(id, no, v, &tx);
    }

    // ---- the state

    fn now(&self) -> String {
        self.h.now.clone()
    }

    fn day_of(&self, id: i64) -> Option<i64> {
        self.h.truth.at(DATE, id, 0, &self.h.now)
    }

    /// The rows with a date.
    fn live(&self) -> Vec<i64> {
        (1..=ROWS).filter(|id| self.day_of(*id).is_some()).collect()
    }

    /// The lines of a row that have an amount.
    fn lines(&self, id: i64) -> Vec<i64> {
        let t = &self.h.truth;
        t.of(AMOUNT)
            .filter(|(i, no, _)| *i == id && t.at(AMOUNT, id, *no, &self.h.now).is_some())
            .map(|x| x.1)
            .collect()
    }

    fn sum_of(&self, id: i64) -> i64 {
        self.h.truth.amounts(&[id], &self.h.now).unwrap_or(0)
    }

    /// One of the first four days, not among these.
    fn day_but(&mut self, not: &[i64]) -> i64 {
        let days: Vec<i64> = (1..DAYS).filter(|d| !not.contains(d)).collect();
        self.r.pick(&days)
    }

    /// A row that is on `day` now, not among `not`, with an account and an amount: one that is there, or one moved there.
    fn row_on(&mut self, day: i64, not: &[i64]) -> i64 {
        let there: Vec<i64> = (1..=ROWS).filter(|id| !not.contains(id) && self.day_of(*id) == Some(day)).collect();
        let id = if there.is_empty() {
            let any: Vec<i64> = (1..=ROWS).filter(|id| !not.contains(id)).collect();
            let id = self.r.pick(&any);
            self.date(id, Some(day));
            id
        } else {
            self.r.pick(&there)
        };
        if self.h.truth.at(ACCOUNT, id, 0, &self.h.now).is_none() {
            let acc = self.r.one_to(ACCS);
            self.account(id, acc);
        }
        if self.lines(id).is_empty() {
            let v = self.r.one_to(3);
            self.amount(id, 1, Some(v));
        }
        id
    }

    /// Gives an amount to every row of the day that has none: one missing amount would hide what a scene is to show.
    fn fill(&mut self, day: i64) {
        for id in self.h.truth.having(DATE, day, &self.now()) {
            if self.lines(id).is_empty() {
                self.amount(id, 1, Some(2));
            }
        }
    }

    // ---- asking

    fn say(&mut self, cell: datumesh_core::CellRef, asof: Option<&str>, want: Got, what: &str) {
        self.asks += 1;
        let mut all = vec![
            ("a fresh engine", self.h.w.engine()),
            ("the long-lived engine", self.h.long.clone()),
            ("the engine with memory 0", self.h.bare.clone()),
            ("the engines in turn", self.turn[self.asks % 2].clone()),
        ];
        let first = self.r.below(4);
        all.rotate_left(first);
        for (who, e) in all {
            let g = got(&e.get(&cell, asof));
            if g != want {
                let args: Vec<String> =
                    cell.args.iter().map(|(k, v)| format!("{k}: {}", v.scalar().unwrap().lexical())).collect();
                self.wrong.push(format!(
                    "{}, {what}: {}({}) as of {}: {who} (order {first}) says {g:?}, the recorded versions {want:?}",
                    self.at,
                    cell.fn_name,
                    args.join(", "),
                    asof.unwrap_or("now")
                ));
            }
        }
    }

    fn ask(&mut self, f: &str, day: i64, asof: Option<&str>, what: &str) {
        let a = asof.map_or_else(|| self.now(), str::to_string);
        let want = value_or_none(self.h.truth.figure(f, day, &a));
        self.say(self.h.day_ref(f, day), asof, want, what);
    }

    fn ask_acc(&mut self, day: i64, acc: i64, asof: Option<&str>, what: &str) {
        let a = asof.map_or_else(|| self.now(), str::to_string);
        let want = value_or_none(self.h.truth.moved_acc(day, acc, &a));
        let cell = self.h.w.cellref(MOVED_ACC, &[("acc", num(&acc.to_string())), ("day", num(&day.to_string()))]);
        self.say(cell, asof, want, what);
    }

    fn ask_whole(&mut self, what: &str) {
        let want = Got::Value(self.h.truth.whole(&self.h.now));
        self.say(self.h.w.cellref(WHOLE, &[("k", num("0"))]), None, want, what);
    }

    /// A question of the walk: any figure, of any day, sometimes as of the past.
    fn question(&mut self) {
        let day = self.r.one_to(DAYS);
        let asof = match self.r.below(6) {
            0 => Some(tx_of(1 + self.r.below(self.k))),
            1 if self.now() == AFTER_AHEAD => Some(self.r.pick(&[JUST_BEFORE, AHEAD]).to_string()),
            _ => None,
        };
        match self.r.below(12) {
            0 => {
                let acc = self.r.one_to(ACCS);
                self.ask_acc(day, acc, asof.as_deref(), "a question");
            }
            1 => self.ask_whole("a question"),
            _ => {
                let f = self.r.pick(&BY_DAY);
                self.ask(f, day, asof.as_deref(), "a question");
            }
        }
    }

    // ---- a step

    fn step(&mut self) {
        let live = self.live();
        let roll = self.r.below(100);
        if live.is_empty() {
            let day = self.day_but(&[]);
            self.row_on(day, &[]);
            return;
        }
        let id = self.r.pick(&live);
        let day = self.day_of(id).unwrap();
        match roll {
            0..=34 => {
                let to = self.day_but(&[day]);
                self.date(id, Some(to));
            }
            35..=38 => {
                self.date(id, Some(day));
            }
            39..=46 => {
                let (no, v) = (self.r.one_to(3), self.r.one_to(3));
                self.amount(id, no, Some(v));
            }
            47..=49 => {
                if let Some(no) = self.lines(id).first().copied() {
                    self.amount(id, no, None);
                }
            }
            50..=52 => {
                let acc = self.r.one_to(ACCS);
                self.account(id, acc);
            }
            53..=60 => {
                // A new row, or one that was withdrawn, recorded again; one in five without an amount as yet.
                let gone: Vec<i64> = (1..=ROWS).filter(|i| !live.contains(i)).collect();
                if !gone.is_empty() {
                    let id = self.r.pick(&gone);
                    let (to, acc, v) = (self.day_but(&[]), self.r.one_to(ACCS), self.r.one_to(3));
                    self.date(id, Some(to));
                    self.account(id, acc);
                    if self.r.below(5) > 0 {
                        self.amount(id, 1, Some(v));
                    }
                }
            }
            61..=64 => {
                self.date(id, None);
            }
            65..=68 => {
                // Recorded LATE: a tx after the row's own last and before that of other cells.
                let late = tx_of(self.k.saturating_sub(6).max(1));
                let last = self.h.truth.0[&(DATE, id, 0)].iter().map(|v| v.tx.clone()).max().unwrap();
                if late > last {
                    let to = self.day_but(&[day]);
                    self.h.date(id, Some(to), &late);
                }
            }
            69..=71 => {
                let to = self.day_but(&[day]);
                self.date_ahead(id, to);
            }
            _ => self.question(),
        }
    }

    // ---- the scenes

    /// Plays scene `n`; whether it is what its name says (the counts of [`SCENES`]).
    fn scene(&mut self, n: usize) -> bool {
        let what = SCENES[n].0;
        let d1 = self.day_but(&[]);
        let d2 = self.day_but(&[d1]);
        let d3 = self.day_but(&[d1, d2]);
        let f = self.r.pick(&BY_DAY);
        for d in [d1, d2, d3] {
            self.fill(d);
        }
        match n {
            0 => {
                let id = self.row_on(d1, &[]);
                self.ask(f, d1, None, "held");
                self.date(id, Some(d2));
                self.ask(f, d1, None, what);
                self.ask(f, d2, None, "the day it went to");
            }
            1 => {
                // The fifth day: nobody is there but in this scene.
                self.ask(f, DAYS, None, "held empty");
                let empty = self.h.truth.having(DATE, DAYS, &self.now()).is_empty();
                let id = self.row_on(d1, &[]);
                self.date(id, Some(DAYS));
                self.ask(f, DAYS, None, what);
                self.date(id, Some(d2));
                self.ask(f, DAYS, None, "left empty again");
                return empty;
            }
            2 => {
                let x = self.row_on(d1, &[]);
                let y = self.row_on(d2, &[x]);
                let more = self.sum_of(x) - self.sum_of(y);
                if more != 0 {
                    let no = self.lines(y)[0];
                    let v = self.h.truth.at(AMOUNT, y, no, &self.now()).unwrap() + more;
                    self.amount(y, no, Some(v));
                }
                self.ask(f, d1, None, "held");
                self.ask(f, d2, None, "held");
                let equal = self.sum_of(x) == self.sum_of(y);
                self.date(x, Some(d2));
                self.date(y, Some(d1));
                self.ask(f, d1, None, "changed places");
                self.ask(f, d2, None, "changed places");
                // The next change of a figure that may have been kept: of the row that came.
                let no = self.lines(y)[0];
                self.amount(y, no, Some(7));
                self.ask(f, d1, None, what);
                return equal;
            }
            3 => {
                let id = self.row_on(d1, &[]);
                self.ask(UP2, d1, None, "held");
                self.ask(UP2, d2, None, "held");
                self.date(id, Some(d2));
                let day = self.r.pick(&[d1, d2]);
                self.ask(UP2, day, None, what);
            }
            4 => {
                let id = self.row_on(d1, &[]);
                self.ask(f, d1, None, "held");
                self.ask(f, d2, None, "held");
                let away = self.date(id, Some(d2));
                self.date(id, Some(d1));
                self.ask(f, d1, None, what);
                self.ask(f, d1, Some(&away), what);
                self.ask(f, d2, Some(&away), what);
            }
            5 => {
                let id = self.row_on(d1, &[]);
                self.date_ahead(id, d2);
                self.ask(f, d1, None, "signed ahead");
                self.ask(f, d2, None, "signed ahead");
                self.ask(f, d3, None, "signed ahead");
                self.date_ahead(id, d3);
                self.ask(f, d3, None, what);
                self.ask(f, d2, None, what);
                self.ask(f, d1, None, what);
                let passed = self.now() == AFTER_AHEAD;
                if passed {
                    self.ask(f, d1, Some(JUST_BEFORE), "before both");
                }
                return passed;
            }
            6 => {
                let id = self.row_on(d1, &[]);
                for d in [d1, d2, d3] {
                    self.ask(f, d, None, "held");
                }
                let between = self.quiet_date(id, d2);
                self.quiet_date(id, d3);
                self.h.tell(DATE, id, 0);
                self.ask(f, d2, Some(&between), what);
                for d in [d2, d3, d1] {
                    self.ask(f, d, None, "told once");
                }
            }
            7 => return self.all_on_one_day(d1, what),
            8 => {
                let id = self.row_on(d1, &[]);
                self.ask(f, d1, None, "held");
                self.line += 1;
                let (no, v) = (self.line, self.r.one_to(3));
                self.amount(id, no, Some(v));
                self.ask(f, d1, None, what);
            }
            9 => {
                let id = self.row_on(d1, &[]);
                for no in self.lines(id) {
                    self.amount(id, no, None);
                }
                let caught = self.r.pick(&[SAFE, SAFE_UP]);
                self.ask(caught, d1, None, "a row without an amount");
                self.ask(MOVED, d1, None, "a row without an amount");
                let was = self.h.truth.figure(SAFE, d1, &self.now());
                let v = self.r.one_to(3);
                self.amount(id, 2, Some(v));
                self.ask(caught, d1, None, what);
                self.ask(UP2, d1, None, what);
                return was == Some(-1);
            }
            _ => {
                let id = self.row_on(d1, &[]);
                let acc = self.h.truth.at(ACCOUNT, id, 0, &self.now()).unwrap();
                let to = acc % ACCS + 1;
                self.ask_acc(d1, acc, None, "held");
                self.ask_acc(d1, to, None, "held");
                self.account(id, to);
                self.ask_acc(d1, to, None, what);
                self.ask_acc(d1, acc, None, what);
            }
        }
        true
    }

    /// Every amount there is belongs to a row of `day`: the read at the keys and the read of the whole list have one entry.
    /// Then an amount of no row: the whole list has it, the day has not.
    fn all_on_one_day(&mut self, day: i64, what: &str) -> bool {
        let now = self.now();
        let with: std::collections::BTreeSet<i64> = self
            .h
            .truth
            .of(AMOUNT)
            .filter(|(_, _, vs)| answering(vs, &now).is_some_and(|v| v.v.is_some()))
            .map(|x| x.0)
            .collect();
        for id in with {
            if id > ROWS {
                for no in self.lines(id) {
                    self.amount(id, no, None);
                }
            } else if self.day_of(id) != Some(day) {
                self.date(id, Some(day));
            }
        }
        self.fill(day);
        self.row_on(day, &[]);
        let one_entry = self.h.truth.moved(day, &now) == Some(self.h.truth.whole(&now));
        let (both, keyed_first) = (self.r.pick(&[BOTH, BOTH2]), self.r.below(2) == 0);
        if keyed_first {
            self.ask(MOVED, day, None, "all rows on one day");
            self.ask_whole("all rows on one day");
        } else {
            self.ask_whole("all rows on one day");
            self.ask(MOVED, day, None, "all rows on one day");
        }
        self.ask(both, day, None, "all rows on one day");
        self.orphan += 1;
        let (id, v) = (self.orphan, 10 * self.r.one_to(9));
        self.amount(id, 1, Some(v));
        if self.r.below(2) == 0 {
            self.ask_whole(what);
            self.ask(both, day, None, what);
        } else {
            self.ask(both, day, None, what);
            self.ask_whole(what);
        }
        self.ask(MOVED, day, None, what);
        // Apart again, so that the walk goes on with rows on every day.
        for id in self.h.truth.having(DATE, day, &now) {
            if self.r.below(4) > 0 {
                let to = self.day_but(&[day]);
                self.date(id, Some(to));
            }
        }
        one_entry
    }
}

fn walk(seed: u64, worlds: usize, steps: usize) -> (Vec<String>, [usize; SCENES.len()], usize) {
    let (mut wrong, mut counts, mut asks) = (Vec::new(), [0usize; SCENES.len()], 0);
    for world_no in 0..worlds {
        let mut w = Walk::new(seed, world_no);
        for _ in 0..9 {
            let id = w.live().len() as i64 + 1;
            let (day, acc, v) = (w.day_but(&[]), w.r.one_to(ACCS), w.r.one_to(3));
            w.date(id, Some(day));
            w.account(id, acc);
            w.amount(id, 1, Some(v));
        }
        for step in 1..=steps {
            w.at = format!("seed {seed}, world {world_no}, step {step}");
            if step == steps / 2 {
                w.h.clock(AFTER_AHEAD);
            }
            if step % 5 == 0 {
                let n = (step / 5 - 1) % SCENES.len();
                counts[n] += usize::from(w.scene(n));
            } else {
                w.step();
            }
        }
        let days: Vec<i64> = (1..=DAYS).collect();
        if w.wrong.is_empty() {
            w.h.receipts(&days, None, &format!("seed {seed}, world {world_no}, at the end"));
        }
        asks += w.asks;
        wrong.extend(w.wrong);
    }
    (wrong, counts, asks)
}

fn run_seed(default: u64) {
    let set = |k: &str| std::env::var(k).ok().and_then(|x| x.parse::<u64>().ok());
    let seed = set("RV_SEED").unwrap_or(default);
    let (worlds, steps) = (set("RV_WORLDS").unwrap_or(6) as usize, set("RV_STEPS").unwrap_or(110) as usize);
    let (wrong, counts, asks) = walk(seed, worlds, steps);
    eprintln!("rows_by_value_walk: seed {seed}: {worlds} worlds of {steps} steps, {asks} questions");
    for ((what, floor), n) in SCENES.iter().zip(counts) {
        eprintln!("rows_by_value_walk:   {n} (floor {floor}): {what}");
    }
    for w in wrong.iter().take(40) {
        eprintln!("rows_by_value_walk: WRONG: {w}");
    }
    assert!(wrong.is_empty(), "{} wrong, the first: {}", wrong.len(), wrong[0]);
    // The floors are those of the run as it stands; a shorter one of one's own has none.
    if worlds >= 6 && steps >= 110 {
        for ((what, floor), n) in SCENES.iter().zip(counts) {
            assert!(n >= *floor, "the walk has gone blunt: {n} of {floor}: {what}");
        }
    }
}

#[test]
fn rv1_seed_11() {
    run_seed(11);
}

#[test]
fn rv2_seed_22() {
    run_seed(22);
}

#[test]
fn rv3_seed_33() {
    run_seed(33);
}
