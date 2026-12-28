//! The rows whose value is this, `Inputs::read_where` and `Inputs::read_slice_at_keys` (provisional; SPEC 15.13 on branch
//! `where`, 8.2, 8.5, 5.9): one test at least for each of the hard cases of CONTRACT-where-engine.md that is the engine's.
//! The number in a test's name is the case's. Cases 11 (the browser's bundle), 24 and 25 have a half in other crates.
//!
//! Every question is put to a long-lived engine, to one with memory 0 and to a fresh one (`where_support.rs`), and each case
//! runs three times, another of them asked first each time: they share a store, and the first to work a figure out anew
//! would mend it for the others. The values come from the recorded versions, worked out in the test. The receipts (what they
//! rest on, `tx`, `asof`) are asked where nothing was held before, because early cutoff keeps an older receipt when a value
//! comes out equal, as for any list.
//!
//! PostgreSQL only, as the engine's other tests. The random walk is `rows_by_value_walk.rs`.

mod common;
#[path = "common/where_support.rs"]
mod where_support;

use std::sync::{Arc, Mutex};

use common::*;
use datumesh_core::{Arg, CellRef, ErrorCode, Manifest, Resolver};
use datumesh_engine::{Clock, EngineError, EvalError, ManifestPolicy, Outcome, Overrides};
use datumesh_store::{PgStore, PoolOptions};
use where_support::*;

/// Signed ahead: a time after the clock of the tests, and one after that.
const AHEAD: &str = "2026-06-01T00:00:00.000000Z";
const JUST_BEFORE: &str = "2026-05-31T23:59:59.999999Z";
const AFTER: &str = "2026-07-01T00:00:00.000000Z";

// ---- a row that moves ------------------------------------------------------------------------------------------------

#[test]
fn case_01_a_row_that_comes_in_is_found_by_its_value_alone() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 2, 7, &t(1, 1));
        // Day 3 is held empty: its receipt lists nothing at all.
        h.ask_all(&[1, 2, 3], "before");
        h.date(1, Some(3), &t(5, 0));
        h.ask(UP2, 3, None, "it came into an empty day, asked two above first");
        h.ask_all(&[3, 2, 1], "it came into an empty day");
        h.date(1, Some(2), &t(6, 0));
        h.ask_all(&[2, 1, 3], "it came into a day with a row");
        h.row(3, 1, 9, &t(7, 0));
        h.ask_all(&[1, 2, 3], "a new row");
        h.ask_all_asof(&[1, 2, 3], &t(5, 12), "as of between");
        h.receipts(&[1, 2, 3], None, "came in");
    });
}

#[test]
fn case_02_a_row_that_leaves_is_found_by_the_value_it_had() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 1, 7, &t(1, 1));
        h.row(3, 2, 9, &t(1, 2));
        h.ask_all(&[1, 2], "before");
        h.date(1, Some(2), &t(5, 0));
        // Only the day it left is asked: nothing in the new receipt names it.
        h.ask(BAL, 1, None, "left, the day it left alone");
        h.ask(IDS, 1, None, "left");
        h.date(2, None, &t(6, 0));
        h.ask(UP2, 1, None, "withdrawn: the day is empty");
        h.ask_all(&[1, 2], "left empty");
        h.ask_all_asof(&[1, 2], &t(5, 12), "as of between");
        h.receipts(&[1, 2], None, "left");
    });
}

#[test]
fn case_03_two_versions_before_the_engine_is_told_of_the_first() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 2, 7, &t(1, 0));
        h.ask_all(&[1, 2, 3], "before");
        h.quiet(DATE, 1, 0, Some(2), &t(5, 0), &t(5, 0), OPEN);
        h.quiet(DATE, 1, 0, Some(3), &t(6, 0), &t(6, 0), OPEN);
        // The engine is told once, when the cell's latest version is the second: day 2 had the row in between.
        h.tell(DATE, 1, 0);
        h.ask(UP2, 2, Some(&t(5, 12)), "the value in between, as of then");
        h.ask(IDS, 2, Some(&t(5, 12)), "the value in between, as of then");
        h.ask_all(&[1, 2, 3], "now");
        h.ask_all_asof(&[1, 2, 3], &t(5, 12), "as of between");
        // A move and a withdrawal, told once.
        h.quiet(DATE, 2, 0, Some(1), &t(7, 0), &t(7, 0), OPEN);
        h.quiet(DATE, 2, 0, None, &t(8, 0), &t(8, 0), OPEN);
        h.tell(DATE, 2, 0);
        h.ask(MOVED, 1, Some(&t(7, 12)), "withdrawn since, as of before");
        h.ask_all(&[1, 2, 3], "now");
        h.receipts(&[1, 2, 3], None, "told once");
    });
}

/// The same moment from the other side: a version that comes while an evaluation runs (`Memo::end`). The figure being worked
/// out has read its rows; then one more comes in. What is kept must not answer the next question.
#[test]
fn case_03_a_row_that_comes_in_while_the_figure_is_worked_out() {
    const HOOKED: &str = "calc.example.net/hooked";
    type Hook = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;
    for first in 0..3 {
        let hook: Hook = Arc::default();
        let mut w = world();
        let run = hook.clone();
        w.native_fn(HOOKED, &[DATE], &[("day", number_arg())], move |c, i, _| {
            let n = where_rows(i, DATE, c.args["day"].scalar().unwrap())?.len();
            let job = run.lock().unwrap().take();
            if let Some(job) = job {
                // On a thread of its own, as another writer is.
                std::thread::spawn(job).join().unwrap();
            }
            Ok(num(&n.to_string()))
        });
        let mut h = Home::on(w, first);
        h.row(1, 1, 5, &t(1, 0));
        let cell = h.cell(DATE, 1, 0);
        let hash = h.sign(&cell, Some(num("2")), &t(5, 0), &t(5, 0), OPEN);
        let (store, long, bare, id, tx) = (h.w.store.clone(), h.long.clone(), h.bare.clone(), cell.id(), t(5, 0));
        *hook.lock().unwrap() = Some(Box::new(move || {
            store.put_version(&id, &tx, &hash).unwrap();
            long.stored_version_added(&id);
            bare.stored_version_added(&id);
        }));
        let day2 = h.w.cellref(HOOKED, &[("day", num("2"))]);
        let engine = if first == 1 { h.bare.clone() } else { h.long.clone() };
        let during = got(&engine.get(&day2, None));
        assert!(matches!(during, Got::Value(0 | 1)), "either is true of some moment of the question: {during:?}");
        h.say(&day2, None, &Got::Value(1), "after a row came in while the figure was worked out");
        h.say(&h.w.cellref(HOOKED, &[("day", num("1"))]), None, &Got::Value(0), "and the day it left");
    }
}

/// The store of today refuses a version between two others of its cell; the text has it, and another store may. The order
/// trigger is taken away and the version written with plain SQL.
#[test]
fn case_04_a_visit_recorded_late() {
    for asked_before in [true, false] {
        each(|h| {
            h.row(1, 2, 5, &t(1, 0));
            h.date(1, Some(3), &t(9, 0));
            if asked_before {
                h.ask_all(&[1, 2, 3], "before the late visit");
                h.ask_all_asof(&[1, 2, 3], &t(5, 0), "before the late visit, as of then");
            }
            let cell = h.cell(DATE, 1, 0);
            let (id, tx) = (cell.id(), t(4, 0));
            let hash = h.sign(&cell, Some(num("1")), &tx, &tx, OPEN);
            let mut c = h.w.db().client();
            c.batch_execute("ALTER TABLE versions DISABLE TRIGGER versions_in_order").unwrap();
            c.execute(
                "INSERT INTO versions (cell_id, tx, tx_at, receipt_hash, recorded)
                 VALUES ($1, $2, $2::text::timestamptz, $3, $2)",
                &[&id, &tx, &hash],
            )
            .unwrap();
            let ver = Ver { tx: tx.clone(), asof: tx, v: Some(1), licence: OPEN.into(), hash };
            h.note(DATE, 1, 0, ver);
            h.tell(DATE, 1, 0);
            if !asked_before {
                // Nothing was held of day 1 as of now: its receipt has the time of the departure.
                let r = receipt_of(&h.w.engine().get(&h.day_ref(IDS, 1), None).unwrap());
                assert_eq!((r.tx(), r.asof()), (t(9, 0).as_str(), t(9, 0).as_str()), "the departure counts");
            }
            // As of now the row answers what it did; day 1 had it from the 4th to the 9th.
            h.ask(UP2, 1, Some(&t(5, 0)), "a late visit, as of then");
            h.ask_all_asof(&[1, 2, 3], &t(5, 0), "a late visit, as of then");
            h.ask_all_asof(&[1, 2, 3], &t(2, 0), "before it");
            h.ask_all(&[1, 2, 3], "a late visit, now");
        });
    }
}

#[test]
fn case_05_a_move_signed_ahead_is_seen_when_its_time_has_come() {
    // What is asked first once the time has come, so that no lower figure is mended before a higher one is looked at.
    for top in [UP2, BAL, SAFE, IDS] {
        each(|h| {
            h.row(1, 1, 5, &t(1, 0));
            h.row(2, 2, 7, &t(1, 0));
            h.amount(3, 1, Some(9), &t(1, 0));
            h.date_ahead(1, Some(2), &t(5, 0), AHEAD);
            // A row whose first date is signed ahead, and a withdrawal signed ahead.
            h.date_ahead(3, Some(1), &t(5, 0), AHEAD);
            h.date_ahead(2, None, &t(6, 0), AHEAD);
            h.ask_all(&[1, 2], "recorded, and it does not answer yet");
            h.clock(AFTER);
            // Nothing is stored at that moment and nobody is told.
            for day in [1, 2] {
                h.ask(top, day, None, "its time has come");
            }
            h.ask_all(&[1, 2], "its time has come");
            h.ask_all_asof(&[1, 2], JUST_BEFORE, "a microsecond before");
            h.ask_all_asof(&[1, 2], AHEAD, "at that instant");
            h.receipts(&[1, 2], None, "signed ahead, and it has come");
            h.receipts(&[1, 2], Some(JUST_BEFORE), "signed ahead, before it has come");
        });
    }
}

#[test]
fn case_05_a_move_signed_ahead_that_is_overtaken_never_answers() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.date_ahead(1, Some(2), &t(5, 0), AHEAD);
        h.ask_all(&[1, 2, 3], "signed ahead");
        // A later version that answers at once: the one signed ahead never does.
        h.date(1, Some(1), &t(6, 0));
        h.ask_all(&[1, 2, 3], "overtaken");
        h.clock(AFTER);
        h.ask_all(&[1, 2, 3], "overtaken, after its time");
        h.receipts(&[1, 2, 3], None, "overtaken");
    });
}

#[test]
fn case_06_one_departure_in_the_place_of_another() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.ask_all(&[1, 2, 3], "before");
        h.clock(AFTER);
        h.date_ahead(1, Some(2), &t(5, 0), AHEAD);
        h.ask_all(&[1, 2, 3], "it left for day 2");
        // Another version answers from the same instant, in the place of the first: day 1 has the later tx though neither
        // the value before nor the value now is day 1.
        h.date_ahead(1, Some(3), &t(6, 0), AHEAD);
        h.ask(UP2, 2, None, "it was never on day 2");
        h.ask_all(&[1, 2, 3], "replaced");
        h.ask_all_asof(&[1, 2, 3], JUST_BEFORE, "before both");
        h.ask_all_asof(&[1, 2, 3], AHEAD, "at that instant");
        h.receipts(&[1, 2, 3], None, "replaced");
    });
}

#[test]
fn case_07_moved_and_moved_back_before_anyone_asks() {
    for told_each in [true, false] {
        each(|h| {
            h.row(1, 1, 5, &t(1, 0));
            h.row(2, 2, 7, &t(1, 0));
            h.ask_all(&[1, 2], "before");
            h.quiet(DATE, 1, 0, Some(2), &t(5, 0), &t(5, 0), OPEN);
            if told_each {
                h.tell(DATE, 1, 0);
            }
            h.quiet(DATE, 1, 0, Some(1), &t(7, 0), &t(7, 0), OPEN);
            h.tell(DATE, 1, 0);
            // The same rows, the same sums: the figure may be kept, but not over the time away.
            h.ask_all(&[1, 2], "back");
            h.ask_all_asof(&[1, 2], &t(6, 0), "while it was away");
            h.ask_all_asof(&[1, 2], &t(4, 0), "before it left");
            h.ask_all_asof(&[1, 2], &t(8, 0), "after it came back");
            h.receipts(&[1, 2], None, "back");
            // Its next change is seen.
            h.date(1, Some(2), &t(9, 0));
            h.ask_all(&[1, 2], "gone for good");
        });
    }
}

/// Two rows with equal amounts change places: every sum and count stays. The figure may be kept; not between the two moves,
/// and its next change is seen.
#[test]
fn case_07_two_rows_change_places_with_an_equal_sum() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 2, 5, &t(1, 0));
        h.ask_all(&[1, 2], "before");
        h.date(1, Some(2), &t(5, 0));
        h.date(2, Some(1), &t(6, 0));
        h.ask_all(&[1, 2], "changed places");
        h.ask_all_asof(&[1, 2], &t(5, 12), "between the two moves");
        // The amount of the row that is there now, and then of the one that is gone.
        h.amount(2, 1, Some(8), &t(7, 0));
        h.ask_all(&[1, 2], "the amount of the row that came");
        h.amount(1, 1, Some(9), &t(8, 0));
        h.ask_all(&[1, 2], "the amount of the row that left");
        h.receipts(&[1, 2], None, "changed places");
    });
}

// ---- the read at the listed keys ---------------------------------------------------------------------------------------

#[test]
fn case_08_a_new_line_of_a_listed_row() {
    // Day 1 has rows 1 and 2; a further amount of row 1 is a cell no manifest names.
    for top in [UP2, SAFE, BOTH, MOVED] {
        each(|h| {
            h.row(1, 1, 5, &t(1, 0));
            h.row(2, 1, 7, &t(1, 0));
            h.row(3, 2, 9, &t(1, 0));
            h.ask_all(&[1, 2], "before");
            h.amount(1, 2, Some(100), &t(5, 0));
            h.ask(top, 1, None, "a new line of a listed row");
            h.ask_all(&[1, 2], "a new line of a listed row");
            h.ask_all_asof(&[1, 2], &t(4, 0), "before it");
            h.amount(1, 1, None, &t(6, 0));
            h.ask(top, 1, None, "a line withdrawn, another left");
            h.ask_all(&[1, 2], "a line withdrawn, another left");
            h.receipts(&[1, 2], None, "lines");
        });
    }
}

/// Each figure asked through a home where the list is found kept: other computed cells over the same reads.
#[test]
fn case_10_two_reads_of_one_function_at_other_keys_are_two_lists() {
    each(|h| {
        for (id, day, v) in [(1, 1, 5), (2, 1, 7), (3, 2, 9), (4, 3, 20)] {
            h.row(id, day, v, &t(1, 0));
        }
        let mut k = 0;
        let mut round = |h: &Home, what: &str| {
            for day in [1, 2, 3, 2, 1, 4] {
                k += 1;
                // A computed cell nobody asked before: only the lists can have been kept.
                let want = value_or_none(h.truth.moved(day, &h.now).map(|m| m + k));
                h.say(
                    &h.w.cellref(MOVEDK, &[("day", num(&day.to_string())), ("k", num(&k.to_string()))]),
                    None,
                    &want,
                    what,
                );
                h.ask_whole(k, what);
            }
        };
        round(h, "lists of days");
        h.amount(3, 2, Some(50), &t(5, 0));
        round(h, "a new line on day 2");
        h.date(1, Some(2), &t(6, 0));
        round(h, "a row moved");
        h.amount(77, 1, Some(1000), &t(7, 0));
        round(h, "an amount of no day");
        h.amount(1, 1, Some(6), &t(8, 0));
        round(h, "an amount corrected");
        h.long.clear_memo();
        h.bare.clear_memo();
        round(h, "the memo cleared");
    });
}

/// The day whose rows are all rows there are: the keyed read and the read of the whole list have one entry, the same text.
#[test]
fn case_09_a_day_whose_rows_are_all_rows_beside_a_figure_over_the_whole_list() {
    for whole_first in [false, true] {
        for one_body in [false, true] {
            each(|h| {
                h.row(1, 1, 5, &t(1, 0));
                h.row(2, 1, 7, &t(1, 0));
                let (_, keyed) = h.truth.entries(&h.w, 1, &h.now);
                let all: Vec<String> = [1, 2].map(|id| h.truth.0[&(AMOUNT, id, 1)][0].hash.clone()).to_vec();
                assert_eq!(keyed, entry_of(amount_slice(&h.w), all), "setup: one entry, two meanings");
                let look = |h: &Home, what: &str| match (one_body, whole_first) {
                    (true, true) => h.ask(BOTH, 1, None, what),
                    (true, false) => h.ask(BOTH2, 1, None, what),
                    (false, true) => {
                        h.ask_whole(0, what);
                        h.ask(MOVED, 1, None, what);
                    }
                    (false, false) => {
                        h.ask(MOVED, 1, None, what);
                        h.ask_whole(0, what);
                    }
                };
                look(h, "all rows");
                look(h, "all rows, again");
                // An amount of a row that is on no day: the whole sum has it, the day's has not.
                h.amount(9, 1, Some(1000), &t(5, 0));
                if one_body {
                    look(h, "an amount of another row");
                }
                h.ask_whole(0, "an amount of another row");
                h.ask(MOVED, 1, None, "an amount of another row");
                h.ask_all(&[1, 2], "an amount of another row");
                // That row withdrawn again: once more one entry, and now a new row on another day.
                h.amount(9, 1, None, &t(6, 0));
                look(h, "all rows once more");
                h.row(3, 2, 40, &t(7, 0));
                look(h, "a new row on another day");
                h.ask_all(&[1, 2], "a new row on another day");
                h.receipts(&[1, 2], None, "all rows and more");
            });
        }
    }
}

/// A receipt's asof, its two entries, and the members of each.
type Lists = (String, String, String, Vec<String>, Vec<String>);

#[test]
fn case_11_the_manifest_of_a_keyed_read_is_stored_and_that_of_a_day_can_be_rebuilt() {
    for policy in [ManifestPolicy::Store, ManifestPolicy::MemberSetOnly, ManifestPolicy::StoreUpTo(1)] {
        let mut h = Home::new(0);
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 1, 7, &t(1, 1));
        h.row(3, 2, 9, &t(1, 2));
        let e = h.w.engine_with(|b| b.manifests(policy));
        let mut seen = Vec::new();
        let look = |h: &Home, seen: &mut Vec<Lists>| {
            for day in [1, 2, 3] {
                let r = receipt_of(&e.get(&h.day_ref(MOVED, day), None).unwrap());
                let (rows, amounts) = h.truth.entries(&h.w, day, &h.now);
                let mut want = vec![rows.clone(), amounts.clone()];
                want.sort();
                assert_eq!(r.inputs(), want, "{policy:?}: day {day}");
                let ids = h.truth.having(DATE, day, &h.now);
                let hashes = |f: &'static str| {
                    let mut out: Vec<String> = h
                        .truth
                        .of(f)
                        .filter(|(id, _, _)| ids.contains(id))
                        .map(|(_, _, vs)| answering(vs, &h.now).unwrap().hash.clone())
                        .collect();
                    out.sort();
                    out
                };
                seen.push((r.asof().to_string(), rows, amounts, hashes(DATE), hashes(AMOUNT)));
            }
        };
        look(&h, &mut seen);
        // The rows and the amounts go on: the old lists must still be had.
        h.date(1, Some(2), &t(5, 0));
        h.amount(2, 2, Some(70), &t(6, 0));
        h.amount(8, 1, Some(80), &t(7, 0));
        look(&h, &mut seen);
        let later = h.w.engine_with(|b| b.manifests(policy));
        for (asof, rows, amounts, dates, lines) in &seen {
            // Built from its definition the keyed read's would be the whole list: it is in the store, whatever the policy.
            let m = h.w.store.manifest(amounts).unwrap_or_else(|| panic!("{policy:?}: {amounts} is stored"));
            assert_eq!(Manifest::from_json(&m).unwrap().members(), lines.as_slice(), "{policy:?}");
            let m = later.manifest_asof(amounts, asof).unwrap().expect("the keyed read's manifest");
            assert_eq!(Manifest::from_json(&m).unwrap().members(), lines.as_slice(), "{policy:?}");
            let m = later.manifest_asof(rows, asof).unwrap().unwrap_or_else(|| panic!("{policy:?}: {rows}"));
            let m = Manifest::from_json(&m).unwrap();
            assert_eq!(&m.entry(), rows, "{policy:?}");
            assert_eq!(m.members(), dates.as_slice(), "{policy:?}");
            assert!(m.slice().value_part().is_some(), "{policy:?}");
        }
    }
}

/// The list has other keys while the amounts at the old ones are as they were. The inputs are judged in the order of their
/// text, so the read at the old keys may come first and prove itself; twelve days give both orders.
#[test]
fn case_12_a_keyed_read_proved_at_the_old_keys_says_nothing_by_itself() {
    for top in [MOVED, UP2, SAFE] {
        each(|h| {
            for day in 1..=12 {
                h.row(day, day, 5, &t(1, 0));
            }
            // Row 50 and its amount are older than every question.
            h.row(50, 99, 1000, &t(1, 1));
            let amounts = amount_slice(&h.w).id().to_string();
            let before = (1..=12).filter(|d| amounts.as_str() < day_slice(&h.w, *d).id()).count();
            eprintln!("case 12: the amounts' slice id is before the day's for {before} of 12 days");
            for day in 1..=12 {
                h.ask(top, day, None, "before");
            }
            for day in 1..=12 {
                h.date(50, Some(day), &t(2, day as u32));
                h.ask(top, day, None, "the row came in, no amount changed");
                if day > 1 {
                    h.ask(top, day - 1, None, "and left the day before");
                }
            }
        });
    }
}

#[test]
fn case_13_a_listed_row_without_an_amount_and_the_amount_that_comes_later() {
    for top in [SAFE, SAFE_UP, UP2, BOTH] {
        each(|h| {
            h.row(1, 1, 5, &t(1, 0));
            h.date(2, Some(1), &t(1, 0));
            h.row(3, 2, 9, &t(1, 0));
            assert_eq!(h.truth.figure(SAFE, 1, &h.now), Some(-1), "setup: the missing amount is caught");
            h.ask_all(&[1, 2], "a row without an amount: no sum, never a smaller one");
            // No receipt names row 2's amount; the caught figure rests on it all the same.
            h.amount(2, 1, Some(7), &t(5, 0));
            h.ask(top, 1, None, "the amount has come");
            h.ask_all(&[1, 2], "the amount has come");
            h.ask_all_asof(&[1, 2], &t(4, 0), "before it came");
            h.amount(2, 1, None, &t(6, 0));
            h.ask(top, 1, None, "the amount is withdrawn");
            h.ask_all(&[1, 2], "the amount is withdrawn");
            h.ask_all_asof(&[1, 2], &t(5, 12), "while it was there");
            // The row without an amount leaves: the sum is there again. And comes into the other day: that one has none.
            h.date(2, Some(2), &t(7, 0));
            h.ask(top, 1, None, "the row without an amount has left");
            h.ask(top, 2, None, "the row without an amount has come in");
            h.ask_all(&[1, 2], "the row without an amount moved");
            h.receipts(&[1, 2], None, "after the faults");
        });
    }
}

/// The amount withdrawn counts for time though the read failed (vector where-for-each-amount-withdrawn).
#[test]
fn case_13_the_withdrawn_amount_counts_for_the_time_of_the_caught_figure() {
    let mut h = Home::new(0);
    h.row(1, 1, 10, &t(1, 0));
    h.date(2, Some(1), &t(2, 0));
    h.amount(2, 1, Some(5), &t(1, 0));
    h.amount(2, 1, None, &t(4, 0));
    let r = receipt_of(&h.w.engine().get(&h.day_ref(SAFE, 1), None).unwrap());
    assert_eq!(r.value(), &num("-1"));
    assert_eq!((r.tx(), r.asof()), (t(4, 0).as_str(), t(4, 0).as_str()));
    assert_eq!(r.inputs(), [h.truth.entries(&h.w, 1, NOW).0], "the read that failed has no entry");
    h.ask(SAFE, 1, Some(&t(3, 0)), "before the withdrawal there was a sum");
}

#[test]
fn case_14_an_amount_that_is_not_read_does_not_count() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 2, 7, &t(1, 0));
        h.ask_all(&[1, 2], "before");
        let bytes = |h: &Home| {
            let all: Vec<Vec<u8>> =
                h.engines().iter().map(|(_, e)| bytes_of(&e.get(&h.day_ref(MOVED, 1), None).unwrap())).collect();
            assert!(all.windows(2).all(|w| w[0] == w[1]), "one receipt");
            all[0].clone()
        };
        let was = bytes(h);
        // Of the row of another day and of no row: a new line, a correction, a withdrawal.
        h.amount(2, 2, Some(70), &t(5, 0));
        assert_eq!(bytes(h), was, "a new line of a row of another day");
        h.amount(2, 1, Some(8), &t(6, 0));
        assert_eq!(bytes(h), was, "a correction");
        h.amount(2, 1, None, &t(7, 0));
        assert_eq!(bytes(h), was, "a withdrawal");
        h.amount(9, 1, Some(1), &t(8, 0));
        assert_eq!(bytes(h), was, "an amount of no row");
        h.ask_all(&[1, 2], "after");
        h.receipts(&[1, 2], None, "what is not read");
    });
}

/// A read with a range: a listed key outside it is left out, not a missing amount (15.13), and a row outside a ranged
/// `where` is no row. The runtime leaves the key out; the engine refuses one that is outside the read.
#[test]
fn a_key_outside_the_range_of_the_read_is_left_out() {
    const RANGED: &str = "calc.example.net/ranged";
    const UNFILTERED: &str = "calc.example.net/unfiltered";
    for first in 0..3 {
        let mut w = world();
        w.native_fn(RANGED, &[DATE, AMOUNT], &[("day", number_arg())], |c, i, _| {
            let day = c.args["day"].scalar().unwrap().clone();
            let low = || range(num("1"), num("5"));
            let within = i.read_where(DATE, &pattern(&[("id", low())]), &day)?.len() as i128;
            let rows = where_rows(i, DATE, &day)?;
            let ids = rows.iter().map(|m| m.args["id"].scalar().unwrap().clone());
            let keys = ids_set(ids.filter(|id| (1..=5).contains(&int(id))));
            let ms = i.read_slice_at_keys(AMOUNT, &pattern(&[("id", low()), ("no", open())]), &keys)?;
            Ok(num(&(1000 * within + int(&total(&ms))).to_string()))
        });
        w.native_fn(UNFILTERED, &[DATE, AMOUNT], &[("day", number_arg())], |c, i, _| {
            let rows = where_rows(i, DATE, c.args["day"].scalar().unwrap())?;
            let keys = ids_set(rows.iter().map(|m| m.args["id"].scalar().unwrap().clone()));
            let within = pattern(&[("id", range(num("1"), num("5"))), ("no", open())]);
            Ok(total(&i.read_slice_at_keys(AMOUNT, &within, &keys)?))
        });
        let mut h = Home::on(w, first);
        let cell = h.day_ref(RANGED, 1);
        h.row(2, 1, 5, &t(1, 0));
        // Row 10 is outside [1 .. 5] as a number, though its text begins as one inside; it has no amount at all.
        h.date(10, Some(1), &t(1, 0));
        h.say(&cell, None, &Got::Value(1005), "one row within");
        for (who, e) in h.engines() {
            match e.get(&h.day_ref(UNFILTERED, 1), None) {
                Err(EngineError::Invalid(err)) => assert_eq!(err.code(), ErrorCode::Slice, "{who}: {err}"),
                other => panic!("{who}: a key outside the range of the read: {other:?}"),
            }
        }
        h.row(5, 1, 7, &t(5, 0));
        h.say(&cell, None, &Got::Value(2012), "the edge is within");
        h.row(6, 1, 100, &t(6, 0));
        h.say(&cell, None, &Got::Value(2012), "just outside");
        h.date(2, Some(2), &t(7, 0));
        h.say(&cell, None, &Got::Value(1007), "left");
    }
}

// ---- time --------------------------------------------------------------------------------------------------------------

/// Cases 15, 16 and 18, and the histories of the vectors `formula-eval/where-*`: the receipts of all three days, by the truth
/// and, for day 1, by the times the vectors give (copied by hand; 0: the convention's first instant and the binding's start).
#[test]
fn case_15_16_18_the_time_of_a_departure() {
    /// (row, day or 0 for a withdrawal, day of the tx, day of the asof)
    type V = (i64, i64, u32, u32);
    #[allow(clippy::type_complexity)]
    const HISTORIES: [(&str, &[V], (u32, u32)); 13] = [
        ("two of three", &[(1, 1, 1, 1), (2, 1, 2, 2), (3, 2, 3, 3)], (2, 2)),
        ("left, one stays", &[(1, 1, 1, 1), (2, 1, 2, 2), (1, 2, 3, 3)], (3, 3)),
        ("left empty", &[(1, 1, 1, 1), (1, 2, 3, 3)], (3, 3)),
        ("none, ever", &[(1, 2, 1, 1), (1, 3, 4, 4)], (0, 0)),
        ("came back", &[(1, 1, 1, 1), (1, 2, 2, 2), (1, 1, 3, 3)], (3, 3)),
        ("the first after", &[(1, 1, 1, 1), (1, 2, 2, 2), (1, 3, 3, 3), (1, 2, 4, 4)], (2, 2)),
        ("recorded again elsewhere", &[(1, 1, 1, 1), (1, 2, 2, 2), (1, 2, 3, 3)], (2, 2)),
        ("left twice", &[(1, 1, 1, 1), (1, 2, 2, 2), (1, 1, 3, 3), (1, 3, 4, 4), (1, 2, 5, 5)], (4, 4)),
        ("withdrawn", &[(1, 1, 1, 1), (2, 1, 2, 2), (1, 0, 4, 4)], (4, 4)),
        ("withdrawn after leaving", &[(1, 1, 1, 1), (1, 2, 2, 2), (1, 0, 4, 4)], (2, 2)),
        ("two departures", &[(1, 1, 1, 1), (2, 1, 2, 2), (1, 2, 3, 5), (2, 2, 4, 4)], (4, 5)),
        ("replaced", &[(1, 1, 1, 1), (1, 2, 2, 5), (1, 3, 3, 5)], (3, 5)),
        ("overtaken", &[(1, 1, 1, 1), (1, 2, 2, 5), (1, 1, 3, 3)], (3, 3)),
    ];
    for (name, versions, (tx, asof)) in HISTORIES {
        let mut h = Home::new(0);
        for (id, day, at, from) in versions {
            h.date_ahead(*id, (*day > 0).then_some(*day), &t(*at, 0), &t(*from, 0));
        }
        let r = receipt_of(&h.w.engine().get(&h.day_ref(IDS, 1), None).unwrap());
        let want = if tx == 0 { (MIN_INSTANT.to_string(), BIND_TX.to_string()) } else { (t(tx, 0), t(asof, 0)) };
        assert_eq!((r.tx().to_string(), r.asof().to_string()), want, "{name}");
        assert_eq!(h.truth.times(1, NOW, false), want, "{name}: the oracle says the same");
        h.receipts(&[1, 2, 3], None, name);
        h.receipts(&[1, 2, 3], Some(&t(3, 12)), name);
    }
}

/// A receipt evaluated again as of its own asof gives itself: only then does the time of a departure do what it is for. Every
/// receipt the long-lived engine signed on the way is recomputed.
#[test]
fn case_15_every_receipt_recomputes_at_its_own_asof() {
    let mut h = Home::new(0);
    for (id, day, v) in [(1, 1, 5), (2, 1, 7), (3, 2, 9), (4, 3, 5)] {
        h.row(id, day, v, &t(1, id as u32));
    }
    h.ask_all(&[1, 2, 3, 4], "the start");
    let moves: [(i64, Option<i64>); 8] =
        [(1, Some(2)), (2, Some(3)), (1, Some(3)), (3, Some(1)), (2, None), (4, Some(1)), (2, Some(2)), (1, Some(4))];
    for (k, (id, day)) in moves.into_iter().enumerate() {
        h.date(id, day, &t(5 + k as u32, 0));
        h.ask_all(&[1, 2, 3, 4], "on the way");
        let left = receipt_of(&h.long.get(&h.day_ref(IDS, 1), None).unwrap());
        let again = h.w.engine().get(&h.day_ref(IDS, 1), Some(left.asof())).unwrap();
        assert_eq!(receipt_of(&again).value(), left.value(), "as of its own asof");
    }
    let n = h.w.verify_all_issued(&h.long, "where_rows");
    assert!(n > 40, "many receipts were signed: {n}");
}

/// A store that records at a clock: a version answers from when it was recorded, and a departure gives that time, not the
/// signed one.
#[test]
fn case_17_the_recorded_time_of_a_departure() {
    for first in 0..3 {
        let mut w = World::new();
        let clock = w.clock.clone();
        let pg = PgStore::connect_with(
            &w.db().url(),
            PoolOptions::new().max_size(8).recording_clock(Arc::new(move || Clock::now(&clock))),
        );
        let pg = Arc::new(pg.unwrap());
        w.store = pg.clone();
        w.pg = pg;
        let mut h = Home::on(world_on(w), first);
        let days = |h: &Home, asof: Option<&str>, want: [i64; 2], what: &str| {
            for (day, n) in [1, 2].into_iter().zip(want) {
                h.say(&h.day_ref(IDS, day), asof, &Got::Value(n), what);
            }
        };
        h.clock(&t(1, 0));
        h.date(1, Some(1), &t(1, 0));
        h.clock(&t(6, 0));
        days(&h, None, [1, 0], "before");
        // Signed on the 2nd, recorded on the 8th.
        h.clock(&t(8, 0));
        h.date(1, Some(2), &t(2, 0));
        h.clock(&t(10, 0));
        days(&h, None, [0, 1], "recorded");
        days(&h, Some(&t(5, 0)), [1, 0], "not here yet, though signed before");
        days(&h, Some(&t(7, 23)), [1, 0], "not here yet");
        days(&h, Some(&t(8, 0)), [0, 1], "from then on");
        for day in [1, 2] {
            let r = receipt_of(&h.w.engine().get(&h.day_ref(IDS, day), None).unwrap());
            assert_eq!(r.asof(), t(8, 0), "day {day}: recorded, not signed");
            assert_eq!(r.tx(), t(8, 0), "day {day}: recorded, not signed");
        }
    }
}

/// After a move, the figures of the days nobody touched are not worked out again and their receipts stay (the brief of the
/// walk, single case c).
#[test]
fn the_days_nobody_touched_are_not_worked_out_again() {
    let mut h = Home::new(0);
    for id in 1..=4 {
        h.row(id, id, 5, &t(1, 0));
    }
    let ask = |h: &Home, d: i64| bytes_of(&h.long.get(&h.day_ref(MOVED, d), None).unwrap());
    let was: Vec<Vec<u8>> = (1..=4).map(|d| ask(&h, d)).collect();
    h.date(1, Some(2), &t(5, 0));
    h.w.reset_calls();
    assert_eq!((ask(&h, 3), ask(&h, 4)), (was[2].clone(), was[3].clone()), "their receipts stay");
    assert_eq!(h.w.calls(MOVED), 0, "and they are not worked out again");
    let fresh = h.w.engine();
    for d in [3, 4] {
        assert_eq!(bytes_of(&fresh.get(&h.day_ref(MOVED, d), None).unwrap()), was[d as usize - 1]);
    }
    assert_eq!(h.w.calls(MOVED), 0, "nor by a fresh engine");
    h.ask_all(&[1, 2, 3, 4], "all of them");
}

// ---- licences ------------------------------------------------------------------------------------------------------------

fn licence_of(h: &Home, f: &str, day: i64, want: &str, what: &str) {
    for (who, e) in h.engines() {
        let r = receipt_of(&e.get(&h.day_ref(f, day), None).unwrap());
        assert_eq!(r.licence(), want, "{what}: {f}({day}): {who} (order {})", h.first);
    }
}

#[test]
fn case_19_only_the_rows_listed_restrict_and_a_refusal_is_never_kept() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        // Row 2, on day 2, has a restricted date.
        h.quiet(DATE, 2, 0, Some(2), &t(1, 0), &t(1, 0), R1);
        h.tell(DATE, 2, 0);
        h.amount(2, 1, Some(7), &t(1, 0));
        // An open row that stays on day 2: a day with no row at all has the mesh's own licence.
        h.row(5, 2, 3, &t(1, 0));
        let open_day = |h: &Home, day: i64, what: &str| {
            for f in [UP2, MOVED, IDS] {
                h.ask(f, day, None, what);
                licence_of(h, f, day, OPEN, what);
            }
        };
        let refused = |h: &Home, day: i64, figures: &[&str], what: &str| {
            for f in figures {
                h.say(&h.day_ref(f, day), None, &Got::Unlicensed, what);
            }
        };
        open_day(h, 1, "a restricted row of another day restricts nothing");
        refused(h, 2, &[UP2, MOVED, IDS], "the day of the restricted row");
        // It moves in: refused there, allowed where it left (its departure is restricted too, and counts for time alone).
        h.quiet(DATE, 2, 0, Some(1), &t(5, 0), &t(5, 0), R1);
        h.tell(DATE, 2, 0);
        refused(h, 1, &[UP2, MOVED, IDS], "it moved in");
        open_day(h, 2, "it left");
        h.quiet(DATE, 2, 0, Some(3), &t(6, 0), &t(6, 0), R1);
        h.tell(DATE, 2, 0);
        open_day(h, 1, "it left again");
        refused(h, 3, &[UP2, MOVED, IDS], "and is there");
        // The amounts too: only those of the rows listed.
        h.date(2, Some(1), &t(7, 0));
        open_day(h, 1, "its date is open now");
        h.quiet(AMOUNT, 2, 1, Some(7), &t(8, 0), &t(8, 0), R1);
        h.tell(AMOUNT, 2, 1);
        refused(h, 1, &[UP2, MOVED], "a restricted amount of a row of the day");
        h.ask(IDS, 1, None, "which how many there are does not rest on");
        h.date(2, Some(2), &t(9, 0));
        open_day(h, 1, "the row with the restricted amount has left");
        refused(h, 2, &[UP2, MOVED], "and brought it along");
    });
}

/// Early cutoff looks at the values; here they all stay and the licences do not.
#[test]
fn case_20_the_values_stay_and_the_licence_changes() {
    for declared in [false, true] {
        each(|h| {
            if declared {
                let one =
                    |f: &str| format!(r#""{f}":[{{"licence":"{R1}","valid_from":"2020-01-01T00:00:00.000000Z"}}]"#);
                h.w.declare(CALC, &format!("{{{},{},{},{}}}", one(IDS), one(MOVED), one(UP), one(UP2)));
            }
            let look = |h: &Home, day: i64, restricted: bool, what: &str| {
                for f in [UP2, MOVED, IDS] {
                    match (restricted, declared) {
                        (true, false) => h.say(&h.day_ref(f, day), None, &Got::Unlicensed, what),
                        (true, true) => licence_of(h, f, day, R1, what),
                        (false, _) => licence_of(h, f, day, OPEN, what),
                    }
                }
            };
            let date = |h: &mut Home, id: i64, day: i64, tx: &str, licence: &str| {
                h.quiet(DATE, id, 0, Some(day), tx, tx, licence);
                h.tell(DATE, id, 0);
            };
            h.row(1, 1, 5, &t(1, 0));
            h.row(2, 2, 5, &t(1, 0));
            look(h, 1, false, "open");
            look(h, 2, false, "open");
            // Recorded again with the same date, under the other licence.
            date(h, 1, 1, &t(5, 0), R1);
            look(h, 1, true, "the same date, restricted now");
            date(h, 1, 1, &t(6, 0), OPEN);
            look(h, 1, false, "open again");
            date(h, 1, 1, &t(7, 0), R1);
            look(h, 1, true, "restricted again");
            look(h, 2, false, "the other day");
            // The restricted row and an open one change places, the sums and the counts equal.
            date(h, 1, 2, &t(8, 0), R1);
            date(h, 2, 1, &t(9, 0), OPEN);
            look(h, 1, false, "the restricted row changed places with an open one");
            look(h, 2, true, "the restricted row changed places with an open one");
        });
    }
}

// ---- the rest ------------------------------------------------------------------------------------------------------------

/// A row whose recorded value is a text where the function declares a number is no row of any day (8.1, 15.13): the list
/// passes over it, and does not fail because of it.
#[test]
fn case_21_a_value_of_another_type_is_passed_over() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 1, 7, &t(1, 0));
        let ids = |h: &Home, n: i64, what: &str| h.say(&h.day_ref(IDS, 1), None, &Got::Value(n), what);
        ids(h, 2, "before");
        let cell = h.cell(DATE, 2, 0);
        let put = |h: &Home, v: datumesh_core::Scalar, tx: &str| {
            let hash = h.sign(&cell, Some(v), tx, tx, OPEN);
            h.w.store.put_version(&cell.id(), tx, &hash).unwrap();
            h.w.notify(&cell.id());
        };
        put(h, text("1"), &t(5, 0));
        h.say(&h.day_ref(UP2, 1), None, &Got::Value(5), "the text \"1\" is not the number 1");
        ids(h, 1, "the text \"1\" is not the number 1");
        h.say(&h.day_ref(IDS, 1), Some(&t(4, 0)), &Got::Value(2), "before it");
        let r = receipt_of(&h.w.engine().get(&h.day_ref(IDS, 2), None).unwrap());
        assert_eq!((r.tx(), r.asof()), (MIN_INSTANT, BIND_TX), "it was never on day 2");
        put(h, num("1"), &t(6, 0));
        ids(h, 2, "a number again");
        h.say(&h.day_ref(MOVED, 1), None, &Got::Value(12), "a number again");
    });
}

#[test]
fn case_22_a_date_bound_to_another_function_has_none_of_the_old_rows() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 1, 7, &t(1, 0));
        h.ask_all(&[1, 3], "before");
        stored_rebound(h, "another date", &t(12, 0));
        let is = |h: &Home, f: &str, day: i64, asof: Option<&str>, v: i64, what: &str| {
            h.say(&h.day_ref(f, day), asof, &Got::Value(v), what);
        };
        is(h, UP2, 1, None, 0, "the old rows are none of the new function's");
        is(h, IDS, 1, None, 0, "the old rows are none of the new function's");
        // Day 3 was held empty: its name is relied on all the same.
        is(h, IDS, 3, None, 0, "still empty");
        is(h, IDS, 1, Some(&t(11, 0)), 2, "as of before the binding they still are");
        // `cell` is a cell of the new function now. The old one's row 1 has no part in it.
        let cell = h.cell(DATE, 7, 0);
        let hash = h.sign(&cell, Some(num("3")), &t(13, 0), &t(13, 0), OPEN);
        h.w.store.put_version(&cell.id(), &t(13, 0), &hash).unwrap();
        h.w.notify(&cell.id());
        is(h, IDS, 3, None, 1, "a row of the new function on a day that was held empty");
        is(h, IDS, 1, None, 0, "and not on the old day");
        is(h, IDS, 3, Some(&t(11, 0)), 0, "nor before");
    });
}

fn stored_rebound(h: &Home, body: &str, tx: &str) {
    let d = descriptor("stored", body, &[], &[("id", number_arg())]);
    let hash = h.w.store.put_descriptor(&d).unwrap();
    h.w.store.bind_name(DATE, &hash, tx).unwrap();
}

// ---- what-if -------------------------------------------------------------------------------------------------------------

fn date_ref(h: &Home, id: i64) -> CellRef {
    h.w.cellref(DATE, &[("id", num(&id.to_string()))])
}

/// The list `date(id: *)`: what an override names, never the rows by value.
fn date_list(h: &Home) -> CellRef {
    let mut c = h.w.cellref(DATE, &[]);
    c.args.insert("id".into(), Arg::Slice);
    c
}

#[test]
fn case_23_a_scenario_moves_the_rows_first_and_then_takes_those_with_the_value() {
    each(|h| {
        for (id, day, v) in [(1, 1, 5), (2, 1, 7), (3, 2, 9)] {
            h.row(id, day, v, &t(1, 0));
        }
        h.amount(8, 1, Some(100), &t(1, 0));
        // The real figures are held first: a scenario that takes one of them for its own is wrong.
        h.ask_all(&[1, 2, 3], "before");
        let day = |d: i64| num(&d.to_string());
        let says = |h: &Home, f: &str, d: i64, o: &Overrides, want: Got, what: &str| {
            for (who, e) in h.engines() {
                let g = match e.whatif(&h.day_ref(f, d), None, o, None) {
                    Ok(s) => Got::Value(int(&s.value) as i64),
                    Err(EngineError::NotCovered { .. }) => Got::NoValue,
                    Err(other) => Got::Other(format!("{other:?}")),
                };
                assert_eq!(g, want, "{what}: {f}({d}): {who}");
            }
        };
        let v = Got::Value;
        // A value: the row leaves the rows of its old day and is among those of its new one.
        let o = Overrides::new().value(date_ref(h, 1), day(2));
        for (f, d, want) in
            [(UP2, 1, 7), (UP2, 2, 14), (IDS, 1, 1), (IDS, 2, 2), (IDS, 3, 0), (BAL, 2, 21), (SAFE, 2, 14)]
        {
            says(h, f, d, &o, v(want), "a date given");
        }
        // Into a day that is held empty.
        let o = Overrides::new().value(date_ref(h, 3), day(3)).value(date_ref(h, 1), day(3));
        for (f, d, want) in [(MOVED, 3, 14), (MOVED, 2, 0), (MOVED, 1, 7)] {
            says(h, f, d, &o, v(want), "two dates given");
        }
        // An amount of a listed row, and of one that is not.
        let amount = |id: i64| h.w.cellref(AMOUNT, &[("id", num(&id.to_string())), ("no", num("1"))]);
        let o = Overrides::new().value(amount(1), num("50")).value(amount(3), num("1000"));
        says(h, UP2, 1, &o, v(57), "an amount given");
        // The list named: a row added, one taken out. Its id is not the id of the rows by value.
        let o = Overrides::new().slice(date_list(h), vec![(date_ref(h, 8), day(1))], vec![date_ref(h, 2)]);
        for (f, d, want) in [(UP2, 1, 105), (IDS, 1, 2), (IDS, 2, 1)] {
            says(h, f, d, &o, v(want), "a row added and one removed");
        }
        // A row added that has no amount: no sum, as for a recorded one.
        let o = Overrides::new().slice(date_list(h), vec![(date_ref(h, 9), day(1))], vec![]);
        says(h, MOVED, 1, &o, Got::NoValue, "an added row without an amount");
        says(h, SAFE, 1, &o, v(-1), "an added row without an amount, caught");
        says(h, IDS, 1, &o, v(3), "an added row without an amount");
        // The whole member set replaced; and by nothing.
        let o = Overrides::new().slice_members(date_list(h), vec![(date_ref(h, 1), day(2)), (date_ref(h, 8), day(2))]);
        for (f, d, want) in [(MOVED, 1, 0), (MOVED, 2, 105), (IDS, 2, 2)] {
            says(h, f, d, &o, v(want), "the member set replaced");
        }
        let o = Overrides::new().slice_members(date_list(h), vec![]);
        says(h, IDS, 1, &o, v(0), "no rows at all");
        // A value of a cell with no version is no row, as in any list, and the answer names the list it does not reach.
        let o = Overrides::new().value(date_ref(h, 8), day(1));
        says(h, IDS, 1, &o, v(2), "a date given to a row that is not there");
        let s = h.long.whatif(&h.day_ref(IDS, 1), None, &o, None).unwrap();
        assert_eq!(s.lists_missed.len(), 1, "{:?}", s.lists_missed);
        let missed = &s.lists_missed[0];
        assert!(missed.list.value_part().is_none(), "the list named is `date(id: *)`: {:?}", missed.list);
        assert_eq!(missed.list.id(), day_slice(&h.w, 1).value_part().unwrap().0.id());
        assert_eq!((missed.not_added.clone(), missed.not_removed.len()), (vec![h.cell(DATE, 8, 0)], 0));
        // Named, it is reached, and nothing is missed.
        let o = Overrides::new().slice(date_list(h), vec![(date_ref(h, 8), day(1))], vec![]);
        let s = h.long.whatif(&h.day_ref(IDS, 1), None, &o, None).unwrap();
        assert_eq!((int(&s.value), s.lists_missed.len()), (3, 0));
        // Nothing real changed.
        h.ask_all(&[1, 2, 3], "after the scenarios");
    });
}

// ---- recheck, an older program, fuel -----------------------------------------------------------------------------------

fn text_of(o: &Outcome) -> String {
    match o {
        Outcome::Value(v) => v.lexical().to_string(),
        other => format!("{other:?}"),
    }
}

/// `recheck` works the rows out from the versions: a gap in `cell_values` must not be in both answers.
#[test]
fn case_24_recheck_sees_a_gap_in_the_table_of_values() {
    let mut h = Home::new(0);
    h.row(1, 1, 5, &t(1, 0));
    h.row(2, 1, 7, &t(1, 0));
    h.row(3, 2, 9, &t(1, 0));
    let cells = [IDS, MOVED, UP2].map(|f| h.w.cell(f, &[("day", num("1"))]));
    // A whole table: no difference, before anything is held and after moves nobody asked about.
    let figs = h.w.engine().recheck(&cells, None).unwrap();
    assert!(figs.iter().all(|f| !f.differs()), "a good home: {figs:?}");
    h.ask_all(&[1, 2], "held");
    h.date(1, Some(2), &t(5, 0));
    h.date(3, Some(1), &t(6, 0));
    for (f, want) in h.w.engine().recheck(&cells, None).unwrap().iter().zip(["2", "16", "16"]) {
        assert!(!f.differs(), "a good home after moves: {f:?}");
        assert_eq!(text_of(&f.recalculated), want);
    }
    // The gap: row 2's values are gone from the table, in a home where nothing was held.
    let h = h.untouched();
    let gone = h.cell(DATE, 2, 0).id();
    h.w.db()
        .client()
        .batch_execute(&format!(
            "ALTER TABLE cell_values DISABLE TRIGGER USER;
             DELETE FROM cell_values WHERE cell_id = '{gone}';
             ALTER TABLE cell_values ENABLE TRIGGER USER;"
        ))
        .unwrap();
    let figs = h.w.engine().recheck(&cells, None).unwrap();
    for (f, want) in figs.iter().zip(["2", "16", "16"]) {
        eprintln!("case 24: today {}, recalculated {}", text_of(&f.today), text_of(&f.recalculated));
        assert_eq!(text_of(&f.recalculated), want, "from the versions, not from the table: {f:?}");
        assert_eq!(f.differs(), text_of(&f.today) != want, "and a wrong figure of today is named: {f:?}");
    }
}

/// Another program, older than this work, writes a version: with its own statement, which names no value.
#[test]
fn case_25_a_version_written_by_an_older_program() {
    each(|h| {
        h.row(1, 1, 5, &t(1, 0));
        h.row(2, 2, 7, &t(1, 0));
        h.amount(3, 1, Some(9), &t(1, 0));
        h.ask_all(&[1, 2, 3], "before");
        for (k, (id, v)) in [(1, Some(3)), (3, Some(1)), (2, None), (1, Some(1))].into_iter().enumerate() {
            let cell = h.cell(DATE, id, 0);
            let tx = t(5 + k as u32, 0);
            let hash = h.sign(&cell, v.map(|v: i64| num(&v.to_string())), &tx, &tx, OPEN);
            h.w.db()
                .client()
                .execute(
                    "INSERT INTO versions (cell_id, tx, tx_at, receipt_hash, recorded)
                     VALUES ($1, $2, $2::text::timestamptz, $3, $2)",
                    &[&cell.id(), &tx, &hash],
                )
                .unwrap();
            h.note(DATE, id, 0, Ver { tx: tx.clone(), asof: tx, v, licence: OPEN.into(), hash });
            // A fresh engine is told of nothing: the store alone must say it.
            for day in [1, 2, 3] {
                for f in [UP2, IDS, BOTH] {
                    let want = value_or_none(h.truth.figure(f, day, &h.now));
                    let g = got(&h.w.engine().get(&h.day_ref(f, day), None));
                    assert_eq!(g, want, "write {k}: {f}({day}), a fresh engine that nobody told");
                }
            }
            h.tell(DATE, id, 0);
            h.ask_all(&[1, 2, 3], "told");
        }
        h.receipts(&[1, 2, 3], None, "after the older program's writes");
    });
}

/// Fuel is charged for the rows found, never for those looked at (15.12, "Fuel"); the candidates that have left are work.
#[test]
fn the_rows_found_are_fuel_and_the_candidates_that_left_are_work() {
    let mut h = Home::new(0);
    // Forty rows that were all on day 1; two stay.
    for id in 1..=40 {
        h.row(id, 1, 1, &t(1, 0));
    }
    for id in 3..=40 {
        h.date(id, Some(2), &t(5, 0));
    }
    // ids: the call 1, the read 1 + 2 rows. moved: and the read at the keys, 1 + 2 amounts.
    for (f, fuel) in [(IDS, 4), (MOVED, 7)] {
        let cell = h.day_ref(f, 1);
        match h.w.engine_with(|b| b.fuel(fuel - 1)).get(&cell, None) {
            Err(EngineError::BudgetExceeded { .. }) => {}
            other => panic!("{f} with fuel {}: {other:?}", fuel - 1),
        }
        // Work is another limit: 38 candidates that are looked at and do not have the value.
        match h.w.engine_with(|b| b.fuel(1000).work_limit(20)).get(&cell, None) {
            Err(EngineError::WorkExceeded { limit: 20 }) => {}
            other => panic!("{f} with a work limit of 20: {other:?}"),
        }
        let e = h.w.engine_with(|b| b.fuel(fuel).work_limit(1000));
        assert_eq!(got(&e.get(&cell, None)), Got::Value(2), "{f} with fuel {fuel}");
    }
    // A day no row was ever on: 1 + 1 + 0.
    let e = h.w.engine_with(|b| b.fuel(2));
    assert_eq!(got(&e.get(&h.day_ref(IDS, 9), None)), Got::Value(0));
}

/// Refused: a function that is worked out, no open argument, another type than the function returns, a blob. Only that each
/// is no answer: the codes are the formula language's, at definition.
#[test]
fn a_read_that_the_text_refuses_is_no_answer() {
    let mut w = world();
    type Read = fn(&mut dyn datumesh_engine::Inputs) -> Result<Vec<datumesh_engine::Member>, EvalError>;
    let bad: [(&str, Read); 4] = [
        ("calc.example.net/bad_worked_out", |i| i.read_where(MOVED, &pattern(&[("day", open())]), &num("5"))),
        ("calc.example.net/bad_no_open", |i| i.read_where(DATE, &pattern(&[("id", bound(num("1")))]), &num("1"))),
        ("calc.example.net/bad_type", |i| i.read_where(DATE, &pattern(&[("id", open())]), &text("1"))),
        ("calc.example.net/bad_blob", |i| {
            let blob = format!("{}:17:text/plain", "a".repeat(64));
            let blob = datumesh_core::Scalar::from_lexical(datumesh_core::Type::Blob, &blob).unwrap();
            i.read_where(DATE, &pattern(&[("id", open())]), &blob)
        }),
    ];
    for (name, read) in bad {
        w.native_fn(name, &[DATE, MOVED], &[], move |_, i, _| Ok(num(&read(i)?.len().to_string())));
    }
    let mut h = Home::on(w, 0);
    h.row(1, 1, 5, &t(1, 0));
    for (name, _) in bad {
        let g = got(&h.long.get(&h.w.cellref(name, &[]), None));
        assert!(!matches!(g, Got::Value(_)), "{name}: {g:?}");
    }
}

/// The value slice's manifest is served as any other, by the store's resolver and by the engine's.
#[test]
fn the_manifest_of_a_day_is_served() {
    let mut h = Home::new(0);
    h.row(1, 1, 5, &t(1, 0));
    let r = receipt_of(&h.long.get(&h.day_ref(IDS, 1), None).unwrap());
    let entry = &r.inputs()[0];
    let m = Manifest::from_json(&Resolver::manifest(&*h.long, entry).expect("served")).unwrap();
    assert_eq!(&m.entry(), entry);
    assert_eq!(m.slice(), &day_slice(&h.w, 1));
}
