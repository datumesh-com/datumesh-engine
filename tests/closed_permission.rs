//! A permission closed, and then the way of a kept figure moves (SPEC 8.5, 9.2; decided on 25 December 2026: refuse; provisional). A
//! figure worked out from restricted data while the publisher declared that licence stays readable after the entry is closed: its receipt
//! is entitled at its own `issued`. When its inputs change and give an equal value, early cutoff would keep it, and the old receipt would
//! stand for a new statement: that this is the figure of the inputs as they are now. That statement is made after the close, so it is
//! refused as a new computation is. Written before the source, NOT compiled or run by me.
//!
//! The world: `a` (open) says which way `top` takes; every way gives 10.
//!
//! | a | `top` reads, besides a | under | after the close |
//! |---|---|---|---|
//! | 1 | r | R1 | the figure as it was held |
//! | 2 | o, then the same r | open, R1 | refused, `declaration_not_open` |
//! | 3 | q | R1, another cell | refused, `declaration_not_open` |
//! | 4 | s | R2, whose entry stays open | given, a new receipt under R2 |
//! | 5 | u | R3, never declared | refused, `not_declared` |
//! | 6 | o | open | given, a new receipt under the open licence: 8.5 step 5, no permission is needed |
//!
//! `above` = `top` + 0, declared alike: where `top` is refused it is refused too, for the cell of `top`. `total` = the sum of the recorded
//! `row(n)`, all under R1.
//!
//! Each history is run with a long-lived engine (told of the versions, as `World` does), one with memory 0, and a fresh engine for every
//! question; and with the entry closed in two ways: its end announced from the start, and a key document recorded at the close. Every
//! wrong answer is listed at the end.
//!
//! Red on the source before the change, by reading: p2 (ways 2 and 3), p4, p5, p6 and the last step of p7. The others say what must not
//! change.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::Receipt;
use datumesh_engine::{Answer, Engine, EngineError};

const A: &str = "rates.example.org/a";
const R: &str = "rates.example.org/r";
const Q: &str = "rates.example.org/q";
const S: &str = "rates.example.org/s";
const U: &str = "rates.example.org/u";
const O: &str = "rates.example.org/o";
const ROW: &str = "rates.example.org/row";
const TOP: &str = "calc.example.net/top";
const ABOVE: &str = "calc.example.net/above";
const TOTAL: &str = "calc.example.net/total";

const OPEN: &str = "CC-BY-4.0";
const R1: &str = "https://rates.example.org/licences/restricted";
const R2: &str = "https://rates.example.org/licences/other-restricted";
const R3: &str = "https://rates.example.org/licences/never-declared";
const FROM: &str = "2020-01-01T00:00:00.000000Z";

/// The minutes of the entry's end and of the start of the next one.
const CLOSE: u32 = 20;
const REOPEN: u32 = 40;

const NOT_OPEN: &str = "refused, declaration_not_open, for top";

/// The instant `m` minutes into the test's hour.
fn at(m: u32) -> String {
    format!("2026-01-01T00:{m:02}:00.000000Z")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Who {
    LongLived,
    Memory0,
    Fresh,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Closed {
    /// The key document had the end from the start.
    Announced,
    /// A key document with the end is recorded at the close.
    Recorded,
}

/// The declarations of `top`, `above` and `total`: R1 in the windows given, and R2 without an end.
fn declarations(r1: &[(String, Option<String>)]) -> String {
    let mut entries: Vec<String> = r1
        .iter()
        .map(|(from, to)| match to {
            Some(t) => format!(r#"{{"licence":"{R1}","valid_from":"{from}","valid_to":"{t}"}}"#),
            None => format!(r#"{{"licence":"{R1}","valid_from":"{from}"}}"#),
        })
        .collect();
    entries.push(format!(r#"{{"licence":"{R2}","valid_from":"{FROM}"}}"#));
    let entries = entries.join(",");
    let of: Vec<String> = [ABOVE, TOP, TOTAL].iter().map(|f| format!(r#""{f}":[{entries}]"#)).collect();
    format!("{{{}}}", of.join(","))
}

/// One world with one kind of engine and one way of closing.
struct Home {
    w: World,
    who: Who,
    closed: Closed,
    engine: Arc<Engine>,
    wrong: Vec<String>,
}

impl Home {
    /// Every way gives 10, `a` is 1, the entry for R1 is open; the clock stands at minute 5.
    fn new(who: Who, closed: Closed) -> Home {
        let mut w = World::new();
        // An argument name each: with one signature they would share one function hash.
        for (f, k) in [(A, "ka"), (R, "kr"), (Q, "kq"), (S, "ks"), (U, "ku"), (O, "ko")] {
            w.stored_fn(f, &[(k, number_arg())]);
        }
        w.stored_fn(ROW, &[("n", number_arg())]);
        w.native_fn(TOP, &[A, R, Q, S, U, O], &[], |_, i, _| {
            let mut read = |f: &str, k: &str| i.read(f, &args(&[(k, num("1"))]));
            match int(&read(A, "ka")?) {
                1 => read(R, "kr"),
                2 => {
                    read(O, "ko")?;
                    read(R, "kr")
                }
                3 => read(Q, "kq"),
                4 => read(S, "ks"),
                5 => read(U, "ku"),
                _ => read(O, "ko"),
            }
        });
        w.native_fn(ABOVE, &[TOP], &[], |_, i, _| Ok(add(&i.read(TOP, &args(&[]))?, &num("0"))));
        w.native_fn(TOTAL, &[ROW], &[], |_, i, _| {
            let rows = i.read_slice(ROW, &pattern(&[("n", open())]))?;
            Ok(sum(rows.iter().map(|m| &m.input.value)))
        });
        let end = (closed == Closed::Announced).then(|| at(CLOSE));
        w.declare(CALC, &declarations(&[(FROM.to_string(), end)]));
        w.clock.set(&at(1));
        let engine = w.engine_with(|b| if who == Who::Memory0 { b.memo_capacity(0) } else { b });
        let mut h = Home { w, who, closed, engine, wrong: Vec::new() };
        for f in [R, Q, S, U, O] {
            h.put(1, f, "10");
        }
        h.put(1, A, "1");
        h.row(1, "1", "4");
        h.row(1, "2", "6");
        h.w.clock.set(&at(5));
        h
    }

    /// Records the one cell of `f` at minute `m`, under its licence, and moves the clock a minute on.
    fn put(&mut self, m: u32, f: &str, v: &str) {
        let (k, licence) = match f {
            A => ("ka", OPEN),
            R => ("kr", R1),
            Q => ("kq", R1),
            S => ("ks", R2),
            U => ("ku", R3),
            O => ("ko", OPEN),
            _ => panic!("{f}"),
        };
        self.w.clock.set(&at(m));
        self.w.publish_licensed(&self.w.cell(f, &[(k, num("1"))]), v, &at(m), licence);
        self.w.clock.set(&at(m + 1));
    }

    fn row(&mut self, m: u32, n: &str, v: &str) {
        self.w.clock.set(&at(m));
        self.w.publish_licensed(&self.w.cell(ROW, &[("n", num(n))]), v, &at(m), R1);
        self.w.clock.set(&at(m + 1));
    }

    /// Records the publisher's key document, at minute `m`.
    fn record(&mut self, m: u32, declarations: &str) {
        self.w.clock.set(&at(m));
        self.w.store.put_namespace(CALC, &key_doc_with(CALC, &key_for(CALC), declarations), &at(m)).unwrap();
        self.w.clock.set(&at(m + 1));
    }

    /// The entry for R1 ends; the clock stands a minute after.
    fn close(&mut self) {
        if self.closed == Closed::Recorded {
            self.record(CLOSE, &declarations(&[(FROM.to_string(), Some(at(CLOSE)))]));
        }
        self.w.clock.set(&at(CLOSE + 1));
    }

    /// A second entry for R1, from minute 40 on.
    fn open_again(&mut self) {
        let both = [(FROM.to_string(), Some(at(CLOSE))), (at(REOPEN), None)];
        self.record(REOPEN, &declarations(&both));
    }

    /// The answer for `f` in one line, and the receipt when there is one.
    fn ask(&self, f: &str, asof: Option<&str>) -> (String, Option<Receipt>) {
        let e = if self.who == Who::Fresh { self.w.engine() } else { self.engine.clone() };
        match e.get(&self.w.cellref(f, &[]), asof) {
            Ok(a @ Answer::Receipt(_)) => {
                let r = receipt_of(&a);
                (format!("{} under {}", r.value().lexical(), r.licence()), Some(r))
            }
            Err(EngineError::Unlicensed { cell_id, reason }) => {
                let named = [TOP, ABOVE, TOTAL].into_iter().find(|f| self.w.cell(f, &[]).id() == cell_id);
                let named = named.map_or("another cell", |f| f.rsplit('/').next().unwrap());
                (format!("refused, {}, for {named}", reason.as_str()), None)
            }
            other => (format!("{other:?}"), None),
        }
    }

    fn note(&mut self, what: String) {
        self.wrong.push(format!("{:?}, {:?}: {what}", self.who, self.closed));
    }

    /// Asks `f` twice; each time it must be `want`. The receipt of the second.
    fn expect(&mut self, f: &str, want: &str, when: &str) -> Option<Receipt> {
        let mut last = None;
        for again in ["", ", asked again"] {
            let (got, r) = self.ask(f, None);
            if got != want {
                self.note(format!("{f} {when}{again}: {got}, not {want}"));
            }
            last = r;
        }
        last
    }

    /// Asks each of `figures`, 10 under R1: the receipts to compare with.
    fn hold(&mut self, figures: &[&str]) -> Vec<(String, String)> {
        let mut held = Vec::new();
        for f in figures {
            let r = self.expect(f, &given(R1), "while the entry is open");
            held.push((f.to_string(), r.map_or("none".to_string(), |r| r.hash().to_string())));
        }
        held
    }

    /// Each figure is given with the very receipt it had.
    fn same(&mut self, held: &[(String, String)], asof: Option<&str>, when: &str) {
        for (f, hash) in held {
            for again in ["", ", asked again"] {
                let (got, r) = self.ask(f, asof);
                if r.as_ref().map(|r| r.hash()) != Some(hash.as_str()) {
                    self.note(format!("{f} {when}{again}: {got}, not the receipt it had"));
                }
            }
        }
    }

    /// After a refusal: as of before the change the figure is what it was, nothing was signed, and with the entry open again it is
    /// given, 10 under R1.
    fn refused_then_open_again(&mut self, held: &[(String, String)], signed: usize) {
        self.same(held, Some(&at(CLOSE + 2)), "as of after the close and before the change");
        let now = self.w.issued_receipts().len();
        if now != signed {
            self.note(format!("{now} receipts are signed, not {signed}: a refusal signs nothing"));
        }
        self.open_again();
        for (f, _) in held {
            self.expect(f, &given(R1), "with the entry open again");
        }
    }

    fn signed(&self) -> usize {
        self.w.issued_receipts().len()
    }
}

/// The value of every way, under this licence.
fn given(licence: &str) -> String {
    format!("10 under {licence}")
}

/// Runs a history with every kind of engine and both ways of closing.
fn each(history: impl Fn(&mut Home)) {
    let mut wrong = Vec::new();
    for closed in [Closed::Announced, Closed::Recorded] {
        for who in [Who::LongLived, Who::Memory0, Who::Fresh] {
            let mut h = Home::new(who, closed);
            history(&mut h);
            wrong.append(&mut h.wrong);
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// 1. Nothing moved: after the close every figure is given with the receipt it had, also when a cell that is on no way changes.
#[test]
fn p1_a_figure_whose_inputs_did_not_change_stays_as_it_is() {
    each(|h| {
        let held = h.hold(&[ABOVE, TOP, TOTAL]);
        h.close();
        h.same(&held, None, "after the close");
        h.put(30, Q, "12");
        h.put(32, O, "13");
        h.same(&held, None, "after a change of cells it does not read");
        let signed = h.signed();
        if signed != 3 {
            h.note(format!("{signed} receipts are signed, not 3"));
        }
    });
}

/// 2. The way moves to one that rests on data under R1, the same cell or another, with an equal value: refused, `above` with it.
#[test]
fn p2_a_way_over_data_under_the_closed_licence_is_refused() {
    for way in ["2", "3"] {
        each(|h| {
            let held = h.hold(&[ABOVE, TOP]);
            h.close();
            h.same(&held, None, "after the close");
            let signed = h.signed();
            h.put(30, A, way);
            h.expect(ABOVE, NOT_OPEN, &format!("by way {way}"));
            h.expect(TOP, NOT_OPEN, &format!("by way {way}"));
            h.refused_then_open_again(&held, signed);
        });
    }
}

/// 3. The way moves to one that needs no closed permission: a new receipt under the licence the rule gives now. A licence that was never
///    declared is refused as ever.
#[test]
fn p3_a_way_that_does_not_need_the_closed_permission_follows_the_rule() {
    for (way, want) in [("4", given(R2)), ("5", "refused, not_declared, for top".to_string()), ("6", given(OPEN))] {
        each(|h| {
            let held = h.hold(&[ABOVE, TOP]);
            h.close();
            h.put(30, A, way);
            for (f, old) in &held {
                let r = h.expect(f, &want, &format!("by way {way}"));
                if r.is_some_and(|r| r.hash() == old || r.issued() < at(CLOSE).as_str()) {
                    h.note(format!("{f} by way {way}: the old receipt, which carries {R1}"));
                }
            }
            h.same(&held, Some(&at(CLOSE + 2)), "as of before the change");
        });
    }
}

/// 4. Rows of a list under R1 change and the sum is the same: refused.
#[test]
fn p4_a_list_whose_rows_changed_and_whose_sum_is_the_same_is_refused() {
    each(|h| {
        let held = h.hold(&[TOTAL]);
        h.close();
        h.same(&held, None, "after the close");
        let signed = h.signed();
        h.row(30, "1", "3");
        h.row(32, "2", "7");
        h.expect(TOTAL, "refused, declaration_not_open, for total", "with 3 and 7 in place of 4 and 6");
        h.refused_then_open_again(&held, signed);
    });
}

/// 5. A row more, of 0: another list, the same sum: refused.
#[test]
fn p5_a_row_more_that_adds_nothing_is_refused() {
    each(|h| {
        let held = h.hold(&[TOTAL]);
        h.close();
        let signed = h.signed();
        h.row(30, "3", "0");
        h.expect(TOTAL, "refused, declaration_not_open, for total", "with a third row of 0");
        h.refused_then_open_again(&held, signed);
    });
}

/// 6. An input recorded again with the value it had, on the same way: the open one, or the restricted one. The inputs are others (their
///    receipts), the value is equal: read here as a change of the inputs, so refused.
#[test]
fn p6_an_input_recorded_again_with_its_value_is_a_change_of_the_inputs() {
    for (f, v) in [(A, "1"), (R, "10")] {
        each(|h| {
            let held = h.hold(&[ABOVE, TOP]);
            h.close();
            let signed = h.signed();
            h.put(30, f, v);
            h.expect(ABOVE, NOT_OPEN, &format!("with {f} recorded again"));
            h.expect(TOP, NOT_OPEN, &format!("with {f} recorded again"));
            h.refused_then_open_again(&held, signed);
        });
    }
}

/// 7. The way moved while the entry was open, and the figure was proved over it then: what was stated while it was allowed stands after
///    the close, although the receipt names the inputs of the first way. The next move is refused.
#[test]
fn p7_a_figure_proved_over_its_new_way_before_the_close_stays() {
    each(|h| {
        let held = h.hold(&[ABOVE, TOP]);
        h.put(10, A, "3");
        h.same(&held, None, "by way 3 while the entry is open (early cutoff)");
        h.close();
        h.same(&held, None, "by way 3 after the close");
        h.put(30, A, "1");
        h.expect(ABOVE, NOT_OPEN, "back by way 1 after the close");
        h.expect(TOP, NOT_OPEN, "back by way 1 after the close");
    });
}

/// 8. Another value is a new computation, and was refused before too.
#[test]
fn p8_another_value_is_refused_as_ever() {
    each(|h| {
        let held = h.hold(&[ABOVE, TOP]);
        h.close();
        let signed = h.signed();
        h.put(30, R, "11");
        h.expect(ABOVE, NOT_OPEN, "with r = 11");
        h.expect(TOP, NOT_OPEN, "with r = 11");
        h.same(&held, Some(&at(CLOSE + 2)), "as of before the change");
        if h.signed() != signed {
            h.note("a refusal signed a receipt".to_string());
        }
        h.open_again();
        h.expect(TOP, &format!("11 under {R1}"), "with the entry open again");
    });
}
