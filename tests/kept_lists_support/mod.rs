//! Shared by tests/kept_lists.rs (compares an engine that keeps lists with one that does not) and
//! tests/kept_lists_guard.rs (the same scenarios on the default engine, with the expected values).
//! Included with `#[path]` after `mod common;`. It uses no new API: the engine is built by the caller.
//!
//! A scenario is a function over a [`Run`]: it stores versions through the world (a world publish
//! tells the engines registered in it, a "told" engine; a bare `builder().build()` engine is not
//! told: another writer), asks the engine, asserts the value when the run is strict, and leaves a
//! transcript (value and receipt hash of every answer, the text of every error) in `Run::seen`.
//! The comparison tests run a scenario in two worlds built alike and require the same transcript.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use super::common::wire::{matching, Wire};
use super::common::*;
use datumesh_core::json::{self, Value};
use datumesh_core::{Arg, Cell, CellRef, Manifest, Receipt, ReceiptBuilder, SigningKey, Withdrawal};
use datumesh_engine::{Answer, Engine, EngineBuilder, EngineError, Overrides};

pub const TEMP: &str = "rates.example.org/temp";
pub const TOTAL: &str = "calc.example.net/total";
pub const TOTALK: &str = "calc.example.net/total_plus_k";
pub const COUNT: &str = "calc.example.net/count";
pub const STR: &str = r#"{"type":"string","valid":false}"#;

pub fn t20() -> String {
    t(20, 0)
}

/// temp(region, station) stored; total(region) = sum of temp(region, *); total_plus_k(region, k) = total + k;
/// count(region) = the number of members.
pub fn world() -> World {
    let mut w = World::new();
    w.stored_fn(TEMP, &[("region", STR), ("station", STR)]);
    let members = |c: &Cell, i: &mut dyn datumesh_engine::Inputs| {
        let region = c.args["region"].scalar().unwrap().clone();
        i.read_slice(TEMP, &pattern(&[("region", bound(region)), ("station", open())]))
    };
    w.native_fn(TOTAL, &[TEMP], &[("region", STR)], move |c, i, _| {
        Ok(sum(members(c, i)?.iter().map(|m| &m.input.value)))
    });
    w.native_fn(TOTALK, &[TEMP], &[("region", STR), ("k", number_arg())], move |c, i, _| {
        let k = c.args["k"].scalar().unwrap().clone();
        Ok(add(&sum(members(c, i)?.iter().map(|m| &m.input.value)), &k))
    });
    w.native_fn(COUNT, &[TEMP], &[("region", STR)], move |c, i, _| Ok(num(&members(c, i)?.len().to_string())));
    w
}

pub fn temp(w: &World, region: &str, station: &str) -> Cell {
    w.cell(TEMP, &[("region", text(region)), ("station", text(station))])
}

pub fn temp_ref(w: &World, region: &str, station: &str) -> CellRef {
    w.cellref(TEMP, &[("region", text(region)), ("station", text(station))])
}

pub fn slice_ref(w: &World, region: &str) -> CellRef {
    let mut c = w.cellref(TEMP, &[("region", text(region))]);
    c.args.insert("station".into(), Arg::Slice);
    c
}

pub fn total(w: &World, region: &str) -> CellRef {
    w.cellref(TOTAL, &[("region", text(region))])
}

pub fn count(w: &World, region: &str) -> CellRef {
    w.cellref(COUNT, &[("region", text(region))])
}

pub fn totalk(w: &World, region: &str, k: i32) -> CellRef {
    w.cellref(TOTALK, &[("region", text(region)), ("k", num(&k.to_string()))])
}

/// An engine of `w` (the mesh host): `told` registers it in the world, so that a publish tells it; else it is
/// a process beside another writer. `memo0` builds it with no memo (every request goes through the store).
/// `tweak` is the only place a test names a builder setting.
pub fn engine(w: &World, told: bool, memo0: bool, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    let b = tweak(w.builder());
    let b = if memo0 { b.memo_capacity(0) } else { b };
    let e = Arc::new(b.build().unwrap());
    if told {
        w.engines.lock().unwrap().push(std::sync::Arc::downgrade(&e));
    }
    e
}

/// What a run saw, and the checks it makes.
pub struct Run<'a> {
    pub w: &'a World,
    pub e: &'a Engine,
    /// Whether the values asserted in the scenario are asserted (not for an untold engine with a memo, which
    /// serves what it knows: only the comparison with another engine means something there).
    pub strict: bool,
    pub seen: Vec<String>,
    pub last: Option<Receipt>,
    /// Clear the memo after every answer, as datumesh-local does after a question that stored versions.
    pub clear_after: bool,
}

impl<'a> Run<'a> {
    pub fn new(w: &'a World, e: &'a Engine, strict: bool) -> Run<'a> {
        Run { w, e, strict, seen: Vec::new(), last: None, clear_after: false }
    }

    /// Asks for `cell` as of `asof`; `want` is the value's text, or "!" for no value / an error.
    pub fn get(&mut self, cell: &CellRef, asof: Option<&str>, want: &str) {
        let line = match self.e.get(cell, asof) {
            Ok(a @ Answer::Receipt(_)) => {
                let r = receipt_of(&a);
                let line = format!("{} @{:?} = {} {}", cell.fn_name, asof, r.value().lexical(), r.hash());
                if self.strict {
                    assert_eq!(r.value().lexical(), want, "{} @{asof:?}", cell.fn_name);
                }
                self.last = Some(r);
                line
            }
            Ok(other) => {
                if self.strict {
                    assert_eq!(want, "!", "{} @{asof:?}: {other:?}", cell.fn_name);
                }
                self.last = None;
                format!("{} @{:?} = {other:?}", cell.fn_name, asof)
            }
            Err(e) => {
                if self.strict {
                    assert_eq!(want, "!", "{} @{asof:?}: {e}", cell.fn_name);
                }
                self.last = None;
                format!("{} @{:?} = ERR {e}", cell.fn_name, asof)
            }
        };
        self.seen.push(line);
        if self.clear_after {
            self.e.clear_memo();
        }
    }

    /// A scenario's answer (`Engine::whatif`).
    pub fn whatif(&mut self, cell: &CellRef, asof: Option<&str>, o: &Overrides, want: &str) {
        let line = match self.e.whatif(cell, asof, o, None) {
            Ok(s) => {
                if self.strict {
                    assert_eq!(s.value.lexical(), want, "whatif {} @{asof:?}", cell.fn_name);
                }
                format!("whatif {} @{:?} = {} {}", cell.fn_name, asof, s.value.lexical(), s.asof)
            }
            Err(e) => {
                if self.strict {
                    assert_eq!(want, "!", "whatif {} @{asof:?}: {e}", cell.fn_name);
                }
                format!("whatif {} = ERR {e}", cell.fn_name)
            }
        };
        self.seen.push(line);
    }

    pub fn publish(&self, region: &str, station: &str, v: &str, tx: &str) {
        self.w.publish(&temp(self.w, region, station), v, tx);
    }
}

// ---- scenarios over the north slice -----------------------------------------------------------------------

/// A new member between two requests.
pub fn sc_new_member(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    let (n, c) = (total(r.w, "north"), count(r.w, "north"));
    r.get(&n, Some(&t20()), "30");
    r.get(&n, Some(&t20()), "30");
    r.publish("north", "c", "5", &t(12, 0));
    r.get(&n, Some(&t20()), "35");
    r.get(&n, Some(&t20()), "35");
    r.get(&n, None, "35");
    r.get(&c, Some(&t20()), "3");
    r.publish("north", "d", "1", &t(12, 6));
    r.get(&n, Some(&t20()), "36");
    r.get(&c, Some(&t20()), "4");
    r.get(&n, None, "36");
}

/// A member corrected between two requests; a read before the correction is the old value, then again.
pub fn sc_corrected_member(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    let n = total(r.w, "north");
    r.get(&n, Some(&t20()), "30");
    r.publish("north", "a", "11", &t(13, 0));
    r.get(&n, Some(&t20()), "31");
    r.get(&n, Some(&t(12, 0)), "30");
    r.get(&n, Some(&t20()), "31");
    r.publish("north", "a", "12", &t(14, 0));
    r.get(&n, Some(&t20()), "32");
    r.get(&n, Some(&t(13, 12)), "31");
    r.get(&n, Some(&t20()), "32");
}

/// A member stored late with an earlier signed time (a backfill), and one signed late (asof after its tx).
pub fn sc_backfill(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    let n = total(r.w, "north");
    r.get(&n, Some(&t20()), "30");
    // c is recorded now but answers from the 5th: it is a member of every read from then on.
    r.publish("north", "c", "7", &t(5, 0));
    r.get(&n, Some(&t20()), "37");
    r.get(&n, Some(&t(5, 12)), "7");
    r.get(&n, Some(&t(10, 12)), "17");
    r.get(&n, Some(&t20()), "37");
    // d: recorded on the 9th, signed (answering) from the 18th.
    r.w.publish_late(&temp(r.w, "north", "d"), "1", &t(9, 0), &t(18, 0));
    r.get(&n, Some(&t20()), "38");
    r.get(&n, Some(&t(15, 0)), "37");
    r.get(&n, Some(&t20()), "38");
    r.get(&n, Some(&t(18, 0)), "38");
}

/// A member with a version after the asof, read at the earlier asof first and at the later first, both ways round.
pub fn sc_after_the_asof(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    r.publish("north", "c", "5", &t(25, 0));
    let n = total(r.w, "north");
    r.get(&n, Some(&t20()), "30");
    r.get(&n, Some(&t(26, 0)), "35");
    r.get(&n, Some(&t20()), "30");
    r.get(&n, Some(&t(26, 0)), "35");
    r.get(&n, None, "35");
    // The kept-at-the-later-asof first: a region whose later member is read before an earlier asof.
    r.publish("south", "a", "1", &t(10, 0));
    r.publish("south", "b", "2", &t(11, 0));
    let s = total(r.w, "south");
    r.get(&s, Some(&t(26, 0)), "3");
    r.get(&s, Some(&t(10, 12)), "1");
    r.get(&s, Some(&t(26, 0)), "3");
    r.get(&s, Some(&t(5, 0)), "0");
    r.get(&s, Some(&t(27, 0)), "3");
    // And a read between, after another write.
    r.publish("south", "c", "4", &t(28, 0));
    r.get(&s, Some(&t(27, 0)), "3");
    r.get(&s, Some(&t(29, 0)), "7");
    r.get(&s, Some(&t(27, 0)), "3");
}

/// An empty list, then a first member.
pub fn sc_empty_list(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    let (e, ec) = (total(r.w, "east"), count(r.w, "east"));
    r.get(&e, Some(&t20()), "0");
    r.get(&ec, Some(&t20()), "0");
    r.get(&e, Some(&t20()), "0");
    r.publish("east", "x", "4", &t(11, 0));
    r.get(&e, Some(&t20()), "4");
    r.get(&ec, Some(&t20()), "1");
    r.get(&total(r.w, "north"), Some(&t20()), "10");
}

/// A write to another slice of the same function (same fn_seq, not the same slice).
pub fn sc_other_slice(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    r.publish("south", "x", "1000", &t(11, 0));
    let n = total(r.w, "north");
    r.get(&n, Some(&t20()), "30");
    r.publish("south", "y", "1", &t(12, 0));
    r.get(&n, Some(&t20()), "30");
    r.get(&total(r.w, "south"), Some(&t20()), "1001");
    r.get(&n, Some(&t20()), "30");
    // A correction in the other slice, then one in this.
    r.publish("south", "x", "2000", &t(13, 0));
    r.get(&n, Some(&t20()), "30");
    r.publish("north", "b", "21", &t(14, 0));
    r.get(&n, Some(&t20()), "31");
    r.get(&total(r.w, "south"), Some(&t20()), "2001");
}

/// Different computed cells over one list, and a write between them.
pub fn sc_shared_list(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    r.publish("north", "c", "30", &t(12, 0));
    r.get(&total(r.w, "north"), Some(&t20()), "60");
    for k in 1..=6 {
        r.get(&totalk(r.w, "north", k), Some(&t20()), &(60 + k).to_string());
    }
    r.get(&count(r.w, "north"), Some(&t20()), "3");
    r.publish("north", "d", "1", &t(13, 0));
    for k in 7..=9 {
        r.get(&totalk(r.w, "north", k), Some(&t20()), &(61 + k).to_string());
    }
    r.get(&total(r.w, "north"), Some(&t20()), "61");
    r.get(&totalk(r.w, "north", 1), Some(&t20()), "62");
}

/// `clear_memo` and `memo_known_through`: after a clear nothing stale is served, whoever wrote.
pub fn sc_clear(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    let n = total(r.w, "north");
    r.get(&n, Some(&t20()), "30");
    r.publish("north", "c", "5", &t(12, 0));
    r.e.clear_memo();
    r.get(&n, Some(&t20()), "35");
    r.e.clear_memo();
    r.get(&n, Some(&t20()), "35");
    // The way datumesh-local uses it: the horizon is told, then the memo cleared when another process wrote.
    r.e.memo_known_through(r.w.store.seq_horizon().unwrap());
    r.publish("north", "d", "1", &t(13, 0));
    r.e.clear_memo();
    r.get(&n, Some(&t20()), "36");
    r.get(&totalk(r.w, "north", 1), Some(&t20()), "37");
    r.publish("north", "a", "11", &t(14, 0));
    r.e.clear_memo();
    r.get(&totalk(r.w, "north", 2), Some(&t20()), "39");
    r.get(&n, Some(&t20()), "37");
}

/// What-if over a kept list, both ways round: its values never reach the list, and it answers right when the
/// list is kept.
pub fn sc_whatif(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    r.publish("east", "a", "1", &t(10, 0));
    r.publish("east", "b", "2", &t(11, 0));
    let n = total(r.w, "north");
    // Kept first, then the scenario, then the real read.
    r.get(&n, Some(&t20()), "30");
    let o = Overrides::new().value(temp_ref(r.w, "north", "a"), num("100"));
    r.whatif(&n, Some(&t20()), &o, "120");
    r.get(&n, Some(&t20()), "30");
    r.whatif(&n, Some(&t20()), &o, "120");
    r.get(&count(r.w, "north"), Some(&t20()), "2");
    // The scenario first, on a list not read yet, then the real read.
    let e = total(r.w, "east");
    let oe = Overrides::new().value(temp_ref(r.w, "east", "b"), num("50"));
    r.whatif(&e, Some(&t20()), &oe, "51");
    r.get(&e, Some(&t20()), "3");
    r.whatif(&e, Some(&t20()), &oe, "51");
    r.get(&e, Some(&t20()), "3");
    // A whole member set, an added and a removed member, over the kept list.
    let all = Overrides::new().slice_members(slice_ref(r.w, "north"), vec![(temp_ref(r.w, "north", "z"), num("7"))]);
    r.whatif(&n, Some(&t20()), &all, "7");
    r.get(&n, Some(&t20()), "30");
    let none = Overrides::new().slice_members(slice_ref(r.w, "north"), vec![]);
    r.whatif(&n, Some(&t20()), &none, "0");
    r.get(&n, Some(&t20()), "30");
    let edit = Overrides::new().slice_full(
        slice_ref(r.w, "north"),
        None,
        vec![(temp_ref(r.w, "north", "d"), num("5"))],
        vec![temp_ref(r.w, "north", "b")],
    );
    r.whatif(&n, Some(&t20()), &edit, "15");
    r.get(&n, Some(&t20()), "30");
    r.whatif(&totalk(r.w, "north", 1), Some(&t20()), &o, "121");
    r.get(&totalk(r.w, "north", 1), Some(&t20()), "31");
    // A write after the scenario: the scenario and the real read see it.
    r.publish("north", "c", "5", &t(12, 0));
    r.whatif(&n, Some(&t20()), &o, "125");
    r.get(&n, Some(&t20()), "35");
    r.whatif(&n, None, &o, "125");
    r.get(&n, None, "35");
}

/// Reads and writes with the engine's `store_past_reads` and no clock help: a read at the clock's now and at
/// explicit times, repeated, as a client does.
pub fn sc_now_and_then(r: &mut Run) {
    r.publish("north", "a", "10", &t(10, 0));
    r.publish("north", "b", "20", &t(11, 0));
    let n = total(r.w, "north");
    r.get(&n, None, "30");
    r.get(&n, None, "30");
    r.publish("north", "c", "5", &t(12, 0));
    r.get(&n, None, "35");
    r.get(&n, Some(&t(11, 12)), "30");
    r.get(&n, None, "35");
}

/// Every scenario over the north slice.
/// A scenario over the north slice.
pub type Scenario = for<'a, 'b> fn(&'a mut Run<'b>);

pub fn scenarios() -> Vec<(&'static str, Scenario)> {
    vec![
        ("new_member", sc_new_member),
        ("corrected_member", sc_corrected_member),
        ("backfill", sc_backfill),
        ("after_the_asof", sc_after_the_asof),
        ("empty_list", sc_empty_list),
        ("other_slice", sc_other_slice),
        ("shared_list", sc_shared_list),
        ("clear", sc_clear),
        ("whatif", sc_whatif),
        ("now_and_then", sc_now_and_then),
    ]
}

// ---- withdrawal (the spec vectors of tests/engine_060_withdrawal_times.rs) --------------------------------------

pub const FXR: &str = "rates.example.org/fx_rate";
pub const FXTOTAL: &str = "calc.example.net/fx_total";
pub const D15: &str = "2024-03-15";
pub const T0: &str = "2024-03-10T12:00:00.000000Z";
pub const TW: &str = "2024-03-15T16:00:00.000000Z"; // the withdrawal's tx
pub const MIDDLE: &str = "2024-03-15T20:00:00.000000Z"; // after its tx, before its asof
pub const AW: &str = "2024-03-16T09:00:00.000000Z"; // its asof
pub const AFTER: &str = "2024-03-18T00:00:00.000000Z";
pub const T2: &str = "2024-03-20T08:30:00.000000Z"; // a valued version ends the withdrawal
pub const LATER: &str = "2024-03-25T00:00:00.000000Z";

fn vector(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/vectors/receipt/{name}.json"));
    json::parse(&std::fs::read(path).unwrap()).unwrap()
}

pub struct Fx {
    pub w: World,
    pub base: Receipt,
    pub key: SigningKey,
    pub wbytes: Vec<u8>,
    pub wd: Withdrawal,
}

impl Fx {
    pub fn cell(&self, date_: &str, quote: &str) -> Cell {
        let mut c = self.base.cell().clone();
        c.args = args(&[("base", text("EUR")), ("date", date(date_)), ("quote", text(quote))]);
        c
    }

    pub fn publish(&self, date_: &str, quote: &str, value: &str, tx: &str) -> String {
        let cell = self.cell(date_, quote);
        let r = ReceiptBuilder::new()
            .cell(cell.clone())
            .value(num(value))
            .valid(args(&[("date", date(date_))]))
            .asof(tx)
            .tx(tx)
            .issued(tx)
            .publisher(self.base.publisher())
            .signer_host(self.base.signer_host())
            .licence(self.base.licence())
            .summary(format!("1 EUR was worth {value} {quote}."))
            .sign(&self.key)
            .unwrap();
        let h = self.w.store.put_receipt(&receipt_json(&r)).unwrap();
        self.w.store.put_version(&cell.id(), tx, &h).unwrap();
        self.w.notify(&cell.id());
        h
    }

    pub fn withdraw(&self) -> String {
        let h = self.w.store.put_receipt(&self.wbytes).unwrap();
        let id = self.cell(D15, "USD").id();
        assert_eq!(id, self.wd.cell().id());
        self.w.store.put_version(&id, TW, &h).unwrap();
        self.w.notify(&id);
        h
    }

    pub fn total(&self, day: &str) -> CellRef {
        self.w.cellref(FXTOTAL, &[("day", date(day))])
    }
}

/// fx_rate (the vectors' descriptor, key and keypair): USD, GBP, JPY of 15 March and GBP, JPY of 16 March at T0;
/// fx_total(day) = the sum over quote of fx_rate(EUR, day, *).
pub fn fx_world() -> Fx {
    let mut w = World::new();
    let stored = vector("stored-number");
    let base = Receipt::from_json(stored.get("input").and_then(Value::as_str).unwrap().as_bytes()).unwrap();
    let s = stored.get("keypair").and_then(|k| k.get("seed")).and_then(Value::as_str).unwrap();
    let seed: [u8; 32] =
        (0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let key = SigningKey::from_seed(&seed);
    let key_doc = stored
        .get("keys")
        .and_then(|k| k.get(RATES))
        .and_then(|k| k.get("https"))
        .and_then(|h| h.get("body"))
        .and_then(Value::as_str)
        .unwrap()
        .as_bytes()
        .to_vec();
    w.store.put_namespace(RATES, &key_doc, "2024-01-01T00:00:00.000000Z").unwrap();
    let h =
        w.store.put_descriptor(&stored.get("recompute").and_then(|r| r.get("descriptor")).unwrap().to_jcs()).unwrap();
    assert_eq!(h, base.cell().fn_hash);
    w.store.bind_name(FXR, &h, BIND_TX).unwrap();
    w.native_fn(FXTOTAL, &[FXR], &[("day", r#"{"type":"date","valid":false}"#)], |c, i, _| {
        let day = c.args["day"].scalar().unwrap().clone();
        let ms =
            i.read_slice(FXR, &pattern(&[("base", bound(text("EUR"))), ("date", bound(day)), ("quote", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    let wbytes = vector("withdrawn-primary").get("input").and_then(Value::as_str).unwrap().as_bytes().to_vec();
    let wd = Withdrawal::from_json(&wbytes).unwrap();
    let x = Fx { w, base, key, wbytes, wd };
    for (q, v) in [("USD", "100"), ("GBP", "85"), ("JPY", "16000")] {
        x.publish(D15, q, v, T0);
    }
    x
}

/// A member withdrawn between two requests: the answer time carries the withdrawal (its tx and asof), before
/// the withdrawal's asof the member still answers, and a valued version ends it.
pub fn sc_withdrawal(x: &Fx, r: &mut Run) {
    let d = x.total(D15);
    r.get(&d, Some(AFTER), "16185");
    r.get(&d, Some(LATER), "16185");
    x.withdraw();
    r.get(&d, Some(AFTER), "16085");
    if r.strict {
        let rc = r.last.as_ref().unwrap();
        assert_eq!((rc.tx(), rc.asof()), (TW, AW), "the withdrawal counts in the answer's tx and asof");
    }
    r.get(&d, Some(MIDDLE), "16185");
    if r.strict {
        assert_eq!(r.last.as_ref().unwrap().asof(), T0, "before the withdrawal's asof: the members' latest");
    }
    r.get(&d, Some(AFTER), "16085");
    r.get(&d, Some(LATER), "16085");
    if r.strict {
        let rc = r.last.as_ref().unwrap();
        assert_eq!((rc.tx(), rc.asof()), (TW, AW));
    }
    r.get(&d, Some(AFTER), "16085");
    x.publish(D15, "USD", "110", T2);
    r.get(&d, Some(LATER), "16195");
    r.get(&d, Some(AFTER), "16085");
    r.get(&d, Some(LATER), "16195");
}

/// The list read (and kept) first at a later asof than the withdrawal's, the withdrawal then stored.
pub fn sc_withdrawal_after_kept_later(x: &Fx, r: &mut Run) {
    let d = x.total(D15);
    r.get(&d, Some(LATER), "16185");
    r.get(&d, Some(AFTER), "16185");
    x.withdraw();
    r.get(&d, Some(LATER), "16085");
    r.get(&d, Some(AFTER), "16085");
    r.get(&d, Some(MIDDLE), "16185");
    r.get(&d, Some(LATER), "16085");
}

// ---- licences ---------------------------------------------------------------------------------------------------

pub const LOCAL: &str = "local.invalid";
pub const R1: &str = "https://rates.example.org/licences/restricted";
pub const R2: &str = "https://rates.example.org/licences/other-restricted";

/// temp(region, station) with members of two restricted licences; total over them; the namespace of an unrooted host.
pub fn licensed_world() -> World {
    let w = world();
    w.store.put_namespace(LOCAL, &key_doc(LOCAL, &key_for(LOCAL)), "2020-01-01T00:00:00.000000Z").unwrap();
    w
}

/// An engine on the unrooted host `LOCAL`, accepting `accepted` (told when `told`).
pub fn local_engine(
    w: &World,
    told: bool,
    accepted: &[&str],
    tweak: impl FnOnce(EngineBuilder) -> EngineBuilder,
) -> Arc<Engine> {
    let acc: Vec<String> = accepted.iter().map(|s| s.to_string()).collect();
    let b = Engine::builder(w.store.clone(), LOCAL)
        .signing_key(key_for(LOCAL))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())))
        .accepted_licences(acc);
    let e = Arc::new(tweak(b).build().unwrap());
    if told {
        w.engines.lock().unwrap().push(Arc::downgrade(&e));
    }
    e
}

fn set(l: &[&str]) -> std::collections::BTreeSet<String> {
    l.iter().map(|s| s.to_string()).collect()
}

/// Accepted licences changed between requests over a kept list: the refusal is the one an engine that keeps
/// nothing gives (`NotAccepted` naming the restricted licences not accepted), at once, every time.
pub fn sc_licences(r: &mut Run) {
    r.w.publish_licensed(&temp(r.w, "north", "a"), "1", &t(10, 0), R1);
    r.w.publish_licensed(&temp(r.w, "north", "b"), "2", &t(11, 0), R2);
    let n = total(r.w, "north");
    let refused = |r: &mut Run, names: &[&str]| {
        let line = match r.e.get(&n, Some(&t20())) {
            Err(e @ EngineError::NotAccepted { .. }) => {
                let EngineError::NotAccepted { licences, .. } = &e else { unreachable!() };
                let mut want: Vec<String> = names.iter().map(|s| s.to_string()).collect();
                want.sort();
                if r.strict {
                    assert_eq!(licences, &want);
                }
                format!("refused: {e}")
            }
            other => panic!("not NotAccepted: {other:?}"),
        };
        r.seen.push(line);
    };
    refused(r, &[R1, R2]);
    refused(r, &[R1, R2]);
    r.e.set_accepted_licences(set(&[R1]));
    refused(r, &[R2]);
    r.e.set_accepted_licences(set(&[R1, R2]));
    r.get(&n, Some(&t20()), "3");
    if r.strict {
        assert_eq!(r.last.as_ref().unwrap().licence(), datumesh_engine::LOCAL_DERIVATION_LICENCE);
    }
    r.get(&n, Some(&t20()), "3");
    r.e.set_accepted_licences(set(&[]));
    refused(r, &[R1, R2]);
    r.e.set_accepted_licences(set(&[R1, R2]));
    r.get(&n, Some(&t20()), "3");
    // A new member under a third licence, stored between two requests: the refusal names it.
    r.w.publish_licensed(&temp(r.w, "north", "c"), "4", &t(12, 0), "https://rates.example.org/licences/third");
    refused(r, &["https://rates.example.org/licences/third"]);
    r.e.set_accepted_licences(set(&[R1, R2, "https://rates.example.org/licences/third"]));
    r.get(&n, Some(&t20()), "7");
}

// ---- receipts and records --------------------------------------------------------------------------------------

/// Every receipt the mesh signed verifies at level recomputed, through the engine's resolver for its asof (a
/// manifest held, else rebuilt from the row, else from the members as of the asof).
pub fn verify_issued(w: &World, e: &Engine, what: &str) -> usize {
    let keys = all_keys();
    let receipts = w.issued_receipts();
    for bytes in &receipts {
        let r = Receipt::from_json(bytes).unwrap();
        let resolver = e.resolver_for(r.asof());
        let out = datumesh_core::verify(bytes, &keys, Some(&resolver as &dyn datumesh_core::Resolver), None);
        assert!(out.ok, "{what}: {out:?}\n{}", String::from_utf8_lossy(bytes));
        assert_eq!(out.level, Some(datumesh_core::Level::Recomputed), "{what}: {out:?}");
    }
    receipts.len()
}

/// The slice entries the issued computed receipts cite.
pub fn slice_entries(w: &World) -> Vec<String> {
    let mut out: Vec<String> = w
        .issued_receipts()
        .iter()
        .flat_map(|b| Receipt::from_json(b).unwrap().inputs().to_vec())
        .filter(|i| i.starts_with("slice:"))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The member-set row of every slice entry is held, and its manifest when `store_manifests`; the manifest's
/// members are the receipt hashes of the members.
pub fn assert_records(w: &World, store_manifests: bool, what: &str) {
    let entries = slice_entries(w);
    assert!(!entries.is_empty(), "{what}: no slice entry");
    for e in &entries {
        let row = w.store.member_set(e).unwrap().unwrap_or_else(|| panic!("{what}: no member-set row for {e}"));
        assert_eq!(&row.entry, e);
        match (store_manifests, w.store.manifest(e)) {
            (true, Some(m)) => {
                let m = Manifest::from_json(&m).unwrap();
                assert_eq!(m.members().len() as u64, row.members, "{what}: {e}");
                assert_eq!(m.members_hash(), row.members_hash, "{what}: {e}");
            }
            (true, None) => panic!("{what}: no manifest for {e}"),
            (false, m) => assert!(m.is_none(), "{what}: a manifest under MemberSetOnly for {e}"),
        }
    }
}

/// The records scenario: a cold read, then other computed cells over the list from memory (Store policy and
/// MemberSetOnly): their receipts, rows and manifests are there and verify.
pub fn records_run(w: &World, e: &Engine, store_manifests: bool) {
    w.publish(&temp(w, "north", "a"), "10", &t(10, 0));
    w.publish(&temp(w, "north", "b"), "20", &t(11, 0));
    let mut r = Run::new(w, e, true);
    r.get(&total(w, "north"), Some(&t20()), "30");
    for k in 1..=3 {
        r.get(&totalk(w, "north", k), Some(&t20()), &(30 + k).to_string());
    }
    assert_records(w, store_manifests, "after the cold read and three from memory");
    assert_eq!(verify_issued(w, e, "from memory"), 4);
    // A new member: a new entry, written and verified; the old receipts still verify.
    w.publish(&temp(w, "north", "c"), "5", &t(12, 0));
    r.get(&totalk(w, "north", 4), Some(&t20()), "39");
    r.get(&totalk(w, "north", 5), Some(&t20()), "40");
    assert_eq!(slice_entries(w).len(), 2, "two member sets were read");
    assert_records(w, store_manifests, "after a new member");
    assert_eq!(verify_issued(w, e, "after a new member"), 6);
}

// ---- counting statements ---------------------------------------------------------------------------------------

/// An engine on a wire-counted store of `w`'s database (tweaked by the caller).
pub fn counted(w: &World, wire: &Wire, memo0: bool, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Engine {
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let b = Engine::builder(store, MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())));
    let b = tweak(b);
    (if memo0 { b.memo_capacity(0) } else { b }).build().unwrap()
}

/// Statements that read a slice's members: `slice_values` (the value queries end `ORDER BY a.name), c.sort_key`).
pub fn member_reads(sql: &std::collections::BTreeMap<String, usize>) -> usize {
    matching(sql, "ORDER BY a.name), c.sort_key")
}

/// Statements that write a slice record: a member-set row or a manifest.
pub fn record_writes(sql: &std::collections::BTreeMap<String, usize>) -> usize {
    matching(sql, "INSERT INTO member_sets") + matching(sql, "INSERT INTO manifests")
}

pub struct Counts {
    /// Member reads of the first request, a cold one.
    pub cold: usize,
    /// Member reads of 15 requests for other computed cells over the same list.
    pub after: usize,
    /// Record writes of those 15 requests.
    pub records_after: usize,
    /// Member reads of 10 requests for new cells over the list after another writer stored a member.
    pub after_write: usize,
}

/// Many requests over one list, then a write by another writer (the world's store handle, not the engine's), then many more.
pub fn count_run(w: &World, wire: &Wire, e: &Engine) -> Counts {
    w.publish(&temp(w, "north", "a"), "10", &t(10, 0));
    w.publish(&temp(w, "north", "b"), "20", &t(11, 0));
    w.publish(&temp(w, "north", "c"), "30", &t(12, 0));
    wire.take();
    let n = total(w, "north");
    assert_eq!(receipt_of(&e.get(&n, Some(&t20())).unwrap()).value(), &num("60"));
    let sql = wire.take();
    let cold = member_reads(&sql);
    for k in 1..=15 {
        let a = e.get(&totalk(w, "north", k), Some(&t20())).unwrap();
        assert_eq!(receipt_of(&a).value(), &num(&(60 + k).to_string()));
    }
    let sql = wire.take();
    let (after, records_after) = (member_reads(&sql), record_writes(&sql));
    w.publish(&temp(w, "north", "d"), "1", &t(13, 0));
    wire.take();
    for k in 16..=25 {
        let a = e.get(&totalk(w, "north", k), Some(&t20())).unwrap();
        assert_eq!(receipt_of(&a).value(), &num(&(61 + k).to_string()), "right at once after the write");
    }
    let after_write = member_reads(&wire.take());
    Counts { cold, after, records_after, after_write }
}

// ---- threads ----------------------------------------------------------------------------------------------------

fn tx_of(i: usize) -> String {
    format!("2024-03-10T{:02}:{:02}:00.000000Z", i / 60, i % 60)
}

/// Two threads read the total while a third stores members of value 1 one by one: every answer is a count that
/// was true at its asof (between the members stored when it began and when it ended), and a reader never sees a
/// smaller one than it saw before.
pub fn threads_run(w: Arc<World>, e: Arc<Engine>, members: usize) {
    let done = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for reader in 0..2 {
        let (w, e, done, finished) = (w.clone(), e.clone(), done.clone(), finished.clone());
        readers.push(std::thread::spawn(move || {
            let cell = if reader == 0 { total(&w, "north") } else { totalk(&w, "north", 0) };
            let mut last = 0i128;
            let mut reads = 0;
            loop {
                let stop = finished.load(Ordering::SeqCst);
                let before = done.load(Ordering::SeqCst) as i128;
                let v = int(receipt_of(&e.get(&cell, Some(&t20())).unwrap()).value());
                let after = done.load(Ordering::SeqCst) as i128;
                // The writer counts a member after storing it: a member stored but not yet counted may already be
                // seen, so `after + 1` is a right answer; the lower bound stays strict (nothing counted is missed).
                assert!(before <= v && v <= after + 1, "reader {reader}: {v} not in {before}..={}", after + 1);
                assert!(v >= last, "reader {reader}: {v} after {last}");
                last = v;
                reads += 1;
                if stop {
                    break;
                }
            }
            reads
        }));
    }
    let writer = {
        let (w, done, finished) = (w.clone(), done.clone(), finished.clone());
        std::thread::spawn(move || {
            for i in 0..members {
                w.publish(&temp(&w, "north", &format!("s{i:03}")), "1", &tx_of(i));
                done.fetch_add(1, Ordering::SeqCst);
                std::thread::yield_now();
            }
            finished.store(true, Ordering::SeqCst);
        })
    };
    writer.join().unwrap();
    let reads: Vec<i32> = readers.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(reads.iter().all(|&n| n >= 2), "{reads:?}");
    let last = receipt_of(&e.get(&total(&w, "north"), Some(&t20())).unwrap());
    assert_eq!(last.value(), &num(&members.to_string()), "after the writer: all of them");
}

/// An engine on a store handle of its own (a second `PgStore` on the world's database), tweaked by the caller.
pub fn handle_engine(w: &World, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(w.db().store());
    let b = Engine::builder(store, MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())));
    Arc::new(tweak(b).build().unwrap())
}

/// Empties the store of every manifest and member-set row (a restored or pruned database).
pub fn empty_records(w: &World) {
    let mut c = w.db().client();
    // The tables are append-only (triggers refuse DELETE); a restore leaves them empty, so this connection alone
    // switches the triggers off (session_replication_role = replica) around the DELETE, then back.
    c.batch_execute(
        "SET session_replication_role = replica; DELETE FROM member_sets; DELETE FROM manifest_members; \
         DELETE FROM manifests; SET session_replication_role = DEFAULT",
    )
    .unwrap();
}
