//! The checks beside a figure (provisional; SPEC 16.10): the hard cases of BRIEF-checks.md that are the engine's, one by one. The
//! world, the oracle and the home are `common/checks_support.rs`; the random walk is `checks_walk.rs`.
//!
//! Every case is played three times, each time in a world of its own: a long-lived engine, one with memory 0 and a fresh one are asked
//! on the same store, with another one first; in the third the runtime does not say which bodies may catch a fault. Half of
//! them are asked for the checks before the figure. Every expected number is stated by hand AND worked out by the oracle, which
//! runs every body again from the recorded versions.
//!
//! The careless walk these cases are made against follows the receipt hashes in `inputs`: a figure kept because its value came out
//! equal names what it read before. So in most of them the figure keeps its value while its way changes, it is asked from two
//! above, and it is asked before anything below it is.

#[path = "common/checks_support.rs"]
mod checks_support;
mod common;

use std::collections::BTreeSet;

use checks_support::*;
use common::*;
use datumesh_core::Fault;
use datumesh_engine::{Answer, Engine, EngineError, EvalError, Figure};

const ONE: Given = &[("account", 1)];
const CHOSEN: &str = "calc.example.net/chosen";
const UP: &str = "calc.example.net/up";
const UP2: &str = "calc.example.net/up2";

fn movement(i: &mut dyn Src, account: i64, day: i64) -> Result<i64, EvalError> {
    read(i, MOVEMENT, &[("account", account), ("day", day)])
}

/// `up` and `up2`, one and two above the figure `of` of an account.
fn above(h: &mut Home, of: &'static str) {
    h.figure(UP, &["account"], "", &[of], move |a, i| i.one(of, &[("account", a["account"])], How::Name));
    h.figure(UP2, &["account"], "", &[UP], |a, i| i.one(UP, &[("account", a["account"])], How::Name));
}

/// `chosen` = `if side = 1 then movement of day 1 else movement of day 2`, with two figures above it.
fn chosen(h: &mut Home) {
    h.figure(CHOSEN, &["account"], "", &[SIDE, MOVEMENT], |a, i| {
        let side = read(i, SIDE, &[("account", a["account"])])?;
        Ok(V::N(movement(i, a["account"], if side == 1 { 1 } else { 2 })?))
    });
    above(h, CHOSEN);
}

/// Binds the ledger again, from now on, with one recorded check more and these `checked_by`.
fn ledger_again(h: &mut Home, more: (&str, &String), by: &[(&str, &[&str])]) {
    let methods: Vec<(String, String)> =
        h.m.class_at(L, NOW).unwrap().methods.iter().map(|(m, (hash, _))| (m.clone(), hash.clone())).collect();
    let mut own: Vec<(&str, &String)> = methods.iter().map(|(m, hash)| (m.as_str(), hash)).collect();
    own.push(more);
    let tx = h.tick();
    h.class(L, None, &["account"], &own, by, &tx);
}

const D1: Given = &[("account", 1), ("day", 1)];

// ---- 1. A figure kept across a change below it: its way is today's -----------------------------------------------------------

/// The figure sums the days that are put in group 7. Day 1 leaves the group and day 2 comes in with the same amount: the figure and
/// the two above it keep their receipts, which name day 1. Day 1 agrees with the bank and day 2 does not.
#[test]
fn c01_a_figure_kept_while_its_rows_change_places() {
    each(|h| {
        let f = "calc.example.net/group";
        h.figure(f, &["account"], "", &[PICKED, MOVEMENT], |a, i| {
            let account = [("account", a["account"])];
            let days = i.found(PICKED, &account, "day", &V::N(7))?;
            Ok(V::N(total(&i.at_keys(MOVEMENT, &account, "day", &days)?)))
        });
        above(h, f);
        h.days(1, &[(100, Some(100)), (100, Some(150))]);
        h.row(PICKED, 1, 1, 7);
        let before = h.row(PICKED, 1, 2, 0);
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "day 1 is in the group");
        h.row(PICKED, 1, 1, 0);
        h.row(PICKED, 1, 2, 7);
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 2)], "day 2 took its place");
        h.say(UP2, ONE, Some(&before), [1, 0, 0, 0], &[], "as of before it is day 1 still");
        // The walk may not be taken from the answer before: both are asked again, and the way changes once more.
        h.row(PICKED, 1, 1, 7);
        h.row(MOVED, 1, 1, 0);
        h.row(MOVED, 1, 2, 100);
        h.say(UP2, ONE, None, [0, 0, 2, 0], &[day(1, 1), day(1, 2)], "both, and the sum is 100 as ever");
        h.row(PICKED, 1, 1, 0);
        h.row(PICKED, 1, 2, 0);
        h.say(UP2, ONE, None, [0; 4], &[], "none: no check, and everything was looked at");
    });
}

/// Nothing of the figure changes, only what its check compares it with. A walk or its answer that is kept with the figure misses it.
#[test]
fn c01_only_the_other_source_changes() {
    each(|h| {
        above(h, "calc.example.net/first_two");
        h.figure("calc.example.net/first_two", &["account"], "", &[BALANCE], |a, i| {
            i.one(BALANCE, &[("account", a["account"]), ("to", 2)], How::Name)
        });
        h.days(1, &[(100, Some(100)), (200, None)]);
        h.say(UP2, ONE, None, [1, 0, 0, 1], &[], "day 2 has no statement");
        let e = h.long.clone();
        let receipt = bytes_of(&e.get(&h.cellref(UP2, ONE), None).unwrap());
        let then = h.row(BANK, 1, 2, 201);
        h.say(UP2, ONE, None, [1, 0, 1, 0], &[day(1, 2)], "the statement has come, and differs");
        h.row(NOTED, 1, 2, -1);
        h.say(UP2, ONE, None, [1, 1, 0, 0], &[], "explained");
        h.row(BANK, 1, 2, 202);
        h.say(UP2, ONE, None, [1, 0, 1, 0], &[day(1, 2)], "another difference than the one explained");
        h.row(BANK, 1, 2, 200);
        h.say(UP2, ONE, None, [2, 0, 0, 0], &[], "and mended");
        h.say(UP2, ONE, Some(&then), [1, 0, 1, 0], &[day(1, 2)], "as of then");
        assert_eq!(
            bytes_of(&e.get(&h.cellref(UP2, ONE), None).unwrap()),
            receipt,
            "the figure's receipt is the one it had"
        );
    });
}

/// A cell on the way is recorded again with the same value: everything above is kept, and the way goes through it still.
#[test]
fn c01_the_same_value_again() {
    each(|h| {
        chosen(h);
        h.put(SIDE, ONE, V::N(1));
        h.days(1, &[(100, Some(90)), (100, Some(100))]);
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 1)], "held");
        h.row(MOVED, 1, 1, 100);
        h.put(SIDE, ONE, V::N(1));
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 1)], "recorded again");
        h.row(BANK, 1, 1, 100);
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "and then the bank");
    });
}

// ---- 2. A chosen side that changes while its value stays -------------------------------------------------------------------------

#[test]
fn c02_the_other_side_with_the_same_value() {
    each(|h| {
        chosen(h);
        h.put(SIDE, ONE, V::N(1));
        h.days(1, &[(100, Some(100)), (100, Some(150))]);
        let held = tx_of(h.k);
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "side 1");
        let two = h.put(SIDE, ONE, V::N(2));
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 2)], "side 2, the same 100");
        // Another value of the side, and the same branch: the receipt that is kept names neither.
        h.put(SIDE, ONE, V::N(3));
        h.say(UP, ONE, None, [0, 0, 1, 0], &[day(1, 2)], "side 3 reads day 2 as well");
        h.put(SIDE, ONE, V::N(1));
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "back on side 1");
        h.say(UP2, ONE, Some(&two), [0, 0, 1, 0], &[day(1, 2)], "as of side 2");
        h.say(UP2, ONE, Some(&held), [1, 0, 0, 0], &[], "as of side 1, the first time");
        // The side that is not read any more may break without anybody being told of it.
        h.row(BANK, 1, 2, 7);
        h.row(MOVED, 1, 2, 9);
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "day 2 is not on the way");
    });
}

// ---- 3. A cell that failed and was caught ----------------------------------------------------------------------------------------

const TENTH: &str = "calc.example.net/tenth";
const CAUGHT: &str = "calc.example.net/caught";

/// `tenth` = 10 / movement of the day; `caught` = the sum of the tenths of the days 1 to 3, or 7 when one has no value.
fn caught(h: &mut Home) {
    h.figure(TENTH, &["account", "day"], "", &[MOVEMENT], |a, i| match movement(i, a["account"], a["day"])? {
        0 => Err(EvalError::Fault(Fault::DivZero)),
        m => Ok(V::N(10 / m)),
    });
    h.figure(CAUGHT, &["account"], "#catch", &[TENTH], |a, i| {
        let list = i.list(TENTH, &[("account", a["account"])], "day", (1, 3)).map(|ms| total(&ms));
        Ok(V::N(otherwise(list, 7)?))
    });
    above(h, CAUGHT);
}

/// The receipt of `caught` names no input at all. On its way are the days up to the first that has no value: day 3 is not read.
#[test]
fn c03_a_fault_that_was_caught() {
    each(|h| {
        caught(h);
        h.days(1, &[(5, Some(5)), (0, Some(3)), (10, Some(11))]);
        h.say(UP2, ONE, None, [1, 0, 1, 0], &[day(1, 2)], "day 2 fails, 7 is given, and day 3 is not looked at");
        h.row(BANK, 1, 2, 0);
        h.say(UP2, ONE, None, [2, 0, 0, 0], &[], "only a check below what failed changed");
        // The figure stays 7, nothing is caught any more, and day 3 has come in.
        let then = tx_of(h.k);
        h.row(MOVED, 1, 2, 2);
        h.row(MOVED, 1, 1, 10);
        h.say(UP2, ONE, None, [0, 0, 3, 0], &[day(1, 1), day(1, 2), day(1, 3)], "1 + 5 + 1 = 7, without a fault");
        h.row(MOVED, 1, 1, 0);
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 1)], "day 1 fails: the others are not read");
        h.say(UP2, ONE, Some(&then), [2, 0, 0, 0], &[], "as of then");
    });
}

/// A recorded row that is missing below a list ends it as well, and what was read until then is on the way.
#[test]
fn c03_a_missing_row_that_was_caught() {
    each(|h| {
        caught(h);
        h.days(1, &[(5, Some(6))]);
        h.say(
            UP,
            ONE,
            None,
            [0, 0, 1, 1],
            &[day(1, 1)],
            "day 2 is not recorded: its movement is read, its check has no value",
        );
        h.row(MOVED, 1, 2, 0);
        h.row(BANK, 1, 2, 0);
        h.say(UP, ONE, None, [1, 0, 1, 0], &[day(1, 1)], "it is 0 now, and fails for another reason: 7 all the same");
    });
}

// ---- 4. The same check by two ways, once -------------------------------------------------------------------------------------------

#[test]
fn c04_each_check_counts_once() {
    each(|h| {
        let f = "calc.example.net/twice";
        h.figure(f, &["account"], "", &[BALANCE, MOVEMENT], |a, i| {
            let account = a["account"];
            let sum = read(i, BALANCE, &[("account", account), ("to", 3)])?;
            Ok(V::N(sum + movement(i, account, 3)? + movement(i, account, 3)?))
        });
        h.days(1, &[(1, Some(1)), (2, None), (3, Some(4))]);
        h.say(f, ONE, None, [1, 0, 1, 1], &[day(1, 3)], "day 3 by the balance, and twice directly");
        // One recorded check for the whole account, of both methods: one cell for every day and for the balance.
        let signed = h.stored("rates.example.org/ledger/signed", &["account"], true);
        ledger_again(h, ("signed", &signed), &[("movement", &["bank_agrees", "signed"]), ("balance", &["signed"])]);
        h.say(f, ONE, None, [1, 0, 1, 2], &[day(1, 3)], "signed is there once, without a word");
        h.put("rates.example.org/ledger/signed", ONE, w("not_agreed"));
        let not_signed = call("rates.example.org/ledger/signed", ONE);
        h.say(f, ONE, None, [1, 0, 2, 1], &[day(1, 3), not_signed], "and with one, once");
    });
}

// ---- 5. An override answers for the parent's cell ------------------------------------------------------------------------------------

const S: &str = "rates.example.org/tax_ledger";
const S_MOVEMENT: &str = "rates.example.org/tax_ledger/movement";
const S_AGREES: &str = "rates.example.org/tax_ledger/bank_agrees";
const S_TAX: &str = "rates.example.org/tax_ledger/tax";
const S_FILED: &str = "rates.example.org/tax_ledger/filed";

/// `tax_ledger`, built on `ledger`: its movement is the parent's (by `super`, `back` days earlier) and the tax recorded for the day;
/// `bank_agrees` is rebuilt for it; it adds the recorded check `filed`. Returns the hash of its movement.
fn tax_ledger(h: &mut Home, back: i64, marks: &str, tx: &str) -> String {
    let both = ["account", "day"];
    let parent = h.m.hash_of(MOVEMENT, tx).unwrap().clone();
    let tax = h.stored(S_TAX, &both, false);
    let filed = h.stored(S_FILED, &both, true);
    let moved = h.formula(S_MOVEMENT, &both, marks, &[MOVEMENT, S_TAX], move |a, i| {
        let (account, day) = (a["account"], a["day"]);
        let of = i.one(MOVEMENT, &[("account", account), ("day", day - back)], How::Pin(&parent))?.n();
        Ok(V::N(of + total(&i.list(S_TAX, &[("account", account)], "day", (day, day))?)))
    });
    let agree =
        h.check(S_AGREES, &both, "", &[S_MOVEMENT, BANK, NOTED], |a, i| agrees(i, S_MOVEMENT, a["account"], a["day"]));
    let own = [("movement", &moved), ("bank_agrees", &agree), ("tax", &tax), ("filed", &filed)];
    h.class(S, Some(L), &["account"], &own, &[("movement", &["filed"])], tx);
    moved
}

fn of_day(f: &str, account: i64, day: i64) -> String {
    call(f, &[("account", account), ("day", day)])
}

/// The parent's 100 does not agree with the bank's 110; the override adds 10 of tax and does. Read directly as well, before the
/// override or after it, the parent's cell has its own check on that way.
#[test]
fn c05_an_override_answers_for_the_cell_it_corrects() {
    each(|h| {
        tax_ledger(h, 0, "", BIND_TX);
        for (name, parent_first) in [("calc.example.net/both_a", true), ("calc.example.net/both_b", false)] {
            h.figure(name, &["account"], "", &[MOVEMENT, S_MOVEMENT], move |a, i| {
                let mut names = [MOVEMENT, S_MOVEMENT];
                if !parent_first {
                    names.reverse();
                }
                let a = [("account", a["account"]), ("day", 1)];
                Ok(V::N(read(i, names[0], &a)? + read(i, names[1], &a)?))
            });
        }
        h.days(1, &[(100, Some(110))]);
        h.row(S_TAX, 1, 1, 10);
        h.say(S_MOVEMENT, D1, None, [1, 0, 0, 1], &[], "its own two checks; filed has no word yet");
        h.put(S_FILED, D1, w("explained"));
        h.say(S_MOVEMENT, D1, None, [1, 1, 0, 0], &[], "and not the parent's");
        for f in ["calc.example.net/both_a", "calc.example.net/both_b"] {
            h.say(f, ONE, None, [1, 1, 1, 0], &[day(1, 1)], "the parent's cell is read directly too");
        }
        h.say(MOVEMENT, D1, None, [0, 0, 1, 0], &[day(1, 1)], "the parent's own figure");
        h.row(S_TAX, 1, 1, 11);
        h.say(
            S_MOVEMENT,
            D1,
            None,
            [0, 1, 1, 0],
            &[of_day(S_AGREES, 1, 1)],
            "still not the bank's: the class's own check says it",
        );
    });
}

/// `super` for another day is another figure: its check counts. And what lies below the parent's cell counts in any case.
#[test]
fn c05_super_of_another_day() {
    each(|h| {
        tax_ledger(h, 1, "", BIND_TX);
        h.days(1, &[(100, Some(110)), (0, Some(110))]);
        let d2: Given = &[("account", 1), ("day", 2)];
        h.row(S_TAX, 1, 2, 10);
        h.put(S_FILED, d2, w("agreed"));
        h.say(S_MOVEMENT, d2, None, [2, 0, 1, 0], &[day(1, 1)], "day 1 of the parent");
    });
}

/// An override of an override: the last one answers for both. Its class is bound again with another function: the old one, read by
/// its pin, is no method of the class any more, so it answers for nothing.
#[test]
fn c05_two_levels_and_a_class_that_moved_on() {
    each(|h| {
        let first = tax_ledger(h, 0, "", BIND_TX);
        let (t_class, t_movement) = ("rates.example.org/third_ledger", "rates.example.org/third_ledger/movement");
        let super_ = first.clone();
        let both = ["account", "day"];
        let third = h.formula(t_movement, &both, "", &[S_MOVEMENT], move |a, i| {
            i.one(S_MOVEMENT, &[("account", a["account"]), ("day", a["day"])], How::Pin(&super_))
        });
        let agree =
            h.check("rates.example.org/third_ledger/bank_agrees", &both, "", &[t_movement, BANK, NOTED], |a, i| {
                agrees(i, "rates.example.org/third_ledger/movement", a["account"], a["day"])
            });
        h.class(t_class, Some(S), &["account"], &[("movement", &third), ("bank_agrees", &agree)], &[], BIND_TX);
        let pin = first.clone();
        h.figure("calc.example.net/old", &["account"], "", &[S_MOVEMENT], move |a, i| {
            i.one(S_MOVEMENT, &[("account", a["account"]), ("day", 1)], How::Pin(&pin))
        });
        h.days(1, &[(100, Some(110))]);
        h.row(S_TAX, 1, 1, 10);
        h.put(S_FILED, D1, w("agreed"));
        // `filed` is inherited: the one cell of tax_ledger, for its movement and for the third's.
        h.say(t_movement, D1, None, [2, 0, 0, 0], &[], "the last one answers for both");
        h.say("calc.example.net/old", ONE, None, [2, 0, 0, 0], &[], "the pinned function is the class's");
        let before = tx_of(h.k);
        let tx = h.tick();
        tax_ledger(h, 0, "again", &tx);
        // The class has a new recorded `filed` of the same hash, so the same cell; its movement is another function.
        h.say(
            "calc.example.net/old",
            ONE,
            None,
            [0, 0, 1, 0],
            &[day(1, 1)],
            "no method now: the parent's check counts",
        );
        h.say("calc.example.net/old", ONE, Some(&before), [2, 0, 0, 0], &[], "as of before it was");
    });
}

/// The parent is bound anew with one check more, and the subclass is not defined again: the class it names as its parent has no name
/// bound to it, so the check it inherits cannot be read. It is not checked, and is not the parent's own cell of today. Defined
/// again, the subclass has it back, and the new one too (16.3, 16.10).
#[test]
fn c05_a_parent_bound_anew() {
    let (signed_of, stamped_of) = ("rates.example.org/ledger/signed", "rates.example.org/ledger/stamped");
    each(|h| {
        let signed = h.stored(signed_of, &["account"], true);
        ledger_again(h, ("signed", &signed), &[("movement", &["bank_agrees", "signed"])]);
        let tx = h.tick();
        tax_ledger(h, 0, "", &tx);
        let both = "calc.example.net/parent_and_child";
        h.figure(both, &["account"], "", &[MOVEMENT, S_MOVEMENT], |a, i| {
            let a = [("account", a["account"]), ("day", 1)];
            Ok(V::N(read(i, S_MOVEMENT, &a)? + read(i, MOVEMENT, &a)?))
        });
        h.days(1, &[(100, Some(110))]);
        h.row(S_TAX, 1, 1, 10);
        h.put(S_FILED, D1, w("agreed"));
        h.put(signed_of, ONE, w("agreed"));
        let not = [day(1, 1)];
        h.say(S_MOVEMENT, D1, None, [3, 0, 0, 0], &[], "its own two, and the one it inherits");
        h.say(both, ONE, None, [3, 0, 1, 0], &not, "signed is one cell for both");
        let before = tx_of(h.k);
        let stamped = h.stored(stamped_of, &["account"], true);
        ledger_again(h, ("stamped", &stamped), &[("movement", &["bank_agrees", "signed", "stamped"])]);
        h.put(stamped_of, ONE, w("explained"));
        h.say(S_MOVEMENT, D1, None, [2, 0, 0, 1], &[], "the inherited one cannot be read");
        h.say(MOVEMENT, D1, None, [1, 1, 1, 0], &not, "the parent has all of its own");
        h.say(both, ONE, None, [3, 1, 1, 1], &not, "signed of the parent, and one that cannot be read");
        h.say(S_MOVEMENT, D1, Some(&before), [3, 0, 0, 0], &[], "as of before it could");
        let tx = h.tick();
        tax_ledger(h, 0, "", &tx);
        h.say(S_MOVEMENT, D1, None, [3, 1, 0, 0], &[], "defined again, with the new one");
        h.say(both, ONE, None, [3, 1, 1, 0], &not, "and each is one cell again");
    });
}

// ---- 6. A check that reads the figure it checks ------------------------------------------------------------------------------------

/// `bank_agrees` reads `movement`, which it checks: no circle. Asked for itself it is a figure as any other. What a check reads is not
/// followed: a check of the check, and the checks of the other source, are on no figure's way because a check reads them.
#[test]
fn c06_a_check_that_reads_its_figure_and_has_a_check() {
    each(|h| {
        let word = "rates.example.org/ledger/looked_at";
        let looked = h.stored(word, &["account", "day"], true);
        ledger_again(
            h,
            ("looked_at", &looked),
            &[("movement", &["bank_agrees"]), ("bank", &["looked_at"]), ("bank_agrees", &["looked_at"])],
        );
        h.days(1, &[(100, Some(100))]);
        h.put(word, D1, w("not_agreed"));
        h.say(MOVEMENT, D1, None, [1, 0, 0, 0], &[], "looked_at checks the check, and is not on the way");
        h.say(
            AGREES,
            D1,
            None,
            [1, 0, 1, 0],
            &[of_day(word, 1, 1)],
            "asked for itself: the figure it reads, itself, and the bank",
        );
        h.say(BANK, D1, None, [0, 0, 1, 0], &[of_day(word, 1, 1)], "a recorded figure with a check");
    });
}

// ---- 7 and 8. A class bound again ----------------------------------------------------------------------------------------------------

const C: &str = "rates.example.org/book";
const C_IN: &str = "rates.example.org/book/entered";
const C_VALUE: &str = "rates.example.org/book/value";
const C_SAID: &str = "rates.example.org/book/said";
const N1: Given = &[("n", 1)];

/// `book` (key n): `value` = what was entered, and a recorded word; without a check from BIND_TX on. Returns the hashes.
fn book(h: &mut Home) -> [String; 3] {
    let entered = h.stored(C_IN, &["n"], false);
    let said = h.stored(C_SAID, &["n"], true);
    let value = h.formula(C_VALUE, &["n"], "", &[C_IN], |a, i| i.one(C_IN, &[("n", a["n"])], How::Name));
    h.class(C, None, &["n"], &[("entered", &entered), ("said", &said), ("value", &value)], &[], BIND_TX);
    let f = "calc.example.net/of_book";
    h.figure(f, &["n"], "", &[C_VALUE], |a, i| i.one(C_VALUE, &[("n", a["n"])], How::Name));
    [entered, said, value]
}

#[test]
fn c07_a_check_added_to_the_class_later() {
    each(|h| {
        let [entered, said, value] = book(h);
        let of = "calc.example.net/of_book";
        h.put(C_IN, N1, V::N(5));
        h.put(C_SAID, N1, w("not_agreed"));
        let before = tx_of(h.k);
        h.say(of, N1, None, [0; 4], &[], "the class has no check");
        let tx = h.tick();
        let own = [("entered", &entered), ("said", &said), ("value", &value)];
        h.class(C, None, &["n"], &own, &[("value", &["said"])], &tx);
        let said_of = call(C_SAID, N1);
        h.say(
            of,
            N1,
            None,
            [0, 0, 1, 0],
            std::slice::from_ref(&said_of),
            "it has one now, and nothing of the figure changed",
        );
        h.say(of, N1, Some(&before), [0; 4], &[], "as of before it had none");
        h.say(of, N1, Some(&tx), [0, 0, 1, 0], std::slice::from_ref(&said_of), "as of that very instant it has");
        h.put(C_SAID, N1, w("agreed"));
        h.say(of, N1, None, [1, 0, 0, 0], &[], "the word of now");
        h.say(of, N1, Some(&tx), [0, 0, 1, 0], &[said_of], "and that of then");
        let tx = h.tick();
        h.class(C, None, &["n"], &own, &[], &tx);
        h.say(of, N1, None, [0; 4], &[], "and taken away again");
    });
}

/// The method is bound to another function that gives the same value: the figure above keeps the receipt that names the old cell,
/// whose function is no method of the class any more. A walk by the cells of that receipt finds no check at all.
#[test]
fn c08_the_figures_function_is_replaced() {
    each(|h| {
        let [entered, said, value] = book(h);
        let of = "calc.example.net/of_book";
        h.figure("calc.example.net/of_of", &["n"], "", &[of], move |a, i| i.one(of, &[("n", a["n"])], How::Name));
        let tx = h.tick();
        h.class(
            C,
            None,
            &["n"],
            &[("entered", &entered), ("said", &said), ("value", &value)],
            &[("value", &["said"])],
            &tx,
        );
        h.put(C_IN, N1, V::N(5));
        h.put(C_SAID, N1, w("not_agreed"));
        let said_of = [call(C_SAID, N1)];
        let up = "calc.example.net/of_of";
        h.say(up, N1, None, [0, 0, 1, 0], &said_of, "the first function");
        let before = tx_of(h.k);
        let again = h.formula(C_VALUE, &["n"], "again", &[C_IN], |a, i| i.one(C_IN, &[("n", a["n"])], How::Name));
        let tx = h.tick();
        let own = [("entered", &entered), ("said", &said), ("value", &again)];
        h.class(C, None, &["n"], &own, &[("value", &["said"])], &tx);
        h.say(up, N1, None, [0, 0, 1, 0], &said_of, "another function, the same value");
        h.say(up, N1, Some(&before), [0, 0, 1, 0], &said_of, "as of before");
    });
}

/// The counts of the one check of `book`, and its call when it does not agree.
fn one_word(place: usize) -> ([u64; 4], Vec<String>) {
    let mut n = [0; 4];
    n[place] = 1;
    (n, if place == 2 { vec![call(C_SAID, N1)] } else { vec![] })
}

/// The check is bound to another function: a computed one in the place of a recorded one, and then another computed one.
#[test]
fn c08_the_checks_function_is_replaced() {
    each(|h| {
        let [entered, said, value] = book(h);
        let of = "calc.example.net/of_book";
        let by: &[(&str, &[&str])] = &[("value", &["said"])];
        let tx = h.tick();
        h.class(C, None, &["n"], &[("entered", &entered), ("said", &said), ("value", &value)], by, &tx);
        h.put(C_IN, N1, V::N(5));
        let recorded = h.put(C_SAID, N1, w("agreed"));
        h.say(of, N1, None, [1, 0, 0, 0], &[], "the recorded word");
        let mut then = vec![(recorded, 0)];
        for (most, place) in [(4, 2), (5, 0)] {
            let small = h.check(C_SAID, &["n"], &format!("at most {most}"), &[C_VALUE], move |a, i| {
                let v = read(i, C_VALUE, &[("n", a["n"])])?;
                Ok(w(if v <= most { "agreed" } else { "not_agreed" }))
            });
            let tx = h.tick();
            h.class(C, None, &["n"], &[("entered", &entered), ("said", &small), ("value", &value)], by, &tx);
            let (n, first) = one_word(place);
            h.say(of, N1, None, n, &first, "the check of now");
            then.push((tx, place));
        }
        for (tx, place) in then {
            let (n, first) = one_word(place);
            h.say(of, N1, Some(&tx), n, &first, "the check of that instant");
        }
    });
}

// ---- 9. The numbers of the design ------------------------------------------------------------------------------------------------------

/// 2,200 days: three do not agree, one is explained, 40 have no statement. Then the explained difference changes, and then the
/// three are mended. The balance is the same throughout.
#[test]
fn c09_two_thousand_two_hundred_days() {
    let mut h = Home::new(0, false);
    let (not, explained) = ([31, 701, 2151], 1201);
    for d in 1..=2200 {
        h.row(MOVED, 1, d, d);
        // Forty without a statement: 50, 100, ..., 2000.
        if d % 50 != 0 || d > 2000 {
            h.row(BANK, 1, d, if not.contains(&d) || d == explained { d + 1 } else { d });
        }
    }
    h.row(NOTED, 1, explained, -1);
    let f: Given = &[("account", 1), ("to", 2200)];
    // In the order of the text of the calls.
    let three = [day(1, 2151), day(1, 31), day(1, 701)];
    h.say(BALANCE, f, None, [2156, 1, 3, 40], &three, "the numbers of the design");
    let ask = |h: &Home, n: [u64; 4], first: &[String], what: &str| {
        for (who, e) in [("the long-lived engine", h.long.clone()), ("a fresh engine", h.engine_with(|b| b))] {
            let c = engine_checks(&e, &h.cellref(BALANCE, f), None, &anyone, ALL).unwrap();
            assert_eq!(Said::of(&c), Said { n, first: first.to_vec(), unfinished: false }, "{what}: {who}");
            assert_eq!(c.status().as_str(), if n[2] > 0 { "not_agreed" } else { "not_checked" }, "{what}: {who}");
        }
    };
    h.row(BANK, 1, explained, explained + 2);
    let four = [day(1, 1201), day(1, 2151), day(1, 31), day(1, 701)];
    ask(&h, [2156, 0, 4, 40], &four, "the note was for a difference of 1");
    h.row(NOTED, 1, explained, -2);
    for d in not {
        h.row(BANK, 1, d, d);
    }
    ask(&h, [2159, 1, 0, 40], &[], "mended, and noted again");
}

/// Twelve do not agree: all are counted, and ten are named, the first in the order of the text of the calls.
#[test]
fn c09_ten_are_named() {
    each(|h| {
        h.days(1, &[(1, Some(0)); 12]);
        let first = [1, 10, 11, 12, 2, 3, 4, 5, 6, 7].map(|d| day(1, d));
        h.say(BALANCE, &[("account", 1), ("to", 12)], None, [0, 0, 12, 0], &first, "twelve");
    });
}

// ---- 10. What-ifs -------------------------------------------------------------------------------------------------------------------------

/// The four days of the specification: one agrees, one is explained, one does not agree, one has no statement.
fn four_days(h: &mut Home) {
    h.days(1, &[(100, Some(100)), (250, Some(200)), (1200, Some(1250)), (7, None)]);
    h.row(NOTED, 1, 2, 50);
}

const FOUR: Given = &[("account", 1), ("to", 4)];

/// One that breaks, one that mends, the checked figure itself given, the check itself given, the other source, the explanation, and one
/// that sends the figure another way. Nothing of it is written or kept: what is asked after them is what was asked before.
#[test]
fn c10_what_ifs() {
    each(|h| {
        chosen(h);
        h.put(SIDE, ONE, V::N(1));
        four_days(h);
        let (d2, d3): (Given, Given) = (&[("account", 1), ("day", 2)], &[("account", 1), ("day", 3)]);
        let d4: Given = &[("account", 1), ("day", 4)];
        let real = |h: &Home, what: &str| {
            h.say(BALANCE, FOUR, None, [1, 1, 1, 1], &[day(1, 3)], what);
            h.say(UP2, ONE, None, [1, 0, 0, 0], &[], what);
            h.say(MOVEMENT, d3, None, [0, 0, 1, 0], &[day(1, 3)], what);
        };
        real(h, "before");
        let stored = rows(&h.w);
        let not = |d: i64| [day(1, d)];
        h.say_if(BALANCE, FOUR, &over(&[(MOVED, d3, V::N(1250))]), [2, 1, 0, 1], &[], "one that mends");
        h.say_if(MOVEMENT, D1, &over(&[(MOVED, D1, V::N(90))]), [0, 0, 1, 0], &not(1), "one that breaks");
        h.say_if(BALANCE, FOUR, &over(&[(MOVEMENT, d3, V::N(1250))]), [2, 1, 0, 1], &[], "the figure is given");
        h.say_if(
            MOVEMENT,
            d3,
            &over(&[(MOVEMENT, d3, V::N(1251))]),
            [0, 0, 1, 0],
            &not(3),
            "the one asked for is given",
        );
        h.say_if(MOVEMENT, d3, &over(&[(AGREES, d3, w("explained"))]), [0, 1, 0, 0], &[], "the check is given");
        h.say_if(BALANCE, FOUR, &over(&[(BANK, d4, V::N(7))]), [2, 1, 1, 0], &not(3), "a statement that is not there");
        h.say_if(MOVEMENT, d2, &over(&[(NOTED, d2, V::N(49))]), [0, 0, 1, 0], &not(2), "another explanation");
        h.say_if(UP2, ONE, &over(&[(SIDE, ONE, V::N(2))]), [0, 1, 0, 0], &[], "day 2 in place of day 1");
        let both = over(&[(SIDE, ONE, V::N(2)), (MOVED, d2, V::N(100))]);
        h.say_if(UP2, ONE, &both, [0, 0, 1, 0], &not(2), "day 2 with the amount of day 1: the value stays");
        assert_eq!(rows(&h.w), stored, "a scenario writes nothing, nor do its checks");
        real(h, "after");
    });
}

// ---- 11. A reader who may not see a check ---------------------------------------------------------------------------------------------------

/// What the one reader may not see is not checked for him and not named, whatever it says; the next reader of the same engine is told
/// all of it, and the one after him again not. The reader is asked about checks and nothing else.
#[test]
fn c11_a_reader_who_may_not_see_a_check() {
    each(|h| {
        four_days(h);
        let cell = h.cellref(BALANCE, FOUR);
        for (who, e) in h.engines() {
            let seen = std::cell::RefCell::new(BTreeSet::new());
            let ask = |hidden: &[i64]| {
                let hidden: Vec<String> = hidden.iter().map(|d| day(1, *d)).collect();
                let reader = |c: &datumesh_core::Cell| {
                    seen.borrow_mut().insert(c.function_name());
                    !hidden.contains(&call_of(c))
                };
                let c = engine_checks(&e, &cell, None, &reader, ALL).unwrap();
                assert!(!c.unfinished, "{who}: everything was looked at");
                (Said::of(&c).n, c.first_not_agreed)
            };
            let all = ([1, 1, 1, 1], vec![day(1, 3)]);
            assert_eq!(ask(&[3]), ([1, 1, 0, 2], vec![]), "{who}: the one that does not agree is hidden");
            assert_eq!(ask(&[]), all, "{who}: another reader");
            assert_eq!(ask(&[1, 2]), ([0, 0, 1, 3], vec![day(1, 3)]), "{who}: the good words are hidden");
            assert_eq!(ask(&[1, 2, 3, 4]), ([0, 0, 0, 4], vec![]), "{who}: all are");
            assert_eq!(ask(&[]), all, "{who}: and again another");
            assert_eq!(seen.into_inner(), BTreeSet::from([AGREES.to_string()]), "{who}");
        }
    });
}

// ---- 12. The limit reached ---------------------------------------------------------------------------------------------------------------------

/// Whatever the limit is: the whole answer, or one that says it is not whole. Never `agreed`, `explained` or `no_check` of a part;
/// what is said of a part is true of the whole; and a check that was found and not worked out is a not_checked.
#[test]
fn c12_a_limit_never_makes_it_agreed() {
    each(|h| {
        h.figure("calc.example.net/rows", &["account"], "", &[MOVED], |a, i| {
            Ok(V::N(total(&i.list(MOVED, &[("account", a["account"])], "day", (1, 6))?)))
        });
        h.days(1, &[(1, Some(1)), (2, Some(2)), (3, Some(3)), (4, Some(4)), (5, Some(5)), (6, Some(6))]);
        h.days(2, &[(1, Some(1)), (2, Some(1)), (3, Some(3)), (4, Some(4)), (5, Some(5)), (6, Some(6))]);
        let two: Given = &[("account", 2), ("to", 6)];
        let figures: [(&str, Given, [u64; 4]); 3] = [
            (BALANCE, &[("account", 1), ("to", 6)], [6, 0, 0, 0]),
            (BALANCE, two, [5, 0, 1, 0]),
            ("calc.example.net/rows", ONE, [0; 4]),
        ];
        let limits: Vec<u64> = (0..40).chain([50, 70, 100, 150, 250, 1000, 100_000, ALL]).collect();
        for (f, a, full) in figures {
            let mut parts = 0;
            for (i, limit) in limits.iter().enumerate() {
                // In turn the long-lived one, which holds what the last answers left, and a fresh one.
                let e = if i.is_multiple_of(2) { h.long.clone() } else { h.engine_with(|b| b) };
                let what = format!("{} with a limit of {limit}", call(f, a));
                let c = engine_checks(&e, &h.cellref(f, a), None, &anyone, *limit);
                let c = c.unwrap_or_else(|x| panic!("{what}: the figure has a value: {x}"));
                let n = Said::of(&c).n;
                if n == full && !c.unfinished {
                    continue;
                }
                parts += 1;
                let word = if n[2] > 0 { "not_agreed" } else { "not_checked" };
                assert_eq!(c.status().as_str(), word, "{what}: {c:?}");
                assert!((0..3).all(|k| n[k] <= full[k]), "{what}: {n:?} of {full:?}");
                if !c.unfinished {
                    assert_eq!(
                        n.iter().sum::<u64>(),
                        full.iter().sum::<u64>(),
                        "{what}: all found, some not worked out"
                    );
                }
                assert_eq!(c.first_not_agreed, if n[2] > 0 { vec![day(2, 2)] } else { vec![] }, "{what}");
            }
            // Where no function has a check there is nothing to look at, and no limit to reach.
            assert!(parts > 0 || full == [0; 4], "{}: the limit of 0 was never reached", call(f, a));
            // What was left unfinished is not kept as the answer.
            let first = if full[2] > 0 { vec![day(2, 2)] } else { vec![] };
            h.say(f, a, None, full, &first, "without a limit, afterwards");
        }
    });
}

// ---- 13 and 15. Recorded figures with checks: alone, in a list, by their versions, by their value --------------------------------------------

const PAGES: &str = "calc.example.net/pages";

/// Four recorded figures: 1 agrees, 2 does not, 3 has no word, 4 is explained.
fn pages(h: &mut Home) {
    for (n, word) in [(1, "agreed"), (2, "not_agreed"), (3, ""), (4, "explained")] {
        h.put(FIGURE, &[("n", n)], V::N(10 * n));
        if !word.is_empty() {
            h.put(SAID, &[("n", n)], w(word));
        }
    }
}

#[test]
fn c13_recorded_figures() {
    each(|h| {
        h.figure("calc.example.net/one", &["n"], "", &[FIGURE], |a, i| i.one(FIGURE, &[("n", a["n"])], How::Name));
        h.figure(PAGES, &["account"], "", &[FIGURE], |a, i| {
            let from = if a["account"] == 1 { 1 } else { 3 };
            Ok(V::N(total(&i.list(FIGURE, &[], "n", (from, 9))?)))
        });
        above(h, PAGES);
        h.figure("calc.example.net/history", &[], "", &[FIGURE], |_, i| {
            let all = i.versions(FIGURE, &[("n", 2)], BIND_TX, "2025-12-31T00:00:00.000000Z")?;
            Ok(all.last().cloned().unwrap_or(V::N(0)))
        });
        pages(h);
        let said2 = [call(SAID, &[("n", 2)])];
        h.say(FIGURE, N1, None, [1, 0, 0, 0], &[], "alone");
        h.say("calc.example.net/one", &[("n", 2)], None, [0, 0, 1, 0], &said2, "read by a formula");
        h.say(UP2, ONE, None, [1, 1, 1, 1], &said2, "in a list");
        h.say(UP2, &[("account", 2)], None, [0, 1, 0, 1], &[], "in a part of it: 3 and 4 only");
        h.say("calc.example.net/history", &[], None, [0, 0, 1, 0], &said2, "by its versions, once");
        // A new member that adds nothing to the sum: the figures above are kept, and there is one check more on the way.
        h.put(FIGURE, &[("n", 5)], V::N(0));
        h.say(UP2, ONE, None, [1, 1, 1, 2], &said2, "a fifth one, of 0");
        h.put(SAID, &[("n", 5)], w("not_agreed"));
        let two = [said2[0].clone(), call(SAID, &[("n", 5)])];
        h.say(UP2, ONE, None, [1, 1, 2, 1], &two, "and its word");
        h.put(FIGURE, &[("n", 2)], V::N(20));
        h.put(SAID, &[("n", 2)], w("agreed"));
        h.say("calc.example.net/history", &[], None, [1, 0, 0, 0], &[], "a second version, and another word");
    });
}

/// The rows whose value is this, of a recorded function with checks: those found are members of a list as any others, and are on the
/// way. The count stays while another row takes the place.
#[test]
fn c15_rows_found_by_their_value() {
    each(|h| {
        let f = "calc.example.net/of_twenty";
        h.figure(f, &["account"], "", &[FIGURE], |_, i| Ok(V::N(i.found(FIGURE, &[], "n", &V::N(20))?.len() as i64)));
        above(h, f);
        pages(h);
        let then = tx_of(h.k);
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[call(SAID, &[("n", 2)])], "page 2 has 20");
        h.put(FIGURE, &[("n", 2)], V::N(21));
        h.put(FIGURE, &[("n", 4)], V::N(20));
        h.say(UP2, ONE, None, [0, 1, 0, 0], &[], "page 4 has it now, and there is one as before");
        h.say(UP2, ONE, Some(&then), [0, 0, 1, 0], &[call(SAID, &[("n", 2)])], "as of then");
        h.put(FIGURE, &[("n", 4)], V::N(40));
        h.say(UP2, ONE, None, [0; 4], &[], "none has it");
    });
}

// ---- 14. What an engine holds makes no difference ----------------------------------------------------------------------------------------------

/// One engine through a life of changes, its memory cleared at some of them, against one that was started again for the question.
#[test]
fn c14_cleared_restarted_and_long_lived() {
    each(|h| {
        chosen(h);
        h.put(SIDE, ONE, V::N(1));
        h.days(1, &[(100, Some(100)), (100, Some(99))]);
        let (none, two) = (Vec::new(), vec![day(1, 2)]);
        for step in 0..6 {
            let side = 1 + step % 2;
            h.put(SIDE, ONE, V::N(side));
            match step {
                2 => h.long.clear_memo(),
                4 => {
                    h.long.clear_memo();
                    h.long.clear_kept();
                }
                _ => {}
            }
            let (n, first) = if side == 1 { ([1, 0, 0, 0], &none) } else { ([0, 0, 1, 0], &two) };
            h.say(UP2, ONE, None, n, first, &format!("step {step}"));
            h.say(UP2, ONE, None, n, first, &format!("step {step}, asked again"));
        }
    });
}

// ---- 16. A figure without a value ---------------------------------------------------------------------------------------------------------------

/// A figure that stops, one above it, one that fails, and one that reads a row that is not there: no value, so no checks. An answer of
/// `no_check`, or the checks of what was read until then, would be one.
#[test]
fn c16_a_figure_without_a_value_has_no_checks() {
    each(|h| {
        let f = "calc.example.net/halts";
        h.figure(f, &["account"], "#stop", &[MOVEMENT], |a, i| match movement(i, a["account"], 1)? {
            0 => Err(EvalError::Fault(Fault::DivZero)),
            100 => Err(EvalError::Stopped("Closed".into())),
            m => Ok(V::N(m)),
        });
        above(h, f);
        let none = |h: &Home, what: &str, stopped: bool| {
            for (who, e) in h.engines() {
                for f in [UP, f] {
                    let c = h.cellref(f, ONE);
                    let got = engine_checks(&e, &c, None, &anyone, ALL);
                    let right = match &got {
                        Err(EngineError::Stopped { .. }) => stopped,
                        Err(EngineError::NotCovered { .. }) => !stopped,
                        _ => false,
                    };
                    assert!(right, "{what}: {f}: {who}: {got:?}");
                    let answer = e.get(&c, None).unwrap();
                    assert_eq!(matches!(answer, Answer::Stopped(_)), stopped, "{what}: {f}: {who}: {answer:?}");
                    assert!(!matches!(answer, Answer::Receipt(_)), "{what}: {f}: {who}");
                }
            }
        };
        none(h, "no row", false);
        h.days(1, &[(100, Some(100))]);
        none(h, "it stops", true);
        h.row(MOVED, 1, 1, 0);
        none(h, "it fails", false);
        h.row(MOVED, 1, 1, 5);
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 1)], "a value again, and its checks");
        h.row(MOVED, 1, 1, 100);
        none(h, "and stops again", true);
    });
}

/// A check that stops, fails, breaks, is missing a row or says another word takes nothing from the figure: it is not checked.
#[test]
fn c16_a_check_without_a_word() {
    type Bad = fn(&mut dyn Src) -> Out;
    let cases: [(&str, Bad); 8] = [
        ("#stop", |_| Err(EvalError::Stopped("The statement is not complete".into()))),
        ("fault", |_| Err(EvalError::Fault(Fault::DivZero))),
        ("broken", |_| Err(EvalError::Runtime("broken".into()))),
        ("missing", |i| i.one(C_IN, &[("n", 99)], How::Name)),
        ("capital", |_| Ok(w("Agreed"))),
        ("space", |_| Ok(w("agreed "))),
        ("empty", |_| Ok(w(""))),
        ("not_checked", |_| Ok(w("not_checked"))),
    ];
    each(|h| {
        let [entered, _, value] = book(h);
        h.put(C_IN, N1, V::N(5));
        for (marks, body) in cases {
            let said = h.check(C_SAID, &["n"], marks, &[C_IN], move |_, i| match body(i) {
                Ok(V::N(_)) => Ok(w("agreed")),
                other => other,
            });
            let tx = h.tick();
            let own = [("entered", &entered), ("said", &said), ("value", &value)];
            h.class(C, None, &["n"], &own, &[("value", &["said"])], &tx);
            h.say("calc.example.net/of_book", N1, None, [0, 0, 0, 1], &[], marks);
        }
    });
}

// ---- the instant ----------------------------------------------------------------------------------------------------------------------------------

/// A body that asks for the instant: the receipt of one instant does not tell the way of another.
#[test]
fn a_body_that_asks_for_the_instant() {
    each(|h| {
        let f = "calc.example.net/by_instant";
        h.figure(f, &["account"], "#asof", &[MOVEMENT], |a, i| {
            let early = i.instant() < tx_of(100);
            Ok(V::N(movement(i, a["account"], if early { 1 } else { 2 })?))
        });
        above(h, f);
        h.days(1, &[(100, Some(100)), (100, Some(7))]);
        let (early, late) = (tx_of(99), tx_of(100));
        for f in [UP2, f] {
            h.say(f, ONE, Some(&early), [1, 0, 0, 0], &[], "day 1 until then");
            h.say(f, ONE, Some(&late), [0, 0, 1, 0], &[day(1, 2)], "day 2 from then on, with the same value");
            h.say(f, ONE, None, [0, 0, 1, 0], &[day(1, 2)], "and now");
            h.say(f, ONE, Some(&early), [1, 0, 0, 0], &[], "and before it still day 1");
        }
    });
}

/// One cell read as of an earlier instant and as of now is two answers with two checks, each as of its own instant, and the class is
/// the one of that instant. Asked as of the earlier one, it is one.
#[test]
fn a_cell_read_as_of_an_earlier_instant() {
    each(|h| {
        let then = tx_of(50);
        let t = then.clone();
        h.figure("calc.example.net/then", &["account"], "", &[MOVEMENT], move |a, i| {
            let a = [("account", a["account"]), ("day", 1)];
            let old = i.one(MOVEMENT, &a, How::At(&t))?.n();
            Ok(V::N(old + read(i, MOVEMENT, &a)?))
        });
        let [entered, said, value] = book(h);
        let t = then.clone();
        h.figure("calc.example.net/then_book", &["n"], "", &[C_VALUE], move |a, i| {
            let a = [("n", a["n"])];
            Ok(V::N(i.one(C_VALUE, &a, How::At(&t))?.n() + read(i, C_VALUE, &a)?))
        });
        h.days(1, &[(100, Some(90))]);
        h.put(C_IN, N1, V::N(5));
        h.put(C_SAID, N1, w("not_agreed"));
        let old = format!("{}?asof={then}", day(1, 1));
        h.k = 60;
        h.say(
            "calc.example.net/then",
            ONE,
            None,
            [0, 0, 2, 0],
            &[day(1, 1), old.clone()],
            "the same cell, as of two instants",
        );
        h.row(BANK, 1, 1, 100);
        h.say("calc.example.net/then", ONE, None, [1, 0, 1, 0], &[old], "mended since, and not as of then");
        h.say("calc.example.net/then", ONE, Some(&then), [0, 0, 1, 0], &[day(1, 1)], "as of then they are one");
        let tx = h.tick();
        let own = [("entered", &entered), ("said", &said), ("value", &value)];
        h.class(C, None, &["n"], &own, &[("value", &["said"])], &tx);
        h.say(
            "calc.example.net/then_book",
            N1,
            None,
            [0, 0, 1, 0],
            &[call(C_SAID, N1)],
            "as of then the class had no check",
        );
    });
}

// ---- nothing of the figure changes, and what it costs ---------------------------------------------------------------------------------------------

/// The same questions in two worlds with the same records: in the one the figures alone, in the other their checks first. The receipts
/// are the same, byte for byte, and what is there besides is the receipts of the checks that have a word.
#[test]
fn asking_for_the_checks_changes_no_receipt() {
    let world = || {
        let mut h = Home::new(0, false);
        caught(&mut h);
        four_days(&mut h);
        h
    };
    let (plain, asked) = (world(), world());
    let figures: [(&str, Given); 2] = [(BALANCE, FOUR), (UP2, ONE)];
    for (f, a) in figures {
        engine_checks(&asked.long, &asked.cellref(f, a), None, &anyone, ALL).unwrap();
    }
    for (f, a) in figures {
        let x = bytes_of(&plain.long.get(&plain.cellref(f, a), None).unwrap());
        let y = bytes_of(&asked.long.get(&asked.cellref(f, a), None).unwrap());
        assert_eq!(x, y, "{}", call(f, a));
    }
    let of = |h: &Home| h.w.issued_receipts().into_iter().collect::<BTreeSet<Vec<u8>>>();
    let (x, y) = (of(&plain), of(&asked));
    assert!(x.is_subset(&y), "every receipt of the figures is there, and no other in its place");
    let more: Vec<String> = y
        .difference(&x)
        .map(|b| call_of(datumesh_core::Receipt::from_json(b).unwrap().cell()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(more, [day(1, 1), day(1, 2), day(1, 3)], "day 4 has no statement, so its check has no receipt");
    assert_eq!(y.len(), x.len() + 3, "each once");
}

/// The fuel of the figure is its own to the unit, and that of each check too: with exactly the fuel the figure needs, three checks of
/// a few steps each are worked out beside it; with one less there is no figure, and so no checks.
#[test]
fn the_fuel_is_the_figures_own() {
    let f: Given = &[("account", 1), ("to", 3)];
    let world = || {
        let mut h = Home::new(0, false);
        h.days(1, &[(1, Some(1)), (2, Some(2)), (3, Some(9))]);
        h
    };
    let with = |h: &Home, fuel: u64| h.engine_with(|b| b.fuel(fuel).work_limit(u64::MAX));
    let h = world();
    let cell = h.cellref(BALANCE, f);
    let need = (1..200).find(|n| with(&h, *n).get(&cell, None).is_ok()).expect("a small figure");
    let h = world();
    let short = with(&h, need - 1);
    assert!(engine_checks(&short, &cell, None, &anyone, ALL).is_err(), "no figure with {} of {need}", need - 1);
    assert!(matches!(short.get(&cell, None), Err(EngineError::BudgetExceeded { .. })), "nothing was kept of it");
    let enough = with(&h, need);
    let c = engine_checks(&enough, &cell, None, &anyone, ALL).unwrap();
    let want = Said { n: [2, 0, 1, 0], first: vec![day(1, 3)], unfinished: false };
    assert_eq!(Said::of(&c), want, "each check has the {need} for itself");
}

/// A check that needs more than its own fuel is not checked. The figure stays, and the answer is whole.
#[test]
fn a_check_that_runs_out_of_its_fuel() {
    each(|h| {
        let [entered, _, value] = book(h);
        let costly = h.check(C_SAID, &["n"], "costly", &[MOVED], |_, i| {
            let sum = total(&i.list(MOVED, &[("account", 5)], "day", (1, 30))?);
            Ok(w(if sum == 30 { "agreed" } else { "not_agreed" }))
        });
        let tx = h.tick();
        let own = [("entered", &entered), ("said", &costly), ("value", &value)];
        h.class(C, None, &["n"], &own, &[("value", &["said"])], &tx);
        h.put(C_IN, N1, V::N(5));
        h.days(5, &[(1, None); 30]);
        let cell = h.cellref(C_VALUE, N1);
        for (fuel, n) in [(20, [0, 0, 0, 1]), (100, [1, 0, 0, 0])] {
            let e = h.engine_with(|b| b.fuel(fuel));
            let c = engine_checks(&e, &cell, None, &anyone, ALL).unwrap();
            assert_eq!(Said::of(&c), Said { n, first: vec![], unfinished: false }, "with {fuel}");
            assert_eq!(receipt_of(&e.get(&cell, None).unwrap()).value(), &num("5"));
        }
        h.say(C_VALUE, N1, None, [1, 0, 0, 0], &[], "with the usual fuel");
    });
}

fn calls(h: &Home) -> Vec<(String, usize)> {
    use std::sync::atomic::Ordering::SeqCst;
    let all = h.w.calls.lock().unwrap();
    all.iter().map(|(f, n)| (f.clone(), n.load(SeqCst))).filter(|(_, n)| *n > 0).collect()
}

/// A figure with no check on its way costs no evaluation more: not when it is held, not after a restart, not with memory 0. The
/// answers of the checks are kept as any: the second time none is worked out.
#[test]
fn what_it_costs() {
    let world = || {
        let mut h = Home::new(0, false);
        h.figure("calc.example.net/rows", &["account"], "", &[MOVED], |a, i| {
            Ok(V::N(total(&i.list(MOVED, &[("account", a["account"])], "day", (1, 4))?)))
        });
        above(&mut h, "calc.example.net/rows");
        // A check stands below the side that is not chosen.
        h.figure("calc.example.net/either", &["account"], "", &[SIDE, MOVED, MOVEMENT], |a, i| {
            let d1 = [("account", a["account"]), ("day", 1)];
            let side = read(i, SIDE, &[("account", a["account"])])?;
            i.one(if side == 1 { MOVED } else { MOVEMENT }, &d1, How::Name)
        });
        four_days(&mut h);
        h.put(SIDE, ONE, V::N(1));
        h
    };
    let h = world();
    let ask =
        |e: &Engine, f: &str, a: Given| Said::of(&engine_checks(e, &h.cellref(f, a), None, &anyone, ALL).unwrap());
    for f in [UP2, "calc.example.net/either"] {
        for (who, e) in h.engines() {
            e.get(&h.cellref(f, ONE), None).unwrap();
            h.w.reset_calls();
            assert_eq!(ask(&e, f, ONE).n, [0; 4], "{f}: {who}");
            assert!(calls(&h).is_empty(), "{f}: {who}: no check on its way: {:?}", calls(&h));
        }
    }
    h.long.get(&h.cellref(BALANCE, FOUR), None).unwrap();
    h.w.reset_calls();
    assert_eq!(ask(&h.long, BALANCE, FOUR).n, [1, 1, 1, 1]);
    let of_checks = |h: &Home| calls(h).into_iter().find(|(f, _)| f == AGREES).map_or(0, |(_, n)| n);
    assert!(of_checks(&h) > 0, "the checks are worked out");
    h.w.reset_calls();
    assert_eq!(ask(&h.long, MOVEMENT, D1).n, [1, 0, 0, 0]);
    assert_eq!(of_checks(&h), 0, "the check of day 1 is held");

    // Asked for with nothing held: the figure is worked out once, as it is without its checks.
    let (plain, asked) = (world(), world());
    plain.long.get(&plain.cellref(UP2, ONE), None).unwrap();
    engine_checks(&asked.long, &asked.cellref(UP2, ONE), None, &anyone, ALL).unwrap();
    assert_eq!(calls(&asked), calls(&plain));
}

/// What is not known today may be known tomorrow: a check that had no value is worked out again when its row comes, also by an engine
/// that has said `not_checked`.
#[test]
fn a_statement_that_comes_later() {
    each(|h| {
        h.days(1, &[(100, None), (200, None)]);
        let f: Given = &[("account", 1), ("to", 2)];
        h.say(BALANCE, f, None, [0, 0, 0, 2], &[], "no statement");
        h.row(BANK, 1, 2, 200);
        h.say(BALANCE, f, None, [1, 0, 0, 1], &[], "one has come");
        h.row(BANK, 1, 1, 200);
        h.say(BALANCE, f, None, [1, 0, 1, 0], &[day(1, 1)], "and the other, which differs");
    });
}

// ---- withdrawn, signed ahead, closed, and a calculation ---------------------------------------------------------------------------

/// A withdrawn row has no value and is in no list: a statement taken back, a note taken back, a recorded figure taken back whose 0
/// leaves the sum as it was, a word taken back, and the row of the figure itself.
#[test]
fn a_withdrawn_row() {
    each(|h| {
        let d2: Given = &[("account", 1), ("day", 2)];
        h.days(1, &[(100, Some(100)), (250, Some(200))]);
        h.row(NOTED, 1, 2, 50);
        let two: Given = &[("account", 1), ("to", 2)];
        h.say(BALANCE, two, None, [1, 1, 0, 0], &[], "explained");
        let before = tx_of(h.k);
        h.withdraw(NOTED, d2);
        h.say(BALANCE, two, None, [1, 0, 1, 0], &[day(1, 2)], "the note is taken back");
        h.withdraw(BANK, d2);
        h.say(BALANCE, two, None, [1, 0, 0, 1], &[], "and the statement");
        h.say(BALANCE, two, Some(&before), [1, 1, 0, 0], &[], "as of before");
        h.withdraw(MOVED, d2);
        for (who, e) in h.engines() {
            let got = engine_checks(&e, &h.cellref(BALANCE, two), None, &anyone, ALL);
            assert!(matches!(got, Err(EngineError::NotCovered { .. })), "no figure, so no checks: {who}: {got:?}");
        }
        h.figure(PAGES, &["account"], "", &[FIGURE], |_, i| Ok(V::N(total(&i.list(FIGURE, &[], "n", (1, 9))?))));
        above(h, PAGES);
        pages(h);
        h.put(FIGURE, &[("n", 5)], V::N(0));
        let said2 = [call(SAID, &[("n", 2)])];
        h.say(UP2, ONE, None, [1, 1, 1, 2], &said2, "five pages");
        h.withdraw(FIGURE, &[("n", 5)]);
        h.say(UP2, ONE, None, [1, 1, 1, 1], &said2, "the fifth, of 0, is taken back");
        h.withdraw(SAID, &[("n", 2)]);
        h.say(UP2, ONE, None, [1, 1, 0, 2], &[], "and a word");
    });
}

/// Rows signed ahead answer when their time comes, and nobody is told then: the other source, and the side, which sends the figure
/// another way with the same value.
#[test]
fn a_row_signed_ahead() {
    let (ahead, just_before) = ("2027-03-01T00:00:00.000000Z", "2027-02-28T23:59:59.999999Z");
    each(|h| {
        chosen(h);
        h.put(SIDE, ONE, V::N(1));
        h.days(1, &[(100, Some(100)), (100, Some(150))]);
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "held");
        for (f, a, v) in [(SIDE, ONE, 2), (BANK, D1, 90)] {
            let tx = h.tick();
            h.record(f, a, Some(V::N(v)), &tx, ahead);
        }
        h.say(UP2, ONE, None, [1, 0, 0, 0], &[], "not yet");
        h.say(MOVEMENT, D1, None, [1, 0, 0, 0], &[], "not yet");
        h.clock("2027-06-01T00:00:00.000000Z");
        h.say(UP2, ONE, None, [0, 0, 1, 0], &[day(1, 2)], "its time has come: side 2, the same 100");
        h.say(MOVEMENT, D1, None, [0, 0, 1, 0], &[day(1, 1)], "and the statement's");
        h.say(UP2, ONE, Some(just_before), [1, 0, 0, 0], &[], "as of just before");
    });
}

/// The binding of the class was closed: a figure that reads the method by its pin has its value and no check, until the class is
/// bound again; as of before it has the one it had.
#[test]
fn a_class_whose_binding_was_closed() {
    let (class, value_of, said_of) =
        ("rates.example.org/shut", "rates.example.org/shut/value", "rates.example.org/shut/said");
    each(|h| {
        let said = h.stored(said_of, &["account"], true);
        let value =
            h.formula(value_of, &["account"], "", &[SIDE], |a, i| i.one(SIDE, &[("account", a["account"])], How::Name));
        let own = [("said", &said), ("value", &value)];
        let by: &[(&str, &[&str])] = &[("value", &["said"])];
        h.class(class, None, &["account"], &own, by, BIND_TX);
        let (f, pin) = ("calc.example.net/pinned", value.clone());
        h.figure(f, &["account"], "", &[value_of], move |a, i| {
            i.one(value_of, &[("account", a["account"])], How::Pin(&pin))
        });
        h.put(SIDE, ONE, V::N(1));
        h.put(said_of, ONE, w("not_agreed"));
        let not = [call(said_of, ONE)];
        h.say(f, ONE, None, [0, 0, 1, 0], &not, "bound");
        let before = tx_of(h.k);
        let tx = h.tick();
        h.close(class, &tx);
        h.say(f, ONE, None, [0; 4], &[], "closed");
        h.say(f, ONE, Some(&before), [0, 0, 1, 0], &not, "as of before");
        let tx = h.tick();
        h.class(class, None, &["account"], &own, by, &tx);
        h.say(f, ONE, None, [0, 0, 1, 0], &not, "bound again");
    });
}

/// A calculation that the caller evaluated: the checks of the cells it read, each as of its instant, one without a value included.
#[test]
fn what_a_calculation_read() {
    each(|h| {
        h.days(1, &[(100, Some(90))]);
        let then = tx_of(h.k);
        h.row(BANK, 1, 1, 100);
        let cell = |d: i64| h.w.cell(MOVEMENT, &[("account", num("1")), ("day", num(&d.to_string()))]);
        let read = [(cell(1), None), (cell(1), None), (cell(1), Some(then.clone())), (cell(2), None)];
        let want = Said { n: [1, 0, 1, 1], first: vec![format!("{}?asof={then}", day(1, 1))], unfinished: false };
        for (who, e) in h.engines() {
            let got = e.checks(Figure::Reads(&read), None, &anyone, ALL).unwrap();
            assert_eq!(Said::of(&got), want, "{who}");
        }
    });
}
