//! Support of the tests of the checks beside a figure (provisional; SPEC 16.10): the world, the plain oracle, and a home that
//! asks every kind of engine.
//!
//! Included with `#[path = "common/checks_support.rs"] mod checks_support;` (the shared `common/mod.rs` is a released file and is
//! not changed).
//!
//! A body is written once, over [`Src`]. The engine runs it through [`Live`]; the oracle ([`Eval`]) runs it through the test's own
//! list of the recorded versions and bindings ([`Model`]), and notes what it reads. So the oracle has no receipt, no hash of one,
//! nothing kept: it runs EVERY body on the way again, takes from the text of 16.10 which cells' checks count, and works each
//! check out in an evaluation of its own.
//!
//! The classes: `ledger` (key `account`), whose `movement` of a day is worked out from the recorded `moved` and is checked by
//! `bank_agrees`; `page` (key `n`) of recorded figures with recorded checks; and what a test adds.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

use datumesh_core::{
    Arg, Args, Cell, CellRef, Checks, ClassDescriptor, Fault, FunctionDescriptor, ReceiptBuilder, Scalar,
};
use datumesh_engine::native_test::{NativeTest, LANG};
use datumesh_engine::{
    Answer, Budget, Engine, EngineBuilder, EngineError, EvalError, Inputs, Member, Overrides, Pattern, Runtime,
    Stopping,
};

use crate::common::*;

// ---- the provisional names, one place each ------------------------------------------------------------------------------

/// No limit on the work of the walk.
pub const ALL: u64 = u64::MAX;

pub type Reader<'a> = &'a dyn Fn(&Cell) -> bool;

/// Every check may be received.
pub fn anyone(_: &Cell) -> bool {
    true
}

/// The checks of the cell that `cell` means as of `asof`.
pub fn engine_checks(
    e: &Engine,
    cell: &CellRef,
    asof: Option<&str>,
    reader: Reader,
    limit: u64,
) -> Result<Checks, EngineError> {
    let figure = e.resolve(cell, asof)?.ok_or(EngineError::NotCovered { fault: None })?;
    e.checks(&figure, asof, reader, limit)
}

/// The checks of a scenario's figure, which has its own instant.
pub fn scenario_checks(
    e: &Engine,
    cell: &CellRef,
    asof: Option<&str>,
    overrides: &Overrides,
    reader: Reader,
    limit: u64,
) -> Result<Checks, EngineError> {
    e.checks(&e.whatif(cell, asof, overrides, None)?, None, reader, limit)
}

// ---- the names of the world ----------------------------------------------------------------------------------------------

pub const L: &str = "rates.example.org/ledger";
pub const MOVED: &str = "rates.example.org/ledger/moved";
pub const BANK: &str = "rates.example.org/ledger/bank";
pub const NOTED: &str = "rates.example.org/ledger/noted";
pub const MOVEMENT: &str = "rates.example.org/ledger/movement";
pub const AGREES: &str = "rates.example.org/ledger/bank_agrees";
pub const BALANCE: &str = "rates.example.org/ledger/balance";
pub const P: &str = "rates.example.org/page";
pub const FIGURE: &str = "rates.example.org/page/figure";
pub const SAID: &str = "rates.example.org/page/said";
/// Which day `chosen` reads; and the group a day is put in.
pub const SIDE: &str = "rates.example.org/side";
pub const PICKED: &str = "rates.example.org/picked";

// ---- bodies ----------------------------------------------------------------------------------------------------------------

/// A value: a number, or a word.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum V {
    N(i64),
    W(String),
}

impl V {
    pub fn n(&self) -> i64 {
        match self {
            V::N(n) => *n,
            V::W(w) => panic!("a number, not {w:?}"),
        }
    }

    fn scalar(&self) -> Scalar {
        match self {
            V::N(n) => num(&n.to_string()),
            V::W(w) => text(w),
        }
    }

    fn of(s: &Scalar) -> V {
        match s {
            Scalar::String(w) => V::W(w.to_string()),
            n => V::N(int(n) as i64),
        }
    }
}

pub fn w(word: &str) -> V {
    V::W(word.to_string())
}

pub type Out = Result<V, EvalError>;
/// Arguments, by name.
pub type Given<'a> = &'a [(&'a str, i64)];

/// How a cell is read: by its name, by a pin (`super`), or as of an earlier instant.
#[derive(Clone, Copy, Debug)]
pub enum How<'a> {
    Name,
    Pin(&'a str),
    At(&'a str),
}

/// What a body reads through.
pub trait Src {
    fn one(&mut self, f: &str, a: Given, how: How) -> Out;
    /// The members whose argument `open` is in `within`: the recorded ones, or every one of a worked-out function.
    fn list(&mut self, f: &str, a: Given, open: &str, within: (i64, i64)) -> Result<Vec<(i64, V)>, EvalError>;
    /// The keys of the recorded rows with this value.
    fn found(&mut self, f: &str, a: Given, open: &str, value: &V) -> Result<Vec<i64>, EvalError>;
    /// A worked-out function at these keys.
    fn at_keys(&mut self, f: &str, a: Given, open: &str, keys: &[i64]) -> Result<Vec<(i64, V)>, EvalError>;
    /// The values recorded from `from` to `to`.
    fn versions(&mut self, f: &str, a: Given, from: &str, to: &str) -> Result<Vec<V>, EvalError>;
    /// The instant of the evaluation.
    fn instant(&mut self) -> String;
}

pub type Body = Arc<dyn Fn(&BTreeMap<String, i64>, &mut dyn Src) -> Out + Send + Sync>;

pub fn read(i: &mut dyn Src, f: &str, a: Given) -> Result<i64, EvalError> {
    Ok(i.one(f, a, How::Name)?.n())
}

pub fn total(ms: &[(i64, V)]) -> i64 {
    ms.iter().map(|(_, v)| v.n()).sum()
}

/// `otherwise`: a fault is caught, a stop and a recorded cell that is not there are not.
pub fn otherwise(r: Result<i64, EvalError>, fallback: i64) -> Result<i64, EvalError> {
    match r {
        Err(EvalError::Fault(f)) if f != Fault::Stop => Ok(fallback),
        other => other,
    }
}

/// `movement = bank`, or the difference is the one noted, whose amount it compares.
pub fn agrees(i: &mut dyn Src, movement: &str, account: i64, day: i64) -> Out {
    let a = [("account", account), ("day", day)];
    let differs = read(i, movement, &a)? - read(i, BANK, &a)?;
    if differs == 0 {
        return Ok(w("agreed"));
    }
    let noted = total(&i.list(NOTED, &[("account", account)], "day", (day, day))?);
    Ok(w(if noted == differs { "explained" } else { "not_agreed" }))
}

/// The engine's inputs.
struct Live<'a>(&'a mut dyn Inputs);

fn given(a: Given) -> Args {
    a.iter().map(|(k, v)| (k.to_string(), Arg::Value(num(&v.to_string())))).collect()
}

fn slice_of(a: Given, open: &str, p: Pattern) -> datumesh_engine::SlicePattern {
    let mut out: datumesh_engine::SlicePattern =
        a.iter().map(|(k, v)| (k.to_string(), bound(num(&v.to_string())))).collect();
    out.insert(open.to_string(), p);
    out
}

fn key_of(m: &Member, open: &str) -> i64 {
    int(m.args[open].scalar().unwrap()) as i64
}

fn members(ms: Vec<Member>, open: &str) -> Vec<(i64, V)> {
    ms.iter().map(|m| (key_of(m, open), V::of(&m.input.value))).collect()
}

impl Src for Live<'_> {
    fn one(&mut self, f: &str, a: Given, how: How) -> Out {
        let a = given(a);
        Ok(V::of(&match how {
            How::Name => self.0.read(f, &a)?,
            How::Pin(h) => self.0.read_pinned(f, h, &a)?.value,
            How::At(t) => self.0.read_asof(f, &a, t)?.value,
        }))
    }

    fn list(&mut self, f: &str, a: Given, open: &str, (lo, hi): (i64, i64)) -> Result<Vec<(i64, V)>, EvalError> {
        let p = slice_of(a, open, range(num(&lo.to_string()), num(&hi.to_string())));
        Ok(members(self.0.read_slice(f, &p)?, open))
    }

    fn found(&mut self, f: &str, a: Given, key: &str, value: &V) -> Result<Vec<i64>, EvalError> {
        let ms = self.0.read_where(f, &slice_of(a, key, open()), &value.scalar())?;
        Ok(ms.iter().map(|m| key_of(m, key)).collect())
    }

    fn at_keys(&mut self, f: &str, a: Given, key: &str, keys: &[i64]) -> Result<Vec<(i64, V)>, EvalError> {
        let cells: Vec<Args> = keys
            .iter()
            .map(|k| {
                let mut c = given(a);
                c.insert(key.to_string(), Arg::Value(num(&k.to_string())));
                c
            })
            .collect();
        Ok(members(self.0.read_slice_at(f, &slice_of(a, key, open()), &cells)?, key))
    }

    fn versions(&mut self, f: &str, a: Given, from: &str, to: &str) -> Result<Vec<V>, EvalError> {
        Ok(self.0.read_versions(f, &given(a), from, to)?.iter().map(|i| V::of(&i.value)).collect())
    }

    fn instant(&mut self) -> String {
        self.0.asof()
    }
}

// ---- the runtime -----------------------------------------------------------------------------------------------------------

/// The world's native functions. A descriptor's body is a word the runtime reads: `#catch` in it means that the body may catch a
/// fault, `#asof` that it asks for the instant, `#stop` that it can stop. With `silent` it does not say which may catch, as a
/// runtime of before does: the engine then has to take every body for one that may.
pub struct CheckRt {
    pub native: Arc<RwLock<NativeTest>>,
    pub silent: bool,
}

impl Runtime for CheckRt {
    fn lang(&self) -> &str {
        LANG
    }
    fn evaluate(
        &self,
        d: &FunctionDescriptor,
        c: &Cell,
        i: &mut dyn Inputs,
        b: &mut Budget,
    ) -> Result<Scalar, EvalError> {
        let rt = self.native.read().unwrap().clone();
        rt.evaluate(d, c, i, b)
    }
    fn asof_dependent(&self, d: &FunctionDescriptor) -> bool {
        d.body.contains("#asof")
    }
    fn stopping(&self, d: &FunctionDescriptor) -> Stopping {
        Stopping::new(d.body.contains("#stop"), Vec::new())
    }
    fn catches(&self, d: &FunctionDescriptor) -> bool {
        self.silent || d.body.contains("#catch")
    }
}

// ---- what the test knows ---------------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Ver {
    pub tx: String,
    pub asof: String,
    /// None: a withdrawal.
    pub v: Option<V>,
}

/// The version answering as of `a`: of those whose asof has come, the latest tx.
fn answering<'a>(vs: &'a [Ver], a: &str) -> Option<&'a Ver> {
    vs.iter().filter(|v| v.asof.as_str() <= a).max_by(|x, y| x.tx.cmp(&y.tx))
}

#[derive(Clone)]
pub struct Def {
    pub name: String,
    pub args: Vec<String>,
    /// None: recorded.
    pub body: Option<Body>,
}

/// A class as bound: each method's function hash and, of an inherited one, the hash of the class that defines it (16.3); and its
/// checks. A hash, and no name: which name means that class is a matter of the instant.
#[derive(Clone, Debug, Default)]
pub struct Class {
    pub hash: String,
    pub methods: BTreeMap<String, (String, Option<String>)>,
    pub checked_by: BTreeMap<String, Vec<String>>,
}

type Cellargs = Vec<(String, i64)>;

#[derive(Clone, Default)]
pub struct Model {
    /// By function hash.
    pub defs: BTreeMap<String, Def>,
    /// The bindings of a name, in order of time.
    pub names: BTreeMap<String, Vec<(String, String)>>,
    pub classes: BTreeMap<String, Vec<(String, Class)>>,
    /// The recorded versions, by function hash and arguments.
    pub rows: BTreeMap<(String, Cellargs), Vec<Ver>>,
}

fn bound_at<'a, T>(of: Option<&'a Vec<(String, T)>>, at: &str) -> Option<&'a T> {
    of?.iter().rev().find(|(tx, _)| tx.as_str() <= at).map(|(_, x)| x)
}

impl Model {
    pub fn hash_of(&self, name: &str, at: &str) -> Option<&String> {
        // An empty hash: the binding was closed.
        bound_at(self.names.get(name), at).filter(|h| !h.is_empty())
    }

    pub fn class_at(&self, name: &str, at: &str) -> Option<&Class> {
        bound_at(self.classes.get(name), at)
    }

    /// The first name that is bound to the class with this hash as of `at`.
    fn class_name(&self, hash: &str, at: &str) -> Option<&String> {
        self.classes.keys().find(|n| self.class_at(n, at).is_some_and(|c| c.hash == hash))
    }
}

/// The arguments, in the order of their names.
fn sorted(a: Given) -> Cellargs {
    let mut out: Cellargs = a.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    out.sort();
    out
}

/// The canonical call of a cell whose arguments are numbers (5.8).
pub fn call(name: &str, a: Given) -> String {
    let list: Vec<String> = sorted(a).iter().map(|(k, v)| format!("{k}: {v}")).collect();
    format!("{name}({})", list.join(", "))
}

pub fn call_of(c: &Cell) -> String {
    let a: Vec<(&str, i64)> = c.args.iter().map(|(k, v)| (k.as_str(), int(v.scalar().unwrap()) as i64)).collect();
    call(&c.function_name(), &a)
}

// ---- the oracle ------------------------------------------------------------------------------------------------------------

/// A cell read as of an instant.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub name: String,
    pub hash: String,
    pub args: Cellargs,
    pub at: String,
}

impl Key {
    fn call(&self, asof: &str) -> String {
        let a: Vec<(&str, i64)> = self.args.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let at = if self.at == asof { String::new() } else { format!("?asof={}", self.at) };
        format!("{}{at}", call(&self.name, &a))
    }
}

/// The values a scenario gives, by name and arguments.
pub type Scenario = BTreeMap<(String, Cellargs), V>;

pub fn over(cells: &[(&str, Given, V)]) -> Scenario {
    cells.iter().map(|(f, a, v)| ((f.to_string(), sorted(a)), v.clone())).collect()
}

/// One evaluation, and all that it reads.
struct Eval<'m> {
    m: &'m Model,
    given: &'m Scenario,
    done: HashMap<Key, Out>,
    /// The cells each evaluated cell read, in order, and whether by a pin.
    reads: HashMap<Key, Vec<(Key, bool)>>,
    stack: Vec<Key>,
}

fn not_there() -> EvalError {
    EvalError::InputNotCovered { cell_id: String::new() }
}

fn stops(e: &EvalError) -> bool {
    matches!(e, EvalError::Fault(Fault::Stop) | EvalError::Stopped(_))
}

impl<'m> Eval<'m> {
    fn new(m: &'m Model, given: &'m Scenario) -> Eval<'m> {
        Eval { m, given, done: HashMap::new(), reads: HashMap::new(), stack: Vec::new() }
    }

    fn at(&self) -> String {
        self.stack.last().unwrap().at.clone()
    }

    fn pass(&mut self, key: &Key, pinned: bool) {
        if let Some(reader) = self.stack.last() {
            self.reads.entry(reader.clone()).or_default().push((key.clone(), pinned));
        }
    }

    fn key(&self, name: &str, a: Cellargs, at: &str) -> Result<Key, EvalError> {
        let hash = self.m.hash_of(name, at).cloned();
        let hash = hash.ok_or_else(|| EvalError::NameUnresolved { fn_name: name.into(), asof: at.into() })?;
        Ok(Key { name: name.into(), hash, args: a, at: at.into() })
    }

    fn answer(&mut self, key: &Key) -> Out {
        if let Some(v) = self.given.get(&(key.name.clone(), key.args.clone())) {
            return Ok(v.clone());
        }
        let Some(body) = self.m.defs[&key.hash].body.clone() else {
            let vs = self.m.rows.get(&(key.hash.clone(), key.args.clone()));
            return vs.and_then(|vs| answering(vs, &key.at)).and_then(|v| v.v.clone()).ok_or_else(not_there);
        };
        if let Some(done) = self.done.get(key) {
            return done.clone();
        }
        assert!(!self.stack.contains(key), "a circle in the test's own world: {key:?}");
        self.stack.push(key.clone());
        let a: BTreeMap<String, i64> = key.args.iter().cloned().collect();
        let out = body(&a, self);
        self.stack.pop();
        self.done.insert(key.clone(), out.clone());
        out
    }

    /// The recorded cells of `f` with these arguments and `open` in `within`, that have a value.
    fn recorded(&self, f: &str, a: Given, open: &str, within: (i64, i64)) -> Result<Vec<(i64, Key, V)>, EvalError> {
        let at = self.at();
        let hash = self.key(f, Vec::new(), &at)?.hash;
        let mut out = Vec::new();
        for ((_, args), vs) in self.m.rows.range((hash.clone(), Vec::new())..).take_while(|((h, _), _)| *h == hash) {
            let of = |k: &str| args.iter().find(|(n, _)| n == k).map(|(_, v)| *v);
            let here = of(open).filter(|k| within.0 <= *k && *k <= within.1);
            if !a.iter().all(|(k, v)| of(k) == Some(*v)) {
                continue;
            }
            if let (Some(k), Some(v)) = (here, answering(vs, &at).and_then(|v| v.v.as_ref())) {
                let key = Key { name: f.into(), hash: hash.clone(), args: args.clone(), at: at.clone() };
                let given = self.given.get(&(key.name.clone(), key.args.clone()));
                out.push((k, key, given.unwrap_or(v).clone()));
            }
        }
        out.sort_by_key(|(k, _, _)| *k);
        Ok(out)
    }

    /// The members of a list of a worked-out function: the first without a value ends it (15.12), unless the function can stop,
    /// which no list of these tests has.
    fn worked_out(
        &mut self,
        f: &str,
        a: Given,
        open: &str,
        keys: impl Iterator<Item = i64>,
    ) -> Result<Vec<(i64, V)>, EvalError> {
        let mut out = Vec::new();
        for k in keys {
            let mut args = a.to_vec();
            args.push((open, k));
            match self.one(f, &args, How::Name) {
                Ok(v) => out.push((k, v)),
                Err(e) if stops(&e) => return Err(EvalError::Fault(Fault::Stop)),
                Err(_) => return Err(EvalError::Fault(Fault::Absent)),
            }
        }
        Ok(out)
    }
}

impl Src for Eval<'_> {
    fn one(&mut self, f: &str, a: Given, how: How) -> Out {
        let now = self.at();
        let key = match how {
            How::Name => self.key(f, sorted(a), &now)?,
            How::Pin(h) => Key { name: f.into(), hash: h.into(), args: sorted(a), at: now },
            How::At(t) if t > now.as_str() => return Err(EvalError::Fault(Fault::Future)),
            How::At(t) => self.key(f, sorted(a), t)?,
        };
        self.pass(&key, matches!(how, How::Pin(_)));
        self.answer(&key).map_err(|e| if stops(&e) { EvalError::Fault(Fault::Stop) } else { e })
    }

    fn list(&mut self, f: &str, a: Given, open: &str, within: (i64, i64)) -> Result<Vec<(i64, V)>, EvalError> {
        let at = self.at();
        if self.m.defs[&self.key(f, Vec::new(), &at)?.hash].body.is_some() {
            return self.worked_out(f, a, open, within.0..=within.1);
        }
        let ms = self.recorded(f, a, open, within)?;
        ms.iter().for_each(|(_, key, _)| self.pass(key, false));
        Ok(ms.into_iter().map(|(k, _, v)| (k, v)).collect())
    }

    fn found(&mut self, f: &str, a: Given, open: &str, value: &V) -> Result<Vec<i64>, EvalError> {
        let ms = self.recorded(f, a, open, (i64::MIN, i64::MAX))?;
        let ms: Vec<_> = ms.into_iter().filter(|(_, _, v)| v == value).collect();
        ms.iter().for_each(|(_, key, _)| self.pass(key, false));
        Ok(ms.into_iter().map(|(k, _, _)| k).collect())
    }

    fn at_keys(&mut self, f: &str, a: Given, open: &str, keys: &[i64]) -> Result<Vec<(i64, V)>, EvalError> {
        let keys: BTreeSet<i64> = keys.iter().copied().collect();
        self.worked_out(f, a, open, keys.into_iter())
    }

    fn versions(&mut self, f: &str, a: Given, from: &str, to: &str) -> Result<Vec<V>, EvalError> {
        let at = self.at();
        let key = self.key(f, sorted(a), &at)?;
        self.pass(&key, false);
        let mut vs = self.m.rows.get(&(key.hash.clone(), key.args.clone())).cloned().unwrap_or_default();
        vs.retain(|v| from <= v.tx.as_str() && v.tx.as_str() <= to && v.asof <= at);
        vs.sort_by(|x, y| x.tx.cmp(&y.tx));
        Ok(vs.into_iter().filter_map(|v| v.v).collect())
    }

    fn instant(&mut self) -> String {
        self.at()
    }
}

/// What the checks of a figure say, as far as a test compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    /// agreed, explained, not agreed, not checked.
    pub n: [u64; 4],
    pub first: Vec<String>,
    pub unfinished: bool,
}

impl Said {
    pub fn of(c: &Checks) -> Said {
        Said {
            n: [c.agreed, c.explained, c.not_agreed, c.not_checked],
            first: c.first_not_agreed.clone(),
            unfinished: c.unfinished,
        }
    }
}

/// `C/m` and the class `C` as bound when the cell was read, when its `m` is this cell's function.
fn class_of<'m>(m: &'m Model, key: &Key) -> Option<(&'m Class, &'m [String])> {
    let (class, method) = key.name.rsplit_once('/')?;
    let c = m.class_at(class, &key.at)?;
    let (hash, _) = c.methods.get(method)?;
    (*hash == key.hash).then(|| (c, c.checked_by.get(method).map(Vec::as_slice).unwrap_or_default()))
}

/// The figure as of `asof` and what its checks say; `None` for a figure without a value.
pub fn oracle(
    m: &Model,
    given: &Scenario,
    f: &str,
    a: Given,
    asof: &str,
    reader: &dyn Fn(&str) -> bool,
) -> (Out, Option<Said>) {
    let mut e = Eval::new(m, given);
    let root = match e.key(f, sorted(a), asof) {
        Ok(k) => k,
        Err(x) => return (Err(x), None),
    };
    let figure = e.answer(&root);
    if figure.is_err() {
        return (figure, None);
    }
    // The way: the figure's own cell, and all that the evaluation read, at any depth. A cell counts when it is the figure's, or
    // when one read of it is not that of the override that corrects it.
    let (mut seen, mut todo, mut counts) =
        (BTreeSet::from([root.clone()]), vec![root.clone()], BTreeSet::from([root.clone()]));
    while let Some(key) = todo.pop() {
        for (below, pinned) in e.reads.get(&key).cloned().unwrap_or_default() {
            let method = |k: &Key| k.name.rsplit_once('/').map(|(_, m)| m.to_string());
            let corrects =
                pinned && method(&key) == method(&below) && key.args == below.args && class_of(m, &key).is_some();
            if !corrects {
                counts.insert(below.clone());
            }
            if seen.insert(below.clone()) {
                todo.push(below);
            }
        }
    }
    // Each check once, by its cell and its instant.
    let mut checks: BTreeMap<String, Key> = BTreeMap::new();
    for key in &counts {
        let Some((class, names)) = class_of(m, key) else { continue };
        for c in names {
            let (hash, home) = &class.methods[c];
            let takes = &m.defs[hash].args;
            let args: Cellargs = key.args.iter().filter(|(k, _)| takes.contains(k)).cloned().collect();
            // An inherited check is read under the name of the class that defines it, as bound at the cell's instant. With no
            // name bound to that class the read fails: it is a check of this class then, and has no word.
            let own = key.name.rsplit_once('/').unwrap().0;
            let of = home.as_ref().map_or(Some(own), |d| m.class_name(d, &key.at).map(String::as_str));
            let check =
                Key { name: format!("{}/{c}", of.unwrap_or(own)), hash: hash.clone(), args, at: key.at.clone() };
            checks.insert(check.call(asof), check);
        }
    }
    let mut said = Said { n: [0; 4], first: Vec::new(), unfinished: false };
    for (call, check) in checks {
        let bound = m.hash_of(&check.name, &check.at) == Some(&check.hash);
        let word = if bound && reader(&call) { Eval::new(m, given).answer(&check).ok() } else { None };
        let place = match word {
            Some(V::W(x)) => ["agreed", "explained", "not_agreed"].iter().position(|y| *y == x).unwrap_or(3),
            _ => 3,
        };
        said.n[place] += 1;
        if place == 2 {
            said.first.push(call);
        }
    }
    // The calls are ASCII: the order of their bytes is that of 6.2.
    said.first.sort();
    said.first.truncate(10);
    (figure, Some(said))
}

// ---- the home ----------------------------------------------------------------------------------------------------------------

/// The instant of the k-th thing recorded.
pub fn tx_of(k: usize) -> String {
    format!("2025-06-01T{:02}:{:02}:{:02}.000000Z", k / 3600, (k / 60) % 60, k % 60)
}

/// A world with what the test knows of it, and three kinds of engine on one store: a long-lived one, one with memory 0, both told
/// of every version, and a fresh one for each question. The first asked may mend what the next would have got wrong, so `first`
/// (0, 1, 2) says which that is.
pub struct Home {
    pub w: World,
    pub m: Model,
    pub long: Arc<Engine>,
    pub bare: Arc<Engine>,
    pub first: usize,
    pub silent: bool,
    pub now: String,
    pub k: usize,
}

/// Runs `case` in a home of its own for each order of the engines; in the last, the runtime does not say which bodies may catch.
pub fn each(case: impl Fn(&mut Home)) {
    for first in 0..3 {
        case(&mut Home::new(first, first == 2));
    }
}

fn engine_on(w: &World, silent: bool, f: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    let b = Engine::builder(w.store.clone(), MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(CheckRt { native: w.native.clone(), silent }));
    let e = Arc::new(f(b).build().unwrap());
    w.engines.lock().unwrap().push(Arc::downgrade(&e));
    e
}

impl Home {
    /// The ledger and the page, with their classes, and two recorded functions beside them.
    pub fn new(first: usize, silent: bool) -> Home {
        let w = World::new();
        let long = engine_on(&w, silent, |b| b);
        let bare = engine_on(&w, silent, |b| b.memo_capacity(0));
        let mut h = Home { w, m: Model::default(), long, bare, first, silent, now: NOW.to_string(), k: 0 };
        let both = ["account", "day"];
        let moved = h.stored(MOVED, &both, false);
        let bank = h.stored(BANK, &both, false);
        let noted = h.stored(NOTED, &both, false);
        let movement = h.formula(MOVEMENT, &both, "", &[MOVED], |a, i| {
            Ok(V::N(read(i, MOVED, &[("account", a["account"]), ("day", a["day"])])?))
        });
        let agree =
            h.check(AGREES, &both, "", &[MOVEMENT, BANK, NOTED], |a, i| agrees(i, MOVEMENT, a["account"], a["day"]));
        let balance = h.formula(BALANCE, &["account", "to"], "", &[MOVEMENT], |a, i| {
            Ok(V::N(total(&i.list(MOVEMENT, &[("account", a["account"])], "day", (1, a["to"]))?)))
        });
        let methods = [
            ("moved", &moved),
            ("bank", &bank),
            ("noted", &noted),
            ("movement", &movement),
            ("bank_agrees", &agree),
            ("balance", &balance),
        ];
        h.class(L, None, &["account"], &methods, &[("movement", &["bank_agrees"])], BIND_TX);
        let (figure, said) = (h.stored(FIGURE, &["n"], false), h.stored(SAID, &["n"], true));
        h.class(P, None, &["n"], &[("figure", &figure), ("said", &said)], &[("figure", &["said"])], BIND_TX);
        for (name, args) in [(SIDE, &["account"][..]), (PICKED, &both[..])] {
            let hash = h.stored(name, args, false);
            h.bind(name, &hash, BIND_TX);
        }
        h
    }

    pub fn engine_with(&self, f: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
        engine_on(&self.w, self.silent, f)
    }

    // ---- defining

    fn define(
        &mut self,
        name: &str,
        args: &[&str],
        word: bool,
        marks: &str,
        inputs: &[&str],
        body: Option<Body>,
    ) -> String {
        let quoted = |xs: &[&str]| xs.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(",");
        let decls: BTreeMap<&str, &str> = args.iter().map(|a| (*a, number_arg())).collect();
        let decls: Vec<String> = decls.iter().map(|(a, d)| format!("\"{a}\":{d}")).collect();
        let inputs: BTreeSet<&str> = inputs.iter().copied().collect();
        let text = format!(
            r#"{{"code":{{"body":"{name} {marks}","lang":"{}"}},"inputs":[{}],"signature":{{"args":{{{}}},"order":[{}],"returns":{}}}}}"#,
            if body.is_some() { LANG } else { "stored" },
            quoted(&inputs.into_iter().collect::<Vec<_>>()),
            decls.join(","),
            quoted(args),
            if word { "\"string\"" } else { r#"{"type":"number","unit":"1"}"# },
        );
        let d = FunctionDescriptor::from_json(text.as_bytes()).unwrap();
        let hash = self.w.store.put_descriptor(&d.canonical()).unwrap();
        if let Some(body) = body.clone() {
            let counter = self.w.calls.lock().unwrap().entry(name.to_string()).or_default().clone();
            self.w.native.write().unwrap().register(hash.clone(), move |c, i, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                let a = c.args.iter().map(|(k, v)| (k.clone(), int(v.scalar().unwrap()) as i64)).collect();
                Ok(body(&a, &mut Live(i))?.scalar())
            });
        }
        let def = Def { name: name.into(), args: args.iter().map(|a| a.to_string()).collect(), body };
        self.m.defs.insert(hash.clone(), def);
        hash
    }

    /// A recorded function, bound to no name yet; `word`: its values are words.
    pub fn stored(&mut self, name: &str, args: &[&str], word: bool) -> String {
        self.define(name, args, word, "", &[], None)
    }

    /// A worked-out number, bound to no name yet. Another word in `marks` makes another function of the same name.
    pub fn formula(
        &mut self,
        name: &str,
        args: &[&str],
        marks: &str,
        inputs: &[&str],
        body: impl Fn(&BTreeMap<String, i64>, &mut dyn Src) -> Out + Send + Sync + 'static,
    ) -> String {
        self.define(name, args, false, marks, inputs, Some(Arc::new(body)))
    }

    /// A worked-out word.
    pub fn check(
        &mut self,
        name: &str,
        args: &[&str],
        marks: &str,
        inputs: &[&str],
        body: impl Fn(&BTreeMap<String, i64>, &mut dyn Src) -> Out + Send + Sync + 'static,
    ) -> String {
        self.define(name, args, true, marks, inputs, Some(Arc::new(body)))
    }

    pub fn bind(&mut self, name: &str, hash: &str, tx: &str) {
        self.w.store.bind_name(name, hash, tx).unwrap();
        self.m.names.entry(name.into()).or_default().push((tx.into(), hash.into()));
    }

    /// A formula beside the classes, bound at BIND_TX.
    pub fn figure(
        &mut self,
        name: &str,
        args: &[&str],
        marks: &str,
        inputs: &[&str],
        body: impl Fn(&BTreeMap<String, i64>, &mut dyn Src) -> Out + Send + Sync + 'static,
    ) {
        let hash = self.formula(name, args, marks, inputs, body);
        self.bind(name, &hash, BIND_TX);
    }

    /// Flattens a class onto its parent (16.2), stores it and binds it from `tx`, which binds its own methods.
    pub fn class(
        &mut self,
        name: &str,
        parent: Option<&str>,
        keys: &[&str],
        own: &[(&str, &String)],
        checked_by: &[(&str, &[&str])],
        tx: &str,
    ) {
        let parent = parent.map(|p| self.m.class_at(p, tx).unwrap().clone());
        let mut c = Class { hash: String::new(), ..parent.clone().unwrap_or_default() };
        if let Some(p) = &parent {
            c.methods.values_mut().for_each(|(_, home)| *home = home.take().or(Some(p.hash.clone())));
        }
        let mut made = Vec::new();
        for (m, hash) in own {
            if parent.as_ref().and_then(|p| p.methods.get(*m)).map(|(h, _)| h) != Some(*hash) {
                c.methods.insert(m.to_string(), (hash.to_string(), None));
                made.push((m.to_string(), hash.to_string()));
            }
        }
        for (m, checks) in checked_by {
            let list = c.checked_by.entry(m.to_string()).or_default();
            list.extend(checks.iter().map(|x| x.to_string()));
            list.sort();
            list.dedup();
        }
        let list = |of: Vec<String>| of.join(",");
        let quoted = |xs: &[String]| list(xs.iter().map(|x| format!("\"{x}\"")).collect());
        let key = |k: &&str| format!(r#""{k}":{{"type":"number","unit":"1"}}"#);
        let mut text = format!(
            r#"{{"keys":{{{}}},"methods":{{{}}},"order":[{}],"steward":{{"namespace":"{RATES}","process":"https://{RATES}/classes/change"}}"#,
            list(keys.iter().map(key).collect()),
            list(c.methods.iter().map(|(m, (h, _))| format!(r#""{m}":"{h}""#)).collect()),
            list(keys.iter().map(|k| format!("\"{k}\"")).collect()),
        );
        if let Some(p) = &parent {
            text.push_str(&format!(r#","parent":"{}""#, p.hash));
        }
        if !c.checked_by.is_empty() {
            let by = c.checked_by.iter().map(|(m, cs)| format!(r#""{m}":[{}]"#, quoted(cs))).collect();
            text.push_str(&format!(r#","checked_by":{{{}}}"#, list(by)));
        }
        text.push('}');
        let d = ClassDescriptor::from_json(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e}"));
        c.hash = self.w.store.put_class(&d.canonical()).unwrap();
        self.w.store.bind_class(name, &c.hash, tx).unwrap();
        for (m, hash) in made {
            self.m.names.entry(format!("{name}/{m}")).or_default().push((tx.into(), hash));
        }
        self.m.classes.entry(name.into()).or_default().push((tx.into(), c));
    }

    /// Closes the binding of a class, and with it those of its methods, from `at` on.
    pub fn close(&mut self, name: &str, at: &str) {
        self.w.store.close_binding(name, at).unwrap();
        let own = format!("{name}/");
        for (_, bindings) in self.m.names.iter_mut().filter(|(n, _)| n.starts_with(&own)) {
            bindings.push((at.into(), String::new()));
        }
        self.m.classes.get_mut(name).unwrap().push((at.into(), Class::default()));
    }

    // ---- recording

    pub fn tick(&mut self) -> String {
        self.k += 1;
        tx_of(self.k)
    }

    pub fn clock(&mut self, now: &str) {
        self.w.clock.set(now);
        self.now = now.into();
    }

    /// Records a version at `tx` (none: a withdrawal) that answers from `asof` on, for the function the name means at `tx`; both
    /// long-lived engines are told.
    pub fn record(&mut self, f: &str, a: Given, v: Option<V>, tx: &str, asof: &str) {
        let hash = self.m.hash_of(f, tx).unwrap().clone();
        let (ns, name) = split(f);
        let cell = Cell { ns: ns.into(), fn_name: name.into(), fn_hash: hash.clone(), args: given(a) };
        let bytes = match &v {
            Some(v) => self.w.sign_stored(&cell, v.scalar(), tx, asof),
            None => ReceiptBuilder::new()
                .cell(cell.clone())
                .valid(Args::new())
                .asof(asof)
                .tx(tx)
                .issued(asof)
                .publisher(ns)
                .signer_host(RATES)
                .licence("CC-BY-4.0")
                .summary("withdrawn")
                .withdrawn("recorded in error")
                .sign_withdrawal(&key_for(RATES))
                .unwrap()
                .canonical()
                .to_vec(),
        };
        let receipt = self.w.store.put_receipt(&bytes).unwrap();
        self.w.store.put_version(&cell.id(), tx, &receipt).unwrap();
        self.w.notify(&cell.id());
        self.m.rows.entry((hash, sorted(a))).or_default().push(Ver { tx: tx.into(), asof: asof.into(), v });
    }

    pub fn put_at(&mut self, f: &str, a: Given, v: V, tx: &str) {
        self.record(f, a, Some(v), tx, tx);
    }

    pub fn withdraw(&mut self, f: &str, a: Given) {
        let tx = self.tick();
        self.record(f, a, None, &tx, &tx);
    }

    pub fn put(&mut self, f: &str, a: Given, v: V) -> String {
        let tx = self.tick();
        self.put_at(f, a, v, &tx);
        tx
    }

    /// A number of the ledger, by account and day.
    pub fn row(&mut self, f: &str, account: i64, day: i64, v: i64) -> String {
        self.put(f, &[("account", account), ("day", day)], V::N(v))
    }

    /// The days from 1 on: what the books moved, and what the bank says (none: no statement).
    pub fn days(&mut self, account: i64, days: &[(i64, Option<i64>)]) {
        for (i, (moved, bank)) in days.iter().enumerate() {
            self.row(MOVED, account, i as i64 + 1, *moved);
            if let Some(b) = bank {
                self.row(BANK, account, i as i64 + 1, *b);
            }
        }
    }

    // ---- asking

    pub fn cellref(&self, f: &str, a: Given) -> CellRef {
        let (ns, name) = split(f);
        CellRef { ns: ns.into(), fn_name: name.into(), args: given(a), asof: None }
    }

    /// Every kind of engine, the one of `first` first.
    pub fn engines(&self) -> Vec<(&'static str, Arc<Engine>)> {
        let mut all = vec![
            ("the long-lived engine", self.long.clone()),
            ("the engine with memory 0", self.bare.clone()),
            ("a fresh engine", self.engine_with(|b| b)),
        ];
        all.rotate_left(self.first % 3);
        all
    }

    /// What is wrong in what `e` says of the figure and its checks, against the oracle; the checks are asked before the figure, or
    /// after it.
    pub fn wrong(&self, e: &Engine, f: &str, a: Given, asof: Option<&str>, checks_first: bool) -> Option<String> {
        let (figure, want) = oracle(&self.m, &Scenario::new(), f, a, asof.unwrap_or(&self.now), &|_| true);
        let cell = self.cellref(f, a);
        let checks = || engine_checks(e, &cell, asof, &anyone, ALL);
        let before = checks_first.then(checks);
        let value = match e.get(&cell, asof) {
            Ok(x @ Answer::Receipt(_)) => Some(V::of(receipt_of(&x).value())),
            Ok(_) | Err(EngineError::NotCovered { .. }) => None,
            Err(x) => return Some(format!("the figure: {x}")),
        };
        if value != figure.clone().ok() {
            return Some(format!("the figure is {value:?}, the recorded versions say {figure:?}"));
        }
        match (before.unwrap_or_else(checks), want) {
            (Ok(got), Some(want)) if Said::of(&got) == want => None,
            (Ok(got), want) => Some(format!("says {:?}, the bodies run again say {want:?}", Said::of(&got))),
            (Err(x), Some(want)) => Some(format!("fails with {x}, the bodies run again say {want:?}")),
            (Err(_), None) => None,
        }
    }

    /// Asks every engine for the figure and its checks, now or as of `asof`: each must say what the oracle says, and the oracle
    /// what the test says by hand: the counts (agreed, explained, not agreed, not checked) and the calls that do not agree.
    pub fn say(&self, f: &str, a: Given, asof: Option<&str>, n: [u64; 4], first: &[String], what: &str) {
        let at = asof.unwrap_or(&self.now);
        let (_, want) = oracle(&self.m, &Scenario::new(), f, a, at, &|_| true);
        let by_hand = Said { n, first: first.to_vec(), unfinished: false };
        assert_eq!(want, Some(by_hand), "{what}: {}: the oracle against the numbers of the test", call(f, a));
        for (i, (who, e)) in self.engines().into_iter().enumerate() {
            if let Some(x) = self.wrong(&e, f, a, asof, (i + self.first).is_multiple_of(2)) {
                panic!("{what}: {} as of {asof:?}: {who} (order {}) {x}", call(f, a), self.first);
            }
        }
    }

    /// The scenario's overrides for the engine.
    fn overrides(&self, given: &Scenario) -> Overrides {
        given.iter().fold(Overrides::new(), |all, ((f, a), v)| {
            let a: Vec<(&str, i64)> = a.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            all.value(self.cellref(f, &a), v.scalar())
        })
    }

    /// The same of a what-if.
    pub fn say_if(&self, f: &str, a: Given, given: &Scenario, n: [u64; 4], first: &[String], what: &str) {
        let (figure, want) = oracle(&self.m, given, f, a, &self.now, &|_| true);
        let by_hand = Said { n, first: first.to_vec(), unfinished: false };
        assert_eq!(want, Some(by_hand.clone()), "{what}: the oracle against the numbers of the test");
        let (cell, o) = (self.cellref(f, a), self.overrides(given));
        for (who, e) in self.engines() {
            let what = format!("{what}: {who} (order {})", self.first);
            let got = scenario_checks(&e, &cell, None, &o, &anyone, ALL).unwrap_or_else(|x| panic!("{what}: {x}"));
            assert_eq!(Said::of(&got), by_hand, "{what}");
            let s = e.whatif(&cell, None, &o, None).unwrap_or_else(|x| panic!("{what}: {x}"));
            assert_eq!(V::of(&s.value), *figure.as_ref().unwrap(), "{what}");
        }
    }
}

/// `bank_agrees` of a day of the ledger.
pub fn day(account: i64, day: i64) -> String {
    call(AGREES, &[("account", account), ("day", day)])
}
