//! `kept_at_limit` counts the HELD figures that were evaluated again (tests first; track 1, 25 Dec; test writer's; not compiled or run).
//! SEEN on a real home: 365 balances were held; ONE recorded cell was corrected and none of the balances changed value. Their receipts still cite
//! the list before the correction, so nothing but running the formula again can prove them (about 100,000 steps each). With checks whose mark the
//! store does not trust, `lowest` over the year stops at the limit after about 105 balances; those get a trusted check, so the question asked
//! again goes on. But `kept_at_limit` said `Some(0)`, and the user read "It had finished no figure on the way, so asking the same again stops at the
//! same place": false.
//!
//! THE RULE: `Some(n)` counts the new figures stored PLUS the held ones that were evaluated again, gave the same value and have their check written.
//! A held figure that was only PROVED (no run) is NOT counted: it costs no fuel, so a question that stops although it only proved still says `Some(0)`.
//!
//! World: recorded `row(id)`, 20 of them; `bal(d)` (d = 1 to 40) = the sum of rows 1 to 10 read from the WHOLE list, plus d (so that a correction of a
//! row from 11 on changes the list and not the value), charging 800 steps; `lowest` = the min over the 40 balances; the fuel of a question 10,000, so
//! that about 12 balances fit; an engine with `keep_at_limit(true)`, a fresh one for each question. Each run of a balance is logged.
//!
//! a. held, one row corrected without a change of any balance, old marks (spoiled as checks_moved_together.rs p1c does: `mark = ''`): `lowest` asked
//!    again and again: every stopped try says `Some(n)`, n > 0; each balance runs about once in all (not tries x 40); it answers within 5 tries, by the
//!    oracle, with the held receipts of the balances unchanged; b. the same with good marks (the checks are moved, not written anew); c. marks spoiled
//!    and NO correction: proved without a run, answered at the first try, 0 runs; d. a question that only proves held figures and stops at ONE heavy new
//!    figure: `Some(0)`, also the second try; e. a pinned past asof keeps nothing (None or `Some(0)`), a what-if None; f. `check_figures` over every
//!    balance and `lowest` after a and b: no difference; g. random rounds.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use datumesh_engine::{kept_at_limit, Engine, EngineError};

const ROW: &str = "rates.example.org/row";
const BAL: &str = "calc.example.net/bal";
const LOWEST: &str = "calc.example.net/lowest";
const HEAVY: &str = "calc.example.net/heavy";
const LOWEST_H: &str = "calc.example.net/lowest_h";
const ROWS: i64 = 20;
const DAYS: i64 = 40;
const FUEL: u64 = 10_000;
const COST: u64 = 800;

type Log = Arc<Mutex<Vec<i64>>>;

fn ext(rows: i64) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn n(v: i64) -> datumesh_core::Scalar {
    num(&v.to_string())
}

fn world(log: &Log) -> World {
    let mut w = World::new();
    w.stored_fn(ROW, &[("id", &ext(ROWS))]);
    let l = log.clone();
    w.native_fn(BAL, &[ROW], &[("d", &ext(DAYS))], move |c, i, b| {
        let d = int(c.args["d"].scalar().unwrap()) as i64;
        l.lock().unwrap().push(d);
        // The whole list is read; only rows 1 to 10 count.
        let ms = i.read_slice(ROW, &pattern(&[("id", open())]))?;
        let total: i128 =
            ms.iter().filter(|m| int(m.args["id"].scalar().unwrap()) <= 10).map(|m| int(&m.input.value)).sum();
        b.charge(COST)?;
        Ok(num(&(total + d as i128).to_string()))
    });
    w.native_fn(LOWEST, &[BAL], &[], |_, i, _| {
        let mut lowest: Option<i128> = None;
        for d in 1..=DAYS {
            let v = int(&i.read(BAL, &args(&[("d", n(d))]))?);
            lowest = Some(lowest.map_or(v, |l| l.min(v)));
        }
        Ok(num(&lowest.unwrap().to_string()))
    });
    w.native_fn(HEAVY, &[ROW], &[], |_, i, b| {
        let v = i.read_slice(ROW, &pattern(&[("id", open())]))?.len();
        b.charge(3 * FUEL)?;
        Ok(num(&v.to_string()))
    });
    w.native_fn(LOWEST_H, &[BAL, HEAVY], &[], |_, i, _| {
        let mut lowest = i128::MAX;
        for d in 1..=DAYS {
            lowest = lowest.min(int(&i.read(BAL, &args(&[("d", n(d))]))?));
        }
        let _ = i.read(HEAVY, &args(&[]))?;
        Ok(num(&lowest.to_string()))
    });
    for id in 1..=ROWS {
        w.publish(&w.cell(ROW, &[("id", n(id))]), &id.to_string(), &t(10, 0));
    }
    w
}

/// The oracle: the min over the balances.
fn oracle(rows: &[i64]) -> i64 {
    rows.iter().take(10).sum::<i64>() + 1
}

fn truth() -> Vec<i64> {
    (1..=ROWS).collect()
}

fn runs(log: &Log) -> usize {
    log.lock().unwrap().len()
}

fn limited(w: &World) -> Arc<Engine> {
    w.engine_with(|b| b.fuel(FUEL).keep_at_limit(true))
}

fn stopped<T>(r: &Result<T, EngineError>) -> bool {
    matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. }))
}

/// The balances' receipts, as bytes, from an engine with plenty of fuel.
fn receipts(w: &World) -> Vec<Vec<u8>> {
    let e = w.engine();
    (1..=DAYS).map(|d| bytes_of(&e.get(&w.cellref(BAL, &[("d", n(d))]), None).unwrap())).collect()
}

fn held() -> (World, Log) {
    let log: Log = Arc::default();
    let w = world(&log);
    w.engine().get(&w.cellref(LOWEST, &[]), None).unwrap();
    log.lock().unwrap().clear();
    (w, log)
}

/// Asks `lowest` again and again (a fresh engine each time) until it answers or `most` tries; the tries: (answered, kept, the runs so far).
fn ask_on(w: &World, log: &Log, most: usize) -> Vec<(Option<i64>, Option<u64>, usize)> {
    let mut out = Vec::new();
    for _ in 0..most {
        let e = limited(w);
        let (r, kept) = kept_at_limit(|| e.get(&w.cellref(LOWEST, &[]), None));
        let value = r.as_ref().ok().map(|a| int(receipt_of(a).value()) as i64);
        assert!(value.is_some() || stopped(&r), "{r:?}");
        out.push((value, kept, runs(log)));
        if value.is_some() {
            break;
        }
    }
    out
}

fn spoil_marks(w: &World) {
    w.db().client().batch_execute("UPDATE computed_checks SET mark = ''").unwrap();
}

fn no_difference(w: &World, what: &str) {
    let mut cells = vec![w.cell(LOWEST, &[])];
    cells.extend((1..=DAYS).map(|d| w.cell(BAL, &[("d", n(d))])));
    for f in w.engine().check_figures(&cells, None).unwrap() {
        assert!(!f.differs(), "{what}: check_figures finds a difference: {f:?}");
    }
}

fn goes_on(label: &str, tries: &[(Option<i64>, Option<u64>, usize)], want: i64) {
    eprintln!("keep_at_limit_held: {label}: {tries:?}");
    assert!(tries.len() <= 5, "{label}: it answers within 5 tries: {tries:?}");
    let last = tries.last().unwrap();
    assert_eq!(last.0, Some(want), "{label}: the oracle's value: {tries:?}");
    let mut before = 0;
    for t in &tries[..tries.len() - 1] {
        assert!(t.1.is_some_and(|k| k > 0), "{label}: a stopped try says Some(n), n > 0: {tries:?}");
        assert!(t.2 > before, "{label}: each stopped try gets further than the one before: {tries:?}");
        before = t.2;
    }
    assert!(
        last.2 <= DAYS as usize + tries.len(),
        "{label}: each balance runs about once in all, not tries x {DAYS}: {tries:?}"
    );
}

// ------------------------------------------------------------------------------------------------------------------------ a, b, c, f

/// a. A correction that changes no balance, old marks.
#[test]
fn a_a_correction_with_old_marks_goes_on_and_runs_each_balance_once() {
    let (w, log) = held();
    let before = receipts(&w);
    log.lock().unwrap().clear();
    w.publish(&w.cell(ROW, &[("id", n(15))]), "99", &t(11, 0));
    spoil_marks(&w);
    let tries = ask_on(&w, &log, 6);
    let mut rows = truth();
    rows[14] = 99;
    goes_on("a", &tries, oracle(&rows));
    assert_eq!(receipts(&w), before, "the held receipts of the balances are unchanged");
    no_difference(&w, "a");
}

/// b. The same with good marks: the checks are moved, not written anew.
#[test]
fn b_a_correction_with_good_marks_goes_on_too() {
    let (w, log) = held();
    let before = receipts(&w);
    log.lock().unwrap().clear();
    w.publish(&w.cell(ROW, &[("id", n(15))]), "99", &t(11, 0));
    let tries = ask_on(&w, &log, 6);
    let mut rows = truth();
    rows[14] = 99;
    goes_on("b", &tries, oracle(&rows));
    assert_eq!(receipts(&w), before, "the held receipts of the balances are unchanged");
    no_difference(&w, "b");
}

/// c. Marks spoiled, NO correction: proved without a run, answered at the first try, 0 runs of a balance.
#[test]
fn c_spoiled_marks_without_a_correction_are_proved_without_a_run() {
    let (w, log) = held();
    spoil_marks(&w);
    let tries = ask_on(&w, &log, 3);
    eprintln!("keep_at_limit_held: c: {tries:?}");
    assert_eq!(tries.len(), 1, "answered at the first try: {tries:?}");
    assert_eq!(tries[0].0, Some(oracle(&truth())));
    assert_eq!(runs(&log), 0, "0 runs of a balance");
}

// ------------------------------------------------------------------------------------------------------------------------ d

/// d. A question that only proves held figures and then stops at ONE heavy new figure: `Some(0)`, and the same at the second try.
#[test]
fn d_proving_only_then_a_heavy_figure_says_some_zero() {
    let (w, log) = held();
    for k in 1..=2 {
        let e = limited(&w);
        let (r, kept) = kept_at_limit(|| e.get(&w.cellref(LOWEST_H, &[]), None));
        assert!(stopped(&r), "try {k}: {r:?}");
        assert_eq!(kept, Some(0), "try {k}: the balances were only proved: nothing counted");
    }
    assert_eq!(runs(&log), 0, "no balance ran");
}

// ------------------------------------------------------------------------------------------------------------------------ e

/// e. A pinned past asof keeps nothing (None or `Some(0)`), a what-if None.
#[test]
fn e_a_past_asof_and_a_whatif_keep_nothing() {
    let log: Log = Arc::default();
    let w = world(&log);
    let rows_before = (w.db().count("receipts"), w.db().count("computed_versions"));
    let past = w.engine_with(|b| b.fuel(FUEL).keep_at_limit(true).store_past_reads(false));
    let (r, kept) = kept_at_limit(|| past.get(&w.cellref(LOWEST, &[]), Some(&t(20, 0))));
    assert!(stopped(&r), "{r:?}");
    assert!(matches!(kept, None | Some(0)), "a past asof keeps nothing: {kept:?}");
    assert_eq!((w.db().count("receipts"), w.db().count("computed_versions")), rows_before, "no row");
    let e = limited(&w);
    let o = datumesh_engine::Overrides::new().value(w.cellref(ROW, &[("id", n(1))]), num("5"));
    let (r, kept) = kept_at_limit(|| e.whatif(&w.cellref(LOWEST, &[]), None, &o, None));
    assert!(matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. })), "{r:?}");
    assert_eq!(kept, None, "a what-if: None");
}

// ------------------------------------------------------------------------------------------------------------------------ g

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, k: usize) -> usize {
        (self.next() % k as u64) as usize
    }
}

/// g. Random rounds of corrections (some change values, some do not), marks spoiled at random: `lowest` asked until it answers, always the oracle's
///    value, and every stopped try with n > 0 gets further than the one before. Seed KH_SEED.
#[test]
fn g_random_rounds() {
    let seed: u64 = std::env::var("KH_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(7);
    eprintln!("keep_at_limit_held: g: seed {seed}");
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (w, log) = held();
    let mut rows = truth();
    for round in 0..6 {
        let id = 1 + r.below(ROWS as usize);
        // Rows 11 and up change the list and not the value; rows 1 to 10 change the value.
        let v = 100 + r.below(50) as i64;
        rows[id - 1] = v;
        w.publish(&w.cell(ROW, &[("id", n(id as i64))]), &v.to_string(), &t(11, round));
        if r.below(2) == 0 {
            spoil_marks(&w);
        }
        log.lock().unwrap().clear();
        let mut before = 0;
        let mut answered = None;
        for _ in 0..12 {
            let e = limited(&w);
            let (res, kept) = kept_at_limit(|| e.get(&w.cellref(LOWEST, &[]), None));
            if let Ok(a) = &res {
                answered = Some(int(receipt_of(a).value()) as i64);
                break;
            }
            assert!(stopped(&res), "round {round}: {res:?}");
            let now = runs(&log);
            if kept.is_some_and(|k| k > 0) {
                assert!(now > before, "round {round}: a stopped try with n > 0 gets further than the one before");
            }
            before = now;
        }
        assert_eq!(answered, Some(oracle(&rows)), "round {round}: the oracle's value");
    }
}
