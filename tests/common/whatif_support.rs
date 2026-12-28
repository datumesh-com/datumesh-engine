//! Support of the tests of the what-if that reaches every list (row 15 of 28 December 2026; provisional; SPEC 5.9): a ledger in
//! which the same row stands in many lists, a change that can be asked as a what-if and that can be recorded, and what an
//! engine said, short enough to compare. Used by `whatif_every_list.rs` (the cases, worked out by hand) and
//! `whatif_every_list_walk.rs` (the random test).
//!
//! Included with `#[path = "common/whatif_support.rs"] mod whatif_support;` beside `stop_support.rs` (the shared
//! `common/mod.rs` is a released file and is not changed).
//!
//! Recorded, all of numbers: `amount(account, day, n)`, `date(id)` whose value is a day, `fee(id, no)`, `rate(account)`. The
//! figures over them are [`FIGURES`]: sums over every shape of list of the amounts (one account, one day, a range of days, all),
//! one amount alone, the last amount up to a day; the ids of a day by their value and by looking at every row; the fees at those
//! ids; the total of a worked-out figure over the ids there are, as a class's total is; the sum of a worked-out list with an
//! `extent`; two and more levels, a running balance, a figure that stops, and one that reads an older function by its hash, as
//! `super` does, while the name means another.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use datumesh_core::{Arg, Args, Cell, CellRef, Fault, ReceiptBuilder, Scalar};
use datumesh_engine::{Answer, Engine, EngineError, EvalError, Inputs, Member, Overrides, Pattern, ScenarioAnswer};
use datumesh_store::KeySet;

use crate::common::*;
use crate::stop_support::{define, engine_with};

pub const AMOUNT: &str = "rates.example.org/amount";
pub const DATE: &str = "rates.example.org/date";
pub const FEE: &str = "rates.example.org/fee";
pub const RATE: &str = "rates.example.org/rate";

pub const ACC: &str = "calc.example.net/acc";
pub const DAY: &str = "calc.example.net/day";
pub const ACC_DAY: &str = "calc.example.net/acc_day";
pub const BETWEEN: &str = "calc.example.net/between";
pub const ALL: &str = "calc.example.net/all";
pub const ALONE: &str = "calc.example.net/alone";
pub const SAFE_ALONE: &str = "calc.example.net/safe_alone";
pub const LAST: &str = "calc.example.net/last";
pub const COUNT: &str = "calc.example.net/count";
pub const COUNT_ALL: &str = "calc.example.net/count_all";
pub const MOVED: &str = "calc.example.net/moved";
pub const SAFE_MOVED: &str = "calc.example.net/safe_moved";
pub const OBJECT: &str = "calc.example.net/object";
pub const CLASS_TOTAL: &str = "calc.example.net/class_total";
pub const TWICE: &str = "calc.example.net/twice";
pub const TWICE_ALL: &str = "calc.example.net/twice_all";
pub const BAL: &str = "calc.example.net/bal";
pub const UP: &str = "calc.example.net/up";
pub const GATE: &str = "calc.example.net/gate";
pub const ABOVE: &str = "calc.example.net/above";
pub const PARENT: &str = "calc.example.net/parent";
pub const CHILD: &str = "calc.example.net/child";
pub const GRANDCHILD: &str = "calc.example.net/grandchild";

/// Every figure, with the names of its arguments.
pub const FIGURES: [(&str, &[&str]); 21] = [
    (ACC, &["account"]),
    (DAY, &["day"]),
    (ACC_DAY, &["account", "day"]),
    (BETWEEN, &["from", "to"]),
    (ALL, &[]),
    (ALONE, &["account", "day", "n"]),
    (SAFE_ALONE, &["account", "day", "n"]),
    (LAST, &["account", "day"]),
    (COUNT, &["day"]),
    (COUNT_ALL, &["day"]),
    (MOVED, &["day"]),
    (SAFE_MOVED, &["day"]),
    (OBJECT, &["id"]),
    (CLASS_TOTAL, &[]),
    (TWICE_ALL, &[]),
    (BAL, &["day"]),
    (UP, &["day"]),
    (GATE, &["day"]),
    (ABOVE, &["day"]),
    (CHILD, &["day"]),
    (GRANDCHILD, &["day"]),
];

/// The days there are: `twice(day: *)` is a list of these, whatever is recorded.
pub const DAYS: i64 = 6;
/// `gate` stops above this.
pub const LIMIT: i128 = 120;
pub const GATE_TEXT: &str = "Over the limit";
/// Until then `parent` means the sum of a day's amounts, from then on a rate.
const PARENT_ANEW: &str = "2021-01-01T00:00:00.000000Z";

// ---- cells, lists, changes -----------------------------------------------------------------------------------------------

/// The names of the arguments of a recorded function, in the order of a canonical call.
pub fn args_of(f: &str) -> &'static [&'static str] {
    match f {
        AMOUNT => &["account", "day", "n"],
        DATE => &["id"],
        FEE => &["id", "no"],
        RATE => &["account"],
        _ => panic!("{f} is not recorded"),
    }
}

fn pairs(names: &[&'static str], values: &[i64]) -> Vec<(&'static str, Scalar)> {
    names.iter().zip(values).map(|(k, v)| (*k, num(&v.to_string()))).collect()
}

/// A recorded cell.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub f: &'static str,
    pub a: Vec<i64>,
}

pub fn amount(account: i64, day: i64, n: i64) -> Key {
    Key { f: AMOUNT, a: vec![account, day, n] }
}

pub fn date_of(id: i64) -> Key {
    Key { f: DATE, a: vec![id] }
}

pub fn fee(id: i64, no: i64) -> Key {
    Key { f: FEE, a: vec![id, no] }
}

impl Key {
    pub fn cell(&self, w: &World) -> Cell {
        w.cell(self.f, &pairs(args_of(self.f), &self.a))
    }

    pub fn cellref(&self, w: &World) -> CellRef {
        w.cellref(self.f, &pairs(args_of(self.f), &self.a))
    }
}

/// The canonical call.
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let a: Vec<String> = args_of(self.f).iter().zip(&self.a).map(|(k, v)| format!("{k}: {v}")).collect();
        write!(f, "{}({})", self.f, a.join(", "))
    }
}

/// A list of a recorded function: an argument without a value is open.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct List {
    pub f: &'static str,
    pub at: Vec<Option<i64>>,
}

pub fn list(f: &'static str, at: &[Option<i64>]) -> List {
    assert!(at.len() == args_of(f).len() && at.contains(&None), "a list of {f}: {at:?}");
    List { f, at: at.to_vec() }
}

/// The amounts of one account.
pub fn of_account(account: i64) -> List {
    list(AMOUNT, &[Some(account), None, None])
}

/// The amounts of one day.
pub fn of_day(day: i64) -> List {
    list(AMOUNT, &[None, Some(day), None])
}

pub fn dates() -> List {
    list(DATE, &[None])
}

impl List {
    pub fn holds(&self, k: &Key) -> bool {
        self.f == k.f && self.at.iter().zip(&k.a).all(|(at, v)| at.is_none_or(|at| at == *v))
    }

    pub fn cellref(&self, w: &World) -> CellRef {
        let mut c = w.cellref(self.f, &[]);
        for (k, at) in args_of(self.f).iter().zip(&self.at) {
            let a = at.map_or(Arg::Slice, |v| Arg::Value(num(&v.to_string())));
            c.args.insert(k.to_string(), a);
        }
        c
    }
}

impl fmt::Display for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let one = |(k, at): (&&str, &Option<i64>)| format!("{k}: {}", at.map_or("*".into(), |v| v.to_string()));
        let a: Vec<String> = args_of(self.f).iter().zip(&self.at).map(one).collect();
        write!(f, "{}({})", self.f, a.join(", "))
    }
}

/// One override of a what-if.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Put {
    Value(Key, i64),
    List { list: List, add: Vec<(Key, i64)>, remove: Vec<Key> },
    Members { list: List, members: Vec<(Key, i64)> },
}

pub fn value(k: Key, v: i64) -> Put {
    Put::Value(k, v)
}

pub fn added(list: List, add: &[(Key, i64)]) -> Put {
    Put::List { list, add: add.to_vec(), remove: vec![] }
}

pub fn removed(list: List, remove: &[Key]) -> Put {
    Put::List { list, add: vec![], remove: remove.to_vec() }
}

pub fn members(list: List, members: &[(Key, i64)]) -> Put {
    Put::Members { list, members: members.to_vec() }
}

fn shown(cells: &[(Key, i64)]) -> String {
    cells.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("; ")
}

impl fmt::Display for Put {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Put::Value(k, v) => write!(f, "{k} = {v}"),
            Put::List { list, add, remove } => {
                let gone: Vec<String> = remove.iter().map(Key::to_string).collect();
                write!(f, "list {list}: add [{}], remove [{}]", shown(add), gone.join("; "))
            }
            Put::Members { list, members } => write!(f, "list {list}: members [{}]", shown(members)),
        }
    }
}

/// The change as the engine takes it, in the order written.
pub fn overrides(w: &World, change: &[Put]) -> Overrides {
    let given = |cells: &[(Key, i64)]| -> Vec<(CellRef, Scalar)> {
        cells.iter().map(|(k, v)| (k.cellref(w), num(&v.to_string()))).collect()
    };
    change.iter().fold(Overrides::new(), |all, p| match p {
        Put::Value(k, v) => all.value(k.cellref(w), num(&v.to_string())),
        Put::List { list, add, remove } => {
            all.slice(list.cellref(w), given(add), remove.iter().map(|k| k.cellref(w)).collect())
        }
        Put::Members { list, members } => all.slice_members(list.cellref(w), given(members)),
    })
}

/// The recorded cells that have a value.
pub type Books = BTreeMap<Key, i64>;
/// What a change says that each cell holds: a value, or nothing.
pub type Effect = BTreeMap<Key, Option<i64>>;

/// The rule, from its words: what the change says of each cell; or the code of its refusal, when it contradicts itself or
/// names a member that is not (or is already) there.
pub fn effect(books: &Books, change: &[Put]) -> Result<Effect, &'static str> {
    const TWO_VALUES: &str = "E_CANON_ARG_DUPLICATE";
    const MEMBER: &str = "E_SLICE_MEMBER";
    let mut given: Books = Books::new();
    let mut gone: Vec<Key> = Vec::new();
    let mut lists: Vec<&List> = Vec::new();
    let mut alone: Vec<&Key> = Vec::new();
    let mut code = Ok(());
    let mut refuse = |c: &'static str| {
        if code.is_ok() {
            code = Err(c);
        }
    };
    for p in change {
        let (values, removes): (Vec<(Key, i64)>, &[Key]) = match p {
            Put::Value(k, v) => (vec![(k.clone(), *v)], &[]),
            Put::List { list, add, remove } => {
                let ok = add.iter().all(|(k, _)| list.holds(k) && !books.contains_key(k))
                    && remove.iter().all(|k| list.holds(k) && books.contains_key(k));
                if !ok {
                    refuse(MEMBER);
                }
                (add.clone(), remove)
            }
            Put::Members { list, members } => {
                if !members.iter().all(|(k, _)| list.holds(k)) {
                    refuse(MEMBER);
                }
                let left_out = |k: &&Key| list.holds(k) && !members.iter().any(|(m, _)| m == *k);
                gone.extend(books.keys().filter(left_out).cloned());
                (members.clone(), &[])
            }
        };
        for (k, v) in values {
            if given.insert(k, v).is_some_and(|held| held != v) {
                refuse(TWO_VALUES);
            }
        }
        gone.extend(removes.iter().cloned());
        // Two overrides of one cell, or of one list, are refused whatever they say.
        let again = match p {
            Put::Value(k, _) => {
                alone.push(k);
                alone[..alone.len() - 1].contains(&k)
            }
            Put::List { list, .. } | Put::Members { list, .. } => {
                lists.push(list);
                lists[..lists.len() - 1].contains(&list)
            }
        };
        if again {
            refuse(TWO_VALUES);
        }
    }
    for p in change {
        if let Put::Members { list, members } = p {
            if given.keys().any(|k| list.holds(k) && !members.iter().any(|(m, _)| m == k)) {
                refuse(MEMBER);
            }
        }
    }
    if gone.iter().any(|k| given.contains_key(k)) {
        refuse(MEMBER);
    }
    code?;
    let given = given.into_iter().map(|(k, v)| (k, Some(v)));
    Ok(given.chain(gone.into_iter().map(|k| (k, None))).collect())
}

/// The cells of the change that are not recorded, once each, in the order written.
pub fn new_in(books: &Books, change: &[Put]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in change {
        let cells: Vec<&Key> = match p {
            Put::Value(k, _) => vec![k],
            Put::List { add, .. } => add.iter().map(|(k, _)| k).collect(),
            Put::Members { members, .. } => members.iter().map(|(k, _)| k).collect(),
        };
        for k in cells {
            if !books.contains_key(k) && !out.contains(&k.to_string()) {
                out.push(k.to_string());
            }
        }
    }
    out
}

/// The canonical call of a cell whose arguments are numbers, as all of this file's are.
pub fn call(c: &Cell) -> String {
    let a: Vec<String> =
        c.args.iter().map(|(k, a)| format!("{k}: {}", a.scalar().map_or("*", |v| v.lexical()))).collect();
    format!("{}({})", c.function_name(), a.join(", "))
}

/// The cells an answer names as new, all of them, by their calls.
pub fn not_recorded(a: &ScenarioAnswer) -> Vec<String> {
    a.not_recorded.iter().map(call).collect()
}

// ---- what an engine said -----------------------------------------------------------------------------------------------------

/// A value, or no value with the code of the fault if there was one, or a stop with its text and its cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Value(i128),
    NoValue(Option<Fault>),
    Stop { text: String, cell: String },
    Other(String),
}

fn no_answer(e: &EngineError) -> Said {
    match e {
        EngineError::NotCovered { fault } => Said::NoValue(*fault),
        EngineError::Stopped(s) => Said::Stop { text: s.text.clone(), cell: call(&s.cell) },
        EngineError::Override(code) => Said::Other(format!("refused: {code}")),
        other => Said::Other(format!("{other:?}")),
    }
}

/// What the books say of `cell`.
pub fn recorded(e: &Engine, cell: &CellRef, asof: Option<&str>) -> Said {
    match e.get(cell, asof) {
        Ok(a @ Answer::Receipt(_)) => Said::Value(int(receipt_of(&a).value())),
        Ok(Answer::NotCovered { fault }) => Said::NoValue(fault),
        Ok(Answer::Withdrawn { .. }) => Said::NoValue(None),
        Ok(Answer::Stopped(s)) => Said::Stop { text: s.text.clone(), cell: call(&s.cell) },
        Ok(other) => Said::Other(format!("{other:?}")),
        Err(e) => no_answer(&e),
    }
}

pub fn scenario(r: &Result<ScenarioAnswer, EngineError>) -> Said {
    match r {
        Ok(a) => Said::Value(int(&a.value)),
        Err(e) => no_answer(e),
    }
}

/// A figure, or a recorded cell, and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fig {
    pub f: &'static str,
    pub a: Vec<(&'static str, i64)>,
}

/// The figure with its arguments in the order of [`FIGURES`].
pub fn fig(f: &'static str, a: &[i64]) -> Fig {
    let names = FIGURES.iter().find(|(g, _)| *g == f).unwrap_or_else(|| panic!("{f} is no figure")).1;
    assert_eq!(names.len(), a.len(), "{f}");
    Fig { f, a: names.iter().copied().zip(a.iter().copied()).collect() }
}

/// The recorded cell, asked for itself.
pub fn itself(k: &Key) -> Fig {
    Fig { f: k.f, a: args_of(k.f).iter().copied().zip(k.a.iter().copied()).collect() }
}

impl Fig {
    pub fn cellref(&self, w: &World) -> CellRef {
        let a: Vec<(&str, Scalar)> = self.a.iter().map(|(k, v)| (*k, num(&v.to_string()))).collect();
        w.cellref(self.f, &a)
    }
}

impl fmt::Display for Fig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let a: Vec<String> = self.a.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        write!(f, "{}({})", self.f, a.join(", "))
    }
}

// ---- the ledger --------------------------------------------------------------------------------------------------------------

/// A world and what is recorded in it.
pub struct Ledger {
    pub w: World,
    pub books: Books,
    /// Seconds: the time of the last record.
    tick: u32,
}

/// The `k`th second of a day after every binding and before the clock's now.
fn second(k: u32) -> String {
    format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", k / 3600, (k / 60) % 60, k % 60)
}

impl Ledger {
    pub fn new(books: &Books) -> Ledger {
        let mut l = Ledger { w: world(), books: Books::new(), tick: 0 };
        l.record(&books.iter().map(|(k, v)| (k.clone(), Some(*v))).collect());
        l
    }

    /// Records what each of these cells holds, a withdrawal for nothing, all at the next second, and tells the engines. Gives
    /// the time.
    pub fn record(&mut self, what: &Effect) -> String {
        self.tick += 1;
        let tx = second(self.tick);
        for (k, v) in what {
            let cell = k.cell(&self.w);
            match v {
                Some(v) => {
                    self.w.publish(&cell, &v.to_string(), &tx);
                    self.books.insert(k.clone(), *v);
                }
                None => {
                    self.withdraw(&cell, &tx);
                    self.books.remove(k);
                }
            }
        }
        tx
    }

    fn withdraw(&self, cell: &Cell, tx: &str) {
        let host = cell.ns.split('/').next().unwrap().to_string();
        let r = ReceiptBuilder::new()
            .cell(cell.clone())
            .valid(Args::new())
            .asof(tx)
            .tx(tx)
            .issued(tx)
            .publisher(cell.ns.clone())
            .signer_host(host.clone())
            .licence("CC-BY-4.0")
            .summary("withdrawn")
            .withdrawn("recorded in error")
            .sign_withdrawal(&key_for(&host))
            .unwrap();
        let hash = self.w.store.put_receipt(r.canonical()).unwrap();
        self.w.store.put_version(&cell.id(), tx, &hash).unwrap();
        self.w.notify(&cell.id());
    }

    /// An engine of the ledger, told of what is recorded.
    pub fn engine(&self) -> Arc<Engine> {
        engine_with(&self.w, |b| b)
    }

    /// The same with no memory.
    pub fn bare(&self) -> Arc<Engine> {
        engine_with(&self.w, |b| b.memo_capacity(0))
    }
}

fn arg(c: &Cell, k: &str) -> Scalar {
    c.args[k].scalar().unwrap().clone()
}

fn total(ms: &[Member]) -> Scalar {
    sum(ms.iter().map(|m| &m.input.value))
}

/// The amounts with these accounts and days.
fn amounts(i: &mut dyn Inputs, account: Pattern, day: Pattern) -> Result<Vec<Member>, EvalError> {
    i.read_slice(AMOUNT, &pattern(&[("account", account), ("day", day), ("n", open())]))
}

fn ids_with(i: &mut dyn Inputs, day: Scalar) -> Result<Vec<Member>, EvalError> {
    i.read_where(DATE, &pattern(&[("id", open())]), &day)
}

/// `sum(for_each(fee(id: *, no: *), where(date(id: *), day)))`.
fn moved(i: &mut dyn Inputs, day: Scalar) -> Result<Scalar, EvalError> {
    let rows = ids_with(i, day)?;
    let keys = KeySet::new(["id"], rows.iter().map(|m| vec![arg_of(m, "id")])).unwrap();
    Ok(total(&i.read_slice_at_keys(FEE, &pattern(&[("id", open()), ("no", open())]), &keys)?))
}

fn world() -> World {
    let w = World::new();
    let n = number_arg();
    for f in [AMOUNT, DATE, FEE, RATE] {
        let decls: Vec<(&str, &str)> = args_of(f).iter().map(|k| (*k, n)).collect();
        // The body tells the functions apart whose arguments are the same.
        let h = w.store.put_descriptor(&descriptor("stored", f, &[], &decls)).unwrap();
        w.store.bind_name(f, &h, BIND_TX).unwrap();
    }
    let days: Vec<String> = (1..=DAYS).map(|d| format!("\"{d}\"")).collect();
    let every_day = format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, days.join(","));
    let day: [(&str, &str); 1] = [("day", n)];
    let one: [(&str, &str); 3] = [("account", n), ("day", n), ("n", n)];

    define(&w, ACC, "acc", &[AMOUNT], &[("account", n)], BIND_TX, |c, i, _| {
        Ok(total(&amounts(i, bound(arg(c, "account")), open())?))
    });
    define(&w, DAY, "day", &[AMOUNT], &day, BIND_TX, |c, i, _| Ok(total(&amounts(i, open(), bound(arg(c, "day")))?)));
    define(&w, ACC_DAY, "acc_day", &[AMOUNT], &one[..2], BIND_TX, |c, i, _| {
        Ok(total(&amounts(i, bound(arg(c, "account")), bound(arg(c, "day")))?))
    });
    define(&w, BETWEEN, "between", &[AMOUNT], &[("from", n), ("to", n)], BIND_TX, |c, i, _| {
        Ok(total(&amounts(i, open(), range(arg(c, "from"), arg(c, "to")))?))
    });
    define(&w, ALL, "all", &[AMOUNT], &[], BIND_TX, |_, i, _| Ok(total(&amounts(i, open(), open())?)));
    define(&w, ALONE, "alone", &[AMOUNT], &one, BIND_TX, |c, i, _| Ok(add(&i.read(AMOUNT, &c.args)?, &num("1"))));
    define(&w, SAFE_ALONE, "safe_alone", &[AMOUNT], &one, BIND_TX, |c, i, _| match i.read(AMOUNT, &c.args) {
        Err(EvalError::InputNotCovered { .. }) => Ok(num("-1")),
        other => other,
    });
    // The last amount of the account up to the day: of the latest day the one with the highest n.
    define(&w, LAST, "last", &[AMOUNT], &one[..2], BIND_TX, |c, i, _| {
        let ms = amounts(i, bound(arg(c, "account")), range(num("1"), arg(c, "day")))?;
        let last = ms.iter().max_by_key(|m| (int(&arg_of(m, "day")), int(&arg_of(m, "n"))));
        last.map(|m| m.input.value.clone()).ok_or(EvalError::Fault(Fault::Empty))
    });

    define(&w, COUNT, "count", &[DATE], &day, BIND_TX, |c, i, _| {
        Ok(num(&ids_with(i, arg(c, "day"))?.len().to_string()))
    });
    define(&w, COUNT_ALL, "count_all", &[DATE], &day, BIND_TX, |c, i, _| {
        let rows = i.read_slice(DATE, &pattern(&[("id", open())]))?;
        let day = arg(c, "day");
        Ok(num(&rows.iter().filter(|m| m.input.value == day).count().to_string()))
    });
    define(&w, MOVED, "moved", &[DATE, FEE], &day, BIND_TX, |c, i, _| moved(i, arg(c, "day")));
    define(&w, SAFE_MOVED, "safe_moved", &[DATE, FEE], &day, BIND_TX, |c, i, _| match moved(i, arg(c, "day")) {
        Err(EvalError::Fault(_)) => Ok(num("-1")),
        other => other,
    });
    // A class whose objects are the ids that have a date: its figure of one object, and the total over the objects there are.
    define(&w, OBJECT, "object", &[DATE, FEE], &[("id", n)], BIND_TX, |c, i, _| {
        let fees = i.read_slice(FEE, &pattern(&[("id", bound(arg(c, "id"))), ("no", open())]))?;
        Ok(add(&i.read(DATE, &c.args)?, &total(&fees)))
    });
    define(&w, CLASS_TOTAL, "class_total", &[DATE, OBJECT], &[], BIND_TX, |_, i, _| {
        let objects: Vec<Args> = i.read_slice(DATE, &pattern(&[("id", open())]))?.into_iter().map(|m| m.args).collect();
        Ok(total(&i.read_slice_at(OBJECT, &pattern(&[("id", open())]), &objects)?))
    });

    define(&w, TWICE, "twice", &[DAY], &[("day", &every_day)], BIND_TX, |c, i, _| {
        let v = i.read(DAY, &c.args)?;
        Ok(add(&v, &v))
    });
    define(&w, TWICE_ALL, "twice_all", &[TWICE], &[], BIND_TX, |_, i, _| {
        Ok(total(&i.read_slice(TWICE, &pattern(&[("day", open())]))?))
    });
    define(&w, BAL, "bal", &[BAL, DAY], &day, BIND_TX, |c, i, _| {
        let d = int(&arg(c, "day"));
        let below = if d <= 1 { num("0") } else { i.read(BAL, &args(&[("day", num(&(d - 1).to_string()))]))? };
        Ok(add(&below, &i.read(DAY, &c.args)?))
    });
    define(&w, UP, "up", &[MOVED, DAY], &day, BIND_TX, |c, i, _| {
        Ok(add(&i.read(DAY, &c.args)?, &i.read(MOVED, &c.args)?))
    });
    define(&w, GATE, "gate #stop", &[DAY], &day, BIND_TX, |c, i, _| {
        let v = i.read(DAY, &c.args)?;
        match int(&v) {
            0 => Err(EvalError::Fault(Fault::DivZero)),
            x if x > LIMIT => Err(EvalError::Stopped(GATE_TEXT.into())),
            _ => Ok(v),
        }
    });
    // It catches a fault. A stop is caught by nothing.
    define(&w, ABOVE, "above", &[GATE], &day, BIND_TX, |c, i, _| match i.read(GATE, &c.args) {
        Err(EvalError::Fault(_)) => Ok(num("-1")),
        other => other,
    });

    let older = define(&w, PARENT, "parent", &[AMOUNT], &day, BIND_TX, |c, i, _| {
        Ok(total(&amounts(i, open(), bound(arg(c, "day")))?))
    });
    define(&w, PARENT, "parent anew", &[RATE], &day, PARENT_ANEW, |_, i, _| {
        i.read(RATE, &args(&[("account", num("1"))]))
    });
    let body = format!("child pin={older}");
    define(&w, CHILD, &body, &[PARENT], &day, BIND_TX, move |c, i, _| {
        Ok(add(&i.read_pinned(PARENT, &older, &c.args)?.value, &num("1")))
    });
    define(&w, GRANDCHILD, "grandchild", &[CHILD], &day, BIND_TX, |c, i, _| {
        Ok(add(&i.read(CHILD, &c.args)?, &num("1000")))
    });
    w
}

fn arg_of(m: &Member, k: &str) -> Scalar {
    m.args[k].scalar().unwrap().clone()
}
