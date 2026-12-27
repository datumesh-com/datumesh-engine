//! A receipt is parsed once (tests first; track 1, 25 Dec; test writer's; written before the source; not compiled or run). New hooks
//! (feature native-test): `Engine::receipts_parsed(&self) -> u64`, how many receipts the engine has parsed from the store's bytes since it was
//! built. New read (provisional, provided in the trait): `Inputs::receipt_terms(&mut self, receipt: &str) -> Result<Option<ReceiptTerms>,
//! EvalError>`, `ReceiptTerms { licence: String, signer_host: String }` (#[non_exhaustive]): the licence and the signer's host of a receipt that
//! a read gave; None when the store does not hold it (a figure this question has just signed), and always None from an Inputs that does not
//! offer it. It costs no fuel, is no input and changes no receipt.
//!
//! The world is that of given_members_proved.rs (the index, rows with amounts and accounts, the pointers, the movements and the balance
//! chain), without the run log, and `all` = the balances of the two codes of the last month, so that one question reads everything.
//!
//! a. 12 months, a fresh engine, one cell outside changed, all balances in one question: receipts parsed <= the receipts the store has (an upper
//!    bound of the distinct ones read), default memory; b. the same with `cache_bytes` so small that the parsed receipts of the whole question do
//!    not fit but a few months' lists do (a quarter of it is the receipts' share; an entry counts 2,500 + 3 x the receipt's bytes + 40 for each
//!    input): still <= that and 10 %; c. a native that reads a list of recorded cells and asks `receipt_terms` of every member: the right licence
//!    and signer for each, no parse beyond the distinct receipts, and the receipt of the figure is the same as of one that does not ask; d.
//!    `receipt_terms` of a hash the store does not hold, and of a figure just made in this question: None, no error; e. a receipt whose stored
//!    bytes do not hash to its name (tampered): refused as today; f. the memory never holds more than its share.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::*;
use datumesh_core::Cell;
use datumesh_engine::{Engine, EvalError, Inputs};

const INDEX: &str = "rates.example.org/index";
const AMOUNT: &str = "rates.example.org/amount";
const ACCOUNT: &str = "rates.example.org/account";
const PA: &str = "calc.example.net/pa";
const PC: &str = "calc.example.net/pc";
const MOVEMENT: &str = "calc.example.net/movement";
const BALANCE: &str = "calc.example.net/balance";
const ALL: &str = "calc.example.net/all";
const TERMS: &str = "calc.example.net/terms";
const FRESH_ONE: &str = "calc.example.net/fresh_one";
const NOTHELD: &str = "calc.example.net/notheld";
const MONTHS: i64 = 12;
const OUTSIDE: i64 = 99;

fn ext(rows: i64) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn n(v: i64) -> datumesh_core::Scalar {
    num(&v.to_string())
}

fn arg(c: &Cell, k: &str) -> i64 {
    int(c.args[k].scalar().unwrap()) as i64
}

fn movement_of(i: &mut dyn Inputs, code: i64, month: i64) -> Result<datumesh_core::Scalar, EvalError> {
    let ms = i.read_slice(INDEX, &pattern(&[("month", bound(n(month))), ("k", open())]))?;
    let cells: Vec<datumesh_core::Args> = ms.iter().map(|m| args(&[("id", m.input.value.clone())])).collect();
    let amounts = i.read_slice_at(PA, &pattern(&[("id", open())]), &cells)?;
    let accounts = i.read_slice_at(PC, &pattern(&[("id", open())]), &cells)?;
    let mut total = num("0");
    for a in &amounts {
        if accounts.iter().find(|c| c.args == a.args).map(|c| int(&c.input.value) as i64) == Some(code) {
            total = add(&total, &a.input.value);
        }
    }
    Ok(total)
}

/// `ask_terms`: whether the native `terms` asks `receipt_terms` of the members it reads (the receipt must be the same either way).
fn world(ask_terms: Arc<AtomicBool>) -> World {
    let mut w = World::new();
    w.stored_fn(INDEX, &[("month", &ext(MONTHS)), ("k", &ext(2))]);
    w.stored_fn(AMOUNT, &[("id", &ext(OUTSIDE))]);
    w.stored_fn(ACCOUNT, &[("id", &ext(OUTSIDE + 1))]);
    w.native_fn(PA, &[AMOUNT], &[("id", &ext(OUTSIDE))], |c, i, _| i.read(AMOUNT, &args(&[("id", n(arg(c, "id")))])));
    w.native_fn(PC, &[ACCOUNT], &[("id", &ext(OUTSIDE))], |c, i, _| i.read(ACCOUNT, &args(&[("id", n(arg(c, "id")))])));
    w.native_fn(MOVEMENT, &[INDEX, PA, PC], &[("code", &ext(2)), ("month", &ext(MONTHS))], |c, i, _| {
        movement_of(i, arg(c, "code"), arg(c, "month"))
    });
    w.native_fn(BALANCE, &[BALANCE, MOVEMENT], &[("code", &ext(2)), ("month", &ext(MONTHS))], |c, i, _| {
        let (code, month) = (arg(c, "code"), arg(c, "month"));
        let below =
            if month <= 1 { num("0") } else { i.read(BALANCE, &args(&[("code", n(code)), ("month", n(month - 1))]))? };
        Ok(add(&below, &i.read(MOVEMENT, &args(&[("code", n(code)), ("month", n(month))]))?))
    });
    w.native_fn(ALL, &[BALANCE], &[], |_, i, _| {
        let a = i.read(BALANCE, &args(&[("code", n(1)), ("month", n(MONTHS))]))?;
        let b = i.read(BALANCE, &args(&[("code", n(2)), ("month", n(MONTHS))]))?;
        Ok(add(&a, &b))
    });
    // c: reads the index list and (if asked to) the terms of every member, checking each against what the recorded rows carry.
    let ask = ask_terms.clone();
    w.native_fn(TERMS, &[INDEX], &[], move |_, i, _| {
        let ms = i.read_slice(INDEX, &pattern(&[("month", open()), ("k", open())]))?;
        if ask.load(Ordering::SeqCst) {
            for m in &ms {
                match i.receipt_terms(&m.input.receipt_hash)? {
                    Some(t) => {
                        if t.licence != "CC-BY-4.0" || t.signer_host != RATES {
                            return Err(EvalError::Runtime(format!(
                                "wrong terms for a member: {} {}",
                                t.licence, t.signer_host
                            )));
                        }
                    }
                    None => return Err(EvalError::Runtime("no terms for a stored member".into())),
                }
            }
        }
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    // d: a hash the store does not hold, and a figure made in this very question.
    w.native_fn(FRESH_ONE, &[], &[], |_, _, _| Ok(num("1")));
    w.native_fn(NOTHELD, &[FRESH_ONE], &[], |_, i, _| {
        let unknown = i.receipt_terms(&"0".repeat(64))?;
        // The figure made in this very question: its Input carries the receipt hash after the read, and the store does not hold it yet.
        let made = i.read_cell(FRESH_ONE, &args(&[]))?;
        let just_made = i.receipt_terms(&made.receipt_hash)?;
        Ok(num(if unknown.is_none() && just_made.is_none() { "1" } else { "0" }))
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
    for id in 1..=2 * MONTHS {
        w.publish(&w.cell(AMOUNT, &[("id", n(id))]), &(10 * id).to_string(), &t(10, 1));
        w.publish(&w.cell(ACCOUNT, &[("id", n(id))]), &(1 + id % 2).to_string(), &t(10, 2));
    }
    w
}

fn plain() -> World {
    world(Arc::new(AtomicBool::new(false)))
}

/// A fresh engine on the same store, with `cache_bytes` when given.
fn fresh(w: &World, kept: Option<usize>) -> Arc<Engine> {
    w.engine_with(|b| match kept {
        Some(k) => b.cache_bytes(k),
        None => b,
    })
}

/// Holds everything, then one cell outside every list changes: the state of a question after one changed cell.
fn after_one_change() -> World {
    let w = plain();
    w.engine().get(&w.cellref(ALL, &[]), None).unwrap();
    w.publish(&w.cell(ACCOUNT, &[("id", n(OUTSIDE))]), "1", &t(11, 0));
    w
}

fn all_ref(w: &World) -> datumesh_core::CellRef {
    w.cellref(ALL, &[])
}

/// a. All balances in one question: receipts parsed <= the receipts the store has (an upper bound of the distinct ones read).
#[test]
fn a_each_receipt_is_parsed_once_in_a_question() {
    let w = after_one_change();
    let e = fresh(&w, None);
    e.get(&all_ref(&w), None).unwrap();
    let stored = w.db().count("receipts") as u64;
    let parsed = e.receipts_parsed();
    eprintln!("receipts_parsed_once: a: parsed {parsed}, the store holds {stored}");
    assert!(parsed <= stored, "no receipt is parsed twice: {parsed} parsed, {stored} in the store");
}

/// b. The same with a memory so small that the question's receipts do not all fit: at most 10 % beyond.
#[test]
fn b_a_small_memory_does_not_make_the_engine_parse_again() {
    let w = after_one_change();
    let e = fresh(&w, Some(400_000));
    e.get(&all_ref(&w), None).unwrap();
    let stored = w.db().count("receipts") as u64;
    let parsed = e.receipts_parsed();
    eprintln!("receipts_parsed_once: b: parsed {parsed}, the store holds {stored}");
    assert!(parsed <= stored + stored / 10, "a small memory: {parsed} parsed, {stored} in the store, and 10 %");
}

/// c. A native that asks `receipt_terms` of every member of a list it reads: the right terms for each, no parse beyond the distinct receipts,
///    and the figure's receipt is the same as of a function that does not ask.
#[test]
fn c_asking_for_the_terms_parses_nothing_more_and_changes_no_receipt() {
    let asking = world(Arc::new(AtomicBool::new(true)));
    let not_asking = world(Arc::new(AtomicBool::new(false)));
    let (e1, e2) = (asking.engine(), not_asking.engine());
    let r1 = e1.get(&asking.cellref(TERMS, &[]), None).expect("every member's terms are right: no runtime error");
    let r2 = e2.get(&not_asking.cellref(TERMS, &[]), None).unwrap();
    assert_eq!(bytes_of(&r1), bytes_of(&r2), "the receipt is the same as that of a function that does not ask");
    let stored = asking.db().count("receipts") as u64;
    assert!(
        e1.receipts_parsed() <= stored,
        "no parse beyond the distinct receipts: {} for {stored}",
        e1.receipts_parsed()
    );
}

/// d. `receipt_terms` of a hash the store does not hold, and of a figure just made in this question (read with `read_cell`, whose Input carries
///    the receipt hash after the read): None, no error.
#[test]
fn d_unknown_and_just_made_receipts_have_no_terms_and_no_error() {
    let w = plain();
    let e = w.engine();
    let r = e.get(&w.cellref(NOTHELD, &[]), None).expect("no error");
    assert_eq!(receipt_of(&r).value(), &num("1"), "the unknown hash and the figure just made have no terms");
}

/// e. A receipt whose stored bytes do not hash to its name: refused as today (nothing here changes the trust).
#[test]
fn e_a_tampered_receipt_is_refused_as_today() {
    let w = plain();
    let amount = w.cell(AMOUNT, &[("id", n(3))]);
    let hash: String = w
        .db()
        .client()
        .query_one("SELECT receipt_hash FROM versions WHERE cell_id = $1", &[&amount.id()])
        .map(|r| r.get(0))
        .unwrap();
    let mut c = w.db().client();
    c.batch_execute(&format!(
        "SET session_replication_role = replica; ALTER TABLE receipts DROP CONSTRAINT receipts_asof_is_the_receipts; UPDATE receipts SET bytes = overlay(bytes placing '\\x20'::bytea from 10 for 1) WHERE hash = '{hash}'"
    ))
    .unwrap();
    let r = w.engine().get(&w.cellref(PA, &[("id", n(3))]), None);
    assert!(!matches!(r, Ok(datumesh_engine::Answer::Receipt(_))), "refused as today: {r:?}");
}

/// f. The memory never holds more than its share: with many receipts and a small `cache_bytes` the memo's bytes stay within it.
#[test]
fn f_the_memory_never_holds_more_than_its_share() {
    let w = after_one_change();
    let e = fresh(&w, Some(400_000));
    e.get(&all_ref(&w), None).unwrap();
    assert!(e.memo_stats().bytes <= 400_000, "the memo holds {} bytes of 400,000", e.memo_stats().bytes);
}
