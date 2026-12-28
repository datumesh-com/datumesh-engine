//! The what-if that reaches every list (row 15 of 28 December 2026; BRIEF-row-15-what-if.md, DESIGN-what-if-every-list.md;
//! provisional; SPEC 5.9). Written from the brief before the source, not compiled or run here.
//!
//! THE RULE: for each cell it changes a what-if says what it holds, a value or nothing, and every read the cell belongs to sees
//! that, whichever list the change was written under. The answer is the one the books would give if the change were recorded.
//!
//! The figures are worked out by hand, and each case is also asked of a copy of the books in which the change is recorded: the
//! three must agree. Every case is asked where nothing was held, where the real figures were asked first, and without memory; each
//! figure alone and all of them together, in both orders; and afterwards nothing is written and the real figures are what they
//! were ([`says`]). The world is `common/whatif_support.rs`; the random test is `whatif_every_list_walk.rs`.
//!
//! In the place of `whatif_lists_missed.rs`, which held the old rule: the values left as they were, and the lists named that the
//! change did not reach.

mod common;
#[path = "common/stop_support.rs"]
mod stop_support;
#[path = "common/whatif_support.rs"]
mod whatif_support;

use common::*;
use datumesh_core::{Fault, Slice};
use datumesh_engine::{Engine, EngineError, Overrides, Solve};
use stop_support::define;
use whatif_support::*;

const V: fn(i128) -> Said = Said::Value;
const NONE: Said = Said::NoValue(None);

/// The amounts of the design: r1 (1200, day 1) = 100, r2 (1300, day 1) = 10, r3 (1200, day 2) = 5. `r4` is not recorded.
fn r1() -> Key {
    amount(1200, 1, 1)
}
fn r2() -> Key {
    amount(1300, 1, 2)
}
fn r3() -> Key {
    amount(1200, 2, 3)
}
fn r4() -> Key {
    amount(1200, 1, 4)
}

fn amounts() -> Books {
    Books::from([(r1(), 100), (r2(), 10), (r3(), 5)])
}

/// Ids 1 and 2 on day 1 and id 3 on day 2, each with a fee; id 8 has a fee and no date.
fn dated() -> Books {
    let dates = [(1, 1), (2, 1), (3, 2)].map(|(id, day)| (date_of(id), day));
    let fees = [(1, 5), (2, 7), (3, 9), (8, 100)].map(|(id, v)| (fee(id, 1), v));
    dates.into_iter().chain(fees).collect()
}

fn all_amounts() -> List {
    list(AMOUNT, &[None, None, None])
}

fn stop(day: i64) -> Said {
    Said::Stop { text: GATE_TEXT.into(), cell: fig(GATE, &[day]).to_string() }
}

/// Every figure of `want` under `change`, of one engine: alone, and together in both orders.
fn scenarios(l: &Ledger, e: &Engine, change: &[Put], want: &[(Fig, Said)], what: &str) {
    let o = overrides(&l.w, change);
    let new = new_in(&l.books, change);
    for (f, said) in want {
        let a = e.whatif(&f.cellref(&l.w), None, &o, None);
        assert_eq!(&scenario(&a), said, "{what}: {f}, alone");
        if let Ok(a) = &a {
            assert_eq!(not_recorded(a), new, "{what}: {f}: the cells that are new");
        }
    }
    for turned in [false, true] {
        let mut order: Vec<&(Fig, Said)> = want.iter().collect();
        if turned {
            order.reverse();
        }
        let cells: Vec<_> = order.iter().map(|(f, _)| f.cellref(&l.w)).collect();
        let answers = e.whatif_many(&cells, None, &o).unwrap_or_else(|e| panic!("{what}: together: {e:?}"));
        assert_eq!(answers.len(), order.len());
        for ((f, said), a) in order.into_iter().zip(&answers) {
            assert_eq!(&scenario(a), said, "{what}: {f}, together with the others (turned: {turned})");
            if let Ok(a) = a {
                assert_eq!(not_recorded(a), new, "{what}: {f}, together: the cells that are new");
            }
        }
    }
}

/// The what-if `change` over `books` says `want`, and so do the books in which it is recorded.
fn says(books: &Books, change: &[Put], want: &[(Fig, Said)], what: &str) {
    let l = Ledger::new(books);
    let real = |e: &Engine| -> Vec<Said> { want.iter().map(|(f, _)| recorded(e, &f.cellref(&l.w), None)).collect() };
    let before = rows(&l.w);
    scenarios(&l, &l.engine(), change, want, &format!("{what}: nothing held"));
    assert_eq!(rows(&l.w), before, "{what}: a scenario writes nothing");
    let held = l.engine();
    let was = real(&held);
    let before = rows(&l.w);
    scenarios(&l, &held, change, want, &format!("{what}: the real figures held"));
    scenarios(&l, &l.engine(), change, want, &format!("{what}: the real figures stored"));
    scenarios(&l, &l.bare(), change, want, &format!("{what}: no memory"));
    assert_eq!(rows(&l.w), before, "{what}: a scenario writes nothing");
    assert_eq!(real(&held), was, "{what}: the real figures afterwards");
    assert_eq!(real(&l.engine()), was, "{what}: the real figures afterwards, of a fresh engine");
    // The oracle of the random test, held against the hand.
    let effect = effect(books, change).unwrap_or_else(|c| panic!("{what}: the test's own rule refuses it: {c}"));
    let mut copy = Ledger::new(books);
    copy.record(&effect);
    let e = copy.engine();
    for (f, said) in want {
        assert_eq!(&recorded(&e, &f.cellref(&copy.w), None), said, "{what}: {f}: the books with the change recorded");
    }
}

// ---- a row that comes ---------------------------------------------------------------------------------------------------------

/// Written under any list it belongs to, under two, as a value alone, or as a member of a new member set: one answer.
#[test]
fn a_row_added_is_in_every_list_it_belongs_to() {
    let want = [
        (fig(ACC, &[1200]), V(145)),
        (fig(ACC, &[1300]), V(10)),
        (fig(DAY, &[1]), V(150)),
        (fig(ACC_DAY, &[1200, 1]), V(140)),
        (fig(ACC_DAY, &[1300, 1]), V(10)),
        // A range, both ends in it, and one it is not in.
        (fig(BETWEEN, &[1, 1]), V(150)),
        (fig(BETWEEN, &[1, 3]), V(155)),
        (fig(BETWEEN, &[2, 3]), V(5)),
        (fig(ALL, &[]), V(155)),
        (itself(&r4()), V(40)),
        (fig(ALONE, &[1200, 1, 4]), V(41)),
        (fig(SAFE_ALONE, &[1200, 1, 4]), V(40)),
        (fig(LAST, &[1200, 1]), V(40)),
        (fig(LAST, &[1200, 2]), V(5)),
        (fig(TWICE_ALL, &[]), V(310)),
        (fig(BAL, &[2]), V(155)),
        (fig(UP, &[1]), V(150)),
        (fig(GATE, &[1]), stop(1)),
        (fig(ABOVE, &[1]), stop(1)),
        (fig(ABOVE, &[2]), V(5)),
        // Through an older function, by its hash.
        (fig(CHILD, &[1]), V(151)),
        (fig(GRANDCHILD, &[1]), V(1151)),
    ];
    let row = [(r4(), 40)];
    says(&amounts(), &[added(of_account(1200), &row)], &want, "under its account");
    says(&amounts(), &[added(of_day(1), &row)], &want, "under its day");
    says(&amounts(), &[added(all_amounts(), &row)], &want, "under the list of all");
    says(&amounts(), &[value(r4(), 40)], &want, "a value alone");
    says(&amounts(), &[added(of_account(1200), &row), added(of_day(1), &row)], &want, "under two lists");
    let set = list(AMOUNT, &[Some(1200), Some(1), None]);
    says(&amounts(), &[members(set, &[(r4(), 40), (r1(), 100)])], &want, "in a member set");
}

// ---- a row that goes ----------------------------------------------------------------------------------------------------------

/// It is in no list, and read alone it has no value, as a withdrawn one.
#[test]
fn a_row_removed_is_gone_from_every_list_and_has_no_value() {
    let want = [
        (fig(ACC, &[1200]), V(5)),
        (fig(DAY, &[1]), V(10)),
        (fig(ACC_DAY, &[1200, 1]), V(0)),
        (fig(BETWEEN, &[1, 1]), V(10)),
        (fig(ALL, &[]), V(15)),
        (itself(&r1()), NONE),
        (fig(ALONE, &[1200, 1, 1]), NONE),
        // Whatever the body makes of it: a recorded cell without a value, read alone, leaves the figure without one.
        (fig(SAFE_ALONE, &[1200, 1, 1]), NONE),
        (fig(LAST, &[1200, 1]), Said::NoValue(Some(Fault::Empty))),
        (fig(LAST, &[1200, 2]), V(5)),
        (fig(TWICE_ALL, &[]), V(30)),
        (fig(BAL, &[2]), V(15)),
        (fig(GATE, &[1]), V(10)),
        (fig(CHILD, &[1]), V(11)),
        (fig(GRANDCHILD, &[1]), V(1011)),
    ];
    says(&amounts(), &[removed(of_account(1200), &[r1()])], &want, "under its account");
    says(&amounts(), &[removed(of_day(1), &[r1()])], &want, "under its day");
    says(&amounts(), &[removed(all_amounts(), &[r1()])], &want, "under the list of all");
    let twice = [removed(of_day(1), &[r1()]), removed(of_account(1200), &[r1()])];
    says(&amounts(), &twice, &want, "under two lists that say the same");
    says(&amounts(), &[members(list(AMOUNT, &[Some(1200), Some(1), None]), &[])], &want, "an empty member set");
}

/// What a figure makes of nothing: a fault, and what catches a fault.
#[test]
fn the_last_rows_of_a_day_removed() {
    let want = [
        (fig(DAY, &[1]), V(0)),
        (fig(GATE, &[1]), Said::NoValue(Some(Fault::DivZero))),
        (fig(ABOVE, &[1]), V(-1)),
        (fig(ALL, &[]), V(5)),
    ];
    says(&amounts(), &[removed(all_amounts(), &[r2(), r1()])], &want, "both rows of the day");
}

/// Its own rows are in all their lists, and the rows it leaves out are gone from all.
#[test]
fn a_member_set_says_what_is_there_for_every_list() {
    let want = [
        (fig(ACC, &[1200]), V(7)),
        (fig(DAY, &[1]), V(10)),
        (fig(DAY, &[2]), V(7)),
        (fig(ALL, &[]), V(17)),
        (fig(BETWEEN, &[1, 2]), V(17)),
        (fig(ALONE, &[1200, 1, 1]), NONE),
        (fig(ALONE, &[1200, 2, 3]), V(8)),
    ];
    says(&amounts(), &[members(of_account(1200), &[(r3(), 7)])], &want, "one row of two");
    // The same from two sides: the row left out here is taken out there, the row given here is given there.
    let change = [removed(of_day(1), &[r1()]), members(of_account(1200), &[(r3(), 7)]), value(r3(), 7)];
    says(&amounts(), &change, &want, "and the others say the same");
}

// ---- the rows whose value is this, and the class's objects -----------------------------------------------------------------------

#[test]
fn the_rows_of_a_value_and_the_objects_there_are_follow() {
    let absent = || Said::NoValue(Some(Fault::Absent));
    let moved = [
        (fig(COUNT, &[1]), V(1)),
        (fig(COUNT, &[2]), V(2)),
        (fig(COUNT_ALL, &[2]), V(2)),
        (fig(MOVED, &[1]), V(7)),
        (fig(MOVED, &[2]), V(14)),
        (fig(CLASS_TOTAL, &[]), V(7 + 8 + 11)),
    ];
    says(&dated(), &[value(date_of(1), 2)], &moved, "id 1 moves to the other day");
    // An object that is not there: by a value alone, and under the list.
    let come = [
        (fig(COUNT, &[1]), V(3)),
        (fig(COUNT_ALL, &[1]), V(3)),
        (fig(MOVED, &[1]), V(112)),
        (fig(UP, &[1]), V(112)),
        (fig(OBJECT, &[8]), V(101)),
        (fig(CLASS_TOTAL, &[]), V(6 + 8 + 11 + 101)),
    ];
    says(&dated(), &[value(date_of(8), 1)], &come, "id 8 has a date");
    says(&dated(), &[added(dates(), &[(date_of(8), 1)])], &come, "id 8 added to the list of dates");
    let gone = [
        (fig(COUNT, &[1]), V(1)),
        (fig(MOVED, &[1]), V(5)),
        (fig(OBJECT, &[2]), NONE),
        (fig(CLASS_TOTAL, &[]), V(6 + 11)),
    ];
    says(&dated(), &[removed(dates(), &[date_of(2)])], &gone, "id 2 removed");
    // A row without a fee: no sum, never a smaller one.
    let bare = [
        (fig(COUNT, &[1]), V(3)),
        (fig(MOVED, &[1]), absent()),
        (fig(SAFE_MOVED, &[1]), V(-1)),
        (fig(UP, &[1]), absent()),
        (fig(OBJECT, &[9]), V(1)),
        (fig(CLASS_TOTAL, &[]), V(6 + 8 + 11 + 1)),
    ];
    says(&dated(), &[value(date_of(9), 1)], &bare, "id 9 has no fee");
    let no_fee = [(fig(MOVED, &[1]), absent()), (fig(SAFE_MOVED, &[1]), V(-1)), (fig(CLASS_TOTAL, &[]), V(1 + 8 + 11))];
    says(&dated(), &[removed(list(FEE, &[Some(1), None]), &[fee(1, 1)])], &no_fee, "the fee of id 1 removed");
    // Another fee of a row of the day: a cell that the read at the listed keys has now.
    let more = [(fig(MOVED, &[1]), V(15)), (fig(MOVED, &[2]), V(9)), (fig(CLASS_TOTAL, &[]), V(9 + 8 + 11))];
    says(&dated(), &[value(fee(1, 2), 3)], &more, "a second fee of id 1");
}

// ---- contradictions -----------------------------------------------------------------------------------------------------------------

/// Refused in both orders, whatever is asked, and of the whole when several figures are asked.
#[test]
fn a_what_if_that_contradicts_itself_is_refused() {
    const TWO: &str = "E_CANON_ARG_DUPLICATE";
    const MEMBER: &str = "E_SLICE_MEMBER";
    let (acc, day) = (|| of_account(1200), || of_day(1));
    let cases = [
        ("two values", value(r4(), 1), value(r4(), 2), TWO),
        // Two value overrides of one cell are refused, whatever they say.
        ("one value given twice", value(r4(), 1), value(r4(), 1), TWO),
        ("a value and another added", value(r4(), 1), added(acc(), &[(r4(), 2)]), TWO),
        ("two values under two lists", added(acc(), &[(r4(), 1)]), added(day(), &[(r4(), 2)]), TWO),
        ("a value and another in a member set", value(r1(), 1), members(acc(), &[(r1(), 2), (r3(), 5)]), TWO),
        ("added, and another in a member set", added(day(), &[(r4(), 1)]), members(acc(), &[(r4(), 2)]), TWO),
        ("a value, and removed", value(r1(), 1), removed(acc(), &[r1()]), MEMBER),
        ("a value, and left out of a member set", value(r1(), 1), members(acc(), &[(r3(), 5)]), MEMBER),
        ("a new cell, and left out of a member set", value(r4(), 1), members(day(), &[]), MEMBER),
        ("added, and left out of a member set", added(day(), &[(r4(), 1)]), members(acc(), &[(r1(), 100)]), MEMBER),
        ("removed, and in a member set", removed(day(), &[r1()]), members(acc(), &[(r1(), 100)]), MEMBER),
    ];
    let l = Ledger::new(&amounts());
    let e = l.engine();
    let figures = [fig(ACC, &[1200]), fig(COUNT, &[1])].map(|f| f.cellref(&l.w));
    for (what, one, other, code) in cases {
        for change in [[one.clone(), other.clone()], [other, one]] {
            assert_eq!(effect(&l.books, &change), Err(code), "{what}: the test's own rule");
            let o = overrides(&l.w, &change);
            // Also of a figure that reads none of it.
            for f in &figures {
                match e.whatif(f, None, &o, None) {
                    Err(EngineError::Override(c)) => assert_eq!(c, code, "{what}: {change:?}"),
                    x => panic!("{what}: {change:?}: {x:?}"),
                }
            }
            match e.whatif_many(&figures, None, &o) {
                Err(EngineError::Override(c)) => assert_eq!(c, code, "{what}, together: {change:?}"),
                x => panic!("{what}, together: {change:?}: {x:?}"),
            }
        }
    }
}

/// The same value under two lists, or as a value and under a list, is no contradiction, and counts once. Among the overrides of the
/// answer it stands where it was written.
#[test]
fn the_same_value_twice_counts_once() {
    let row = [(r4(), 40)];
    let want = [(fig(DAY, &[1]), V(150)), (fig(ACC, &[1200]), V(145)), (fig(ALL, &[]), V(155))];
    let cases = [
        ("a value and the same added", vec![value(r4(), 40), added(of_day(1), &row)]),
        ("under two lists", vec![added(of_day(1), &row), added(of_account(1200), &row)]),
        (
            "in a member set and as a value",
            vec![members(of_account(1200), &[(r1(), 100), (r3(), 5), (r4(), 40)]), value(r4(), 40)],
        ),
    ];
    for (what, change) in cases {
        says(&amounts(), &change, &want, what);
        let l = Ledger::new(&amounts());
        let a = l.engine().whatif(&fig(ALL, &[]).cellref(&l.w), None, &overrides(&l.w, &change), None).unwrap();
        assert_eq!(a.overrides.len(), 2, "{what}: {:?}", a.overrides);
    }
}

// ---- the cells that are new -----------------------------------------------------------------------------------------------------------

/// In the order written, inside a list too, each once; a recorded cell and a removed one are not named.
#[test]
fn the_answer_names_the_new_cells_in_the_order_written() {
    let l = Ledger::new(&amounts());
    let (x, y) = (amount(1300, 5, 5), amount(1300, 4, 4));
    let change = [
        value(r2(), 1),
        added(of_account(1300), &[(x.clone(), 1), (y.clone(), 2)]),
        removed(of_day(1), &[r1()]),
        members(of_day(2), &[(amount(9, 2, 9), 1), (r3(), 5), (amount(8, 2, 8), 1)]),
        value(y.clone(), 2),
        value(amount(7, 6, 7), 1),
    ];
    let want: Vec<String> =
        [x, y, amount(9, 2, 9), amount(8, 2, 8), amount(7, 6, 7)].iter().map(Key::to_string).collect();
    let o = overrides(&l.w, &change);
    // Whatever the figure reads: also one that reads none of them.
    for f in [fig(ALL, &[]), fig(COUNT, &[1])] {
        let a = l.engine().whatif(&f.cellref(&l.w), None, &o, None).unwrap();
        assert_eq!(not_recorded(&a), want, "{f}");
    }
    assert_eq!(want[0], "rates.example.org/amount(account: 1300, day: 5, n: 5)", "the canonical call");
}

/// Not recorded is: no version with a value as of the instant the scenario is of. A worked-out cell is never new.
#[test]
fn a_cell_is_new_as_of_the_instant_of_the_scenario() {
    let mut l = Ledger::new(&amounts());
    let was = l.record(&Effect::from([(r2(), Some(10))]));
    let there = l.record(&Effect::from([(r4(), Some(30))]));
    let gone = l.record(&Effect::from([(r4(), None)]));
    let e = l.engine();
    let (o, cell) = (overrides(&l.w, &[value(r4(), 40)]), fig(DAY, &[1]).cellref(&l.w));
    for (asof, new) in [(&was, true), (&there, false), (&gone, true)] {
        let a = e.whatif(&cell, Some(asof), &o, None).unwrap();
        assert_eq!(int(&a.value), 150, "as of {asof}");
        assert_eq!(!not_recorded(&a).is_empty(), new, "as of {asof}: {:?}", not_recorded(&a));
    }
    // The list of worked-out figures keeps the members its definition gives it, and has the value given.
    let twice = l.w.cellref(TWICE, &[("day", num("1"))]);
    let a = e.whatif(&fig(TWICE_ALL, &[]).cellref(&l.w), None, &Overrides::new().value(twice, num("1000")), None);
    let a = a.unwrap();
    assert_eq!(int(&a.value), 1010);
    assert_eq!(not_recorded(&a), Vec::<String>::new());
    // Nothing given, nothing new.
    let none = removed(of_day(1), &[r1()]);
    let a = e.whatif(&cell, None, &overrides(&l.w, &[none]), None).unwrap();
    assert_eq!((int(&a.value), not_recorded(&a)), (10, vec![]));
}

/// The two calls for a caller that lists cells itself: a list of recorded cells as the change leaves it, and which cell a refusal
/// is of.
#[test]
fn a_list_as_the_change_leaves_it_and_the_cell_of_a_refusal() {
    let l = Ledger::new(&amounts());
    let e = l.engine();
    let hash = r1().cell(&l.w).fn_hash;
    let text =
        format!(r#"{{"args":{{"account":"*","day":"*","n":"*"}},"fn":"amount","fn_hash":"{hash}","ns":"{RATES}"}}"#);
    let all = Slice::from_json(text.as_bytes()).unwrap();
    let recorded: Vec<_> = l.books.keys().map(|k| k.cell(&l.w)).collect();
    let left = |change: &[Put]| -> Vec<String> {
        let cells = e.whatif_list(&all, recorded.clone(), None, &overrides(&l.w, change)).unwrap();
        let mut calls: Vec<String> = cells.iter().map(call).collect();
        calls.sort();
        calls
    };
    let calls = |keys: &[Key]| -> Vec<String> {
        let mut calls: Vec<String> = keys.iter().map(Key::to_string).collect();
        calls.sort();
        calls
    };
    assert_eq!(left(&[value(r4(), 40)]), calls(&[r1(), r2(), r3(), r4()]), "one comes");
    assert_eq!(left(&[value(r1(), 1)]), calls(&[r1(), r2(), r3()]), "one has another value, and is there once");
    assert_eq!(left(&[removed(of_day(1), &[r1()])]), calls(&[r2(), r3()]), "one goes, under another list");
    assert_eq!(left(&[members(of_account(1200), &[(r4(), 1)])]), calls(&[r2(), r4()]), "a member set of another list");
    assert_eq!(left(&[value(date_of(1), 1)]), calls(&[r1(), r2(), r3()]), "a cell of another function");

    let conflict = |change: &[Put], solve: Option<&Solve>| {
        e.override_conflict(&overrides(&l.w, change), solve, None).unwrap().map(|c| (call(&c.cell), c.code))
    };
    assert_eq!(conflict(&[value(r1(), 1), added(of_day(1), &[(r4(), 2)])], None), None);
    let two = conflict(&[value(r4(), 1), added(of_day(1), &[(r4(), 2)])], None);
    assert_eq!(two, Some((r4().to_string(), "E_CANON_ARG_DUPLICATE")));
    let gone = removed(of_day(1), &[r1()]);
    let both = conflict(&[value(r2(), 1), gone.clone(), value(r1(), 1)], None);
    assert_eq!(both, Some((r1().to_string(), "E_SLICE_MEMBER")));
    let day = fig(DAY, &[1]).cellref(&l.w);
    let varied = Solve::new(r1().cellref(&l.w), day, num("50"), num("0"), num("80"));
    assert_eq!(conflict(&[gone], Some(&varied)), Some((r1().to_string(), "E_SLICE_MEMBER")), "the varied cell");
}

// ---- solve -------------------------------------------------------------------------------------------------------------------------------

/// The varied cell is a cell given a value: it joins its lists, is named last, and may not be taken away as well. The ends are
/// chosen so that the first middle is the answer: the figures of this world take whole numbers only.
#[test]
fn solve_varies_a_cell_that_is_not_recorded() {
    let l = Ledger::new(&amounts());
    let e = l.engine();
    let of = |f: Fig| f.cellref(&l.w);
    let solve = Solve::new(r4().cellref(&l.w), of(fig(DAY, &[1])), num("150"), num("0"), num("80"));
    let other = amount(1300, 3, 9);
    let o = overrides(&l.w, &[value(other.clone(), 1)]);
    for (f, want) in [(fig(DAY, &[1]), 150), (fig(ALL, &[]), 156), (fig(CHILD, &[1]), 151)] {
        let a = e.whatif(&of(f.clone()), None, &o, Some(&solve)).unwrap_or_else(|e| panic!("{f}: {e:?}"));
        assert_eq!(int(&a.value), want, "{f}");
        let (cell, found) = a.solved.clone().unwrap();
        assert_eq!((cell, int(&found)), (r4().cell(&l.w), 40), "{f}");
        assert_eq!(not_recorded(&a), [other.to_string(), r4().to_string()], "{f}: the varied cell last");
    }
    // Recorded, removed and varied; and left out of the member set of a list it belongs to.
    let r1_varied = Solve::new(r1().cellref(&l.w), of(fig(DAY, &[1])), num("50"), num("0"), num("80"));
    let left_out = members(of_day(1), &[(r2(), 10)]);
    for (what, solve, change) in [
        ("removed", &r1_varied, removed(of_account(1200), &[r1()])),
        ("left out", &r1_varied, left_out.clone()),
        ("new, and left out", &solve, left_out),
    ] {
        match e.whatif(&of(fig(DAY, &[1])), None, &overrides(&l.w, &[change]), Some(solve)) {
            Err(EngineError::Override(c)) => assert_eq!(c, "E_SLICE_MEMBER", "{what}"),
            x => panic!("{what}: {x:?}"),
        }
    }
}

// ---- an older function, a past time ----------------------------------------------------------------------------------------------------

/// A read at a past time: the name meant another function then, and the change holds at every instant read (5.9). `versions` gives
/// the versions recorded, each with the value given to the cell when it is given one. The figure is held first: one answered from
/// memory without the change is the fault looked for.
#[test]
fn a_read_at_a_past_time_through_an_older_function_sees_the_change() {
    const NAMED: &str = "calc.example.net/named";
    const PAST: &str = "calc.example.net/past";
    const PAST_UP: &str = "calc.example.net/past_up";
    const VERSIONS: &str = "calc.example.net/versions";
    let day = [("day", number_arg())];
    let mut l = Ledger::new(&Books::new());
    let first = l.record(&amounts().into_iter().map(|(k, v)| (k, Some(v))).collect());
    let last = l.record(&Effect::from([(r1(), Some(999))]));
    define(&l.w, NAMED, "named", &[DAY], &day, BIND_TX, |c, i, _| i.read(DAY, &c.args));
    define(&l.w, NAMED, "named anew", &[RATE], &day, "2025-07-01T00:00:00.000000Z", |_, i, _| {
        i.read(RATE, &args(&[("account", num("1"))]))
    });
    let then = first.clone();
    define(&l.w, PAST, "past", &[NAMED], &day, BIND_TX, move |c, i, _| Ok(i.read_asof(NAMED, &c.args, &then)?.value));
    define(&l.w, PAST_UP, "past_up", &[PAST], &day, BIND_TX, |c, i, _| Ok(add(&i.read(PAST, &c.args)?, &num("1000"))));
    let row = args(&[("account", num("1200")), ("day", num("1")), ("n", num("1"))]);
    define(&l.w, VERSIONS, "versions", &[AMOUNT], &[], BIND_TX, move |_, i, _| {
        let all = i.read_versions(AMOUNT, &row, &first, &last)?;
        Ok(sum(all.iter().map(|v| &v.value)))
    });
    let one = [("day", num("1"))];
    let (past, up, versions) = (l.w.cellref(PAST, &one), l.w.cellref(PAST_UP, &one), l.w.cellref(VERSIONS, &[]));
    let held = l.engine();
    for (who, e) in [("held", held), ("fresh", l.engine()), ("no memory", l.bare())] {
        if who == "held" {
            assert_eq!(recorded(&e, &past, None), V(110), "the books");
            assert_eq!(recorded(&e, &up, None), V(1110), "the books");
            assert_eq!(recorded(&e, &versions, None), V(1099), "the books");
        }
        for (change, want, both) in [
            (value(r1(), 1), 11, 2),
            (value(r4(), 40), 150, 1099),
            (added(of_account(1200), &[(r4(), 40)]), 150, 1099),
            (removed(of_account(1200), &[r1()]), 10, 1099),
        ] {
            let o = overrides(&l.w, std::slice::from_ref(&change));
            let ask = |cell| scenario(&e.whatif(cell, None, &o, None));
            assert_eq!(ask(&up), V(1000 + want), "{who}: two above: {change}");
            assert_eq!(ask(&past), V(want), "{who}: {change}");
            assert_eq!(ask(&versions), V(both), "{who}: the two versions of r1: {change}");
        }
        assert_eq!(recorded(&e, &up, None), V(1110), "{who}: the books afterwards");
    }
}

/// One engine, one change after another: nothing of one is in the next.
#[test]
fn one_change_never_answers_for_another() {
    let l = Ledger::new(&amounts());
    let e = l.engine();
    let changes = [
        (vec![value(r4(), 40)], [150, 155, 151]),
        (vec![value(r4(), 41)], [151, 156, 152]),
        (vec![removed(of_day(1), &[r1()])], [10, 15, 11]),
        (vec![value(r3(), 6)], [110, 116, 111]),
    ];
    let cells = [fig(DAY, &[1]), fig(ALL, &[]), fig(CHILD, &[1])].map(|f| f.cellref(&l.w));
    for turn in 0..2 {
        for (change, want) in &changes {
            let o = overrides(&l.w, change);
            let got: Vec<Said> = e.whatif_many(&cells, None, &o).unwrap().iter().map(scenario).collect();
            assert_eq!(got, want.map(V), "turn {turn}: {change:?}");
            for (cell, want) in cells.iter().zip(want) {
                assert_eq!(scenario(&e.whatif(cell, None, &o, None)), V(*want), "turn {turn}, alone: {change:?}");
            }
        }
    }
}
