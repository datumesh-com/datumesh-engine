//! Scenarios (Build 2 Part 3, E1 and E2; SPEC 5.9): [`Engine::whatif`] evaluates a cell as of
//! an asof with overrides in place, and writes nothing. The solver ([`Solve`]) finds the value
//! of one number cell that makes another equal a number, by bisection.
//!
//! The overrides are reduced to one table ([`Changes`]): for each cell they change, the value it holds, or that it holds
//! none. Every read a changed cell belongs to sees that, a list as a cell read alone, whichever list the change was written
//! under. Overrides that contradict each other are refused ([`OverrideConflict`]).
//!
//! A scenario answer is not an [`Answer`](crate::Answer): it has no receipt and is never
//! stored, signed or memoised. Cells that do not depend on the overrides answer as `get` would,
//! from the memo and the store; the dependent ones are evaluated in the request's scope.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use datumesh_core::{
    lexical, Arg, Args, Cell, CellRef, Error as CoreError, ErrorCode, FunctionDescriptor, Scalar, Slice, Type,
};

use crate::check::{check_args, check_no_slice};
use crate::engine::{Engine, STORED};
use crate::error::{EngineError, Stopped, StoreError};
use crate::eval::{canonical_call, Done, Evaluated, Req};
use crate::runtime::{Budget, Pattern, SlicePattern};
use crate::slice::{cells_slice, holds, spec_of, Spec};

/// The most overrides a scenario may have (SPEC 5.9).
const MAX_OVERRIDES: usize = 64;

/// The overrides of a scenario: value overrides and slice overrides, in the order given.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    items: Vec<Override>,
}

#[derive(Clone, Debug)]
enum Override {
    Value { cell: CellRef, value: Scalar },
    Slice { slice: CellRef, members: Option<Vec<(CellRef, Scalar)>>, add: Vec<(CellRef, Scalar)>, remove: Vec<CellRef> },
}

impl Overrides {
    /// No overrides.
    pub fn new() -> Overrides {
        Overrides::default()
    }

    /// `cell` answers `value` (of the function's return type) in the scenario, and is in every list it belongs to, a
    /// recorded cell or not.
    pub fn value(mut self, cell: CellRef, value: Scalar) -> Overrides {
        self.items.push(Override::Value { cell, value });
        self
    }

    /// The members of the stored slice `slice` (a cell reference with its open arguments left
    /// open) change: `add` are new members with their values, `remove` are members that go. The slice only bounds the cells
    /// written under it: every other list they belong to changes too, and a removed cell has no value read alone.
    pub fn slice(self, slice: CellRef, add: Vec<(CellRef, Scalar)>, remove: Vec<CellRef>) -> Overrides {
        self.slice_full(slice, None, add, remove)
    }

    /// The members of the stored slice `slice` become exactly `members` (cells and their values,
    /// possibly none): the stored members left out hold no value, in no list. Since 0.6.0 (SPEC 5.9).
    pub fn slice_members(self, slice: CellRef, members: Vec<(CellRef, Scalar)>) -> Overrides {
        self.slice_full(slice, Some(members), Vec::new(), Vec::new())
    }

    /// The general form of the slice overrides. `members`, when `Some`, is the member set, as
    /// [`slice_members`](Overrides::slice_members); it is refused with a non-empty `add` or
    /// `remove` (`E_SLICE_MEMBER`, when the scenario is built). Since 0.6.0.
    pub fn slice_full(
        mut self,
        slice: CellRef,
        members: Option<Vec<(CellRef, Scalar)>>,
        add: Vec<(CellRef, Scalar)>,
        remove: Vec<CellRef>,
    ) -> Overrides {
        self.items.push(Override::Slice { slice, members, add, remove });
        self
    }

    /// The number of overrides.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether there are no overrides.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A solve for [`Engine::whatif`]: find the value of `vary` (a number cell) in `[lo, hi]` at
/// which `target` (a number cell) equals `equals`. All four are number scalars. The value found
/// carries 15 significant digits (rounded half-even), and the answer is the requested cell's
/// value under it: the target's, when the requested cell is the target.
#[derive(Clone, Debug)]
pub struct Solve {
    vary: CellRef,
    target: CellRef,
    equals: Scalar,
    lo: Scalar,
    hi: Scalar,
}

impl Solve {
    /// The solve of `target = equals` over `vary` in `[lo, hi]`.
    pub fn new(vary: CellRef, target: CellRef, equals: Scalar, lo: Scalar, hi: Scalar) -> Solve {
        Solve { vary, target, equals, lo, hi }
    }
}

/// A scenario's answer ([`Engine::whatif`]): the value of the cell as of the asof, with the
/// overrides in place. It is labelled a scenario: it has no receipt and is never stored.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioAnswer {
    /// The cell asked for.
    pub cell: Cell,
    /// Its type (the function's return type).
    pub ty: Type,
    /// Its value in the scenario.
    pub value: Scalar,
    /// The asof: the one asked for, else the clock's now.
    pub asof: String,
    /// The overrides, sorted by [`ScenarioOverride::id`].
    pub overrides: Vec<ScenarioOverride>,
    /// The solved cell and the value found for it, when the request had a solve.
    pub solved: Option<(Cell, Scalar)>,
    /// The cells of recorded functions to which the scenario gives a value and that have none recorded as of the asof, each
    /// once, in the order the overrides were given and the cells in each of them, a solve's `vary` last: they were counted
    /// in every list they belong to, so a mistyped key is seen here. Provisional.
    pub not_recorded: Vec<Cell>,
    /// What its evaluation found, so that its checks ([`Engine::checks`]) evaluate nothing twice.
    pub(crate) evaluated: Kept,
}

/// What an evaluation in a scope found, kept with its answer and no part of what the answer says.
#[derive(Clone, Default)]
pub(crate) struct Kept(pub(crate) Option<Arc<Evaluated>>);

impl PartialEq for Kept {
    fn eq(&self, _: &Kept) -> bool {
        true
    }
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("..")
    }
}

impl Kept {
    fn of(req: Req<'_>) -> Kept {
        Kept(req.into_evaluated().map(Arc::new))
    }
}

/// What a solve gives: the requested cell's value, the varied cell with the value found for it, and what the last evaluation
/// found.
type Solved = (Scalar, Option<(Cell, Scalar)>, Kept);

/// Two overrides of a scenario that cannot both hold ([`Engine::override_conflict`]); its text says so and names the cell.
/// Provisional.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct OverrideConflict {
    /// The cell.
    pub cell: Cell,
    /// The code the scenario is refused with ([`EngineError::Override`]): `E_CANON_ARG_DUPLICATE` for two value overrides, or two different values,
    /// `E_SLICE_MEMBER` for a value and none.
    pub code: &'static str,
    why: String,
}

impl fmt::Display for OverrideConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", canonical_call(&self.cell), self.why)
    }
}

/// An override of a scenario, as its answer lists it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ScenarioOverride {
    /// A cell with a value.
    Value {
        /// The cell.
        cell: Cell,
        /// Its value.
        value: Scalar,
    },
    /// A stored slice with members added and removed; both sorted by cell id.
    Slice {
        /// The slice (its open arguments are [`Arg::Slice`]).
        slice: Cell,
        /// The added members, with their values.
        add: Vec<(Cell, Scalar)>,
        /// The removed members.
        remove: Vec<Cell>,
    },
    /// A stored slice whose whole member set is replaced (since 0.6.0); the members sorted by
    /// cell id, present even when there are none.
    Members {
        /// The slice (its open arguments are [`Arg::Slice`]).
        slice: Cell,
        /// The members, with their values.
        members: Vec<(Cell, Scalar)>,
    },
}

impl ScenarioOverride {
    /// The id of the overridden cell, or of the slice.
    pub fn id(&self) -> String {
        match self {
            ScenarioOverride::Value { cell, .. } => cell.id(),
            ScenarioOverride::Slice { slice, .. } | ScenarioOverride::Members { slice, .. } => slice.id(),
        }
    }
}

/// What a scenario says of one cell: that it holds `value`, or none.
#[derive(Debug)]
pub(crate) struct Changed {
    id: String,
    pub(crate) cell: Cell,
    pub(crate) value: Option<Scalar>,
}

/// What the overrides of a scenario change, cell by cell, whichever override says it.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// By cell id.
    cells: HashMap<String, Arc<Changed>>,
    /// The names of the functions it changes a cell of.
    functions: HashSet<String>,
    /// The cells given a value, by their function (its name and its hash).
    given: HashMap<(String, String), Column>,
    /// The slices whose whole member set is given: a cell of one that is given no value holds none.
    whole: Vec<(Slice, SlicePattern)>,
}

/// The cells of one function that a scenario gives a value.
#[derive(Debug, Default)]
struct Column {
    all: Vec<Arc<Changed>>,
    /// The places in `all` of those with an argument's value: a list looks only among those with one of its bound values.
    by_arg: HashMap<String, HashMap<Scalar, Vec<usize>>>,
}

impl Column {
    /// Those whose arguments are `pattern`'s.
    fn of<'a>(&'a self, pattern: &'a SlicePattern) -> impl Iterator<Item = &'a Arc<Changed>> {
        let mut least: Option<&[usize]> = None;
        for (k, p) in pattern {
            let Pattern::Value(v) = p else { continue };
            let places = self.by_arg.get(k).and_then(|m| m.get(v)).map_or(&[][..], Vec::as_slice);
            if least.is_none_or(|l| places.len() < l.len()) {
                least = Some(places);
            }
        }
        let places = least.map_or_else(|| (0..self.all.len()).collect(), <[usize]>::to_vec);
        places.into_iter().map(move |i| &self.all[i]).filter(move |c| holds(pattern, &c.cell.args))
    }
}

impl Changes {
    fn put(&mut self, id: String, cell: Cell, value: Option<Scalar>) {
        self.functions.insert(cell.function_name());
        let given = value.is_some();
        let c = Arc::new(Changed { id: id.clone(), cell, value });
        if given {
            let column = self.given.entry((c.cell.function_name(), c.cell.fn_hash.clone())).or_default();
            let place = column.all.len();
            for (k, a) in &c.cell.args {
                if let Some(v) = a.scalar() {
                    column.by_arg.entry(k.clone()).or_default().entry(v.clone()).or_default().push(place);
                }
            }
            column.all.push(c.clone());
        }
        self.cells.insert(id, c);
    }
}

/// What one scenario changes, as the evaluation reads it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scope {
    changes: Arc<Changes>,
    /// The cell a solve varies, with the value tried: it stands before what `changes` says of the cell.
    varied: Option<Arc<Changed>>,
    /// No scenario, but every computed cell evaluated ([`Engine::recheck`]): nothing held answers for one.
    pub(crate) recalculated: bool,
    /// A scenario as of now, which has passed the store's barrier: the lists it reads may be kept in memory, as recorded.
    pub(crate) current: bool,
}

impl Scope {
    /// Every computed cell evaluated, with nothing changed.
    pub(crate) fn recalculated() -> Scope {
        Scope { recalculated: true, ..Scope::default() }
    }

    /// This scope with `cell` holding `value` as well (the solver's trial values).
    fn with_value(&self, cell: Cell, value: Scalar) -> Scope {
        Scope { varied: Some(Arc::new(Changed { id: cell.id(), cell, value: Some(value) })), ..self.clone() }
    }

    /// Whether it changes no cell.
    pub(crate) fn is_empty(&self) -> bool {
        self.varied.is_none() && self.changes.functions.is_empty()
    }

    /// Whether it changes a cell of one of the functions `names`.
    pub(crate) fn changes_one_of(&self, names: &HashSet<String>) -> bool {
        self.changes.functions.iter().any(|n| names.contains(n))
            || self.varied.as_ref().is_some_and(|c| names.contains(&c.cell.function_name()))
    }

    /// The change written for the cell `id` itself.
    fn written(&self, id: &str) -> Option<&Changed> {
        self.varied.as_ref().filter(|c| c.id == id).or_else(|| self.changes.cells.get(id)).map(|c| &**c)
    }

    /// The value it gives the cell `id`, if it gives one.
    pub(crate) fn value_of(&self, id: &str) -> Option<&Scalar> {
        self.written(id).and_then(|c| c.value.as_ref())
    }

    /// Whether the cell `cell`, its id `id`, holds no value in it.
    pub(crate) fn empties(&self, id: &str, cell: &Cell) -> bool {
        match self.written(id) {
            Some(c) => c.value.is_none(),
            None => self.changes.whole.iter().any(|(s, pattern)| {
                s.fn_hash() == cell.fn_hash && s.function_name() == cell.function_name() && holds(pattern, &cell.args)
            }),
        }
    }

    /// Whether a cell of the function of `slice`, by its id and arguments, holds what is recorded: it changes it in no way.
    pub(crate) fn leaves<'a>(&'a self, slice: &Slice) -> impl Fn(&str, &Args) -> bool + 'a {
        let (name, hash) = (slice.function_name(), slice.fn_hash());
        let of_it = |(s, _): &&(Slice, SlicePattern)| s.fn_hash() == hash && s.function_name() == name;
        let whole: Vec<&SlicePattern> = self.changes.whole.iter().filter(of_it).map(|(_, p)| p).collect();
        move |id: &str, args: &Args| self.written(id).is_none() && !whole.iter().any(|p| holds(p, args))
    }

    /// The cells it gives a value that belong to the slice of cells `slice`, whose pattern is `pattern`.
    pub(crate) fn given_to<'a>(
        &'a self,
        slice: &Slice,
        pattern: &'a SlicePattern,
    ) -> impl Iterator<Item = &'a Changed> {
        let name = slice.function_name();
        let varied = self.varied.as_ref().filter(|c| {
            c.cell.fn_hash == slice.fn_hash() && c.cell.function_name() == name && holds(pattern, &c.cell.args)
        });
        let column = self.changes.given.get(&(name, slice.fn_hash().to_string()));
        let tried = self.varied.as_ref().map(|c| c.id.as_str());
        let others = column.into_iter().flat_map(move |c| c.of(pattern)).filter(move |c| tried != Some(c.id.as_str()));
        others.chain(varied).map(|c| &**c)
    }
}

/// An override as it was given, its cells resolved.
#[allow(clippy::large_enum_variant)]
enum Read {
    Value {
        cell: Cell,
        value: Scalar,
        recorded: bool,
    },
    Slice {
        /// As the answer names it.
        named: Cell,
        slice: Slice,
        pattern: SlicePattern,
        members: Option<Vec<(Cell, Scalar)>>,
        add: Vec<(Cell, Scalar)>,
        remove: Vec<Cell>,
    },
}

/// The overrides of a scenario, checked.
struct Built {
    scope: Scope,
    /// As the answer lists them.
    list: Vec<ScenarioOverride>,
    /// See [`ScenarioAnswer::not_recorded`].
    not_recorded: Vec<Cell>,
}

fn refused(code: &str) -> EngineError {
    EngineError::Override(code.to_string())
}

/// The first two of the overrides that cannot both hold (SPEC 5.9): a cell of two value overrides, whatever their values, or
/// given two different values; then one given a value and removed, or left out of a `members` list it belongs to. `vary`, a solve's, counts as given a value, and it is the solve
/// that says which. What is recorded does not matter to it.
fn conflict(reads: &[Read], vary: Option<&Cell>) -> Option<OverrideConflict> {
    let mut alone = HashSet::new();
    for read in reads {
        let Read::Value { cell, .. } = read else { continue };
        if !alone.insert(cell.id()) {
            let why = "is given a value twice, by two value overrides".to_string();
            return Some(OverrideConflict { cell: cell.clone(), code: "E_CANON_ARG_DUPLICATE", why });
        }
    }
    let mut given: HashMap<String, (&Cell, Option<&Scalar>)> = HashMap::new();
    for (cell, value) in reads.iter().flat_map(Read::given) {
        if let Some((_, Some(other))) = given.insert(cell.id(), (cell, Some(value))) {
            if other != value {
                let why = format!("is given two different values, {} and {}", other.lexical(), value.lexical());
                return Some(OverrideConflict { cell: cell.clone(), code: "E_CANON_ARG_DUPLICATE", why });
            }
        }
    }
    if let Some(cell) = vary {
        given.entry(cell.id()).or_insert((cell, None));
    }
    let both = |cell: &Cell, why: &str| {
        Some(OverrideConflict {
            cell: cell.clone(),
            code: "E_SLICE_MEMBER",
            why: format!("is given a value and {why}"),
        })
    };
    for read in reads {
        let Read::Slice { slice, pattern, members, remove, .. } = read else { continue };
        if let Some(cell) = remove.iter().find(|c| given.contains_key(&c.id())) {
            return both(cell, "is removed as well");
        }
        if let Some(members) = members {
            let ids: HashSet<String> = members.iter().map(|(c, _)| c.id()).collect();
            let name = slice.function_name();
            let mut left: Vec<(&String, &Cell)> = given
                .iter()
                .filter(|(id, (c, _))| {
                    c.fn_hash == slice.fn_hash()
                        && c.function_name() == name
                        && holds(pattern, &c.args)
                        && !ids.contains(*id)
                })
                .map(|(id, (c, _))| (id, *c))
                .collect();
            left.sort_by_key(|(id, _)| *id);
            if let Some((_, cell)) = left.first() {
                return both(cell, "is not among the members given for a list it belongs to");
            }
        }
    }
    None
}

impl Read {
    /// The cells it gives a value, as they were written.
    fn given(&self) -> impl Iterator<Item = (&Cell, &Scalar)> {
        let (one, many) = match self {
            Read::Value { cell, value, .. } => (Some((cell, value)), None),
            Read::Slice { members, add, .. } => (None, Some(members.iter().flatten().chain(add).map(|(c, v)| (c, v)))),
        };
        one.into_iter().chain(many.into_iter().flatten())
    }
}

impl Engine {
    /// The value of `cell` as of `asof` (else `cell.asof`, else now) with `overrides` in place.
    /// With `solve`, `vary` is first set to the value that makes its `target` equal its `equals`
    /// (bisection within its interval; see [`Solve`]), and `cell`'s value is then that under the
    /// solved `vary`; the answer's `solved` says what was found.
    ///
    /// The answer is the one the cell would have if the change were recorded: a cell given a value answers it and is in every
    /// list it belongs to, one removed holds none and is in no list, whichever list the change was written under.
    /// [`not_recorded`](ScenarioAnswer::not_recorded) names those given a value that are not recorded. Past versions
    /// (`versions(c, ..)`) stay as recorded, but for the value of an overridden cell. A cell that does not depend on the
    /// overrides answers from the memo and the store as [`get`](Engine::get) would; a dependent cell is evaluated in the
    /// request's scope.
    /// Nothing is written: no receipt, computed version, memo entry or signature. The answer
    /// is labelled a scenario, not a fact.
    ///
    /// With no asof named it is as of now, and like a question as of now it waits for a writer in flight. The lists of
    /// recorded functions it reads are then kept in memory as recorded, without its changes, for the next question or scenario
    /// ([`EngineBuilder::kept_lists`](crate::EngineBuilder::kept_lists)). With a named asof, whatever it is, nothing is kept. For a
    /// request whose now was fixed before, see [`whatif_current`](Engine::whatif_current).
    ///
    /// Errors: [`EngineError::Override`] for overrides that are not valid (or more than 64) or contradict each other
    /// ([`Engine::override_conflict`] says which cell),
    /// [`EngineError::NotCovered`] when the cell has no value (a fault in scope included),
    /// [`EngineError::Stopped`] when it stopped, and
    /// [`EngineError::WhatifNoSolution`] for a solve without a solution (its `target` stopped under a value tried
    /// included) or out of fuel. The
    /// usual request errors (asof, arguments, unlicensed, budget) are those of `get`.
    pub fn whatif(
        &self,
        cell: &CellRef,
        asof: Option<&str>,
        overrides: &Overrides,
        solve: Option<&Solve>,
    ) -> Result<ScenarioAnswer, EngineError> {
        let now = self.clock.now();
        let named = asof.or(cell.asof.as_deref());
        let a = named.unwrap_or(&now).to_string();
        lexical::check_instant(&a, "$.asof").map_err(EngineError::Invalid)?;
        self.whatif_at(cell, a, &now, named.is_none(), overrides, solve)
    }

    /// [`whatif`](Engine::whatif) as of `arrival`, as of now whatever the clock reads when it is evaluated, as
    /// [`get_cell_current`](Engine::get_cell_current): the caller pinned its now, and no asof was named. A `cell` with an asof of its
    /// own is refused ([`EngineError::Invalid`]). Provisional.
    pub fn whatif_current(
        &self,
        cell: &CellRef,
        arrival: &str,
        overrides: &Overrides,
        solve: Option<&Solve>,
    ) -> Result<ScenarioAnswer, EngineError> {
        let now = self.clock.now();
        lexical::check_instant(arrival, "$.arrival").map_err(EngineError::Invalid)?;
        if cell.asof.is_some() {
            let e = CoreError::new(ErrorCode::Schema, "$.asof", "a scenario as of its arrival: the cell has no asof");
            return Err(EngineError::Invalid(e));
        }
        self.whatif_at(cell, arrival.to_string(), &now, true, overrides, solve)
    }

    /// The scenario of `cell` as of `a`; `now` is the request's clock reading, `current` whether no asof was named.
    fn whatif_at(
        &self,
        cell: &CellRef,
        a: String,
        now: &str,
        current: bool,
        overrides: &Overrides,
        solve: Option<&Solve>,
    ) -> Result<ScenarioAnswer, EngineError> {
        check_no_slice(&cell.args)?;
        if overrides.len() > MAX_OVERRIDES {
            return Err(EngineError::Override("E_CANON_LIMIT".into()));
        }
        // Before its first read, as a question does: what it reads may be kept.
        if current {
            self.barrier()?;
        }
        let Some((fn_hash, desc)) = self.function_as_of(&cell.ns, &cell.fn_name, &a)? else {
            return Err(EngineError::NotCovered { fault: None });
        };
        let target = cell.resolve(&fn_hash).map_err(EngineError::Invalid)?;
        check_args(&target, &desc).map_err(EngineError::Invalid)?;
        let Built { scope, list, not_recorded } = self.build_scope(overrides, solve.map(|s| &s.vary), &a)?;
        let scope = Arc::new(Scope { current, ..scope });
        // One budget for the whole request: a solve's iterations share its fuel.
        let budget = Budget::with_work(self.fuel, self.work_limit);
        let ty = desc.signature.returns.ty;
        let (value, solved, evaluated) = match solve {
            None => {
                let (value, evaluated) = self.scope_value(&target, &desc, &a, now, &scope, &budget)?;
                (value, None, evaluated)
            }
            Some(s) => self.solve(s, &target, &desc, &a, now, &scope, &budget)?,
        };
        Ok(ScenarioAnswer { cell: target, ty, value, asof: a, overrides: list, solved, not_recorded, evaluated })
    }

    /// The values of several `cells` as of one `asof` (else now), under one set of `overrides`: the scenario of each, as
    /// [`whatif`](Engine::whatif) gives it, in the order asked. One cell's error is its own; the outer error is of the
    /// asof or of the overrides.
    ///
    /// What one of them evaluates, the others read: a cell is evaluated once. Each has the request's fuel and work for
    /// itself, and a shared cell is charged to the first that needs it. So that a cell's place in the list does not
    /// decide whether it is answered, one that ran out is asked once more after the others, when what they and it have
    /// finished is held. The caller bounds how many there are.
    ///
    /// `asof` is one for all: a cell reference with an asof of its own is refused ([`EngineError::Invalid`]). There is no
    /// solve. Nothing is written, as by `whatif`, and lists are kept in memory as by it. Provisional.
    pub fn whatif_many(
        &self,
        cells: &[CellRef],
        asof: Option<&str>,
        overrides: &Overrides,
    ) -> Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError> {
        let now = self.clock.now();
        let a = asof.unwrap_or(&now).to_string();
        lexical::check_instant(&a, "$.asof").map_err(EngineError::Invalid)?;
        self.whatif_many_at(cells, a, &now, asof.is_none(), overrides)
    }

    /// [`whatif_many`](Engine::whatif_many) as of `arrival`, as of now whatever the clock reads when it is evaluated, as
    /// [`whatif_current`](Engine::whatif_current). Provisional.
    pub fn whatif_many_current(
        &self,
        cells: &[CellRef],
        arrival: &str,
        overrides: &Overrides,
    ) -> Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError> {
        let now = self.clock.now();
        lexical::check_instant(arrival, "$.arrival").map_err(EngineError::Invalid)?;
        self.whatif_many_at(cells, arrival.to_string(), &now, true, overrides)
    }

    /// The scenarios of `cells` as of `a`; `now` and `current` as in [`whatif_at`](Engine::whatif_at).
    fn whatif_many_at(
        &self,
        cells: &[CellRef],
        a: String,
        now: &str,
        current: bool,
        overrides: &Overrides,
    ) -> Result<Vec<Result<ScenarioAnswer, EngineError>>, EngineError> {
        if overrides.len() > MAX_OVERRIDES {
            return Err(EngineError::Override("E_CANON_LIMIT".into()));
        }
        if current {
            self.barrier()?;
        }
        let Built { scope, list, not_recorded } = self.build_scope(overrides, None, &a)?;
        let scope = Arc::new(Scope { current, ..scope });
        let mut req = Req::scoped(self, &a, now, scope, &Budget::with_work(self.fuel, self.work_limit));
        let mut ask = |cell: &CellRef| -> Result<ScenarioAnswer, EngineError> {
            if cell.asof.is_some() {
                let e = CoreError::new(ErrorCode::Schema, "$.asof", "one asof for all the cells of a scenario");
                return Err(EngineError::Invalid(e));
            }
            check_no_slice(&cell.args)?;
            let Some((fn_hash, desc)) = self.function_as_of(&cell.ns, &cell.fn_name, &a)? else {
                return Err(EngineError::NotCovered { fault: None });
            };
            let target = cell.resolve(&fn_hash).map_err(EngineError::Invalid)?;
            check_args(&target, &desc).map_err(EngineError::Invalid)?;
            req.renew_budget();
            let value = scoped_value(&mut req, &target, &desc)?;
            let ty = desc.signature.returns.ty;
            let (asof, overrides, not_recorded) = (a.clone(), list.clone(), not_recorded.clone());
            let evaluated = Kept::default();
            Ok(ScenarioAnswer { cell: target, ty, value, asof, overrides, solved: None, not_recorded, evaluated })
        };
        let mut answers: Vec<_> = cells.iter().map(&mut ask).collect();
        for (cell, answer) in cells.iter().zip(&mut answers) {
            if matches!(answer, Err(EngineError::BudgetExceeded { .. } | EngineError::WorkExceeded { .. })) {
                *answer = ask(cell);
            }
        }
        let evaluated = Kept::of(req);
        for answer in answers.iter_mut().flatten() {
            answer.evaluated = evaluated.clone();
        }
        Ok(answers)
    }

    /// The two of `overrides` that cannot both hold, if any (SPEC 5.9): a cell of two value overrides, one given two different values, or one given a value
    /// and removed or left out of a `members` list it belongs to; the cell a `solve` varies counts as given a value. A
    /// scenario with such overrides is refused with its code. Nothing recorded is read but what the names mean as of `asof`
    /// (else now). An error is of an override that cannot be read. Provisional.
    pub fn override_conflict(
        &self,
        overrides: &Overrides,
        solve: Option<&Solve>,
        asof: Option<&str>,
    ) -> Result<Option<OverrideConflict>, EngineError> {
        let asof = asof.map_or_else(|| self.clock.now(), str::to_string);
        let reads = self.read_overrides(overrides, &asof)?;
        let vary = solve.map(|s| self.resolve_cell(&s.vary, &asof)).transpose()?;
        Ok(conflict(&reads, vary.as_ref().map(|(c, _)| c)))
    }

    /// The cells of the slice of cells `slice` of a stored function as a scenario leaves it as of `asof` (else now), of its
    /// `recorded` ones: those without the ones `overrides` change, and the ones given a value that belong to it. For a caller
    /// that lists cells itself. The errors are those of the overrides, as [`whatif`](Engine::whatif)'s. Provisional.
    pub fn whatif_list(
        &self,
        slice: &Slice,
        recorded: Vec<Cell>,
        asof: Option<&str>,
        overrides: &Overrides,
    ) -> Result<Vec<Cell>, EngineError> {
        let asof = asof.map_or_else(|| self.clock.now(), str::to_string);
        let Some(Spec::Cells { pattern }) = spec_of(slice) else {
            return Err(EngineError::Invalid(CoreError::new(ErrorCode::Slice, "$", "not a slice of cells")));
        };
        let scope = self.build_scope(overrides, None, &asof)?.scope;
        let leaves = scope.leaves(slice);
        let mut cells = recorded;
        cells.retain(|c| leaves(&c.id(), &c.args));
        cells.extend(scope.given_to(slice, &pattern).map(|c| c.cell.clone()));
        Ok(cells)
    }

    /// The function `<ns>/<fn_name>` means as of `asof`: its hash and descriptor, or none when
    /// the name is unbound or has no descriptor.
    fn function_as_of(
        &self,
        ns: &str,
        fn_name: &str,
        asof: &str,
    ) -> Result<Option<(String, Arc<FunctionDescriptor>)>, EngineError> {
        let name = format!("{ns}/{fn_name}");
        let Some(hash) = self.store.resolve_name(&name, asof).map_err(|e| StoreError::new("resolve_name", e))? else {
            return Ok(None);
        };
        Ok(self.descriptor_of(&hash)?.map(|d| (hash, d)))
    }

    /// A cell reference resolved as of `asof`, with its arguments checked against the signature.
    fn resolve_cell(&self, c: &CellRef, asof: &str) -> Result<(Cell, Arc<FunctionDescriptor>), EngineError> {
        check_no_slice(&c.args)?;
        let Some((hash, desc)) = self.function_as_of(&c.ns, &c.fn_name, asof)? else {
            return Err(EngineError::NameUnresolved { fn_name: format!("{}/{}", c.ns, c.fn_name), asof: asof.into() });
        };
        let cell = c.resolve(&hash).map_err(EngineError::Invalid)?;
        check_args(&cell, &desc).map_err(EngineError::Invalid)?;
        Ok((cell, desc))
    }

    /// The overrides resolved as of `asof`, each checked by itself (SPEC 5.9); what is recorded is not read.
    fn read_overrides(&self, overrides: &Overrides, asof: &str) -> Result<Vec<Read>, EngineError> {
        let mut reads = Vec::with_capacity(overrides.items.len());
        let mut slices = HashSet::new();
        for o in &overrides.items {
            let (slice, members, add, remove) = match o {
                Override::Value { cell, value } => {
                    let (cell, desc) = self.resolve_cell(cell, asof)?;
                    if value.ty() != desc.signature.returns.ty {
                        return Err(refused("E_CANON_TYPE"));
                    }
                    reads.push(Read::Value { cell, value: value.clone(), recorded: desc.lang == STORED });
                    continue;
                }
                Override::Slice { slice, members, add, remove } => (slice, members, add, remove),
            };
            if members.is_some() && (!add.is_empty() || !remove.is_empty()) {
                return Err(refused("E_SLICE_MEMBER"));
            }
            let fn_name = format!("{}/{}", slice.ns, slice.fn_name);
            let Some((hash, desc)) = self.function_as_of(&slice.ns, &slice.fn_name, asof)? else {
                return Err(EngineError::NameUnresolved { fn_name, asof: asof.into() });
            };
            // Only stored slices change by membership.
            if desc.lang != STORED {
                return Err(refused("E_SLICE_MEMBER"));
            }
            let pattern: SlicePattern = slice
                .args
                .iter()
                .map(|(k, a)| {
                    let p = match a {
                        Arg::Value(v) => Pattern::Value(v.clone()),
                        Arg::Slice => Pattern::Open,
                    };
                    (k.clone(), p)
                })
                .collect();
            let named = slice.resolve(&hash).map_err(EngineError::Invalid)?;
            let slice = cells_slice(&fn_name, &hash, &desc, &pattern).map_err(EngineError::Invalid)?;
            if !slices.insert(slice.id().to_string()) {
                return Err(refused("E_CANON_ARG_DUPLICATE"));
            }
            // Each a cell of the slice (its function and arguments), once (else `twice`).
            let member = |ids: &mut HashSet<String>, c: &CellRef, twice: &str| -> Result<Cell, EngineError> {
                let cell = c.resolve(&hash).map_err(EngineError::Invalid)?;
                if cell.function_name() != fn_name {
                    return Err(refused("E_SLICE_MEMBER"));
                }
                if !holds(&pattern, &cell.args) {
                    return Err(refused("E_SLICE_MEMBER"));
                }
                check_args(&cell, &desc).map_err(EngineError::Invalid)?;
                if !ids.insert(cell.id()) {
                    return Err(refused(twice));
                }
                Ok(cell)
            };
            let given = |list: &[(CellRef, Scalar)], twice: &str| -> Result<Vec<(Cell, Scalar)>, EngineError> {
                let mut ids = HashSet::new();
                let mut out = Vec::with_capacity(list.len());
                for (c, v) in list {
                    let cell = member(&mut ids, c, twice)?;
                    if v.ty() != desc.signature.returns.ty {
                        return Err(refused("E_CANON_TYPE"));
                    }
                    out.push((cell, v.clone()));
                }
                Ok(out)
            };
            let members = members.as_deref().map(|ms| given(ms, "E_SLICE_MEMBER")).transpose()?;
            let add = given(add, "E_CANON_ARG_DUPLICATE")?;
            let mut ids = HashSet::new();
            let remove: Vec<Cell> =
                remove.iter().map(|c| member(&mut ids, c, "E_CANON_ARG_DUPLICATE")).collect::<Result<_, _>>()?;
            reads.push(Read::Slice { named, slice, pattern, members, add, remove });
        }
        Ok(reads)
    }

    /// Validates the overrides as of `asof` (SPEC 5.9), and reduces them to one table of the cells they change. `vary` is a
    /// solve's.
    fn build_scope(&self, overrides: &Overrides, vary: Option<&CellRef>, asof: &str) -> Result<Built, EngineError> {
        let reads = self.read_overrides(overrides, asof)?;
        let vary = vary.map(|c| self.resolve_cell(c, asof)).transpose()?;
        if let Some(c) = conflict(&reads, vary.as_ref().map(|(c, _)| c)) {
            return Err(refused(c.code));
        }
        let (mut changes, mut list, mut not_recorded) = (Changes::default(), Vec::new(), Vec::new());
        // Whether a cell of a recorded function has a value as of the asof.
        let has_value = |id: &str| -> Result<bool, EngineError> {
            let v = self.store.stored_asof(id, asof).map_err(|e| StoreError::new("stored_asof", e))?;
            Ok(v.is_some_and(|v| !v.withdrawn))
        };
        for read in reads {
            match read {
                Read::Value { cell, value, recorded } => {
                    let id = cell.id();
                    let held = changes.cells.contains_key(&id);
                    if recorded && !held && !has_value(&id)? {
                        not_recorded.push(cell.clone());
                    }
                    if !held {
                        changes.put(id, cell.clone(), Some(value.clone()));
                    }
                    list.push(ScenarioOverride::Value { cell, value });
                }
                Read::Slice { named, slice, pattern, members, mut add, mut remove } => {
                    let values =
                        self.store.slice_values(&slice, asof).map_err(|e| StoreError::new("slice_values", e))?;
                    let stored: HashSet<String> = values.into_iter().map(|v| v.version.cell_id).collect();
                    // An added cell is not in the slice yet, a removed one is.
                    if add.iter().any(|(c, _)| stored.contains(&c.id()))
                        || remove.iter().any(|c| !stored.contains(&c.id()))
                    {
                        return Err(refused("E_SLICE_MEMBER"));
                    }
                    for (cell, value) in members.iter().flatten().chain(&add) {
                        let id = cell.id();
                        if !changes.cells.contains_key(&id) {
                            if !stored.contains(&id) {
                                not_recorded.push(cell.clone());
                            }
                            changes.put(id, cell.clone(), Some(value.clone()));
                        }
                    }
                    for cell in &remove {
                        changes.put(cell.id(), cell.clone(), None);
                    }
                    if members.is_some() {
                        changes.functions.insert(slice.function_name());
                        changes.whole.push((slice, pattern));
                    }
                    add.sort_by_cached_key(|(c, _)| c.id());
                    remove.sort_by_cached_key(Cell::id);
                    list.push(match members {
                        Some(mut members) => {
                            members.sort_by_cached_key(|(c, _)| c.id());
                            ScenarioOverride::Members { slice: named, members }
                        }
                        None => ScenarioOverride::Slice { slice: named, add, remove },
                    });
                }
            }
        }
        if let Some((cell, desc)) = vary {
            let id = cell.id();
            if desc.lang == STORED && !changes.cells.contains_key(&id) && !has_value(&id)? {
                not_recorded.push(cell);
            }
        }
        list.sort_by_cached_key(ScenarioOverride::id);
        let scope = Scope { changes: Arc::new(changes), ..Scope::default() };
        Ok(Built { scope, list, not_recorded })
    }

    /// The value of `target` in `scope` as of `asof`: the override's value when it is
    /// overridden, else what the scenario evaluation gives; with what it found.
    fn scope_value(
        &self,
        target: &Cell,
        desc: &Arc<FunctionDescriptor>,
        asof: &str,
        now: &str,
        scope: &Arc<Scope>,
        budget: &Budget,
    ) -> Result<(Scalar, Kept), EngineError> {
        let mut req = Req::scoped(self, asof, now, scope.clone(), budget);
        let value = scoped_value(&mut req, target, desc)?;
        Ok((value, Kept::of(req)))
    }

    /// The solve of [`Engine::whatif`] (E2): bisection of `target - equals` over `vary`. Out of
    /// fuel, or no sign change, is `WhatifNoSolution`.
    #[allow(clippy::too_many_arguments)]
    fn solve(
        &self,
        s: &Solve,
        target: &Cell,
        desc: &Arc<FunctionDescriptor>,
        asof: &str,
        now: &str,
        scope: &Arc<Scope>,
        budget: &Budget,
    ) -> Result<Solved, EngineError> {
        // The bisection is on the solve's `target`; the answer is the requested cell's value.
        let (vary, vary_desc) = self.resolve_cell(&s.vary, asof)?;
        let (solve_target, solve_desc) = self.resolve_cell(&s.target, asof)?;
        let number = Type::Number;
        if vary_desc.signature.returns.ty != number
            || solve_desc.signature.returns.ty != number
            || [&s.equals, &s.lo, &s.hi].iter().any(|x| x.ty() != number)
        {
            return Err(EngineError::Override("E_CANON_TYPE".into()));
        }
        let result = (|| {
            let num = |x: &Scalar| -> f64 { x.lexical().parse().unwrap_or(f64::NAN) };
            let (eq, lo, hi) = (num(&s.equals), num(&s.lo), num(&s.hi));
            if lo > hi {
                return Err(EngineError::WhatifNoSolution);
            }
            // The scope with `vary` at `x`, rounded as the answer will carry it.
            let trial = |x: f64| -> Result<(Scalar, Arc<Scope>), EngineError> {
                let text = decimal15(x).ok_or(EngineError::WhatifNoSolution)?;
                let value = Scalar::from_lexical(number, &text).map_err(|_| EngineError::WhatifNoSolution)?;
                Ok((value.clone(), Arc::new(scope.with_value(vary.clone(), value))))
            };
            let f = |x: f64| -> Result<f64, EngineError> {
                let (_, sc) = trial(x)?;
                let found = self.scope_value(&solve_target, &solve_desc, asof, now, &sc, budget);
                // A value under which the target stops is no solution (5.9).
                let (v, _) = found.map_err(|e| match e {
                    EngineError::Stopped(_) => EngineError::WhatifNoSolution,
                    e => e,
                })?;
                Ok(num(&v) - eq)
            };
            let flo = f(lo)?;
            let x = if flo == 0.0 {
                lo
            } else {
                let fhi = f(hi)?;
                if fhi == 0.0 {
                    hi
                } else {
                    if (flo < 0.0) == (fhi < 0.0) {
                        return Err(EngineError::WhatifNoSolution);
                    }
                    let (mut a, mut fa, mut b, mut fb) = (lo, flo, hi, fhi);
                    loop {
                        let mid = a + (b - a) / 2.0;
                        if mid <= a || mid >= b {
                            // The interval holds no double between its ends: the nearer one.
                            break if fa.abs() <= fb.abs() { a } else { b };
                        }
                        let fm = f(mid)?;
                        if fm.abs() <= 1e-12 * eq.abs().max(1.0)
                            || (b - a).abs() <= 1e-12 * a.abs().max(b.abs()).max(1.0)
                        {
                            break mid;
                        }
                        if (fm < 0.0) == (fa < 0.0) {
                            a = mid;
                            fa = fm;
                        } else {
                            b = mid;
                            fb = fm;
                        }
                    }
                }
            };
            let (value, sc) = trial(x)?;
            let (v, evaluated) = self.scope_value(target, desc, asof, now, &sc, budget)?;
            Ok((v, Some((vary.clone(), value)), evaluated))
        })();
        match result {
            Err(EngineError::BudgetExceeded { .. } | EngineError::WorkExceeded { .. }) => {
                Err(EngineError::WhatifNoSolution)
            }
            other => other,
        }
    }
}

/// The hash standing for an unsigned scenario answer (an overridden value, or a member a
/// scenario changed): not a receipt's, but distinct for each cell and value.
pub(crate) fn scoped_hash(id: &str, value: &Scalar) -> String {
    datumesh_core::sha256_hex(format!("scenario {id} {} {}", value.ty().as_str(), value.lexical()).as_bytes())
}

/// A finite number rounded to 15 significant digits, half-even (the rounding of the Rust float
/// formatter on the exact binary value), as a canonical decimal (SPEC 3.1: no exponent, no
/// trailing zeros). Solve values carry these digits: the bisection runs on binary doubles, and
/// 15 digits are what a double holds deterministically. `None` for a non-finite value or one
/// whose text is too long.
fn decimal15(x: f64) -> Option<String> {
    if !x.is_finite() {
        return None;
    }
    if x == 0.0 {
        return Some("0".into());
    }
    let text = format!("{:.14e}", x.abs());
    let (mantissa, exp) = text.split_once('e')?;
    let exp: i64 = exp.parse().ok()?;
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let mut out = String::new();
    if x < 0.0 {
        out.push('-');
    }
    if exp >= 0 {
        let int_len = usize::try_from(exp).ok()? + 1;
        if digits.len() <= int_len {
            out.push_str(digits);
            out.extend(std::iter::repeat_n('0', int_len - digits.len()));
        } else {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        }
    } else {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', usize::try_from(-exp - 1).ok()?));
        out.push_str(digits);
    }
    (out.len() <= 128).then_some(out)
}

/// The value of `target` in the scope and as of the asof of `req`: what the scenario says it holds when it changes the
/// cell, else what the scenario evaluation gives.
fn scoped_value(req: &mut Req<'_>, target: &Cell, desc: &Arc<FunctionDescriptor>) -> Result<Scalar, EngineError> {
    let id = target.id();
    if let Some(scope) = req.scenario() {
        if let Some(value) = scope.value_of(&id) {
            return Ok(value.clone());
        }
        if scope.empties(&id, target) {
            return Err(EngineError::NotCovered { fault: None });
        }
    }
    match req.scope_run(target.clone(), desc.clone())? {
        Done::Value(a) => Ok(a.value.clone()),
        Done::Fault(f) => Err(match &f.stop {
            Some(s) => EngineError::Stopped(Box::new(Stopped::clone(s))),
            None => EngineError::NotCovered { fault: Some(f.fault) },
        }),
        Done::NotCovered | Done::Unsigned(..) | Done::Withdrawn(_) => Err(EngineError::NotCovered { fault: None }),
    }
}

#[cfg(test)]
mod tests {
    use super::decimal15;

    #[test]
    fn decimals_are_canonical() {
        assert_eq!(decimal15(3.0).as_deref(), Some("3"));
        assert_eq!(decimal15(-0.5).as_deref(), Some("-0.5"));
        assert_eq!(decimal15(0.0).as_deref(), Some("0"));
        assert_eq!(decimal15(1e-5).as_deref(), Some("0.00001"));
        assert_eq!(decimal15(120.0).as_deref(), Some("120"));
        assert_eq!(decimal15(2f64.sqrt()).as_deref(), Some("1.4142135623731"));
    }
}
