//! Engine, keeping what is worked out when a question stops at the limit of steps (BRIEF-keeping-at-the-limit.md; track 1, 25 Dec; test
//! writer's). The source does not exist yet: these are written against `EngineBuilder::keep_at_limit(bool)`, `keep_at_limit_most(usize)`
//! (native-test only) and `datumesh_engine::kept_at_limit(|| ...) -> (T, Option<u64>)` (all provisional names); expect red. Not compiled or
//! run when written. The limits here are thousands of steps; native functions charge exact sizes with `Budget::charge`.
//!
//! The measures: a chain of 50 figures (about 1/20 of the limit each, charged AFTER the read of the one below: 2.5 limits) and the owner's
//! balance chain of 250 days (the balance does 8 steps, THEN reads the day before; the rows are charged in the movements). Then what must NOT
//! be promised to help, pinned as it is: a chain charged BEFORE its read, a figure that needs more than the limit alone.
//!
//! Left out, said plainly: (1) a store that fails while keeping is made through the database (a trigger on `computed_versions`), and a namespace
//! suspended mid-write is tried as one_request_written_together.rs does; (2) the text a person sees for `Some(0)` (it is local's; here only that the
//! engine's error does not say "nothing was stored" when the switch is on, and does not advise asking again); (3) with the switch OFF `kept_at_limit` answers `None`; `Some(0)` only when an engine WITH the switch stopped and
//! kept nothing (pinned in A4 and F1).
//!
//! Part A the chain of 50 (same engine, a fresh engine each question, `memo_capacity(0)`, switch off, a slice); B the balance chain and its
//! day 251; C the inside-sum variants; D not promised; E never kept (what-if, other failures, `also_computed`, a fault); F instants; G
//! permission; H two askers and a changed input; I the cap of a try.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::{Cell, CellRef};
use datumesh_engine::{kept_at_limit, Answer, Clock, Engine, EngineError, EvalError, Overrides};

const LEAF: &str = "rates.example.org/leaf";
const CHAIN: &str = "calc.example.net/c";
const CHAIN_BEFORE: &str = "calc.example.net/cb";
const MEM: &str = "calc.example.net/m";
const SUMTOP: &str = "calc.example.net/sumtop";
const SMALL: &str = "calc.example.net/small";
const BIG: &str = "calc.example.net/big";
const BIGOVER: &str = "calc.example.net/bigover";
const FAILING: &str = "calc.example.net/failing";
const TAB: &str = "calc.example.net/tab";
const TABTOP: &str = "calc.example.net/tabtop";
const ASOFN: &str = "calc.example.net/asofn";
const ASOFTOP: &str = "calc.example.net/asoftop";
const ROWS: &str = "rates.example.org/rows";
const MOVEMENT: &str = "calc.example.net/movement";
const BALANCE: &str = "calc.example.net/balance";
const BAL_AFTER: &str = "calc.example.net/balafter";
const BAL_BEFORE: &str = "calc.example.net/balbefore";
const R1: &str = "https://rates.example.org/licences/restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";
const SUSPENDED_AT: &str = "2026-02-01T00:00:00.000000Z";

/// The limit of the chain of 50, and the steps each of its figures charges (a figure costs STEP + 2: the call, the read, its charge).
const L: u64 = 2_000;
const STEP: u64 = 98;
const LINKS: usize = 50;
const DAYS: usize = 250;

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn n_of(c: &Cell) -> i64 {
    int(c.args["n"].scalar().unwrap()) as i64
}

/// leaf = 1 (stored). c(n) = c(n-1) + 1 (c(1) = leaf + 1), charging STEP AFTER the read; cb(n) the same, charging BEFORE it; m(n) = leaf + n
/// (charging STEP after its read) for n in 1..=50 and sumtop = the sum of the slice m(n: *); small = leaf + 1; big = leaf, charging 3 limits;
/// bigover = small + big-sized charge; failing(n) = c(n-1) + 1 but a runtime failure at 30; tab(n) = n * 2 saying it also computed n+1,
/// n+2; tabtop = tab(1) then 3 limits; asofn(n) reads the asof (asof-dependent); asoftop = asofn + 3 limits.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    let n_decl = ("n", number_arg());
    for (name, before) in [(CHAIN, false), (CHAIN_BEFORE, true)] {
        w.native_fn(name, &[name, LEAF], &[n_decl], move |c, i, b| {
            if before {
                b.charge(STEP)?;
            }
            let below = if n_of(c) == 1 {
                i.read(LEAF, &args(&[]))?
            } else {
                i.read(name, &args(&[("n", num(&(n_of(c) - 1).to_string()))]))?
            };
            if !before {
                b.charge(STEP)?;
            }
            Ok(add(&below, &num("1")))
        });
    }
    w.native_fn(MEM, &[LEAF], &[("n", &ext(LINKS))], |c, i, b| {
        let v = i.read(LEAF, &args(&[]))?;
        b.charge(STEP)?;
        Ok(add(&v, &num(&n_of(c).to_string())))
    });
    w.native_fn(SUMTOP, &[MEM], &[], |_, i, _| {
        let ms = i.read_slice(MEM, &pattern(&[("n", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w.native_fn(SMALL, &[LEAF], &[], |_, i, _| Ok(add(&i.read(LEAF, &args(&[]))?, &num("1"))));
    w.native_fn(BIG, &[LEAF], &[], |_, i, b| {
        let v = i.read(LEAF, &args(&[]))?;
        b.charge(3 * L)?;
        Ok(v)
    });
    w.native_fn(BIGOVER, &[SMALL], &[], |_, i, b| {
        let v = i.read(SMALL, &args(&[]))?;
        b.charge(3 * L)?;
        Ok(v)
    });
    w.native_fn(FAILING, &[FAILING, LEAF], &[n_decl], |c, i, _| {
        let below = if n_of(c) == 1 {
            i.read(LEAF, &args(&[]))?
        } else {
            i.read(FAILING, &args(&[("n", num(&(n_of(c) - 1).to_string()))]))?
        };
        if n_of(c) == 30 {
            return Err(EvalError::Runtime("boom".into()));
        }
        Ok(add(&below, &num("1")))
    });
    w.native_fn(TAB, &[LEAF], &[n_decl], |c, _, _| {
        let n = n_of(c);
        datumesh_engine::also_computed(vec![
            args(&[("n", num(&(n + 1).to_string()))]),
            args(&[("n", num(&(n + 2).to_string()))]),
        ]);
        Ok(num(&(n * 2).to_string()))
    });
    w.native_fn(TABTOP, &[TAB], &[], |_, i, b| {
        let v = i.read(TAB, &args(&[("n", num("1"))]))?;
        b.charge(3 * L)?;
        Ok(v)
    });
    let h = w.native_fn(ASOFN, &[LEAF], &[], |_, i, _| {
        let v = i.read(LEAF, &args(&[]))?;
        Ok(if i.asof() > t(15, 0) { add(&v, &num("1000")) } else { v })
    });
    w.native.write().unwrap().set_asof_dependent(h);
    w.native_fn(ASOFTOP, &[ASOFN], &[], |_, i, b| {
        let v = i.read(ASOFN, &args(&[]))?;
        b.charge(3 * L)?;
        Ok(v)
    });
    w.publish(&w.cell(LEAF, &[]), "1", &t(10, 0));
    w
}

fn at(w: &World, f: &str, n: usize) -> CellRef {
    w.cellref(f, &[("n", num(&n.to_string()))])
}

fn counts(w: &World) -> [i64; 2] {
    [w.db().count("receipts"), w.db().count("computed_versions")]
}

fn grew(after: [i64; 2], before: [i64; 2]) -> [i64; 2] {
    [after[0] - before[0], after[1] - before[1]]
}

fn is_stop<T>(r: &Result<T, EngineError>) -> bool {
    matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. }))
}

/// One try: whether it answered, what `kept_at_limit` said, and the rows it added.
#[derive(Debug)]
struct Try {
    answered: bool,
    stopped: bool,
    kept: Option<u64>,
    grew: [i64; 2],
    text: String,
}

fn ask(w: &World, e: &Engine, c: &CellRef, asof: Option<&str>) -> Try {
    let before = counts(w);
    let (r, kept) = kept_at_limit(|| e.get(c, asof));
    Try {
        answered: matches!(r, Ok(Answer::Receipt(_))),
        stopped: is_stop(&r),
        kept,
        grew: grew(counts(w), before),
        text: match &r {
            Err(e) => e.to_string(),
            Ok(_) => String::new(),
        },
    }
}

type Make<'a> = &'a dyn Fn() -> Arc<Engine>;

fn keeping(w: &World, limit: u64, memo0: bool) -> Arc<Engine> {
    w.engine_with(|b| {
        let b = b.fuel(limit).keep_at_limit(true);
        if memo0 {
            b.memo_capacity(0)
        } else {
            b
        }
    })
}

/// Asks `top` up to `most` times, one engine per question from `make`; stops at the first answer.
fn tries(w: &World, make: Make, top: &CellRef, most: usize) -> Vec<Try> {
    let mut out = Vec::new();
    for _ in 0..most {
        let t = ask(w, &make(), top, None);
        let done = t.answered;
        out.push(t);
        if done || !out.last().unwrap().stopped {
            break;
        }
    }
    out
}

/// A world's receipts for `figures`, as an engine with the default limit answers them.
fn receipts_of(w: &World, figures: &[CellRef]) -> Vec<Vec<u8>> {
    let e = w.engine();
    figures.iter().map(|c| bytes_of(&e.get(c, None).unwrap())).collect()
}

fn chain_figures(w: &World, f: &str, links: usize) -> Vec<CellRef> {
    (1..=links).map(|n| at(w, f, n)).collect()
}

fn report(label: &str, tries: &[Try]) {
    eprintln!("keep_at_limit: {label}: {tries:#?}");
}

/// The three tries of a measure: the first two stop with figures kept and the rows equal to them, the third answers.
fn assert_three(label: &str, ts: &[Try]) {
    report(label, ts);
    assert_eq!(ts.len(), 3, "{label}: three questions are needed: {ts:#?}");
    for (k, t) in ts[..2].iter().enumerate() {
        assert!(t.stopped && !t.answered, "{label}: question {} stops: {t:#?}", k + 1);
        let kept = t.kept.unwrap_or(0);
        assert!(kept > 0, "{label}: question {} keeps something: {t:#?}", k + 1);
        assert_eq!(
            t.grew,
            [kept as i64, kept as i64],
            "{label}: question {}: the rows are the figures kept, none twice",
            k + 1
        );
    }
    assert!(ts[2].answered, "{label}: question 3 answers: {:#?}", ts[2]);
}

// ---------------------------------------------------------------------------------------------------------------------------- A

/// A1. The chain of 50: three questions on one engine; every figure equals a run with a limit large enough, receipt for receipt.
#[test]
fn a1_a_chain_of_50_is_answered_in_three_questions_on_one_engine() {
    let w = world();
    let e = keeping(&w, L, false);
    let top = at(&w, CHAIN, LINKS);
    let base = counts(&w);
    let ts: Vec<Try> = (0..3).map(|_| ask(&w, &e, &top, None)).collect();
    assert_three("a1", &ts);
    assert!(e.memo_stats().entries > 0, "the figures kept are memoised too");
    assert_eq!(grew(counts(&w), base), [LINKS as i64; 2], "every figure stored once, and no more");
    let figures = chain_figures(&w, CHAIN, LINKS);
    let reference = world();
    assert_eq!(
        receipts_of(&w, &figures),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS)),
        "receipt for receipt"
    );
    w.verify_all_issued(&e, "keep_at_limit_a1");
}

/// A2. The same with a FRESH engine for each question.
#[test]
fn a2_the_same_with_a_fresh_engine_for_each_question() {
    let w = world();
    let top = at(&w, CHAIN, LINKS);
    let make = || keeping(&w, L, false);
    let ts = tries(&w, &make, &top, 6);
    assert_three("a2", &ts);
    let reference = world();
    assert_eq!(
        receipts_of(&w, &chain_figures(&w, CHAIN, LINKS)),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS))
    );
}

/// A3. With `memo_capacity(0)`.
#[test]
fn a3_the_same_with_the_memo_off() {
    let w = world();
    let e = keeping(&w, L, true);
    let top = at(&w, CHAIN, LINKS);
    let ts: Vec<Try> = (0..3).map(|_| ask(&w, &e, &top, None)).collect();
    assert_three("a3", &ts);
    let reference = world();
    assert_eq!(
        receipts_of(&w, &chain_figures(&w, CHAIN, LINKS)),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS))
    );
}

/// A4. With the switch off (the default): three times the error, no row, the memo empty, and `kept_at_limit` says `None` though the question
/// stopped. The text of the two limit errors never says "nothing was stored" (the error cannot know the switch); with the switch on it does not
/// advise asking again either.
#[test]
fn a4_with_the_switch_off_a_stopped_question_stores_nothing() {
    let w = world();
    let e = w.engine_with(|b| b.fuel(L));
    let top = at(&w, CHAIN, LINKS);
    let base = counts(&w);
    for k in 1..=3 {
        let t = ask(&w, &e, &top, None);
        assert!(t.stopped, "question {k}: {t:#?}");
        assert_eq!(counts(&w), base, "question {k}: no row");
        assert_eq!(e.memo_stats().entries, 0, "question {k}: the memo is empty");
        assert_eq!(t.kept, None, "question {k}: the switch is off: `None`, though the question stopped");
        assert!(!t.text.contains("nothing was stored"), "the clause is gone whatever the switch: {}", t.text);
    }
    let on = keeping(&w, L, false);
    let t = ask(&w, &on, &top, None);
    assert!(t.stopped && !t.text.contains("nothing was stored"), "{}", t.text);
    assert!(!t.text.to_lowercase().contains("ask again"), "{}", t.text);
}

/// A5. Once through a slice in place of the chain: a sum over 50 computed members.
#[test]
fn a5_a_sum_over_50_computed_members_in_three_questions() {
    let w = world();
    let e = keeping(&w, L, false);
    let top = w.cellref(SUMTOP, &[]);
    let base = counts(&w);
    let ts: Vec<Try> = (0..3).map(|_| ask(&w, &e, &top, None)).collect();
    report("a5", &ts);
    // The members are kept, and the sum (one more figure) with the last question: the rows are the figures kept each time.
    for t in &ts[..2] {
        assert!(t.stopped && t.kept.unwrap_or(0) > 0 && t.grew == [t.kept.unwrap() as i64; 2], "{t:#?}");
    }
    assert!(ts[2].answered, "{:#?}", ts[2]);
    assert_eq!(grew(counts(&w), base), [LINKS as i64 + 1; 2], "50 members and the sum, each once");
    let reference = world();
    let members =
        |w: &World| -> Vec<CellRef> { (1..=LINKS).map(|n| at(w, MEM, n)).chain([w.cellref(SUMTOP, &[])]).collect() };
    assert_eq!(receipts_of(&w, &members(&w)), receipts_of(&reference, &members(&reference)));
}

// ---------------------------------------------------------------------------------------------------------------------------- B

fn day_of(c: &Cell) -> i64 {
    int(c.args["day"].scalar().unwrap()) as i64
}

fn prev(c: &Cell) -> datumesh_core::Args {
    args(&[("day", num(&(day_of(c) - 1).to_string()))])
}

fn own(c: &Cell) -> datumesh_core::Args {
    args(&[("day", num(&day_of(c).to_string()))])
}

fn balance_world() -> World {
    let mut w = World::new();
    w.stored_fn(ROWS, &[("day", number_arg())]);
    // movement(day): the day's rows, 30 steps charged AFTER reading them: a figure of its own that completes by itself.
    w.native_fn(MOVEMENT, &[ROWS], &[("day", number_arg())], move |c, i, b| {
        let v = i.read(ROWS, &own(c))?;
        b.charge(30)?;
        Ok(add(&v, &v))
    });
    // balance(day): 8 steps, THEN waits for the day before; the rows are charged in the movements.
    w.native_fn(BALANCE, &[BALANCE, MOVEMENT], &[("day", number_arg())], move |c, i, b| {
        b.charge(8)?;
        let before = if day_of(c) == 1 { num("0") } else { i.read(BALANCE, &prev(c))? };
        Ok(add(&before, &i.read(MOVEMENT, &own(c))?))
    });
    // The day's rows summed INSIDE the balance, 32 steps: after the read of the day before (works), or before it (the bad case).
    w.native_fn(BAL_AFTER, &[BAL_AFTER, ROWS], &[("day", number_arg())], move |c, i, b| {
        let before = if day_of(c) == 1 { num("0") } else { i.read(BAL_AFTER, &prev(c))? };
        let v = i.read(ROWS, &own(c))?;
        b.charge(32)?;
        Ok(add(&before, &add(&v, &v)))
    });
    w.native_fn(BAL_BEFORE, &[BAL_BEFORE, ROWS], &[("day", number_arg())], move |c, i, b| {
        b.charge(40)?;
        let before = if day_of(c) == 1 { num("0") } else { i.read(BAL_BEFORE, &prev(c))? };
        let v = i.read(ROWS, &own(c))?;
        Ok(add(&before, &add(&v, &v)))
    });
    for d in 1..=DAYS + 1 {
        w.publish(&w.cell(ROWS, &[("day", num(&d.to_string()))]), &d.to_string(), &t(10, 0));
    }
    w
}

fn day(w: &World, f: &str, d: usize) -> CellRef {
    w.cellref(f, &[("day", num(&d.to_string()))])
}

/// Whether, in a fresh world, a limit gives exactly the pattern of the brief: two questions stop with figures kept, the third answers.
fn three_questions_at(limit: u64) -> bool {
    let w = balance_world();
    let e = keeping(&w, limit, false);
    let top = day(&w, BALANCE, DAYS);
    let ts: Vec<Try> = (0..3).map(|_| ask(&w, &e, &top, None)).collect();
    ts[0].stopped && ts[0].kept.unwrap_or(0) > 0 && ts[1].stopped && ts[1].kept.unwrap_or(0) > 0 && ts[2].answered
}

/// B. The owner's case: 250 days, the limit chosen so that three questions are needed. Every balance and movement equals a run without the
/// limit; afterwards the same question evaluates nothing; day 251 costs its own movement and one link.
#[test]
fn b_a_balance_chain_of_250_days_is_answered_in_three_questions() {
    // The limit is found, not guessed: the first of a few candidates (about 2.5 limits in all) with the pattern of three questions.
    let limit = (4_000..=9_000).step_by(500).find(|l| three_questions_at(*l));
    eprintln!("keep_at_limit: b: the limit that needs three questions: {limit:?}");
    let limit =
        limit.expect("some limit between 4,000 and 9,000 needs exactly three questions: the balance chain is kept");
    let w = balance_world();
    let e = keeping(&w, limit, false);
    let top = day(&w, BALANCE, DAYS);
    let base = counts(&w);
    let ts: Vec<Try> = (0..3).map(|_| ask(&w, &e, &top, None)).collect();
    assert_three("b", &ts);
    assert_eq!(grew(counts(&w), base), [2 * DAYS as i64; 2], "250 balances and 250 movements, each once");
    let figures: Vec<CellRef> = (1..=DAYS).flat_map(|d| [day(&w, BALANCE, d), day(&w, MOVEMENT, d)]).collect();
    let reference = balance_world();
    let want: Vec<CellRef> =
        (1..=DAYS).flat_map(|d| [day(&reference, BALANCE, d), day(&reference, MOVEMENT, d)]).collect();
    assert_eq!(
        receipts_of(&w, &figures),
        receipts_of(&reference, &want),
        "every balance and movement, as a run without the limit"
    );
    // Afterwards, with memo and store as they are: the same question evaluates nothing.
    w.reset_calls();
    assert!(e.get(&top, None).is_ok());
    assert_eq!((w.calls(BALANCE), w.calls(MOVEMENT)), (0, 0), "nothing evaluated");
    // Day 251: its own movement and one link, on this engine and on a fresh one with a small limit.
    // The engine runs a native function again after a read of a figure that must be worked out first (it suspends): balance(251) is
    // called once until it asks for movement(251) and once with it, so BALANCE is called at most twice and MOVEMENT once. That no other
    // day's figure was evaluated is counted by the rows: exactly two figures (balance and movement of day 251) were stored.
    let rows_before = counts(&w);
    w.reset_calls();
    assert!(e.get(&day(&w, BALANCE, DAYS + 1), None).is_ok());
    assert_eq!(w.calls(MOVEMENT), 1, "day 251: its own movement once");
    assert!(
        (1..=2).contains(&w.calls(BALANCE)),
        "day 251: one link, run again after the movement it waited for: {}",
        w.calls(BALANCE)
    );
    assert_eq!(
        grew(counts(&w), rows_before),
        [2, 2],
        "no other day's figure was worked out: the balance and the movement of day 251 only"
    );
    let small = w.engine_with(|b| b.fuel(400));
    assert!(small.get(&day(&w, BALANCE, DAYS + 1), None).is_ok(), "and a limit just above its cost is enough");
}

// ---------------------------------------------------------------------------------------------------------------------------- C

/// C. The day's rows summed INSIDE the balance: written after the read of the day before it works (it ends, each stop keeping something);
/// written BEFORE it, it is the bad case: nothing complete when the question stops, and the second try the same.
#[test]
fn c_rows_summed_inside_the_balance_after_the_read_work_and_before_it_do_not() {
    let w = balance_world();
    let limit = 5_000;
    let top = day(&w, BAL_AFTER, DAYS);
    let make = || keeping(&w, limit, false);
    let ts = tries(&w, &make, &top, 8);
    report("c, after the read", &ts);
    assert!(ts.last().unwrap().answered, "after the read: it ends: {ts:#?}");
    for t in &ts[..ts.len() - 1] {
        assert!(t.stopped && t.kept.unwrap_or(0) > 0, "each stop keeps something: {t:#?}");
    }
    let w = balance_world();
    let top = day(&w, BAL_BEFORE, DAYS);
    let base = counts(&w);
    let make = || keeping(&w, limit, false);
    for k in 1..=2 {
        let t = ask(&w, &make(), &top, None);
        eprintln!("keep_at_limit: c, before the read, try {k}: {t:#?}");
        assert!(t.stopped, "{t:#?}");
        assert_eq!(t.kept, Some(0), "the question stops on the way down with nothing complete: {t:#?}");
        assert_eq!(counts(&w), base, "nothing changed");
    }
}

// ---------------------------------------------------------------------------------------------------------------------------- D

/// D1. A chain charged BEFORE its read: `Some(0)`, twice. Asking a figure in the middle first does help.
#[test]
fn d1_a_chain_charged_before_its_read_keeps_nothing_and_a_figure_in_the_middle_helps() {
    let w = world();
    let top = at(&w, CHAIN_BEFORE, LINKS);
    let base = counts(&w);
    for k in 1..=2 {
        let t = ask(&w, &keeping(&w, L, false), &top, None);
        assert!(t.stopped, "{t:#?}");
        assert_eq!(t.kept, Some(0), "try {k}: {t:#?}");
        assert_eq!(counts(&w), base, "try {k}: nothing changed, so asking again cannot help");
        assert!(!t.text.to_lowercase().contains("ask again"), "{}", t.text);
    }
    // A figure in the middle first: the figures below it finish within one limit, then the next, and the top answers.
    for n in [15, 30, 45, LINKS] {
        let t = ask(&w, &keeping(&w, L, false), &at(&w, CHAIN_BEFORE, n), None);
        assert!(t.answered, "figure {n} asked first: {t:#?}");
    }
}

/// D2. One figure that needs more than the limit alone, its inputs held: `Some(0)` each time.
#[test]
fn d2_a_figure_that_needs_more_than_the_limit_alone_keeps_nothing() {
    let w = world();
    assert!(ask(&w, &w.engine(), &w.cellref(SMALL, &[]), None).answered, "its input is held");
    let base = counts(&w);
    for k in 1..=2 {
        let t = ask(&w, &keeping(&w, L, false), &w.cellref(BIGOVER, &[]), None);
        assert!(t.stopped, "{t:#?}");
        assert_eq!(t.kept, Some(0), "try {k}: {t:#?}");
        assert_eq!(counts(&w), base, "try {k}");
    }
    let t = ask(&w, &keeping(&w, L, false), &w.cellref(BIG, &[]), None);
    assert!(t.stopped && t.kept == Some(0), "{t:#?}");
}

// ---------------------------------------------------------------------------------------------------------------------------- E

/// E2. A what-if keeps nothing, whatever the switch, its second try included.
#[test]
fn e2_a_whatif_keeps_nothing_whatever_the_switch() {
    let w = world();
    for on in [true, false] {
        let e = w.engine_with(|b| b.fuel(L).keep_at_limit(on));
        let top = at(&w, CHAIN, LINKS);
        let o = Overrides::new().value(w.cellref(LEAF, &[]), num("9"));
        let base = counts(&w);
        for k in 1..=2 {
            let (r, _) = kept_at_limit(|| e.whatif(&top, None, &o, None));
            assert!(
                matches!(r, Err(EngineError::BudgetExceeded { .. }) | Err(EngineError::WorkExceeded { .. })),
                "switch {on}, try {k}: {r:?}"
            );
            assert_eq!(counts(&w), base, "switch {on}, try {k}: no row");
        }
        assert_eq!(e.memo_stats().entries, 0, "switch {on}: nothing memoised by a what-if");
    }
}

/// E3. A question that fails for another reason keeps nothing: a runtime's failure at figure 30 of a chain of 40.
#[test]
fn e3_a_question_that_fails_for_another_reason_keeps_nothing() {
    let w = world();
    let e = w.engine_with(|b| b.keep_at_limit(true));
    let base = counts(&w);
    let (r, kept) = kept_at_limit(|| e.get(&at(&w, FAILING, 40), None));
    assert!(matches!(r, Err(EngineError::Runtime { .. })), "{r:?}");
    assert_eq!(kept, None, "no question stopped at the limit");
    assert_eq!(counts(&w), base, "nothing kept for a runtime's failure");
}

/// E4. Rows a table function computed beside the one asked are not kept: there is no "after".
#[test]
fn e4_the_rows_computed_beside_the_one_asked_are_not_kept() {
    let w = world();
    let e = keeping(&w, L, false);
    let t = ask(&w, &e, &w.cellref(TABTOP, &[]), None);
    assert!(t.stopped, "{t:#?}");
    assert_eq!(t.kept, Some(1), "tab(1) finished; tabtop did not: {t:#?}");
    let versions = |n: usize| -> i64 {
        w.db()
            .client()
            .query_one(
                "SELECT count(*) FROM computed_versions WHERE cell_id = $1",
                &[&w.cell(TAB, &[("n", num(&n.to_string()))]).id()],
            )
            .unwrap()
            .get(0)
    };
    assert_eq!(
        (versions(1), versions(2), versions(3)),
        (1, 0, 0),
        "only the one asked for, not its table's other rows"
    );
}

// ---------------------------------------------------------------------------------------------------------------------------- F

/// F1. A named as-of: kept only when `store_past_reads` is on.
#[test]
fn f1_a_named_asof_is_kept_only_when_past_reads_are_stored() {
    let w = world();
    let top = at(&w, CHAIN, LINKS);
    let past = t(20, 0);
    let off = w.engine_with(|b| b.fuel(L).keep_at_limit(true).store_past_reads(false));
    let base = counts(&w);
    let t = ask(&w, &off, &top, Some(&past));
    assert!(t.stopped, "{t:#?}");
    assert_eq!(t.kept, Some(0), "past reads off, switch on: stopped and nothing kept: {t:#?}");
    assert_eq!(counts(&w), base, "no row");
    let on = w.engine_with(|b| b.fuel(L).keep_at_limit(true));
    let t = ask(&w, &on, &top, Some(&past));
    assert!(t.stopped && t.kept.unwrap_or(0) > 0, "past reads on (the default): kept: {t:#?}");
}

/// F2. A figure whose function reads its own as-of is stored, but serves that instant only: asking later works it out again; a plain figure
/// kept at the same stop is served later with no work.
#[test]
fn f2_an_asof_dependent_figure_is_kept_for_its_instant_only() {
    let w = world();
    let e = keeping(&w, L, false);
    let t1 = ask(&w, &e, &w.cellref(ASOFTOP, &[]), None);
    assert_eq!((t1.stopped, t1.kept), (true, Some(1)), "asofn is kept: {t1:#?}");
    let t2 = ask(&w, &keeping(&w, L, false), &at(&w, CHAIN, LINKS), None);
    assert!(t2.stopped && t2.kept.unwrap_or(0) > 0, "{t2:#?}");
    w.clock.set("2026-01-02T00:00:00.000000Z");
    w.reset_calls();
    let later = w.engine();
    assert!(later.get(&w.cellref(ASOFN, &[]), None).is_ok());
    assert_eq!(w.calls(ASOFN), 1, "worked out again at the later instant");
    w.reset_calls();
    assert!(later.get(&at(&w, CHAIN, 1), None).is_ok());
    assert_eq!(w.calls(CHAIN), 0, "a plain figure kept at the stop is served later with no work");
}

// ---------------------------------------------------------------------------------------------------------------------------- G

fn declaring(fns: &[&str]) -> String {
    let parts: Vec<String> =
        fns.iter().map(|f| format!(r#""{f}":[{{"licence":"{R1}","valid_from":"{FROM}"}}]"#)).collect();
    format!("{{{}}}", parts.join(","))
}

/// One minute on from the world's clock, and a key document recorded then (as mesh and local record one).
fn record(w: &World, host: &str, declarations: &str) {
    let tick = |w: &World| {
        let now = w.clock.now();
        let minute: u32 = now[14..16].parse().unwrap();
        format!("{}{:02}{}", &now[..14], minute + 1, &now[16..])
    };
    let at = tick(w);
    w.clock.set(&at);
    w.store.put_namespace(host, &key_doc_with(host, &key_for(host), declarations), &at).unwrap();
    w.clock.set(&tick(w));
}

/// G1. Each kept figure passed the licence rule; after its declaration vanishes it is refused like any held one.
#[test]
fn g1_a_kept_figure_is_refused_when_its_declaration_vanishes() {
    let w = world();
    w.publish_licensed(&w.cell(LEAF, &[]), "1", &t(11, 0), R1);
    w.declare(CALC, &declaring(&[CHAIN]));
    let e = keeping(&w, L, false);
    let t = ask(&w, &e, &at(&w, CHAIN, LINKS), None);
    assert!(t.stopped && t.kept.unwrap_or(0) > 0, "kept under the declaration: {t:#?}");
    let figure = at(&w, CHAIN, 5);
    assert!(e.get(&figure, None).is_ok(), "held and answered while declared");
    record(&w, CALC, &declaring(&["calc.example.net/unused"]));
    for (label, engine) in [("the same engine", e.clone()), ("a fresh engine", w.engine())] {
        match engine.get(&figure, None) {
            Err(EngineError::Unlicensed { .. }) => {}
            other => panic!("{label}: a kept figure whose declaration vanished is refused like a held one: {other:?}"),
        }
    }
}

/// G2. A namespace suspended while the question writes: the answer is the limit's error (or the suspension's, if it came before the stop),
/// never a value, and no version is left without its receipt.
#[test]
fn g2_a_namespace_suspended_while_keeping_leaves_the_limits_error_and_no_orphan() {
    for delay_ms in [0u64, 2, 5, 10, 20, 40] {
        let w = Arc::new(world());
        let e = keeping(&w, L, false);
        let canceller = {
            let w = w.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                w.store.record_namespace_failure(MESH, SUSPENDED_AT, 1).unwrap();
            })
        };
        let (r, _) = kept_at_limit(|| e.get(&at(&w, CHAIN, LINKS), None));
        canceller.join().unwrap();
        assert!(is_stop(&r) || matches!(r, Err(EngineError::NamespaceSuspended { .. })), "delay {delay_ms} ms: {r:?}");
        let orphans: i64 = w
            .db()
            .client()
            .query_one(
                "SELECT count(*) FROM computed_versions cv LEFT JOIN receipts r ON r.hash = cv.receipt_hash WHERE r.hash IS NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(orphans, 0, "delay {delay_ms} ms: a version without its receipt");
    }
}

/// G3. The store fails while keeping (a trigger on `computed_versions` raises on INSERT; a second one only from the fifth row on): the
/// answer is the limit's error, not the store's; nothing kept; no version without its receipt; the memo has no entries. With the trigger
/// dropped the next try keeps something and the chain ends equal to the reference.
#[test]
fn g3_a_store_that_fails_while_keeping_leaves_the_limits_error() {
    for (label, condition) in
        [("every insert", "true"), ("from the fifth row", "(SELECT count(*) FROM computed_versions) >= 4")]
    {
        let w = world();
        let mut c = w.db().client();
        c.batch_execute(&format!(
            "CREATE FUNCTION keep_fails() RETURNS trigger AS $$ BEGIN IF {condition} THEN RAISE EXCEPTION 'the store fails'; END IF; \
             RETURN NEW; END $$ LANGUAGE plpgsql; \
             CREATE TRIGGER keep_fails BEFORE INSERT ON computed_versions FOR EACH ROW EXECUTE FUNCTION keep_fails();"
        ))
        .unwrap();
        let e = keeping(&w, L, false);
        let top = at(&w, CHAIN, LINKS);
        let t = ask(&w, &e, &top, None);
        report(&format!("g3, {label}"), std::slice::from_ref(&t));
        assert!(t.stopped, "{label}: the answer is the limit's error, not the store's: {t:#?}");
        assert_eq!(t.kept, Some(0), "{label}: nothing kept: {t:#?}");
        assert_eq!(e.memo_stats().entries, 0, "{label}: the memo has no entries");
        let orphans: i64 = w
            .db()
            .client()
            .query_one(
                "SELECT count(*) FROM computed_versions cv LEFT JOIN receipts r ON r.hash = cv.receipt_hash WHERE r.hash IS NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(
            orphans, 0,
            "{label}: a version without its receipt (a receipt without a version is true and may stand)"
        );
        w.db()
            .client()
            .batch_execute("DROP TRIGGER keep_fails ON computed_versions; DROP FUNCTION keep_fails();")
            .unwrap();
        let ts = tries(&w, &|| keeping(&w, L, false), &top, 6);
        assert!(ts[0].kept.unwrap_or(0) > 0, "{label}: with the trigger dropped the next try keeps something: {ts:#?}");
        assert!(ts.last().unwrap().answered, "{label}: {ts:#?}");
        let reference = world();
        assert_eq!(
            receipts_of(&w, &chain_figures(&w, CHAIN, LINKS)),
            receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS)),
            "{label}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------------------- H

/// H(a). Two threads on one engine, the same stopped question at once: both get the error, each figure is stored once, no wrong value.
#[test]
fn h_a_two_threads_on_one_engine_asking_the_same_stopped_question() {
    let w = Arc::new(world());
    let e = keeping(&w, L, false);
    let base = counts(&w);
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (w, e) = (w.clone(), e.clone());
            std::thread::spawn(move || {
                let (r, kept) = kept_at_limit(|| e.get(&at(&w, CHAIN, LINKS), None));
                (is_stop(&r), kept)
            })
        })
        .collect();
    for h in handles {
        let (stopped, kept) = h.join().unwrap();
        assert!(stopped, "both get the error");
        assert!(kept.unwrap_or(0) > 0, "{kept:?}");
    }
    let [receipts, versions] = grew(counts(&w), base);
    assert!(
        receipts == versions && receipts > 0 && receipts <= LINKS as i64,
        "each figure once: {receipts} receipts, {versions} versions"
    );
    let ts = tries(&w, &|| keeping(&w, L, false), &at(&w, CHAIN, LINKS), 6);
    assert!(ts.last().unwrap().answered, "{ts:#?}");
    let reference = world();
    assert_eq!(
        receipts_of(&w, &chain_figures(&w, CHAIN, LINKS)),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS)),
        "no wrong value, no other receipt"
    );
}

/// H(b). Two engines on one store, asking at once.
#[test]
fn h_b_two_engines_on_one_store_asking_the_same_stopped_question() {
    let w = Arc::new(world());
    let base = counts(&w);
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let w = w.clone();
            std::thread::spawn(move || {
                let e = keeping(&w, L, false);
                let (r, kept) = kept_at_limit(|| e.get(&at(&w, CHAIN, LINKS), None));
                (is_stop(&r), kept)
            })
        })
        .collect();
    for h in handles {
        let (stopped, kept) = h.join().unwrap();
        assert!(stopped && kept.unwrap_or(0) > 0, "{stopped} {kept:?}");
    }
    let [receipts, versions] = grew(counts(&w), base);
    assert!(receipts == versions && receipts > 0 && receipts <= LINKS as i64, "{receipts} {versions}");
    let ts = tries(&w, &|| keeping(&w, L, false), &at(&w, CHAIN, LINKS), 6);
    assert!(ts.last().unwrap().answered, "{ts:#?}");
    let reference = world();
    assert_eq!(
        receipts_of(&w, &chain_figures(&w, CHAIN, LINKS)),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, LINKS))
    );
}

/// H(c). Between two tries an input gets a new version: the next try gives figures of the new input only, and the end equals an empty
/// store's answer.
#[test]
fn h_c_an_input_changing_between_two_tries() {
    let w = world();
    let top = at(&w, CHAIN, LINKS);
    let t1 = ask(&w, &keeping(&w, L, false), &top, None);
    assert!(t1.stopped && t1.kept.unwrap_or(0) > 0, "{t1:#?}");
    w.publish(&w.cell(LEAF, &[]), "100", &t(12, 0));
    let ts = tries(&w, &|| keeping(&w, L, false), &top, 8);
    report("h(c)", &ts);
    assert!(ts.last().unwrap().answered, "{ts:#?}");
    let e = w.engine();
    let got = e.get(&top, None).unwrap();
    assert_eq!(receipt_of(&got).value(), &num("150"), "the new leaf (100) plus 50 links");
    let reference = world();
    reference.publish(&reference.cell(LEAF, &[]), "100", &t(12, 0));
    let want = reference.engine().get(&at(&reference, CHAIN, LINKS), None).unwrap();
    assert_eq!(bytes_of(&got), bytes_of(&want), "equal to an empty store's answer");
}

// ---------------------------------------------------------------------------------------------------------------------------- I

/// I. The cap of a try, small (`keep_at_limit_most`, native-test only): cap 5, a chain of 40, a limit that would finish about 12 in one try:
/// each try keeps exactly 5, three tries stand at 5, 10 and 15, the rows grow by exactly those and none is written twice, and the chain is
/// answered in the end. Without the cap, `kept` is the number of figures finished (A).
#[test]
fn i_a_try_keeps_at_most_its_cap_of_new_figures() {
    let w = world();
    let limit = 1_250;
    let make = || w.engine_with(|b| b.fuel(limit).keep_at_limit(true).keep_at_limit_most(5));
    let top = at(&w, CHAIN, 40);
    let base = counts(&w);
    let mut stood = 0i64;
    let mut done = false;
    for k in 1..=12 {
        let t = ask(&w, &make(), &top, None);
        report(&format!("i, try {k}"), std::slice::from_ref(&t));
        if t.answered {
            done = true;
            break;
        }
        assert!(t.stopped, "{t:#?}");
        assert_eq!(t.kept, Some(5), "try {k}: exactly the cap");
        stood += 5;
        assert_eq!(grew(counts(&w), base), [stood; 2], "try {k}: the rows grew by exactly those, none twice");
        if k <= 3 {
            assert_eq!(stood, 5 * k as i64, "5, 10, 15");
        }
    }
    assert!(done, "answered in the end, without standing still");
    let reference = world();
    assert_eq!(
        receipts_of(&w, &chain_figures(&w, CHAIN, 40)),
        receipts_of(&reference, &chain_figures(&reference, CHAIN, 40))
    );
}
