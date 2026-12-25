//! A held figure over GIVEN cells (`read_slice_at`, computed cells at given keys) is judged only after its members not yet answered in the
//! question are PROVED from what is stored (tests first; track 1, 25 Dec; test writer's; written before the source; not compiled or run).
//! THE RULE: before a held figure over given cells is judged, the members not yet answered are proved from what is stored (the held version and
//! its check, or the walk over its inputs), at any depth. NOTHING is EVALUATED for that: a member that cannot be proved without running its
//! function ends the proving, the figure is worked out as today, and the function asks for its own members. An old cell can neither fail the
//! question nor cost an evaluation.
//!
//! The world: recorded `row/date` is not needed, the rows are in the recorded INDEX: `index(month, k)` = a row id (two rows a month, 12
//! months); recorded `row/amount(id)` and `row/account(id)` (an account 1 or 2); pointers `pa(id)` = amount and `pc(id)` = account (computed
//! cells that read them); `movement(code, month)` = the sum of the amounts of the rows of the month whose account is `code`, read with
//! `read_slice_at` of both pointer lists at the cells the index gives; `balance(code, month)` = `balance(code, month - 1)` + the movement;
//! `quarter(code, q)` = the sum of three movements read with `read_slice_at` (two levels of given lists). Every native logs each RUN as
//! "name(args)", so runs are counted by name and by cell. Each question is asked of a fresh engine on the same store (as the command line
//! does) and of the same engine.
//!
//! Cases: a. a cell of `row/account` NO list holds is written: every held balance asked again runs nothing; b. one row's account changes in
//! March: only what must run, runs, all values against an oracle; c. an old member no longer wanted that would FAIL if it were run (a
//! poisoned pointer): the answer is as with a fresh store and the counter of that member is 0; d. the same with an old member whose receipt is gone
//! from the store; e. two levels of given lists; f. a member proved by equal value only: the figure above stands, and afterwards a change of
//! the NEW input is seen; g. a pinned past asof, a what-if over it, and `check_figures` finding no difference after each case; h. a chain
//! deeper than a small depth limit; i. value and receipt hash the same wherever the value is unchanged.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use datumesh_core::{Cell, Fault};
use datumesh_engine::{Answer, Engine, EvalError, Inputs};

const INDEX: &str = "rates.example.org/index";
const AMOUNT: &str = "rates.example.org/amount";
const ACCOUNT: &str = "rates.example.org/account";
const POISON: &str = "rates.example.org/poison";
const PA: &str = "calc.example.net/pa";
const PC: &str = "calc.example.net/pc";
const MOVEMENT: &str = "calc.example.net/movement";
const BALANCE: &str = "calc.example.net/balance";
const QUARTER: &str = "calc.example.net/quarter";
const MONTHS: i64 = 12;
const ROWS: i64 = 2 * MONTHS;
/// The row id no list holds (another day outside all months).
const OUTSIDE: i64 = 99;

fn ext(rows: i64) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

type Log = Arc<Mutex<Vec<String>>>;

fn arg(c: &Cell, k: &str) -> i64 {
    int(c.args[k].scalar().unwrap()) as i64
}

fn n(v: i64) -> datumesh_core::Scalar {
    num(&v.to_string())
}

/// The rows of a month, from the recorded index.
fn ids_of(i: &mut dyn Inputs, month: i64) -> Result<Vec<datumesh_core::Args>, EvalError> {
    let ms = i.read_slice(INDEX, &pattern(&[("month", bound(n(month))), ("k", open())]))?;
    Ok(ms.iter().map(|m| args(&[("id", m.input.value.clone())])).collect())
}

fn movement_of(i: &mut dyn Inputs, code: i64, month: i64) -> Result<datumesh_core::Scalar, EvalError> {
    let cells = ids_of(i, month)?;
    let amounts = i.read_slice_at(PA, &pattern(&[("id", open())]), &cells)?;
    let accounts = i.read_slice_at(PC, &pattern(&[("id", open())]), &cells)?;
    let mut total = num("0");
    for a in &amounts {
        let acc = accounts.iter().find(|c| c.args == a.args).map(|c| int(&c.input.value) as i64);
        if acc == Some(code) {
            total = add(&total, &a.input.value);
        }
    }
    Ok(total)
}

fn world(log: &Log) -> World {
    let mut w = World::new();
    w.stored_fn(INDEX, &[("month", &ext(MONTHS)), ("k", &ext(2))]);
    w.stored_fn(AMOUNT, &[("id", &ext(OUTSIDE))]);
    w.stored_fn(ACCOUNT, &[("id", &ext(OUTSIDE + 1))]);
    w.stored_fn(POISON, &[]);
    let l = log.clone();
    w.native_fn(PA, &[AMOUNT], &[("id", &ext(OUTSIDE))], move |c, i, _| {
        l.lock().unwrap().push(format!("pa({})", arg(c, "id")));
        i.read(AMOUNT, &args(&[("id", n(arg(c, "id")))]))
    });
    let l = log.clone();
    w.native_fn(PC, &[ACCOUNT, POISON], &[("id", &ext(OUTSIDE))], move |c, i, _| {
        l.lock().unwrap().push(format!("pc({})", arg(c, "id")));
        // A poisoned pointer faults when it is run (case c).
        let poison = match i.read(POISON, &args(&[])) {
            Ok(v) => int(&v),
            Err(EvalError::InputNotCovered { .. }) => 0,
            Err(e) => return Err(e),
        };
        if poison == 1 && arg(c, "id") == 6 {
            return Err(EvalError::Fault(Fault::Absent));
        }
        i.read(ACCOUNT, &args(&[("id", n(arg(c, "id")))]))
    });
    let l = log.clone();
    w.native_fn(MOVEMENT, &[INDEX, PA, PC], &[("code", &ext(2)), ("month", &ext(MONTHS))], move |c, i, _| {
        l.lock().unwrap().push(format!("movement({},{})", arg(c, "code"), arg(c, "month")));
        movement_of(i, arg(c, "code"), arg(c, "month"))
    });
    let l = log.clone();
    w.native_fn(BALANCE, &[BALANCE, MOVEMENT], &[("code", &ext(2)), ("month", &ext(MONTHS))], move |c, i, _| {
        let (code, month) = (arg(c, "code"), arg(c, "month"));
        l.lock().unwrap().push(format!("balance({code},{month})"));
        let below =
            if month <= 1 { num("0") } else { i.read(BALANCE, &args(&[("code", n(code)), ("month", n(month - 1))]))? };
        Ok(add(&below, &i.read(MOVEMENT, &args(&[("code", n(code)), ("month", n(month))]))?))
    });
    let l = log.clone();
    w.native_fn(QUARTER, &[MOVEMENT], &[("code", &ext(2)), ("q", &ext(4))], move |c, i, _| {
        let (code, q) = (arg(c, "code"), arg(c, "q"));
        l.lock().unwrap().push(format!("quarter({code},{q})"));
        let cells: Vec<datumesh_core::Args> =
            (3 * q - 2..=3 * q).map(|m| args(&[("code", n(code)), ("month", n(m))])).collect();
        let ms = i.read_slice_at(MOVEMENT, &pattern(&[("code", open()), ("month", open())]), &cells)?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    for month in 1..=MONTHS {
        for k in 1..=2 {
            w.publish(
                &w.cell(INDEX, &[("month", n(month)), ("k", n(k))]),
                &(2 * (month - 1) + k).to_string(),
                &t(10, 0),
            );
        }
    }
    for id in 1..=ROWS {
        w.publish(&w.cell(AMOUNT, &[("id", n(id))]), &(10 * id).to_string(), &t(10, 1));
        w.publish(&w.cell(ACCOUNT, &[("id", n(id))]), &(1 + id % 2).to_string(), &t(10, 2));
    }
    w.publish(&w.cell(POISON, &[]), "0", &t(10, 3));
    w
}

/// What the recorded values say: (amount, account) of each row id.
#[derive(Clone)]
struct Truth {
    rows: Vec<(i64, i64)>,
}

impl Truth {
    fn new() -> Truth {
        Truth { rows: (1..=ROWS).map(|id| (10 * id, 1 + id % 2)).collect() }
    }
    fn movement(&self, code: i64, month: i64) -> i64 {
        (2 * (month - 1)..2 * month).map(|i| self.rows[i as usize]).filter(|r| r.1 == code).map(|r| r.0).sum()
    }
    fn balance(&self, code: i64, month: i64) -> i64 {
        (1..=month).map(|m| self.movement(code, m)).sum()
    }
}

fn runs(log: &Log, prefix: &str) -> usize {
    log.lock().unwrap().iter().filter(|s| s.starts_with(prefix)).count()
}

fn runs_exact(log: &Log, name: &str) -> usize {
    log.lock().unwrap().iter().filter(|s| s.as_str() == name).count()
}

fn clear(log: &Log) {
    log.lock().unwrap().clear();
}

fn bal(w: &World, code: i64, month: i64) -> datumesh_core::CellRef {
    w.cellref(BALANCE, &[("code", n(code)), ("month", n(month))])
}

fn value(e: &Engine, w: &World, f: &str, a: &[(&str, datumesh_core::Scalar)], asof: Option<&str>) -> Option<i64> {
    match e.get(&w.cellref(f, a), asof) {
        Ok(x @ Answer::Receipt(_)) => Some(int(receipt_of(&x).value()) as i64),
        _ => None,
    }
}

/// Every balance, as bytes (value and receipt), by the engine.
fn all_balances(e: &Engine, w: &World) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for code in 1..=2 {
        for month in 1..=MONTHS {
            out.push(bytes_of(&e.get(&bal(w, code, month), None).unwrap()));
        }
    }
    out
}

fn check_balances(e: &Engine, w: &World, t: &Truth, what: &str) {
    for code in 1..=2 {
        for month in 1..=MONTHS {
            assert_eq!(
                value(e, w, BALANCE, &[("code", n(code)), ("month", n(month))], None),
                Some(t.balance(code, month)),
                "{what}: balance({code},{month})"
            );
        }
    }
}

/// A world with every balance held.
fn held() -> (World, Log, Truth) {
    let log: Log = Arc::default();
    let w = world(&log);
    let e = w.engine();
    for code in 1..=2 {
        e.get(&bal(&w, code, MONTHS), None).unwrap();
    }
    clear(&log);
    (w, log, Truth::new())
}

fn no_difference(w: &World, what: &str) {
    let cells: Vec<Cell> = (1..=2)
        .flat_map(|code| (1..=MONTHS).map(move |m| (code, m)))
        .map(|(c, m)| w.cell(BALANCE, &[("code", n(c)), ("month", n(m))]))
        .collect();
    for f in w.engine().check_figures(&cells, None).unwrap() {
        assert!(!f.differs(), "{what}: check_figures finds a difference: {f:?}");
    }
}

// ------------------------------------------------------------------------------------------------------------------------ a

/// a. A cell of `row/account` that NO list holds is written (another day outside all months): every held balance asked again runs nothing,
///    on a fresh engine and on the same engine; the values and the receipts are the same as before (i).
#[test]
fn a_a_cell_no_list_holds_costs_no_run() {
    let (w, log, t0) = held();
    let before = all_balances(&w.engine(), &w);
    clear(&log);
    w.publish(&w.cell(ACCOUNT, &[("id", n(OUTSIDE))]), "1", &t(11, 0));
    let long = w.engine();
    for (label, e) in
        [("a fresh engine", w.engine()), ("the same engine again", long.clone()), ("another fresh engine", w.engine())]
    {
        let after = all_balances(&e, &w);
        assert_eq!(after, before, "{label}: the values and the receipts are the same as before (i)");
        for f in ["movement", "balance", "pa", "pc", "quarter"] {
            assert_eq!(runs(&log, f), 0, "{label}: runs of {f}: {:?}", log.lock().unwrap());
        }
    }
    check_balances(&w.engine(), &w, &t0, "a");
    no_difference(&w, "a");
}

// ------------------------------------------------------------------------------------------------------------------------ b

/// b. One row's account changes in March (row 5, account 2 to 1): only what must run, runs: the pointer of the row once, the movements of March,
///    no movement of another month, a balance only where its movement's value changed (March on, not before). All values against the oracle.
#[test]
fn b_one_rows_account_changes_in_march() {
    let (w, log, mut truth) = held();
    w.publish(&w.cell(ACCOUNT, &[("id", n(5))]), "1", &t(11, 0));
    truth.rows[4].1 = 1;
    let e = w.engine();
    check_balances(&e, &w, &truth, "b");
    assert_eq!(runs_exact(&log, "pc(5)"), 1, "the changed pointer runs once: {:?}", log.lock().unwrap());
    assert_eq!(runs(&log, "pa("), 0, "no amount pointer runs");
    for code in 1..=2 {
        for month in (1..=MONTHS).filter(|m| *m != 3) {
            assert_eq!(runs_exact(&log, &format!("movement({code},{month})")), 0, "no movement of month {month}");
        }
        for month in 1..3 {
            assert_eq!(
                runs_exact(&log, &format!("balance({code},{month})")),
                0,
                "no balance before March (month {month})"
            );
        }
    }
    assert!(runs(&log, "movement(") >= 1, "the movements of March run: {:?}", log.lock().unwrap());
    no_difference(&w, "b");
}

// ------------------------------------------------------------------------------------------------------------------------ c, d

/// c. An old member no longer wanted that would FAIL if it were run: row 6's pointer faults once the poison cell is 1 and the index of
///    month 3 no longer lists row 6 (it lists row 5 twice... here: row 6 moves to the index of month 4). The question answers as with a fresh
///    store, and the counter of pointer 6 for month 3's question is 0.
#[test]
fn c_an_old_member_no_longer_wanted_that_would_fail_is_not_run() {
    let (w, log, mut truth) = held();
    // The poison cell, and the index of month 3 now lists row 5 in both places (row 6 is no longer wanted there).
    w.publish(&w.cell(POISON, &[]), "1", &t(11, 0));
    w.publish(&w.cell(INDEX, &[("month", n(3)), ("k", n(2))]), "5", &t(11, 1));
    let wanted = |t: &Truth, code: i64, month: i64| -> i64 {
        // Month 3 now has rows 5 and 5: the oracle sums row 5 once (a given list has each cell once).
        let rows: Vec<usize> =
            if month == 3 { vec![4] } else { vec![(2 * (month - 1)) as usize, (2 * month - 1) as usize] };
        rows.into_iter().map(|i| t.rows[i]).filter(|r| r.1 == code).map(|r| r.0).sum()
    };
    let e = w.engine();
    for code in 1..=2 {
        let m3 = value(&e, &w, MOVEMENT, &[("code", n(code)), ("month", n(3))], None);
        assert_eq!(m3, Some(wanted(&truth, code, 3)), "movement({code},3) is as with a fresh store");
    }
    assert_eq!(runs_exact(&log, "pc(6)"), 0, "the member no longer wanted is not run: {:?}", log.lock().unwrap());
    no_difference(&w, "c");
}

/// d. An old member whose receipt is gone from the store. (1) The index of month 3 no longer lists row 6 (as in c): pc(6) is no longer wanted,
///    so a gone receipt of it is of no consequence: month 3 answers by the oracle, and pc(6) is not run. (2) The wanted case, beside it: a version
///    that the figure NEEDS whose receipt is gone is a damaged store: the answer is an error, before this change and after it, never a wrong value.
#[test]
fn d_an_old_member_whose_receipt_is_gone_does_not_fail_the_question_unless_it_is_wanted() {
    let gone = |w: &World| {
        let c6 = w.cell(PC, &[("id", n(6))]);
        let mut client = w.db().client();
        client
            .batch_execute(&format!(
                "SET session_replication_role = replica; DELETE FROM receipts WHERE hash IN (SELECT receipt_hash FROM computed_versions WHERE cell_id = '{}')",
                c6.id()
            ))
            .unwrap();
    };
    // (1) No longer wanted.
    let (w, log, truth) = held();
    gone(&w);
    w.publish(&w.cell(INDEX, &[("month", n(3)), ("k", n(2))]), "5", &t(11, 0));
    let e = w.engine();
    for code in 1..=2 {
        let want: i64 = if truth.rows[4].1 == code { truth.rows[4].0 } else { 0 };
        assert_eq!(
            value(&e, &w, MOVEMENT, &[("code", n(code)), ("month", n(3))], None),
            Some(want),
            "movement({code},3): month 3 now lists row 5 only"
        );
    }
    assert_eq!(runs_exact(&log, "pc(6)"), 0, "the member no longer wanted is not run: {:?}", log.lock().unwrap());
    // (2) Still wanted: an error, never a wrong value.
    let (w, _log, _truth) = held();
    gone(&w);
    w.publish(&w.cell(ACCOUNT, &[("id", n(6))]), "2", &t(11, 0));
    let r = w.engine().get(&w.cellref(MOVEMENT, &[("code", n(1)), ("month", n(3))]), None);
    assert!(
        !matches!(r, Ok(Answer::Receipt(_))),
        "a needed version without its receipt is a damaged store: an error, never a value: {r:?}"
    );
}

// ------------------------------------------------------------------------------------------------------------------------ e

/// e. Two levels of given lists (a quarter over a given list of movements): after a write no list holds, every quarter asked again runs
///    nothing; after row 5 changes account, only quarter 1 (which has March) runs.
#[test]
fn e_two_levels_of_given_lists() {
    let log: Log = Arc::default();
    let w = world(&log);
    let e = w.engine();
    let q = |code: i64, qn: i64| w.cellref(QUARTER, &[("code", n(code)), ("q", n(qn))]);
    for code in 1..=2 {
        for qn in 1..=4 {
            e.get(&q(code, qn), None).unwrap();
        }
    }
    clear(&log);
    w.publish(&w.cell(ACCOUNT, &[("id", n(OUTSIDE))]), "1", &t(11, 0));
    let fresh = w.engine();
    for code in 1..=2 {
        for qn in 1..=4 {
            fresh.get(&q(code, qn), None).unwrap();
        }
    }
    for f in ["quarter", "movement", "pa", "pc"] {
        assert_eq!(runs(&log, f), 0, "a write no list holds: runs of {f}: {:?}", log.lock().unwrap());
    }
    w.publish(&w.cell(ACCOUNT, &[("id", n(5))]), "1", &t(11, 1));
    clear(&log);
    for code in 1..=2 {
        for qn in 1..=4 {
            let mut truth = Truth::new();
            truth.rows[4].1 = 1;
            let want: i64 = (3 * qn - 2..=3 * qn).map(|m| truth.movement(code, m)).sum();
            assert_eq!(
                value(&w.engine(), &w, QUARTER, &[("code", n(code)), ("q", n(qn))], None),
                Some(want),
                "quarter({code},{qn})"
            );
        }
    }
    for qn in [2, 3, 4] {
        for code in 1..=2 {
            assert_eq!(runs_exact(&log, &format!("quarter({code},{qn})")), 0, "the quarter {qn} does not run");
        }
    }
}

// ------------------------------------------------------------------------------------------------------------------------ f

/// f. A member proved by equal value only (row 3's amount is recorded again with the same value): the figure above stands (0 runs of the
///    movement and the balance above it), and AFTER that a change of the NEW input is seen (the fault of 0.7.1 must not come back).
#[test]
fn f_a_member_proved_by_equal_value_leaves_the_figure_standing_and_a_later_change_is_seen() {
    let (w, log, mut truth) = held();
    w.publish(&w.cell(AMOUNT, &[("id", n(3))]), "30", &t(11, 0));
    let e = w.engine();
    check_balances(&e, &w, &truth, "f, equal");
    assert_eq!(runs(&log, "movement("), 0, "the figure above stands: {:?}", log.lock().unwrap());
    assert_eq!(runs(&log, "balance("), 0);
    // Now a change of the new input is seen.
    w.publish(&w.cell(AMOUNT, &[("id", n(3))]), "35", &t(12, 0));
    truth.rows[2].0 = 35;
    check_balances(&w.engine(), &w, &truth, "f, a later change");
    check_balances(&e, &w, &truth, "f, a later change, the same engine");
    no_difference(&w, "f");
}

// ------------------------------------------------------------------------------------------------------------------------ g

/// g. A pinned past asof, a what-if over it (a member that depends on the override is evaluated, never proved), and check_figures.
#[test]
fn g_a_past_asof_and_a_whatif_over_it() {
    let (w, _log, truth) = held();
    let past = t(10, 5);
    w.publish(&w.cell(AMOUNT, &[("id", n(3))]), "999", &t(11, 0));
    let e = w.engine();
    // As of the past the answers are those of before the change.
    assert_eq!(
        value(&e, &w, BALANCE, &[("code", n(1)), ("month", n(MONTHS))], Some(&past)),
        Some(truth.balance(1, MONTHS))
    );
    // A what-if over it: the amount of row 3 is 7 in the scenario; the figures that depend on it are evaluated, not proved.
    let mut scenario = truth.clone();
    scenario.rows[2].0 = 7;
    let o = datumesh_engine::Overrides::new().value(w.cellref(AMOUNT, &[("id", n(3))]), num("7"));
    let a = e.whatif(&bal(&w, 2, MONTHS), Some(&past), &o, None).unwrap();
    assert_eq!(a.value.lexical(), scenario.balance(2, MONTHS).to_string());
    no_difference(&w, "g");
}

// ------------------------------------------------------------------------------------------------------------------------ h

/// h. A chain deeper than a small depth limit: the same answer as with a fresh store (an empty store, the same limit).
#[test]
fn h_a_chain_deeper_than_the_depth_limit() {
    let (w, _log, mut truth) = held();
    w.publish(&w.cell(ACCOUNT, &[("id", n(5))]), "1", &t(11, 0));
    truth.rows[4].1 = 1;
    let limited = w.engine_with(|b| b.depth_limit(4));
    let fresh_log: Log = Arc::default();
    let reference = world(&fresh_log);
    reference.publish(&reference.cell(ACCOUNT, &[("id", n(5))]), "1", &t(11, 0));
    let ref_engine = reference.engine_with(|b| b.depth_limit(4));
    for code in 1..=2 {
        for month in 1..=MONTHS {
            let a = value(&limited, &w, BALANCE, &[("code", n(code)), ("month", n(month))], None);
            let b = value(&ref_engine, &reference, BALANCE, &[("code", n(code)), ("month", n(month))], None);
            assert_eq!(a, b, "balance({code},{month}) with a depth limit of 4: as with a fresh store");
        }
    }
}
