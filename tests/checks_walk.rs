//! The random walk for the checks beside a figure (provisional; SPEC 16.10, BRIEF-checks.md "The one idea to keep to"). The world,
//! the bodies and the oracle are `common/checks_support.rs`; the single cases are `checks_beside.rs`.
//!
//! The world: two accounts of four days in the class `ledger`, whose `movement` is checked by `bank_agrees`; `tax_ledger`, built on it,
//! which overrides `movement` through `super`, adds a recorded check and has a balance of its own; `page`, recorded figures with
//! recorded words. Above them eight figures, each asked mostly from two above: a side chosen by `if`, a list found by a value, a fault
//! caught by `otherwise`, a balance, one that reads the parent's cell and the override's, the subclass's balance, a list of recorded
//! figures, and one that takes one way or another through these.
//!
//! The steps: corrections, mostly of amounts from a small set, so that sums and quotients often come out equal; statements,
//! mended or not; notes that explain and notes that do not; the side, the group, the tax, the words; the same value again; a
//! row recorded LATE, with a time before other rows'; the ledger bound again with one check more, with fewer, or with another
//! function for `movement`; the subclass bound again. After EVERY step a figure or two, now or as of the past, is asked of a fresh
//! engine, a long-lived one, one with memory 0 and two in turn, another one first each time: its checks, and the figure, must be
//! what the oracle says, which runs every body on the way again from the recorded versions. Every tenth step all are asked.
//!
//! Every fifth step is a scene, one of the six of [`SCENES`] in turn: the thing a careless walk gets wrong, set up, held, changed and
//! asked again. In each the figure keeps its value and what its checks say changes; that is counted, and a scene that does not do
//! it fails the test: the walk would have gone blunt.
//!
//! Seeds printed and settable: CB_SEED, CB_STEPS.

#[path = "common/checks_support.rs"]
mod checks_support;
mod common;

use std::sync::Arc;

use checks_support::*;
use common::*;
use datumesh_core::Fault;
use datumesh_engine::{Engine, EvalError};

const STEPS: usize = 150;

const SCENES: [&str; 6] = [
    "another side with the same amount",
    "a day took the place of another in the group",
    "a fault that is caught, in the place of a value",
    "the class has one check more",
    "another difference than the one explained",
    "a statement recorded late",
];

const S: &str = "rates.example.org/tax_ledger";
const S_MOVEMENT: &str = "rates.example.org/tax_ledger/movement";
const S_AGREES: &str = "rates.example.org/tax_ledger/bank_agrees";
const S_BALANCE: &str = "rates.example.org/tax_ledger/balance";
const S_TAX: &str = "rates.example.org/tax_ledger/tax";
const S_FILED: &str = "rates.example.org/tax_ledger/filed";
const SIGNED: &str = "rates.example.org/ledger/signed";

const CHOSEN: &str = "calc.example.net/chosen";
const GROUP: &str = "calc.example.net/group";
const TENTH: &str = "calc.example.net/tenth";
const CAUGHT: &str = "calc.example.net/caught";
const SUMS: &str = "calc.example.net/sums";
const BOTH: &str = "calc.example.net/both";
const TAXED: &str = "calc.example.net/taxed";
const PAGES: &str = "calc.example.net/pages";
const MIXED: &str = "calc.example.net/mixed";
const FIGURES: [&str; 8] = [CHOSEN, GROUP, CAUGHT, SUMS, BOTH, TAXED, PAGES, MIXED];

const DAYS: i64 = 4;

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

fn of_account(i: &mut dyn Src, f: &str, account: i64) -> Result<i64, EvalError> {
    read(i, f, &[("account", account)])
}

fn of_day(i: &mut dyn Src, f: &str, account: i64, day: i64) -> Result<i64, EvalError> {
    read(i, f, &[("account", account), ("day", day)])
}

/// A figure of an account, with one above it and one above that.
fn figure(
    h: &mut Home,
    name: &'static str,
    marks: &str,
    inputs: &[&str],
    body: impl Fn(i64, &mut dyn Src) -> Result<i64, EvalError> + Send + Sync + 'static,
) {
    h.figure(name, &["account"], marks, inputs, move |a, i| Ok(V::N(body(a["account"], i)?)));
    let (up, up2) = (format!("{name}_up"), format!("{name}_up2"));
    h.figure(&up, &["account"], "", &[name], move |a, i| Ok(V::N(of_account(i, name, a["account"])?)));
    let below = up.clone();
    h.figure(&up2, &["account"], "", &[&up], move |a, i| Ok(V::N(of_account(i, &below, a["account"])?)));
}

fn figures(h: &mut Home) {
    figure(h, CHOSEN, "", &[SIDE, MOVEMENT], |account, i| {
        let side = of_account(i, SIDE, account)?;
        of_day(i, MOVEMENT, account, side)
    });
    figure(h, GROUP, "", &[PICKED, MOVEMENT], |account, i| {
        let a = [("account", account)];
        let days = i.found(PICKED, &a, "day", &V::N(7))?;
        Ok(total(&i.at_keys(MOVEMENT, &a, "day", &days)?))
    });
    h.figure(TENTH, &["account", "day"], "", &[MOVEMENT], |a, i| match of_day(i, MOVEMENT, a["account"], a["day"])? {
        0 => Err(EvalError::Fault(Fault::DivZero)),
        m => Ok(V::N(10 / m)),
    });
    figure(h, CAUGHT, "#catch", &[TENTH], |account, i| {
        otherwise(i.list(TENTH, &[("account", account)], "day", (1, 3)).map(|ms| total(&ms)), 7)
    });
    figure(h, SUMS, "", &[BALANCE], |account, i| read(i, BALANCE, &[("account", account), ("to", DAYS)]));
    figure(h, BOTH, "", &[MOVEMENT, S_MOVEMENT], |account, i| {
        Ok(of_day(i, S_MOVEMENT, account, 1)? + of_day(i, S_MOVEMENT, account, 2)? + of_day(i, MOVEMENT, account, 2)?)
    });
    figure(h, TAXED, "", &[S_BALANCE], |account, i| read(i, S_BALANCE, &[("account", account), ("to", 3)]));
    figure(h, PAGES, "", &[FIGURE], |account, i| Ok(total(&i.list(FIGURE, &[], "n", (account, 4))?)));
    figure(h, MIXED, "", &[MOVEMENT, CHOSEN, CAUGHT, GROUP], |account, i| {
        if of_day(i, MOVEMENT, account, 1)? > of_day(i, MOVEMENT, account, 2)? {
            Ok(of_account(i, CHOSEN, account)? + of_account(i, CAUGHT, account)?)
        } else {
            of_account(i, GROUP, account)
        }
    });
}

struct Walk {
    h: Home,
    r: Rng,
    turn: Vec<Arc<Engine>>,
    asks: usize,
    past: usize,
    /// The hashes of the ledger's methods: `movement` twice, two functions of one value.
    ledger: Vec<(&'static str, String)>,
    again: String,
    signed: String,
    at: String,
    wrong: Vec<String>,
}

impl Walk {
    fn new(seed: u64) -> Walk {
        let mut h = Home::new(0, false);
        let ledger = ["moved", "bank", "noted", "movement", "bank_agrees", "balance"]
            .map(|m| (m, h.m.class_at(L, BIND_TX).unwrap().methods[m].0.clone()));
        let signed = h.stored(SIGNED, &["account"], true);
        let again = h.formula(MOVEMENT, &["account", "day"], "again", &[MOVED], |a, i| {
            Ok(V::N(of_day(i, MOVED, a["account"], a["day"])?))
        });
        subclass(&mut h, "", BIND_TX);
        figures(&mut h);
        let turn = (0..2).map(|_| h.engine_with(|b| b)).collect();
        let r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (asks, past, at, wrong) = (0, 0, String::new(), Vec::new());
        let mut walk = Walk { h, r, turn, asks, past, ledger: ledger.to_vec(), again, signed, at, wrong };
        // From here on `signed` is a method, whichever checks the class has.
        walk.bind_ledger(0);
        walk
    }

    // ---- the classes

    /// Binds the ledger again: 0 as at the start; 1 with the recorded check `signed` more, of the movement and the balance; 2 with
    /// another function for `movement`, and `signed` for the recorded `moved`.
    fn bind_ledger(&mut self, which: usize) {
        let mut own: Vec<(&str, &String)> = self.ledger.iter().map(|(m, x)| (*m, x)).collect();
        own.push(("signed", &self.signed));
        if which == 2 {
            own.retain(|(m, _)| *m != "movement");
            own.push(("movement", &self.again));
        }
        let by: &[(&str, &[&str])] = match which {
            0 => &[("movement", &["bank_agrees"])],
            1 => &[("movement", &["bank_agrees", "signed"]), ("balance", &["signed"])],
            _ => &[("movement", &["bank_agrees"]), ("moved", &["signed"])],
        };
        let tx = self.h.tick();
        self.h.class(L, None, &["account"], &own, by, &tx);
    }

    // ---- asking

    /// Asks every engine, and gives what the oracle says: the figure, when it has a value, and its checks.
    fn ask(&mut self, f: &str, account: i64, asof: Option<&str>, what: &str) -> Option<(V, Said)> {
        self.asks += 1;
        let a = [("account", account)];
        let mut all = vec![
            ("a fresh engine", self.h.engine_with(|b| b)),
            ("the long-lived engine", self.h.long.clone()),
            ("the engine with memory 0", self.h.bare.clone()),
            ("the engines in turn", self.turn[self.asks % 2].clone()),
        ];
        let first = self.r.below(4);
        all.rotate_left(first);
        for (who, e) in all {
            let checks_first = self.r.below(2) == 0;
            if let Some(x) = self.h.wrong(&e, f, &a, asof, checks_first) {
                let at = asof.unwrap_or("now");
                self.wrong.push(format!("{}, {what}: {} as of {at}: {who} (order {first}) {x}", self.at, call(f, &a)));
            }
        }
        let (figure, said) = oracle(&self.h.m, &Scenario::new(), f, &a, asof.unwrap_or(&self.h.now), &|_| true);
        Some((figure.ok()?, said?))
    }

    /// Any figure of any account, mostly from two above, sometimes as of the past.
    fn question(&mut self) {
        let (f, account) = (self.r.pick(&FIGURES), self.r.one_to(2));
        let name = format!("{f}{}", self.r.pick(&["_up2", "_up2", "_up", ""]));
        let asof = (self.r.below(4) == 0).then(|| tx_of(1 + self.r.below(self.h.k)));
        self.past += usize::from(asof.is_some());
        self.ask(&name, account, asof.as_deref(), "a question");
    }

    // ---- a step

    fn step(&mut self) {
        let (account, day) = (self.r.one_to(2), self.r.one_to(DAYS));
        let moved = self.latest(MOVED, account, day).unwrap_or(0);
        let bank = self.latest(BANK, account, day).unwrap_or(0);
        match self.r.below(100) {
            0..=19 => {
                let v = self.r.pick(&[0, 2, 5, 10, 10, 20]);
                self.h.row(MOVED, account, day, v);
            }
            20..=34 => {
                let off = self.r.pick(&[0, 0, 1, 5]);
                self.h.row(BANK, account, day, moved + off);
            }
            35..=44 => {
                let off = self.r.pick(&[0, 0, 0, 1]);
                self.h.row(NOTED, account, day, moved - bank + off);
            }
            45..=54 => {
                let side = self.r.one_to(DAYS);
                self.h.put(SIDE, &[("account", account)], V::N(side));
            }
            55..=64 => {
                let group = self.r.pick(&[0, 7]);
                self.h.row(PICKED, account, day, group);
            }
            65..=69 => {
                let tax = self.r.pick(&[0, 1, 5]);
                self.h.row(S_TAX, account, day, tax);
            }
            70..=77 => {
                let word = w(self.r.pick(&["agreed", "explained", "not_agreed", "signed"]));
                match self.r.below(3) {
                    0 => self.h.put(S_FILED, &[("account", account), ("day", day)], word),
                    1 => self.h.put(SAID, &[("n", day)], word),
                    _ => self.h.put(SIGNED, &[("account", account)], word),
                };
            }
            78..=81 => {
                let v = self.r.pick(&[0, 10, 20]);
                self.h.put(FIGURE, &[("n", day)], V::N(v));
            }
            82..=85 => {
                // The same value again.
                self.h.row(MOVED, account, day, moved);
            }
            86..=91 => {
                let (f, v) = self.r.pick(&[(MOVED, 10), (BANK, 10), (NOTED, 0), (PICKED, 7)]);
                self.late(f, account, day, v);
            }
            92..=96 => {
                let which = self.r.below(3);
                self.bind_ledger(which);
            }
            _ => {
                let tx = self.h.tick();
                let marks = self.r.pick(&["", "again"]);
                subclass(&mut self.h, marks, &tx);
            }
        }
    }

    /// The number of the last version of a row, by its time.
    fn latest(&self, f: &str, account: i64, day: i64) -> Option<i64> {
        self.last(f, account, day).and_then(|v| v.v.as_ref()).map(V::n)
    }

    fn last(&self, f: &str, account: i64, day: i64) -> Option<&Ver> {
        let hash = self.h.m.hash_of(f, &self.h.now)?.clone();
        let args = vec![("account".to_string(), account), ("day".to_string(), day)];
        self.h.m.rows.get(&(hash, args))?.iter().max_by(|x, y| x.tx.cmp(&y.tx))
    }

    /// Recorded LATE: at a time after the row's own last and before that of other rows; nothing when there is no such time.
    fn late(&mut self, f: &str, account: i64, day: i64, v: i64) -> bool {
        let tx = tx_of(self.h.k.saturating_sub(4).max(1));
        if self.last(f, account, day).is_some_and(|last| last.tx >= tx) {
            return false;
        }
        self.h.put_at(f, &[("account", account), ("day", day)], V::N(v), &tx);
        true
    }

    // ---- the scenes

    /// Plays scene `n`; whether the figure kept its value while what its checks say changed.
    fn scene(&mut self, n: usize) -> bool {
        let what = SCENES[n];
        let account = self.r.one_to(2);
        let one: Given = &[("account", account)];
        let day2 = 2;
        // The four days: 10 each, as the bank has them, and nothing noted.
        for d in 1..=DAYS {
            self.h.row(MOVED, account, d, 10);
            self.h.row(BANK, account, d, 10);
            self.h.row(NOTED, account, d, 0);
            self.h.row(PICKED, account, d, if d == 1 { 7 } else { 0 });
        }
        let up = self.r.pick(&["_up", "_up2"]);
        let (f, before) = match n {
            0 | 1 => {
                self.h.row(BANK, account, day2, 11);
                self.h.put(SIDE, one, V::N(1));
                let f = format!("{}{up}", if n == 0 { CHOSEN } else { GROUP });
                let before = self.ask(&f, account, None, "held");
                if n == 0 {
                    self.h.put(SIDE, one, V::N(day2));
                } else {
                    self.h.row(PICKED, account, 1, 0);
                    self.h.row(PICKED, account, day2, 7);
                }
                (f, before)
            }
            2 => {
                // 1 + 5 + 1 = 7, which is the fallback too.
                self.h.row(MOVED, account, day2, 2);
                self.h.row(BANK, account, day2, 2);
                let f = format!("{CAUGHT}{up}");
                let before = self.ask(&f, account, None, "held");
                self.h.row(MOVED, account, day2, 0);
                (f, before)
            }
            3 => {
                self.bind_ledger(0);
                let f = format!("{SUMS}{up}");
                let before = self.ask(&f, account, None, "held");
                self.bind_ledger(1);
                (f, before)
            }
            4 => {
                self.h.row(BANK, account, day2, 5);
                self.h.row(NOTED, account, day2, 5);
                let f = format!("{SUMS}{up}");
                let before = self.ask(&f, account, None, "held");
                self.h.row(BANK, account, day2, 4);
                (f, before)
            }
            _ => {
                let f = format!("{SUMS}{up}");
                let before = self.ask(&f, account, None, "held");
                // Other rows, of the other account, and then one of a time before them.
                let then = tx_of(self.h.k);
                for d in 1..=DAYS {
                    self.h.row(S_TAX, 3 - account, d, 1);
                }
                self.h.row(S_TAX, 3 - account, 1, 0);
                assert!(self.late(BANK, account, DAYS, 13), "there is a time between");
                self.ask(&f, account, Some(&then), "as of before the late row");
                (f, before)
            }
        };
        let after = self.ask(&f, account, None, what);
        // Lower down, and beside it: nothing asked before may have been left behind by the scene.
        self.ask(&format!("{MIXED}_up2"), account, None, what);
        let (Some((v, said)), Some((v2, said2))) = (before, after) else { return false };
        v == v2 && said != said2
    }
}

/// `tax_ledger` from `tx` on: its movement is that of the ledger as bound then, by `super`, and the tax recorded for the day.
fn subclass(h: &mut Home, marks: &str, tx: &str) {
    let both = ["account", "day"];
    let parent = h.m.hash_of(MOVEMENT, tx).unwrap().clone();
    let (tax, filed) = (h.stored(S_TAX, &both, false), h.stored(S_FILED, &both, true));
    // The pin is part of the body: another parent's function is another function here.
    let pinned = format!("{marks} pin={parent}");
    let moved = h.formula(S_MOVEMENT, &both, &pinned, &[MOVEMENT, S_TAX], move |a, i| {
        let (account, day) = (a["account"], a["day"]);
        let of = i.one(MOVEMENT, &[("account", account), ("day", day)], How::Pin(&parent))?.n();
        Ok(V::N(of + total(&i.list(S_TAX, &[("account", account)], "day", (day, day))?)))
    });
    let agree =
        h.check(S_AGREES, &both, "", &[S_MOVEMENT, BANK, NOTED], |a, i| agrees(i, S_MOVEMENT, a["account"], a["day"]));
    let balance = h.formula(S_BALANCE, &["account", "to"], "", &[S_MOVEMENT], |a, i| {
        Ok(V::N(total(&i.list(S_MOVEMENT, &[("account", a["account"])], "day", (1, a["to"]))?)))
    });
    let own = [("movement", &moved), ("bank_agrees", &agree), ("balance", &balance), ("tax", &tax), ("filed", &filed)];
    h.class(S, Some(L), &["account"], &own, &[("movement", &["filed"])], tx);
}

fn run_seed(default: u64) {
    let set = |k: &str| std::env::var(k).ok().and_then(|x| x.parse::<u64>().ok());
    let seed = set("CB_SEED").unwrap_or(default);
    let steps = set("CB_STEPS").map_or(STEPS, |n| n as usize);
    let mut walk = Walk::new(seed);
    for account in 1..=2 {
        walk.h.put(SIDE, &[("account", account)], V::N(account));
        for d in 1..=DAYS {
            walk.h.row(MOVED, account, d, 10 * account);
            walk.h.row(BANK, account, d, 10 * account);
        }
    }
    for n in 1..=DAYS {
        walk.h.put(FIGURE, &[("n", n)], V::N(10));
    }
    let mut counts = [0usize; SCENES.len()];
    for step in 1..=steps {
        walk.at = format!("seed {seed}, step {step}");
        if step.is_multiple_of(5) {
            let n = (step / 5 - 1) % SCENES.len();
            counts[n] += usize::from(walk.scene(n));
        } else {
            walk.step();
            walk.question();
            if walk.r.below(2) == 0 {
                walk.question();
            }
        }
        if step % 10 == 9 {
            for f in FIGURES {
                for account in 1..=2 {
                    walk.ask(&format!("{f}_up2"), account, None, "all of them");
                }
            }
        }
        if walk.wrong.len() > 40 {
            break;
        }
    }
    let (asks, past) = (walk.asks, walk.past);
    eprintln!("checks_walk: seed {seed}: {steps} steps, {asks} questions of four engines each, {past} as of the past");
    for (what, n) in SCENES.iter().zip(counts) {
        eprintln!("checks_walk:   {n}: {what}");
    }
    for x in walk.wrong.iter().take(40) {
        eprintln!("checks_walk: WRONG: {x}");
    }
    assert!(walk.wrong.is_empty(), "{} wrong, the first: {}", walk.wrong.len(), walk.wrong[0]);
    let each = steps / 5 / SCENES.len();
    for (what, n) in SCENES.iter().zip(counts) {
        assert!(n >= each, "the walk has gone blunt: {n} of {each}: {what}");
    }
}

#[test]
fn cb1_seed_11() {
    run_seed(11);
}

#[test]
fn cb2_seed_22() {
    run_seed(22);
}

#[test]
fn cb3_seed_33() {
    run_seed(33);
}
