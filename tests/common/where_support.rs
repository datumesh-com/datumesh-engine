//! Support of the tests of the rows by value (provisional; SPEC 15.13 "The rows whose value is this",
//! CONTRACT-where-engine.md): the world, the oracle over the recorded versions, and a home that asks every kind of engine.
//!
//! Included with `#[path = "common/where_support.rs"] mod where_support;` (the shared `common/mod.rs` is a released file and
//! is not changed).
//!
//! Recorded: `date(id)` and `account(id)` (numbers), `amount(id, no)` (a row may have several amounts, so the read at the
//! listed keys has a second open argument, contract case 8). Worked out, each by `day`: `ids` how many rows are on the day;
//! `moved` the sum of their amounts, read at their keys only; `movedk(day, k)` the same plus k; `moved_acc(day, acc)` through
//! two such reads; `bal` = `bal(day - 1)` + `moved`; `up` and `up2` one and two above `moved`; `safe` is `moved` in one body
//! with the missing amount caught (-1); `safe_up` catches it one above; `whole(k)` = the sum of EVERY amount plus k;
//! `both` = 1000 * the sum of every amount + `moved`, the whole list and the keyed read in one body, `both2` with the keyed
//! read first.
//!
//! The oracle ([`Truth`]) is the recorded versions, worked out in Rust: a version answers from its asof on, and of those that
//! answer the latest tx does. No second engine gives a value.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use datumesh_core::{Args, Cell, CellRef, Manifest, ReceiptBuilder, Scalar, Slice};
use datumesh_engine::{Answer, Engine, EngineError, EvalError, Inputs, Member};
use datumesh_store::KeySet;

use crate::common::*;

pub const DATE: &str = "rates.example.org/date";
pub const ACCOUNT: &str = "rates.example.org/account";
pub const AMOUNT: &str = "rates.example.org/amount";
pub const IDS: &str = "calc.example.net/ids";
pub const MOVED: &str = "calc.example.net/moved";
pub const MOVEDK: &str = "calc.example.net/movedk";
pub const MOVED_ACC: &str = "calc.example.net/moved_acc";
pub const BAL: &str = "calc.example.net/bal";
pub const UP: &str = "calc.example.net/up";
pub const UP2: &str = "calc.example.net/up2";
pub const SAFE: &str = "calc.example.net/safe";
pub const SAFE_UP: &str = "calc.example.net/safe_up";
pub const WHOLE: &str = "calc.example.net/whole";
pub const BOTH: &str = "calc.example.net/both";
pub const BOTH2: &str = "calc.example.net/both2";
pub const OPEN: &str = "CC-BY-4.0";
pub const R1: &str = "https://rates.example.org/licences/restricted";

/// The figures by day alone, the highest first: a figure asked after one that rests on it is no question of its own.
pub const BY_DAY: [&str; 9] = [UP2, SAFE_UP, BAL, BOTH, BOTH2, SAFE, UP, MOVED, IDS];

// ---- the provisional names, one place each ---------------------------------------------------------------------------

/// The rows of recorded function `f` whose value, as of the question's instant, is `v`.
pub fn where_rows(i: &mut dyn Inputs, f: &str, v: &Scalar) -> Result<Vec<Member>, EvalError> {
    i.read_where(f, &pattern(&[("id", open())]), v)
}

/// The key set of these values of the open argument `id`.
pub fn ids_set(ids: impl IntoIterator<Item = Scalar>) -> KeySet {
    let keys: BTreeSet<Vec<Scalar>> = ids.into_iter().map(|v| vec![v]).collect();
    KeySet::new(["id".to_string()].into_iter().collect(), keys.into_iter().collect()).unwrap()
}

/// The amounts at the keys of `rows`: every line of each (`for_each(amount(id: *, no: *), rows)`).
pub fn amounts_at(i: &mut dyn Inputs, rows: &[Member]) -> Result<Vec<Member>, EvalError> {
    let keys = ids_set(rows.iter().map(|m| m.args["id"].scalar().unwrap().clone()));
    i.read_slice_at_keys(AMOUNT, &pattern(&[("id", open()), ("no", open())]), &keys)
}

// ---- the world ---------------------------------------------------------------------------------------------------------

pub fn total(ms: &[Member]) -> Scalar {
    sum(ms.iter().map(|m| &m.input.value))
}

fn arg(c: &Cell, k: &str) -> Scalar {
    c.args[k].scalar().unwrap().clone()
}

fn whole(i: &mut dyn Inputs) -> Result<i128, EvalError> {
    Ok(int(&total(&i.read_slice(AMOUNT, &pattern(&[("id", open()), ("no", open())]))?)))
}

pub fn moved(i: &mut dyn Inputs, day: &Scalar) -> Result<Scalar, EvalError> {
    let rows = where_rows(i, DATE, day)?;
    Ok(total(&amounts_at(i, &rows)?))
}

/// The recorded function `name`, told from others with the same arguments by `body`, bound at BIND_TX.
pub fn stored_as(w: &World, name: &str, body: &str, decls: &[(&str, &str)]) -> String {
    let h = w.store.put_descriptor(&descriptor("stored", body, &[], decls)).unwrap();
    w.store.bind_name(name, &h, BIND_TX).unwrap();
    h
}

pub fn world() -> World {
    world_on(World::new())
}

/// The functions of the world, on a world whose store the test has chosen.
pub fn world_on(mut w: World) -> World {
    let n = number_arg();
    stored_as(&w, DATE, "date", &[("id", n)]);
    stored_as(&w, ACCOUNT, "account", &[("id", n)]);
    stored_as(&w, AMOUNT, "amount", &[("id", n), ("no", n)]);
    let day: [(&str, &str); 1] = [("day", n)];
    w.native_fn(IDS, &[DATE], &day, |c, i, _| Ok(num(&where_rows(i, DATE, &arg(c, "day"))?.len().to_string())));
    w.native_fn(MOVED, &[DATE, AMOUNT], &day, |c, i, _| moved(i, &arg(c, "day")));
    w.native_fn(MOVEDK, &[DATE, AMOUNT], &[("day", n), ("k", n)], |c, i, _| {
        Ok(add(&moved(i, &arg(c, "day"))?, &arg(c, "k")))
    });
    w.native_fn(MOVED_ACC, &[DATE, ACCOUNT, AMOUNT], &[("acc", n), ("day", n)], |c, i, _| {
        let by_day = where_rows(i, DATE, &arg(c, "day"))?;
        let by_acc = where_rows(i, ACCOUNT, &arg(c, "acc"))?;
        let both: Vec<Member> = by_day.into_iter().filter(|m| by_acc.iter().any(|x| x.args == m.args)).collect();
        Ok(total(&amounts_at(i, &both)?))
    });
    w.native_fn(BAL, &[BAL, MOVED], &day, |c, i, _| {
        let d = int(&arg(c, "day"));
        let below = if d <= 1 { num("0") } else { i.read(BAL, &args(&[("day", num(&(d - 1).to_string()))]))? };
        Ok(add(&below, &i.read(MOVED, &c.args)?))
    });
    w.native_fn(UP, &[MOVED], &day, |c, i, _| i.read(MOVED, &c.args));
    w.native_fn(UP2, &[UP], &day, |c, i, _| i.read(UP, &c.args));
    w.native_fn(SAFE, &[DATE, AMOUNT], &day, |c, i, _| {
        let rows = where_rows(i, DATE, &arg(c, "day"))?;
        match amounts_at(i, &rows) {
            Err(EvalError::Fault(_)) => Ok(num("-1")),
            other => Ok(total(&other?)),
        }
    });
    w.native_fn(SAFE_UP, &[MOVED], &day, |c, i, _| match i.read(MOVED, &c.args) {
        Err(EvalError::Fault(_)) => Ok(num("-1")),
        other => other,
    });
    w.native_fn(WHOLE, &[AMOUNT], &[("k", n)], |c, i, _| Ok(num(&(whole(i)? + int(&arg(c, "k"))).to_string())));
    w.native_fn(BOTH, &[DATE, AMOUNT], &day, |c, i, _| {
        let all = whole(i)?;
        Ok(num(&(1000 * all + int(&moved(i, &arg(c, "day"))?)).to_string()))
    });
    w.native_fn(BOTH2, &[DATE, AMOUNT], &day, |c, i, _| {
        let some = int(&moved(i, &arg(c, "day"))?);
        Ok(num(&(1000 * whole(i)? + some).to_string()))
    });
    w
}

/// The slice object `date(id: *)` with the value `day`.
pub fn day_slice(w: &World, day: i64) -> Slice {
    let h = w.cell(DATE, &[]).fn_hash;
    let cells = format!(r#"{{"args":{{"id":"*"}},"fn":"date","fn_hash":"{h}","ns":"rates.example.org"}}"#);
    Slice::by_value(Slice::from_json(cells.as_bytes()).unwrap(), num(&day.to_string())).unwrap()
}

/// The slice object `amount(id: *, no: *)`: that of the whole list and of the keyed read alike.
pub fn amount_slice(w: &World) -> Slice {
    let h = w.cell(AMOUNT, &[]).fn_hash;
    let t = format!(r#"{{"args":{{"id":"*","no":"*"}},"fn":"amount","fn_hash":"{h}","ns":"rates.example.org"}}"#);
    Slice::from_json(t.as_bytes()).unwrap()
}

pub fn entry_of(slice: Slice, mut members: Vec<String>) -> String {
    members.sort();
    Manifest::new(slice, members).unwrap().entry()
}

// ---- the oracle --------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Ver {
    pub tx: String,
    pub asof: String,
    /// None: a withdrawal.
    pub v: Option<i64>,
    pub licence: String,
    pub hash: String,
}

/// The version answering as of `a`: of those whose asof has come, the latest tx (tx is at or before asof).
pub fn answering<'a>(vs: &'a [Ver], a: &str) -> Option<&'a Ver> {
    vs.iter().filter(|v| v.asof.as_str() <= a).max_by(|x, y| x.tx.cmp(&y.tx))
}

/// The version that first answered after the last one with the value, when the value is not there as of `a`.
pub fn departure<'a>(vs: &'a [Ver], want: i64, a: &str) -> Option<&'a Ver> {
    let starts: BTreeSet<&str> = vs.iter().map(|v| v.asof.as_str()).filter(|s| *s <= a).collect();
    let line: Vec<&Ver> = starts.iter().map(|s| answering(vs, s).unwrap()).collect();
    let last = line.iter().rposition(|v| v.v == Some(want))?;
    line.get(last + 1).copied()
}

/// Every recorded version, by function, id and number of the line (0 for `date` and `account`).
#[derive(Clone, Default)]
pub struct Truth(pub BTreeMap<(&'static str, i64, i64), Vec<Ver>>);

impl Truth {
    pub fn at(&self, f: &'static str, id: i64, no: i64, a: &str) -> Option<i64> {
        self.0.get(&(f, id, no)).and_then(|vs| answering(vs, a)).and_then(|v| v.v)
    }

    /// The cells of `f`, with their versions.
    pub fn of(&self, f: &'static str) -> impl Iterator<Item = (i64, i64, &Vec<Ver>)> + '_ {
        self.0.iter().filter(move |((g, _, _), _)| *g == f).map(|((_, id, no), vs)| (*id, *no, vs))
    }

    /// The ids whose value of `f` is `want`.
    pub fn having(&self, f: &'static str, want: i64, a: &str) -> Vec<i64> {
        self.of(f).filter(|(_, _, vs)| answering(vs, a).and_then(|v| v.v) == Some(want)).map(|(id, _, _)| id).collect()
    }

    /// The sum of the amounts at these ids; none when an id has no amount.
    pub fn amounts(&self, ids: &[i64], a: &str) -> Option<i64> {
        ids.iter()
            .map(|id| {
                let lines: Vec<i64> = self
                    .of(AMOUNT)
                    .filter(|(i, _, _)| i == id)
                    .filter_map(|(_, _, vs)| answering(vs, a).and_then(|v| v.v))
                    .collect();
                (!lines.is_empty()).then(|| lines.iter().sum::<i64>())
            })
            .sum()
    }

    pub fn whole(&self, a: &str) -> i64 {
        self.of(AMOUNT).filter_map(|(_, _, vs)| answering(vs, a).and_then(|v| v.v)).sum()
    }

    pub fn moved(&self, day: i64, a: &str) -> Option<i64> {
        self.amounts(&self.having(DATE, day, a), a)
    }

    pub fn moved_acc(&self, day: i64, acc: i64, a: &str) -> Option<i64> {
        let of_acc = self.having(ACCOUNT, acc, a);
        let ids: Vec<i64> = self.having(DATE, day, a).into_iter().filter(|id| of_acc.contains(id)).collect();
        self.amounts(&ids, a)
    }

    /// What figure `f` of `day` is as of `a`; none: no value.
    pub fn figure(&self, f: &str, day: i64, a: &str) -> Option<i64> {
        let m = self.moved(day, a);
        match f {
            IDS => Some(self.having(DATE, day, a).len() as i64),
            MOVED | UP | UP2 => m,
            SAFE | SAFE_UP => Some(m.unwrap_or(-1)),
            BOTH | BOTH2 => m.map(|m| 1000 * self.whole(a) + m),
            BAL => (1..=day).map(|d| self.moved(d, a)).sum(),
            _ => panic!("{f} is no figure by day alone"),
        }
    }

    /// The latest tx and the latest asof, each by itself, of the rows of the day and of the departures from it, and with
    /// `amounts` of the amounts at those rows, withdrawn ones too; the convention's when nothing counts (8.2).
    pub fn times(&self, day: i64, a: &str, amounts: bool) -> (String, String) {
        let ids = self.having(DATE, day, a);
        let mut count: Vec<&Ver> = Vec::new();
        for (id, _, vs) in self.of(DATE) {
            count.extend(if ids.contains(&id) { answering(vs, a) } else { departure(vs, day, a) });
        }
        if amounts {
            count.extend(
                self.of(AMOUNT).filter(|(id, _, _)| ids.contains(id)).filter_map(|(_, _, vs)| answering(vs, a)),
            );
        }
        let tx = count.iter().map(|v| v.tx.as_str()).max().unwrap_or(MIN_INSTANT);
        let asof = count.iter().map(|v| v.asof.as_str()).max().unwrap_or(BIND_TX);
        (tx.to_string(), asof.to_string())
    }

    fn hashes(&self, f: &'static str, ids: &[i64], a: &str) -> Vec<String> {
        self.of(f)
            .filter(|(id, _, _)| ids.contains(id))
            .filter_map(|(_, _, vs)| answering(vs, a))
            .filter(|v| v.v.is_some())
            .map(|v| v.hash.clone())
            .collect()
    }

    /// The entry of the rows of the day, and that of the amounts at them.
    pub fn entries(&self, w: &World, day: i64, a: &str) -> (String, String) {
        let ids = self.having(DATE, day, a);
        (
            entry_of(day_slice(w, day), self.hashes(DATE, &ids, a)),
            entry_of(amount_slice(w), self.hashes(AMOUNT, &ids, a)),
        )
    }
}

// ---- asking ------------------------------------------------------------------------------------------------------------

/// What an engine said, as far as a test compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    Value(i64),
    /// Not covered, with or without a fault.
    NoValue,
    Unlicensed,
    Other(String),
}

pub fn got(r: &Result<Answer, EngineError>) -> Got {
    match r {
        Ok(a @ Answer::Receipt(_)) => Got::Value(int(receipt_of(a).value()) as i64),
        Ok(Answer::NotCovered { .. }) | Err(EngineError::NotCovered { .. }) => Got::NoValue,
        Err(EngineError::Unlicensed { .. }) => Got::Unlicensed,
        other => Got::Other(format!("{other:?}")),
    }
}

pub fn value_or_none(v: Option<i64>) -> Got {
    v.map_or(Got::NoValue, Got::Value)
}

/// A world with its truth and three kinds of engine: a long-lived one, a long-lived one with memory 0 (both told of every
/// version unless a test says otherwise) and a fresh one for each question. All use one store, so the first of them to be
/// asked may mend what the next would have got wrong: `first` (0, 1, 2) says which is asked first.
pub struct Home {
    pub w: World,
    pub truth: Truth,
    pub long: Arc<Engine>,
    pub bare: Arc<Engine>,
    pub first: usize,
    /// The clock, as set last.
    pub now: String,
}

/// Runs `case` in a home of its own for each order of the engines.
pub fn each(case: impl Fn(&mut Home)) {
    for first in 0..3 {
        case(&mut Home::new(first));
    }
}

fn day_arg(day: i64) -> [(&'static str, Scalar); 1] {
    [("day", num(&day.to_string()))]
}

impl Home {
    pub fn new(first: usize) -> Home {
        Home::on(world(), first)
    }

    pub fn on(w: World, first: usize) -> Home {
        let long = w.engine();
        let bare = w.engine_with(|b| b.memo_capacity(0));
        Home { w, truth: Truth::default(), long, bare, first, now: NOW.to_string() }
    }

    pub fn clock(&mut self, now: &str) {
        self.w.clock.set(now);
        self.now = now.to_string();
    }

    pub fn cell(&self, f: &str, id: i64, no: i64) -> Cell {
        let (id, no) = (num(&id.to_string()), num(&no.to_string()));
        if f == AMOUNT {
            self.w.cell(f, &[("id", id), ("no", no)])
        } else {
            self.w.cell(f, &[("id", id)])
        }
    }

    /// Signs a version (`v` none: a withdrawal) and stores its receipt.
    pub fn sign(&self, cell: &Cell, v: Option<Scalar>, tx: &str, asof: &str, licence: &str) -> String {
        let bytes = match v {
            Some(v) => self.w.sign_stored_licensed(cell, v, tx, asof, licence),
            None => {
                let host = cell.ns.split('/').next().unwrap().to_string();
                ReceiptBuilder::new()
                    .cell(cell.clone())
                    .valid(Args::new())
                    .asof(asof)
                    .tx(tx)
                    .issued(asof)
                    .publisher(cell.ns.clone())
                    .signer_host(host.clone())
                    .licence(licence)
                    .summary("withdrawn")
                    .withdrawn("recorded in error")
                    .sign_withdrawal(&key_for(&host))
                    .unwrap()
                    .canonical()
                    .to_vec()
            }
        };
        self.w.store.put_receipt(&bytes).unwrap()
    }

    /// Records a version, in the store and in the truth, and tells nobody.
    #[allow(clippy::too_many_arguments)]
    pub fn quiet(&mut self, f: &'static str, id: i64, no: i64, v: Option<i64>, tx: &str, asof: &str, licence: &str) {
        let cell = self.cell(f, id, no);
        let hash = self.sign(&cell, v.map(|v| num(&v.to_string())), tx, asof, licence);
        self.w.store.put_version(&cell.id(), tx, &hash).unwrap();
        self.note(f, id, no, Ver { tx: tx.into(), asof: asof.into(), v, licence: licence.into(), hash });
    }

    pub fn note(&mut self, f: &'static str, id: i64, no: i64, ver: Ver) {
        self.truth.0.entry((f, id, no)).or_default().push(ver);
    }

    pub fn tell(&self, f: &str, id: i64, no: i64) {
        self.w.notify(&self.cell(f, id, no).id());
    }

    /// A row's date (none: withdrawn) at `tx`, told.
    pub fn date(&mut self, id: i64, day: Option<i64>, tx: &str) {
        self.date_ahead(id, day, tx, tx);
    }

    /// The same, answering from `asof` on.
    pub fn date_ahead(&mut self, id: i64, day: Option<i64>, tx: &str, asof: &str) {
        self.quiet(DATE, id, 0, day, tx, asof, OPEN);
        self.tell(DATE, id, 0);
    }

    pub fn amount(&mut self, id: i64, no: i64, v: Option<i64>, tx: &str) {
        self.quiet(AMOUNT, id, no, v, tx, tx, OPEN);
        self.tell(AMOUNT, id, no);
    }

    /// A row: its date and one amount.
    pub fn row(&mut self, id: i64, day: i64, amount: i64, tx: &str) {
        self.date(id, Some(day), tx);
        self.amount(id, 1, Some(amount), tx);
    }

    // ---- asking

    /// Every kind of engine, the one of `first` first.
    pub fn engines(&self) -> Vec<(&'static str, Arc<Engine>)> {
        let mut all = vec![
            ("the long-lived engine", self.long.clone()),
            ("the engine with memory 0", self.bare.clone()),
            ("a fresh engine", self.w.engine()),
        ];
        all.rotate_left(self.first % 3);
        all
    }

    /// Asks `cell` of every engine; each must say `want`.
    pub fn say(&self, cell: &CellRef, asof: Option<&str>, want: &Got, what: &str) {
        for (who, e) in self.engines() {
            let g = got(&e.get(cell, asof));
            assert_eq!(
                &g, want,
                "{what}: {}{:?} as of {asof:?}: {who} (order {})",
                cell.fn_name, cell.args, self.first
            );
        }
    }

    /// Figure `f` of `day`, now or as of `asof`, against the truth.
    pub fn ask(&self, f: &str, day: i64, asof: Option<&str>, what: &str) {
        let want = value_or_none(self.truth.figure(f, day, asof.unwrap_or(&self.now)));
        self.say(&self.w.cellref(f, &day_arg(day)), asof, &want, what);
    }

    /// The sum of every amount, plus k.
    pub fn ask_whole(&self, k: i64, what: &str) {
        let want = Got::Value(self.truth.whole(&self.now) + k);
        self.say(&self.w.cellref(WHOLE, &[("k", num(&k.to_string()))]), None, &want, what);
    }

    /// Every figure of these days, the highest first, and the whole sum.
    pub fn ask_all(&self, days: &[i64], what: &str) {
        for f in BY_DAY {
            for d in days {
                self.ask(f, *d, None, what);
            }
        }
        self.ask_whole(0, what);
    }

    /// The same as of `asof`.
    pub fn ask_all_asof(&self, days: &[i64], asof: &str, what: &str) {
        for f in BY_DAY {
            for d in days {
                self.ask(f, *d, Some(asof), what);
            }
        }
    }

    pub fn day_ref(&self, f: &str, day: i64) -> CellRef {
        self.w.cellref(f, &day_arg(day))
    }

    /// The recorded versions, put into a world where nobody has asked anything: no figure is held, so none is kept over a
    /// change by early cutoff and each receipt has the times its rows and departures give.
    pub fn untouched(&self) -> Home {
        let mut h = Home::new(self.first);
        for ((f, id, no), vs) in &self.truth.0 {
            for v in vs {
                h.quiet(*f, *id, *no, v.v, &v.tx, &v.asof, &v.licence);
            }
        }
        h.clock(&self.now);
        for (k, vs) in &self.truth.0 {
            let hashes = |vs: &[Ver]| vs.iter().map(|v| v.hash.clone()).collect::<Vec<_>>();
            assert_eq!(hashes(vs), hashes(&h.truth.0[k]), "the same receipts in the second world");
        }
        h
    }

    /// The receipts of `ids(day)` and `moved(day)` as of `asof` in an untouched world: the value, what they rest on (the rows
    /// of the day and no others, their amounts and no others) and the times, by the truth.
    pub fn receipts(&self, days: &[i64], asof: Option<&str>, what: &str) {
        let h = self.untouched();
        let a = asof.unwrap_or(&h.now).to_string();
        let e = h.w.engine();
        for day in days {
            let what = format!("{what}: day {day} as of {a}, worked out where nothing was held");
            let (rows, amounts) = h.truth.entries(&h.w, *day, &a);
            for f in [IDS, MOVED] {
                let Some(v) = h.truth.figure(f, *day, &a) else { continue };
                let r = receipt_of(&e.get(&h.day_ref(f, *day), asof).unwrap());
                assert_eq!(int(r.value()) as i64, v, "{what}: {f}");
                let mut inputs = vec![rows.clone()];
                if f == MOVED {
                    inputs.push(amounts.clone());
                }
                inputs.sort();
                assert_eq!(r.inputs(), inputs, "{what}: {f}: what it rests on");
                let times = h.truth.times(*day, &a, f == MOVED);
                assert_eq!((r.tx().to_string(), r.asof().to_string()), times, "{what}: {f}: (tx, asof)");
            }
        }
    }
}
