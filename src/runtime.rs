//! What a function's language plugs into: [`Runtime`], the [`Inputs`] it reads through and
//! the [`Budget`] it charges.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use datumesh_core::{Args, Cell, FunctionDescriptor, Scalar};
use datumesh_store::KeySet;

use crate::error::EvalError;

/// The evaluator of one function language (`code.lang` of a descriptor).
///
/// `evaluate` computes the value of `cell` (a cell of the function `descriptor` describes;
/// `cell.fn_hash` is the descriptor's hash) from the cell's arguments and from the values of
/// other cells, which it reads through `inputs`. It must be a pure function of those (and of
/// [`Inputs::asof`] for an asof-dependent function): no clock, no randomness, no I/O. It
/// charges its work to `budget` and propagates every error `inputs` and `budget` return (see
/// [`EvalError`]); it may catch an [`EvalError::Fault`] its language lets it catch.
///
/// It may be called more than once for one cell in one request: when it reads an input that
/// is not available yet, the read returns [`EvalError::Suspended`], the engine evaluates the
/// input, then calls `evaluate` again from the start (reads already made are then answered at
/// once). So `evaluate` must not have side effects either. Each call is an attempt with a
/// budget meter of its own: the fuel of a cell's evaluation is that of its last, completed
/// call ([`Budget`]).
pub trait Runtime: Send + Sync {
    /// The language this runtime evaluates: a name (SPEC 2.2), e.g. `formula`. `stored` is
    /// the engine's own (a lookup) and cannot be configured.
    fn lang(&self) -> &str;

    /// The value of `cell`, whose type must be the descriptor's declared return type; or
    /// [`EvalError::Fault`]: the cell has no value (SPEC 15.12); or [`EvalError::Stopped`]: its function
    /// says that there is none, and why.
    fn evaluate(
        &self,
        descriptor: &FunctionDescriptor,
        cell: &Cell,
        inputs: &mut dyn Inputs,
        budget: &mut Budget,
    ) -> Result<Scalar, EvalError>;

    /// Whether the function is **asof-dependent** (SPEC 15.12: its body uses `asof()` or a
    /// bounded `latest`), derived from the descriptor alone. Its receipts then have the
    /// evaluation asof as their `asof`, one per requested asof, and the engine never reuses
    /// one for another asof, from the memo or from the store. Provided: `false`.
    ///
    /// A function that reads [`Inputs::asof`] is treated as asof-dependent for that
    /// evaluation even when this says `false`; its receipt is then not kept as a computed
    /// version (a later request could not tell it apart), so declaring it is cheaper.
    fn asof_dependent(&self, descriptor: &FunctionDescriptor) -> bool {
        let _ = descriptor;
        false
    }

    /// What of the function's body decides whether it **can stop** (SPEC 15.12), derived from the descriptor alone.
    /// The engine asks it when a member of a slice of a computed function has no value: when the function of the slice
    /// can stop, the members after it are evaluated too, so that no fault hides a stop. A runtime that wraps another
    /// passes this on. Provided: no `stop` and no pin. Provisional.
    fn stopping(&self, descriptor: &FunctionDescriptor) -> Stopping {
        let _ = descriptor;
        Stopping::default()
    }

    /// Whether the function's body may catch a fault (SPEC 15.12, `otherwise`), derived from the descriptor alone: the
    /// receipt of such a figure does not name the cells that failed, so its way (SPEC 16.10) is not told by it. This engine
    /// knows of each answer whether a fault was caught for it, and does not ask; another reader of receipts has to. A
    /// runtime that wraps another passes this on. Provided: `true`. Provisional.
    fn catches(&self, descriptor: &FunctionDescriptor) -> bool {
        let _ = descriptor;
        true
    }
}

/// What a function's body says of stopping ([`Runtime::stopping`]). Provisional.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stopping {
    /// Whether the body itself has a `stop`.
    pub own: bool,
    /// The function hashes it reads by pin. What it reads by name is in the descriptor's `inputs`.
    pub pinned: Vec<String>,
}

impl Stopping {
    /// Whether the body has a `stop`, and the function hashes it reads by pin. Provisional.
    pub fn new(own: bool, pinned: Vec<String>) -> Stopping {
        Stopping { own, pinned }
    }
}

/// What a read gave: the value and the receipt stating it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// The value.
    pub value: Scalar,
    /// The hash of the receipt stating it (SPEC 8.3).
    pub receipt_hash: String,
    /// The receipt's `tx`.
    pub tx: String,
    /// The receipt's `asof`.
    pub asof: String,
}

impl Input {
    /// An input (for a runtime's own tests).
    pub fn new(
        value: Scalar,
        receipt_hash: impl Into<String>,
        tx: impl Into<String>,
        asof: impl Into<String>,
    ) -> Input {
        Input { value, receipt_hash: receipt_hash.into(), tx: tx.into(), asof: asof.into() }
    }
}

/// A member of a slice ([`Inputs::read_slice`]): the member cell's arguments and its input.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// Every argument of the member cell.
    pub args: Args,
    /// Its value and receipt.
    pub input: Input,
}

impl Member {
    /// A member (for a runtime's own tests).
    pub fn new(args: Args, input: Input) -> Member {
        Member { args, input }
    }
}

/// One argument of a slice pattern ([`Inputs::read_slice`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Bound to a value.
    Value(Scalar),
    /// Open (`*`): any value.
    Open,
    /// Within `[lo..hi]`, both ends inclusive, in the type's order (SPEC 15.13); `lo` after
    /// `hi` is empty. Both ends are of the argument's type: `number`, `date`, `instant` or
    /// `string`.
    Range {
        /// The low end.
        lo: Scalar,
        /// The high end.
        hi: Scalar,
    },
}

/// A slice pattern: every argument of the function, by name.
pub type SlicePattern = BTreeMap<String, Pattern>;

/// A function name's binding ([`Inputs::binding`]).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct FnBinding {
    /// The function hash the name means.
    pub fn_hash: String,
    /// When the binding began (an instant).
    pub start: String,
    /// The function's descriptor.
    pub descriptor: Arc<FunctionDescriptor>,
}

impl FnBinding {
    /// A binding (for a runtime's own tests, without a store). Since 0.3.1.
    pub fn new(fn_hash: impl Into<String>, start: impl Into<String>, descriptor: Arc<FunctionDescriptor>) -> FnBinding {
        FnBinding { fn_hash: fn_hash.into(), start: start.into(), descriptor }
    }
}

/// What a receipt says of its use ([`Inputs::receipt_terms`]). Provisional.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptTerms {
    /// Its licence.
    pub licence: String,
    /// The host whose key signed it.
    pub signer_host: String,
}

/// How a runtime reads the cells its function depends on, and the evaluation's asof.
///
/// Every read checks that the function read is in the descriptor's `inputs`
/// ([`EvalError::UndeclaredInput`]) and resolves its name ([`EvalError::NameUnresolved`]),
/// and is recorded: it becomes one of the computed receipt's `inputs` entries, and the name's
/// binding is relied on (its start is a candidate for the receipt's `asof`, SPEC 8.2) as soon
/// as the read is attempted. The fuel each costs is SPEC 15.12's.
///
/// Errors a runtime must propagate (with `?`): [`EvalError::Suspended`] (an input not
/// evaluated yet: the engine evaluates it and calls the runtime again),
/// [`EvalError::InputNotCovered`] (an input with no value: neither has the cell, whatever the
/// runtime returns next), [`EvalError::BudgetExceeded`] and the engine's failures. A
/// [`EvalError::Fault`] it may catch where its language allows (SPEC 15.12: `otherwise`
/// catches `E_FORMULA_EMPTY` and `E_FORMULA_ABSENT`); `E_FORMULA_STOP` (a cell read has stopped, provisional)
/// stands whatever the runtime returns next.
pub trait Inputs {
    /// The value of the cell of function `fn_name` (fully qualified, `<namespace>/<name>`)
    /// with arguments `args`, as of the evaluation's asof: [`read_cell`](Inputs::read_cell)'s
    /// value. Costs 1.
    fn read(&mut self, fn_name: &str, args: &Args) -> Result<Scalar, EvalError>;

    /// The cell of `fn_name` with `args` as of the evaluation's asof: its value and the
    /// receipt that answers (hash, `tx`, `asof`). A computed cell is evaluated by the engine;
    /// its fault, if it has one, is returned ([`EvalError::Fault`]). Costs 1.
    fn read_cell(&mut self, fn_name: &str, args: &Args) -> Result<Input, EvalError>;

    /// The cell of `fn_name` with `args` as of the transaction time `t` (SPEC 15.13,
    /// `asof(cell, T)`): the name resolved as of `t`, the version answering as of `t`; an
    /// ordinary single-cell input, and `t` a candidate for the receipt's `asof`. `t` after the
    /// evaluation's asof is the fault `E_FORMULA_FUTURE`, before anything is read. Costs 1.
    fn read_asof(&mut self, fn_name: &str, args: &Args, t: &str) -> Result<Input, EvalError>;

    /// The members of the slice of `fn_name` with `pattern` (every declared argument; at least
    /// one open or ranged) as of the evaluation's asof, in SPEC 15.13 key order: for a stored
    /// function, its cells matching the pattern with a version answering then; for any other,
    /// the cells of the declared `extent` (or, for a range over a `date` or integer `number`
    /// argument without one, every day or integer in it) within the pattern, each evaluated
    /// by the engine, and every one must have a value: else the read is the fault
    /// `E_FORMULA_ABSENT`. One `inputs` entry `slice:<slice id>:<members hash>`, whose
    /// manifest the engine stores. Costs 1 + members, charged once the members are obtained.
    fn read_slice(&mut self, fn_name: &str, pattern: &SlicePattern) -> Result<Vec<Member>, EvalError>;

    /// [`read_slice`](Inputs::read_slice) of a function that is not stored, at the cells `cells` in place of those of
    /// its extent (SPEC 15.13, "A slice at the keys of a list"; provisional, the class layer): each gives every declared
    /// argument a value, within `pattern`. The members come in key order, a cell given twice once, and every one must
    /// have a value (`E_FORMULA_ABSENT`). The slice object, and so the entry's slice id, is the one of `read_slice`; the
    /// members hash tells the lists apart, and the engine stores the manifest whatever its policy, since no extent gives
    /// it again. The list is the runtime's to account for: what it was made from is read, and is an input, by itself.
    /// Costs 1 + members.
    ///
    /// Provided: [`EvalError::Runtime`] (an `Inputs` that offers none; the engine's inputs override it).
    fn read_slice_at(
        &mut self,
        fn_name: &str,
        pattern: &SlicePattern,
        cells: &[Args],
    ) -> Result<Vec<Member>, EvalError> {
        let _ = (fn_name, pattern, cells);
        Err(EvalError::Runtime("these inputs offer no slice at given cells".into()))
    }

    /// The members of the slice of the stored function `fn_name` with `pattern` whose value is `value` (SPEC 15.13, "The rows
    /// whose value is this"; provisional), in key order: the same type and text, and none is no fault. `value` is of the
    /// function's return type and no blob. The entry is that of the value slice, so the reader rests on these rows and on no
    /// others; a row that left counts for the time. Costs 1 + the members found; the rows that once had the value and are
    /// looked at for it count as work of the request, not as fuel.
    ///
    /// Provided: [`EvalError::Runtime`] (an `Inputs` that offers none; the engine's inputs override it, and one that wraps
    /// another passes it on).
    fn read_where(&mut self, fn_name: &str, pattern: &SlicePattern, value: &Scalar) -> Result<Vec<Member>, EvalError> {
        let _ = (fn_name, pattern, value);
        Err(EvalError::Runtime("these inputs offer no rows by value".into()))
    }

    /// [`read_slice`](Inputs::read_slice) of the stored function `fn_name`, only at the keys `keys` of some of the open or
    /// ranged arguments of `pattern` (SPEC 15.13, a `for_each` whose every list is a `where`; provisional). Every key has at
    /// least one cell with a value, or the read is `E_FORMULA_ABSENT`; one of another type, or outside the range of its
    /// argument, is an error. The slice object is that of `read_slice`; the engine stores the manifest whatever its policy. The
    /// lists the keys come from are read, and are inputs, by themselves. Costs 1 + members.
    ///
    /// Provided: [`EvalError::Runtime`], as [`read_where`](Inputs::read_where).
    fn read_slice_at_keys(
        &mut self,
        fn_name: &str,
        pattern: &SlicePattern,
        keys: &KeySet,
    ) -> Result<Vec<Member>, EvalError> {
        let _ = (fn_name, pattern, keys);
        Err(EvalError::Runtime("these inputs offer no slice at keys".into()))
    }

    /// The versions of the stored cell of `fn_name` with `args` whose `tx` is in `[from, to]`,
    /// as known as of the evaluation's asof, ascending by `tx` (SPEC 15.13 `versions`): a
    /// version slice, one `inputs` entry, `to` a candidate for the receipt's `asof`. `to` after
    /// the evaluation's asof is `E_FORMULA_FUTURE`. Costs 1 + versions.
    fn read_versions(&mut self, fn_name: &str, args: &Args, from: &str, to: &str) -> Result<Vec<Input>, EvalError>;

    /// The cell of the function `fn_name` **at the function hash** `fn_hash`, with `args`, as
    /// of the evaluation's asof: `P/m@<fn_hash>(...)` (SPEC 16.3 `super`). The cell is
    /// evaluated with the descriptor stored under `fn_hash` and relies on no binding: the
    /// name is not resolved, so no binding start is a candidate for the receipt's `asof` and
    /// a later rebinding of `fn_name` does not change the answer. Otherwise it is an
    /// ordinary read ([`read_cell`](Inputs::read_cell)): the receipt becomes an `inputs`
    /// entry, an evaluation is suspended and restarted, a fault is returned, and it costs 1.
    /// `fn_name` must be declared in the descriptor's `inputs` ([`EvalError::UndeclaredInput`]);
    /// a `fn_hash` with no stored descriptor is a store failure ([`EvalError::Store`],
    /// `NotFound`). Since 0.4.2.
    ///
    /// Provided: [`EvalError::Runtime`] (an `Inputs` with no pinned reads to offer; the
    /// engine's inputs override it). Being a provided method of a trait implemented by the
    /// engine and by runtimes' test doubles, it adds no obligation to an implementor.
    fn read_pinned(&mut self, fn_name: &str, fn_hash: &str, args: &Args) -> Result<Input, EvalError> {
        let _ = (fn_name, fn_hash, args);
        Err(EvalError::Runtime("these inputs offer no pinned reads".into()))
    }

    /// The licence and the signer's host of the receipt `receipt` (its hash), one that a read gave: from the engine's own
    /// reading of it, so that a runtime that judges its inputs by them opens no receipt. `None` when the store does not
    /// hold it (an answer the request has just signed). Free: no fuel, no input, and nothing of the answer rests on it.
    /// Provisional.
    ///
    /// Provided: `None` (an `Inputs` that does not offer it).
    fn receipt_terms(&mut self, receipt: &str) -> Result<Option<ReceiptTerms>, EvalError> {
        let _ = receipt;
        Ok(None)
    }

    /// The binding of `fn_name` as of the evaluation's asof, or as of `at`: its function hash,
    /// when it began and the descriptor; `None` when it has none then. Relied on as a read's
    /// name is. Free.
    fn binding(&mut self, fn_name: &str, at: Option<&str>) -> Result<Option<FnBinding>, EvalError>;

    /// The evaluation's asof (SPEC 15.12 `asof()`). Reading it makes the evaluation
    /// asof-dependent (see [`Runtime::asof_dependent`]). Free.
    fn asof(&mut self) -> String;

    /// The binding of `fn_name` as of the evaluation's asof, or as of `at`, looked up without
    /// being relied on: no asof candidate, no dependency of the answer on the name. For a
    /// runtime that needs to know what a name means (to check a body against it, say) before,
    /// or without, reading it; a read of the name still relies on it. Free. Since 0.3.1.
    ///
    /// Provided: [`binding`](Inputs::binding), which relies on it (the engine's inputs
    /// override it).
    fn binding_peek(&mut self, fn_name: &str, at: Option<&str>) -> Result<Option<FnBinding>, EvalError> {
        self.binding(fn_name, at)
    }

    /// The content of the blob whose SHA-256 is `sha256` (64 lowercase hex digits) and whose
    /// length is `length` bytes, as a blob value states them (`<sha256>:<length>:<media
    /// type>`, SPEC 3.7). Since 0.3.2, for `text_of` (SPEC 15.7).
    ///
    /// The engine reads it from the store (`Store::blob`) and checks its length and SHA-256
    /// against `length` and `sha256`. Content it cannot obtain, or that does not match, is
    /// [`EvalError::BlobUnavailable`]: the evaluator's failure, not a fault of the cell; the
    /// request fails with it whatever the runtime does next. The content adds no `inputs`
    /// entry (the blob is an input already, as an argument or an input's value, and its
    /// hash fixes the content), and it is free: the runtime charges what its language says
    /// (SPEC 15.12: `text_of` 1 + bytes / 64, once the content is obtained), knowing the
    /// length. The runtime checks the media type, before asking.
    ///
    /// Provided: [`EvalError::BlobUnavailable`] (an `Inputs` with no content to offer).
    fn read_blob(&mut self, sha256: &str, length: u64) -> Result<Vec<u8>, EvalError> {
        let _ = length;
        Err(EvalError::BlobUnavailable {
            sha256: sha256.to_string(),
            reason: "these inputs offer no blob content".into(),
        })
    }

    /// How the instant `t` compares with the evaluation's asof (`t.cmp(asof)`), without
    /// making the evaluation asof-dependent when the answer cannot change at a later asof.
    /// Free. Since 0.3.1.
    ///
    /// What the engine records: when `t` is at or before the asof (`Less` or `Equal`), `t` is
    /// a candidate for the receipt's `asof` (as `T` of a transaction-time read is), so every
    /// asof the receipt answers or is validated at is at or after `t` and the comparison gives
    /// the same there; the receipt recomputes at its own asof. When `t` is after it
    /// (`Greater`), the answer would change once the asof reaches `t`: the evaluation is then
    /// asof-dependent, as by [`asof`](Inputs::asof) (and a runtime may report
    /// `E_FORMULA_FUTURE` for it, even after an input without a value). A `t` that is not an
    /// instant is [`EvalError::InvalidInput`].
    ///
    /// Provided: by [`asof`](Inputs::asof), which always makes the evaluation asof-dependent
    /// (the engine's inputs override it).
    fn asof_compare(&mut self, t: &str) -> Result<std::cmp::Ordering, EvalError> {
        datumesh_core::lexical::check_instant(t, "$.t").map_err(EvalError::InvalidInput)?;
        Ok(t.cmp(self.asof().as_str()))
    }
}

/// The fuel of an evaluation attempt, on the request's meter.
///
/// Fuel is normative (SPEC 15.12): the fuel of a cell's evaluation is what its last,
/// completed attempt charges ([`used`](Budget::used)), whatever number of times the engine
/// restarted it. A request's normative fuel is the sum of the evaluations it completes, and
/// its limit ([`limit`](Budget::limit)) is checked at every charge against a lower bound of
/// that sum (each suspended evaluation will charge at least what its last attempt did), so a
/// request fails with `BudgetExceeded` exactly when its normative fuel exceeds the limit.
/// Separately the request's **work** (every attempt, those discarded by a restart included,
/// and the engine's validation reads) has a limit of its own, which bounds the total cost.
/// When either runs out, the request fails and stores nothing (unless the engine keeps what was finished,
/// [`EngineBuilder::keep_at_limit`](crate::EngineBuilder::keep_at_limit)).
pub struct Budget {
    meter: Arc<Mutex<Meter>>,
}

#[derive(Debug)]
pub(crate) struct Meter {
    limit: u64,
    work_limit: u64,
    /// The normative fuel of the evaluations completed.
    committed: u64,
    /// The lower bounds of the suspended evaluations on the stack.
    pending: u64,
    /// The running attempt: its charges and its lower bound (its earlier attempt's charges).
    attempt: u64,
    floor: u64,
    work: u64,
    pub(crate) exhausted: Exhausted,
}

/// What ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exhausted {
    No,
    Fuel,
    Work,
}

impl Meter {
    fn bound(&self) -> u64 {
        self.committed.saturating_add(self.pending).saturating_add(self.attempt.max(self.floor))
    }
}

impl Budget {
    /// A budget of `fuel` units, with no work limit (for a runtime's own tests; the engine
    /// makes the budget of a request from its configuration).
    pub fn new(fuel: u64) -> Budget {
        Budget::with_work(fuel, u64::MAX)
    }

    pub(crate) fn with_work(fuel: u64, work_limit: u64) -> Budget {
        Budget {
            meter: Arc::new(Mutex::new(Meter {
                limit: fuel,
                work_limit,
                committed: 0,
                pending: 0,
                attempt: 0,
                floor: 0,
                work: 0,
                exhausted: Exhausted::No,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Meter> {
        self.meter.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Charges `steps` units of work to this attempt. [`EvalError::BudgetExceeded`] when the
    /// request's fuel (or its work) runs out: the budget is then exhausted for the rest of the
    /// request.
    pub fn charge(&mut self, steps: u64) -> Result<(), EvalError> {
        self.charge_shared(steps)
    }

    /// The fuel this attempt has charged so far: at the end of a completed attempt, the
    /// normative fuel of the evaluation.
    pub fn used(&self) -> u64 {
        self.lock().attempt
    }

    /// The fuel left: the limit less the lower bound of the request's normative fuel.
    pub fn remaining(&self) -> u64 {
        let m = self.lock();
        if m.exhausted != Exhausted::No {
            return 0;
        }
        m.limit.saturating_sub(m.bound())
    }

    /// The request's fuel limit.
    pub fn limit(&self) -> u64 {
        self.lock().limit
    }

    /// Whether a charge has failed.
    pub fn is_exhausted(&self) -> bool {
        self.lock().exhausted != Exhausted::No
    }

    /// Whether what ran out is the request's fuel ([`limit`](Budget::limit)), and not its work, which is this engine's
    /// own bound: [`EvalError::BudgetExceeded`] is the runtime's error for both.
    pub fn is_out_of_fuel(&self) -> bool {
        self.lock().exhausted == Exhausted::Fuel
    }

    pub(crate) fn exhausted(&self) -> Exhausted {
        self.lock().exhausted
    }

    /// Whether more than half of the request's work is done.
    pub(crate) fn past_half_work(&self) -> bool {
        let m = self.lock();
        m.work > m.work_limit / 2
    }

    pub(crate) fn work_limit(&self) -> u64 {
        self.lock().work_limit
    }

    /// The work left.
    pub(crate) fn work_left(&self) -> u64 {
        let m = self.lock();
        m.work_limit.saturating_sub(m.work)
    }

    /// Another handle on the same meter.
    pub(crate) fn share(&self) -> Budget {
        Budget { meter: Arc::clone(&self.meter) }
    }

    /// A normative charge of the running attempt.
    pub(crate) fn charge_shared(&self, steps: u64) -> Result<(), EvalError> {
        let mut m = self.lock();
        if m.exhausted != Exhausted::No {
            return Err(EvalError::BudgetExceeded { fuel: m.limit });
        }
        // The normative limit first: a charge exceeding both is BudgetExceeded.
        m.work = m.work.saturating_add(steps);
        m.attempt = m.attempt.saturating_add(steps);
        if m.bound() > m.limit {
            m.exhausted = Exhausted::Fuel;
            return Err(EvalError::BudgetExceeded { fuel: m.limit });
        }
        if m.work > m.work_limit {
            m.exhausted = Exhausted::Work;
            return Err(EvalError::BudgetExceeded { fuel: m.limit });
        }
        Ok(())
    }

    /// Work that is not normative (validation reads, rechecks).
    pub(crate) fn work(&self, steps: u64) -> Result<(), EvalError> {
        let mut m = self.lock();
        if m.exhausted != Exhausted::No {
            return Err(EvalError::BudgetExceeded { fuel: m.limit });
        }
        m.work = m.work.saturating_add(steps);
        if m.work > m.work_limit {
            m.exhausted = Exhausted::Work;
            return Err(EvalError::BudgetExceeded { fuel: m.limit });
        }
        Ok(())
    }

    /// Starts an attempt of a frame whose earlier attempts charged at most `floor` (0 for a
    /// first attempt); the frame's floor is no longer pending.
    pub(crate) fn begin_attempt(&self, floor: u64) {
        let mut m = self.lock();
        m.pending = m.pending.saturating_sub(floor);
        m.attempt = 0;
        m.floor = floor;
    }

    /// The running attempt suspended: returns the frame's new floor, now pending.
    pub(crate) fn suspend_attempt(&self) -> u64 {
        let mut m = self.lock();
        let floor = m.attempt.max(m.floor);
        m.pending = m.pending.saturating_add(floor);
        m.attempt = 0;
        m.floor = 0;
        floor
    }

    /// A suspended frame set aside (its stack split): its floor is no longer pending.
    pub(crate) fn release(&self, floor: u64) {
        let mut m = self.lock();
        m.pending = m.pending.saturating_sub(floor);
    }

    /// The running attempt completed: its fuel is the evaluation's.
    pub(crate) fn finish_attempt(&self) -> u64 {
        let mut m = self.lock();
        let used = m.attempt;
        m.committed = m.committed.saturating_add(used);
        m.attempt = 0;
        m.floor = 0;
        used
    }
}

impl fmt::Debug for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.lock();
        f.debug_struct("Budget")
            .field("limit", &m.limit)
            .field("used", &m.attempt)
            .field("committed", &m.committed)
            .field("exhausted", &(m.exhausted != Exhausted::No))
            .finish()
    }
}

thread_local! {
    /// The rows the runtime evaluating on this thread said it also computed ([`also_computed`]).
    static ALSO: std::cell::RefCell<Option<Vec<Args>>> = const { std::cell::RefCell::new(None) };
}

/// Tells the engine, from inside [`Runtime::evaluate`], the other cells of the evaluated
/// function (by their arguments) that this evaluation computed as well: for a runtime that
/// computes a function's whole table at once (as `lang: python` does). The engine then answers
/// each in the same request, once the cell asked for is answered, at the same asof, each
/// evaluated as a cell of its own (the runtime is asked for it, with its own reads, receipt and
/// budget), so the runtime answers them from the table it holds, and the slices the request read
/// are read once. A request that stores nothing (a scenario, a past read) ignores them, as it
/// does arguments that do not fit the signature, and a call outside an evaluation is ignored.
///
/// A free function rather than a method of [`Inputs`], so that every wrapper of a runtime's
/// inputs passes it on without knowing of it: the engine evaluates on the calling thread, and the
/// call is taken from that thread. Since 0.8.1.
pub fn also_computed(rows: Vec<Args>) {
    ALSO.with(|a| {
        if let Some(list) = a.borrow_mut().as_mut() {
            list.extend(rows);
        }
    });
}

/// Runs `f` (a runtime's `evaluate`), returning what it said it also computed.
pub(crate) fn collecting_also<T>(f: impl FnOnce() -> T) -> (T, Vec<Args>) {
    let outer = ALSO.with(|a| a.borrow_mut().replace(Vec::new()));
    let out = f();
    let rows = ALSO.with(|a| std::mem::replace(&mut *a.borrow_mut(), outer)).unwrap_or_default();
    (out, rows)
}
