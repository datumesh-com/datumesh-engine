//! Whether held figures are right: [`Engine::check_figures`]. Provisional.
//!
//! Every other way to an answer trusts something this engine wrote: an answer in memory, a held computed version, its
//! lineage check. A fault in one of them is not seen by the others. Here a figure is worked out from the recorded cells and
//! the definitions alone, and compared with what a question would answer.

use std::collections::HashSet;
use std::sync::Arc;

use datumesh_core::{lexical, Cell, Fault, FunctionDescriptor, Scalar};

use crate::check::{check_args, check_no_slice};
use crate::engine::Engine;
use crate::error::EngineError;
use crate::eval::{Ans, Done, Req, Use};
use crate::runtime::Budget;
use crate::whatif::Scope;

/// What one of the two ways gives for a figure ([`CheckedFigure`]). Provisional.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Its value.
    Value(Scalar),
    /// It has no value: a fault of its evaluation, or none (an input without a value).
    None(Option<Fault>),
    /// It could not be worked out: no licence for it now, over the limit, an input that cannot be had.
    Refused(EngineError),
}

impl Outcome {
    fn same(&self, other: &Outcome) -> bool {
        match (self, other) {
            (Outcome::Value(a), Outcome::Value(b)) => a == b,
            (Outcome::None(a), Outcome::None(b)) => a == b,
            _ => false,
        }
    }
}

/// A figure answered twice as of one instant ([`Engine::check_figures`]). Provisional.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct CheckedFigure {
    /// The figure.
    pub cell: Cell,
    /// What a new process would answer: held versions and their checks are used, and nothing is written.
    pub today: Outcome,
    /// What the recorded cells and the definitions give, with nothing held read at any depth.
    pub anew: Outcome,
    /// When the two differ: the lowest figure below it for which they differ and none below which differs, which is
    /// where the fault is. `None` when that is the figure itself.
    pub lowest: Option<Box<CheckedFigure>>,
    /// Whether its function reads the as-of itself: the held version is of its own as-of, and no other answer rests on it.
    pub own_asof: bool,
}

impl CheckedFigure {
    /// Whether the two answers differ. A refusal on either side is not a difference: nothing was compared.
    pub fn differs(&self) -> bool {
        self.comparable() && !self.today.same(&self.anew)
    }

    /// Whether both ways gave an answer.
    pub fn comparable(&self) -> bool {
        !matches!(self.today, Outcome::Refused(_)) && !matches!(self.anew, Outcome::Refused(_))
    }
}

/// How often a figure that ran out of its fuel is asked again while each time more below it is finished.
const TRIES: usize = 10;
/// The cells answered in the two ways at which what they hold is dropped: a check of a large home holds no more than this.
const HELD: usize = 100_000;

/// Checks held figures one after the other as of one instant ([`Engine::figure_checker`]). Provisional.
///
/// Each of the two ways keeps what it has answered for the next figures, so a chain is worked out once, whatever the order
/// its links are asked in.
pub struct FigureChecker<'e> {
    eng: &'e Engine,
    asof: String,
    today: Req<'e>,
    anew: Req<'e>,
}

impl Engine {
    /// Answers each of `cells` (a computed cell, its function pinned by its hash) twice as of `asof` (else now): as a new
    /// process would answer it today, and worked out anew. In the order given; each has its own fuel and work, and what one
    /// has worked out the next ones read, in each way for itself. Worked out anew, a figure that runs out goes on while it gets
    /// further, up to ten times its fuel. Nothing is written, and nothing in
    /// memory is read or changed.
    ///
    /// **Anew trusts nothing this engine wrote.** Every computed cell, at any depth, is evaluated; no answer in memory, no
    /// computed version, no lineage check and no member-set row is read. What is read: the recorded versions (each receipt
    /// parsed and hashed again; the members of a list from the store's columns), the bindings, the descriptors and the key
    /// documents. A scenario without an override is not this: its cells depend on no override and answer from what is held.
    ///
    /// The outer error is of the asof or of the store. Provisional.
    pub fn check_figures(&self, cells: &[Cell], asof: Option<&str>) -> Result<Vec<CheckedFigure>, EngineError> {
        let mut checker = self.figure_checker(asof)?;
        cells.iter().map(|c| checker.check(c)).collect()
    }

    /// The check of [`check_figures`](Engine::check_figures), one figure at a time, as of `asof` (else now). Provisional.
    pub fn figure_checker(&self, asof: Option<&str>) -> Result<FigureChecker<'_>, EngineError> {
        let now = self.clock.now();
        let a = asof.unwrap_or(&now).to_string();
        lexical::check_instant(&a, "$.asof").map_err(EngineError::Invalid)?;
        self.barrier()?;
        let scope = Arc::new(Scope { anew: true, ..Scope::default() });
        let budget = Budget::with_work(self.fuel, self.work_limit);
        Ok(FigureChecker {
            eng: self,
            today: Req::new(self, &a, &now).with_current(asof.is_none()).apart(),
            anew: Req::scoped(self, &a, &now, scope, &budget).apart(),
            asof: a,
        })
    }

    /// The second way of [`check_figures`](Engine::check_figures) alone, so that a test can count what it reads.
    #[cfg(feature = "native-test")]
    pub fn check_figures_anew_only(&self, cell: &Cell, asof: &str) -> Result<Outcome, EngineError> {
        let scope = Arc::new(Scope { anew: true, ..Scope::default() });
        let budget = Budget::with_work(self.fuel, self.work_limit);
        let Some(desc) = self.descriptor_of(&cell.fn_hash)? else { return Ok(Outcome::None(None)) };
        outcome(&mut Req::scoped(self, asof, asof, scope, &budget).apart(), cell, &desc)
    }
}

impl FigureChecker<'_> {
    /// `cell` answered twice (see [`Engine::check_figures`]). The error is of the store.
    pub fn check(&mut self, cell: &Cell) -> Result<CheckedFigure, EngineError> {
        let alike = |both: Outcome| CheckedFigure {
            cell: cell.clone(),
            today: both.clone(),
            anew: both,
            lowest: None,
            own_asof: false,
        };
        let Some(desc) = self.eng.descriptor_of(&cell.fn_hash)? else { return Ok(alike(Outcome::None(None))) };
        let valid = check_no_slice(&cell.args).and_then(|()| check_args(cell, &desc).map_err(EngineError::Invalid));
        if let Err(e) = valid {
            return Ok(alike(Outcome::Refused(e)));
        }
        if self.today.answered() + self.anew.answered() > HELD {
            self.today.forget_answers();
            self.anew.forget_answers();
        }
        let mut c = self.both(cell, &desc)?;
        if c.differs() {
            c.lowest = self.lowest(cell)?.map(Box::new);
        }
        Ok(c)
    }

    fn both(&mut self, cell: &Cell, desc: &Arc<FunctionDescriptor>) -> Result<CheckedFigure, EngineError> {
        let today = outcome(&mut self.today, cell, desc)?;
        let mut before = self.anew.answered();
        // Worked out in one go it may need more than one question may take, though it was made in several: asked again it
        // goes on from what it finished, as those did.
        let mut anew = outcome(&mut self.anew, cell, desc)?;
        for _ in 1..TRIES {
            let over =
                matches!(anew, Outcome::Refused(EngineError::BudgetExceeded { .. } | EngineError::WorkExceeded { .. }));
            let finished = self.anew.answered();
            if !over || finished == before {
                break;
            }
            before = finished;
            anew = outcome(&mut self.anew, cell, desc)?;
        }
        let own_asof = self.eng.asof_dependent(&cell.fn_hash, desc);
        Ok(CheckedFigure { cell: cell.clone(), today, anew, lowest: None, own_asof })
    }

    /// Below `cell`, which differs: from what it read when it was worked out anew, down through one input that differs
    /// each time, to one below which none does. `None` when none of its own inputs differs.
    fn lowest(&mut self, cell: &Cell) -> Result<Option<CheckedFigure>, EngineError> {
        let mut found: Option<CheckedFigure> = None;
        let mut seen: HashSet<String> = HashSet::from([cell.id()]);
        let mut at = cell.id();
        loop {
            let mut next = None;
            for input in self.computed_below(&at) {
                if !seen.insert(input.id()) {
                    continue;
                }
                let Some(desc) = self.eng.descriptor_of(&input.fn_hash)? else { continue };
                let c = self.both(&input, &desc)?;
                if c.differs() {
                    next = Some(c);
                    break;
                }
            }
            let Some(c) = next else { return Ok(found) };
            at = c.cell.id();
            found = Some(c);
        }
    }

    /// The computed cells that the cell `id` read as of the asof when it was worked out anew, those that faulted included.
    fn computed_below(&self, id: &str) -> Vec<Cell> {
        let of = |a: &Arc<Ans>| a.cell.clone();
        let mut out = Vec::new();
        let (inputs, faulted) = match self.anew.done_at(&self.asof, id) {
            Some(Done::Value(a)) => (&a.inputs, a.caught.as_slice()),
            Some(Done::Fault(f)) => (&f.inputs, f.faulted.as_slice()),
            _ => return out,
        };
        for u in inputs {
            match u {
                Use::Cell { cell, at: None, .. } => out.push(cell.clone()),
                Use::Cell { .. } => {}
                Use::Slice(s) if s.computed => out.extend(s.member_ans.iter().map(of)),
                Use::Slice(_) => {}
            }
        }
        out.extend(faulted.iter().filter_map(|id| match self.anew.done_at(&self.asof, id) {
            Some(Done::Fault(f)) => Some(f.cell.clone()),
            _ => None,
        }));
        out
    }
}

/// What `req` gives for `cell`. A failure of the store is an error; any other is the figure's own.
fn outcome(req: &mut Req<'_>, cell: &Cell, desc: &Arc<FunctionDescriptor>) -> Result<Outcome, EngineError> {
    req.renew_budget();
    let done = req.answer_apart(cell, desc);
    req.forget_made();
    match done {
        Ok(Done::Value(a)) => Ok(Outcome::Value(a.value.clone())),
        Ok(Done::Fault(f)) => Ok(Outcome::None(Some(f.fault))),
        Ok(Done::NotCovered | Done::Withdrawn(_) | Done::Unsigned(..)) => Ok(Outcome::None(None)),
        Err(e @ EngineError::Store(_)) => Err(e),
        Err(e) => Ok(Outcome::Refused(e)),
    }
}
