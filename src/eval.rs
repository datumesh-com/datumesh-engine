//! One request's evaluation: an explicit stack of frames, never native recursion.
//!
//! A frame evaluates one computed cell as of one asof (the request's, or the transaction time
//! `T` of an `asof(c, T)` read). Its runtime reads inputs through [`Reader`]; a stored input,
//! or one already answered in this request, is answered at once. A computed input not
//! answered yet suspends the frame: the read returns [`EvalError::Suspended`], the engine
//! pushes a frame for the input (for a slice over a computed function, for each missing
//! member in turn), and once they are done it runs the suspended frame's runtime again from
//! the start. Every cell answered is kept in the request, so a re-run reads it at once. New
//! receipts, manifests and versions are written to the store only when the whole request has
//! succeeded.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use datumesh_core::{
    inherit_licence, is_unrooted, lexical, Arg, Args, Cell, Declarations, Error as CoreError, ErrorCode, Fault,
    FunctionDescriptor, KeyDocument, LicenceReason, Manifest, Receipt, ReceiptBuilder, Scalar, Slice, Withdrawal,
};

use datumesh_store::{KeySet, KeyedRead};

use crate::acceptance::{decide, is_open, overridable, Rule, Verdict};
use crate::cache::Parsed;
use crate::check::{check_args, valid_args};
use crate::engine::{Engine, ManifestPolicy, STORED};
use crate::error::{EngineError, EvalError, Stopped, StoreError};
use crate::memo::{Entry, Watch};
use crate::runtime::{Budget, FnBinding, Input, Inputs, Member, Pattern, ReceiptTerms, SlicePattern, Stopping};
use crate::sign::receipt_json;
use crate::size::{args as args_bytes, text};
use crate::slice::{cells_slice, cmp_keys, extent_cells, spec_of, versions_cell, versions_slice, Given, Spec};
use crate::whatif::{scoped_hash, Scope};

/// The earliest instant: the asof and tx of a computed receipt with no inputs.
pub(crate) const MIN_INSTANT: &str = "0001-01-01T00:00:00.000000Z";

/// The latest instant.
const MAX_INSTANT: &str = "9999-12-31T23:59:59.999999Z";

/// The `seen_seq` of the member-set row of a slice read at given cells ([`SliceRead::given`]), which says so: a slice over
/// a computed function has none of its own (0, for one read by its extent), and is never reused by its row.
const GIVEN: i64 = 1;

/// The most receipts a request stores in one transaction: what another writer waits for.
const RECEIPTS_AT_ONCE: usize = 256;
/// The most computed versions, or checks of them, a request stores in one transaction.
const VERSIONS_AT_ONCE: usize = 256;

/// A string just after the instant `a` and before every later instant (instants have a fixed
/// width, so `a` followed by any character is): the exclusive end of an interval holding at
/// `a` only.
pub(crate) fn just_after(a: &str) -> String {
    format!("{a}~")
}

/// The function names an answer relies on: (name, the transaction time it was resolved at,
/// none for the answer's own asof) to the function hash it resolved to.
pub(crate) type Names = BTreeMap<(String, Option<String>), String>;

/// An answer: the receipt that answers a cell, and over which asofs it is known to.
#[derive(Debug)]
pub(crate) struct Ans {
    /// The cell id.
    pub(crate) id: String,
    /// The receipt's hash, canonical bytes, value, tx and asof.
    pub(crate) hash: String,
    pub(crate) bytes: Arc<Vec<u8>>,
    pub(crate) value: Scalar,
    pub(crate) tx: String,
    pub(crate) asof: String,
    /// The receipt's licence (an input's, for licence inheritance: SPEC 8.5).
    pub(crate) licence: String,
    /// The answer holds for every asof in `[lo, hi)` (`hi` none: unbounded), given the store
    /// as it was read and the names in `names` resolving as recorded.
    pub(crate) lo: String,
    pub(crate) hi: Option<String>,
    /// Every function name the answer depends on (the cell's inputs, transitively).
    pub(crate) names: Arc<Names>,
    /// The cell.
    pub(crate) cell: Cell,
    /// The inputs this answer rests on, with the receipt and value each gave (for a version
    /// kept or validated across a change, the inputs as of then, not its receipt's).
    pub(crate) inputs: Vec<Use>,
    /// The ids of the cells read that faulted, whose faults the runtime caught.
    pub(crate) caught: Vec<String>,
    /// Whether the memo may keep it: not when its value rests on a fault a runtime caught
    /// (which no receipt lists), or on such an answer.
    pub(crate) memo: bool,
    /// What the answer rests on, for its computed version's lineage check (see [`Lin`]); none when
    /// that is not known.
    pub(crate) lin: Option<Lin>,
    /// For a computed answer under a licence that is not open: the latest validation of the key documents of the
    /// publishers whose declarations allowed it, its inputs' included (see [`Req::judged`]).
    pub(crate) judged: Option<String>,
    /// Whether `inputs` name every cell the value was worked out from: not for a version held by its lineage check
    /// alone, nor when a fault was caught on the way (see [`Req::way`]).
    pub(crate) listed: bool,
}

/// The lineage of an answer (CONTRACT-freshness-walk section 2): the stored functions it read and the
/// publishing hosts of the stored cells read, transitively, with the publishers of the computed cells whose
/// licence is not open, its own included: their declarations allowed it (SPEC 8.5), so a key document of theirs
/// recorded since has it judged again. It is bounded by the code, not by the data:
/// a computed function is left out (its change reaches the answer through its inputs), a stored one is
/// one entry however many of its cells were read. Names and licences are kept elsewhere ([`Ans::names`],
/// the direct inputs' licences of the version).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lin {
    pub(crate) fns: BTreeSet<String>,
    pub(crate) hosts: BTreeSet<String>,
}

/// The publishing host of a namespace or function name: the part before its first `/`.
fn host_of(ns: &str) -> String {
    ns.split('/').next().unwrap_or(ns).to_string()
}

/// Adds `add` to the lineage `lin` (none stays none: a lineage that is not known stays unknown).
fn join_lin(lin: &mut Option<Lin>, add: Option<&Lin>) {
    match (lin.as_mut(), add) {
        (Some(acc), Some(b)) => {
            acc.fns.extend(b.fns.iter().cloned());
            acc.hosts.extend(b.hosts.iter().cloned());
        }
        _ => *lin = None,
    }
}

/// Counts the publisher of `cell` in the lineage of its answer, when the answer's `licence` is not an open one: see
/// [`Lin`]. By the cell and not by a name, so that a pinned function's counts too.
fn count_publisher(lin: &mut Option<Lin>, cell: &Cell, licence: &str) {
    if let Some(lin) = lin.as_mut().filter(|_| !is_open(licence)) {
        lin.hosts.insert(host_of(&cell.ns));
    }
}

/// An input an answer rests on.
#[derive(Clone, Debug)]
pub(crate) enum Use {
    /// A cell, read as of the answer's asof, or as of the transaction time `at`.
    Cell { id: String, cell: Cell, hash: String, value: Scalar, at: Option<String> },
    /// A slice.
    Slice(Arc<SliceRead>),
}

/// The ids of the cells read whose changes reach an answer through the dependents index:
/// single cells and the members of slices over computed functions (one with [`Stands`] is followed by the
/// stored functions it rests on instead: [`Entry::fns`](crate::memo::Entry::fns)). (A slice over a stored
/// function is matched by its pattern instead: [`input_patterns`].)
fn input_deps(inputs: &[Use]) -> impl Iterator<Item = &String> {
    inputs.iter().flat_map(|u| -> Box<dyn Iterator<Item = &String> + '_> {
        match u {
            Use::Cell { id, .. } => Box::new(std::iter::once(id)),
            Use::Slice(s) if s.computed && s.stands.is_none() => Box::new(s.members.iter().map(|m| &m.id)),
            Use::Slice(_) => Box::new(std::iter::empty()),
        }
    })
}

/// The slices over stored functions (and version slices) read, each with the keys it was read at.
fn input_patterns(inputs: &[Use]) -> impl Iterator<Item = &Arc<Watch>> {
    inputs.iter().filter_map(|u| match u {
        Use::Slice(s) if !s.computed => Some(&s.watch),
        _ => None,
    })
}

impl Ans {
    /// See [`input_deps`].
    pub(crate) fn deps(&self) -> impl Iterator<Item = &String> {
        input_deps(&self.inputs)
    }

    /// See [`input_patterns`].
    pub(crate) fn patterns(&self) -> impl Iterator<Item = &Arc<Watch>> {
        input_patterns(&self.inputs)
    }
}

/// A cell with no value because its evaluation faulted (SPEC 15.12). A fault is memoised as an
/// answer is: it holds for the asofs `[lo, hi)`, and is dropped when a stored version it rests
/// on is added. It has no receipt, so it is never stored.
#[derive(Debug)]
pub(crate) struct FaultAns {
    /// The cell id.
    pub(crate) id: String,
    pub(crate) cell: Cell,
    pub(crate) fault: Fault,
    /// With [`Fault::Stop`], and only then: the cell whose own function stopped, this one or one below it, and its text.
    pub(crate) stop: Option<Arc<Stopped>>,
    /// The instant the fault holds from: the latest of what the evaluation read and relied
    /// on (as of the asof, for an asof-dependent fault).
    pub(crate) known: String,
    /// The fault holds for every asof in `[lo, hi)`, given the store as it was read and the
    /// names in `names` resolving as recorded.
    pub(crate) lo: String,
    pub(crate) hi: Option<String>,
    /// Every function name the fault depends on, transitively.
    pub(crate) names: Arc<Names>,
    /// The inputs that gave a value, as an answer's are.
    pub(crate) inputs: Vec<Use>,
    /// The inputs that faulted (their cell ids; their own dependencies are theirs).
    pub(crate) faulted: Vec<String>,
    /// Whether the memo may keep it.
    pub(crate) memo: bool,
    /// The lineage of the fault, as an answer's (see [`Lin`]): a value that rests on the fault, caught, rests on it
    /// too. None when it is not known.
    pub(crate) lin: Option<Lin>,
}

impl FaultAns {
    /// The cell ids whose changes reach this fault through the dependents index (see
    /// [`Ans::deps`]).
    pub(crate) fn deps(&self) -> impl Iterator<Item = &String> {
        self.faulted.iter().chain(input_deps(&self.inputs))
    }

    /// The slices over stored functions it read (see [`Ans::patterns`]).
    pub(crate) fn patterns(&self) -> impl Iterator<Item = &Arc<Watch>> {
        input_patterns(&self.inputs)
    }
}

/// A slice read as of an asof: its entry and manifest, and its members.
#[derive(Debug)]
pub(crate) struct SliceRead {
    /// What the read is kept and found by: the slice id, and for given cells or keys a hash of them ([`Given::key`]).
    pub(crate) key: String,
    /// By what a new version finds its readers in the memo, with the keys a slice of a stored function was read at
    /// (`Inputs::read_slice_at_keys`). The entry of such a read is that of the whole slice when its members are all there
    /// are, so whatever finds or judges a read by its entry asks for the keys too ([`SliceRead::keys`]).
    pub(crate) watch: Arc<Watch>,
    /// Over a computed function, at cells its runtime gave (`Inputs::read_slice_at`), not those of its extent.
    pub(crate) given: bool,
    pub(crate) entry: String,
    pub(crate) manifest: Arc<Vec<u8>>,
    /// The manifest object the bytes are of (for the member-set row); none for a slice read from
    /// a stored row (G3), which is never written again.
    pub(crate) set: Option<Manifest>,
    /// The slice's seq read before its members (G3, decided 26 Nov). 0 when a version of the slice
    /// was recorded after the read's asof: a changed slice has a version, so its seq is at least 1,
    /// and a row of 0 is never reused (`reuse_entry`). Stores refuse a negative seq.
    pub(crate) seen_seq: i64,
    /// The members' distinct licences, in the order met: found once, from the members' receipts
    /// ([`Req::slice_licences`]), or the stored row's (G3) when the read is from it (its members are not read).
    licences: OnceLock<Vec<String>>,
    /// The latest tx and the latest asof of what left the slice without a member (SPEC 8.2), when there is such: the
    /// withdrawals, and for a value slice the departures.
    withdrawn: Option<(String, String)>,
    /// What a kept list over a computed function stands by; none when it is not kept.
    pub(crate) stands: Option<Stands>,
    /// Whether this engine has written the slice's member-set row and manifest (set once they are committed).
    recorded: AtomicBool,
    /// The as-of the read was made at (the member-set row's `asof`).
    pub(crate) asof: String,
    pub(crate) slice: Arc<Slice>,
    pub(crate) fn_name: String,
    pub(crate) fn_hash: String,
    /// Over a computed function (members evaluated by the engine).
    pub(crate) computed: bool,
    /// The members in key order (ascending tx for a version slice).
    pub(crate) members: Vec<MemberRec>,
    /// The members' answers, for a slice over a computed function.
    pub(crate) member_ans: Vec<Arc<Ans>>,
    /// Where the read holds from (the latest member asof, and `to`), and until.
    lo: Option<String>,
    hi: Option<String>,
    /// The latest member tx (by recorded time, CONTRACT-guard-patch G9).
    tx: Option<String>,
    memo: bool,
}

/// A recorded member's licence once its receipt was read, shared by every copy of the member.
type MemberLicence = Arc<OnceLock<Arc<str>>>;

/// What a list over a computed function rests on, all its members together: while none of it moved, the list is the
/// slice at its asof and later, and its members need not be asked one by one.
#[derive(Debug)]
pub(crate) struct Stands {
    /// The stored functions read, and the hosts whose key documents count (the functions' publishers too).
    lineage: datumesh_store::Lineage,
    lin: Lin,
    names: Arc<Names>,
    /// The order number the reading began at: every version at or below it was seen.
    pub(crate) born: i64,
    /// The latest validation of those hosts' key documents when it was read.
    host_at: String,
}

impl SliceRead {
    /// The stored functions a list over a computed function rests on, when they are what follows it: a version stored
    /// of any of them, and the list no longer stands ([`Req::list_stands`]).
    pub(crate) fn fns(&self) -> Option<&BTreeSet<String>> {
        self.stands.as_ref().map(|s| &s.lin.fns)
    }

    /// The order number the reading stands at.
    pub(crate) fn seq(&self) -> i64 {
        self.stands.as_ref().map_or(self.seen_seq, |s| s.born)
    }

    /// The keys a slice of a stored function was read at; none when it was read whole.
    fn keys(&self) -> Option<&Arc<KeySet>> {
        self.watch.keys.as_ref()
    }

    /// The cells it was read at, when they were given: every one is a member. Or the keys.
    fn given_cells(&self) -> Option<Given> {
        if let Some(keys) = self.keys() {
            return Some(Given { cells: Vec::new(), keys: Some(keys.clone()), key: self.key.clone() });
        }
        let cells = || self.member_ans.iter().map(|a| a.cell.clone()).collect();
        self.given.then(|| Given { cells: cells(), keys: None, key: self.key.clone() })
    }

    /// An estimate of the bytes it takes, its members' answers left out (a slice over a computed function shares them).
    pub(crate) fn own_bytes(&self) -> usize {
        // A hash in the manifest object: the string and its text.
        const HASH: usize = 104;
        // A key in the set of keys: its list, and its part of the set's nodes.
        const KEY: usize = 48;
        std::mem::size_of::<SliceRead>()
            + text(self.entry.len())
            + text(self.key.len()) * 2
            + self.keys().map_or(0, |k| {
                let key = |k: &[Scalar]| k.iter().map(|v| 32 + text(v.lexical().len())).sum::<usize>() + KEY;
                k.keys().map(key).sum::<usize>()
            })
            + text(self.fn_name.len())
            + self.manifest.len()
            + self.slice.canonical().len() * 3
            + self.set.as_ref().map_or(0, |m| m.members().len() * HASH)
            + self.member_ans.len() * std::mem::size_of::<Arc<Ans>>()
            + self.members.iter().map(MemberRec::bytes).sum::<usize>()
    }
}

/// A member of a slice read.
#[derive(Clone, Debug)]
pub(crate) struct MemberRec {
    pub(crate) id: String,
    pub(crate) hash: String,
    pub(crate) value: Scalar,
    args: Args,
    tx: String,
    asof: String,
    /// When the store recorded the member's version (G9): its answer is not before it.
    recorded: String,
    /// A member a scenario changed: its hash is a scenario's, not a receipt's.
    scoped: bool,
    /// Of a recorded member of a stored function: a scenario's copy of a kept list finds here what was read for the list,
    /// and the list what was read for the copy ([`Req::slice_licences`]). None for any other.
    licence: Option<MemberLicence>,
}

impl MemberRec {
    fn bytes(&self) -> usize {
        std::mem::size_of::<MemberRec>()
            + [self.id.len(), self.hash.len(), self.value.lexical().len(), self.tx.len(), self.asof.len()]
                .into_iter()
                .map(text)
                .sum::<usize>()
            + text(self.recorded.len())
            + args_bytes(&self.args)
            // Counted from the start, known or not; the text itself is shared by the list's members.
            + self.licence.as_ref().map_or(0, |_| text(16 + std::mem::size_of::<OnceLock<Arc<str>>>()))
    }

    fn input(&self) -> Input {
        Input::new(self.value.clone(), self.hash.clone(), self.tx.clone(), self.asof.clone())
    }
}

/// How a cell ended in a request.
#[derive(Clone, Debug)]
pub(crate) enum Done {
    Value(Arc<Ans>),
    /// No value as of the asof.
    NotCovered,
    /// No value: the evaluation faulted (SPEC 15.12), as a memoised answer: the fault and the
    /// instant it holds from (the latest asof of what the evaluation read, and of the bindings
    /// it relied on).
    Fault(Arc<FaultAns>),
    /// The top cell evaluated without a receipt (`Resolver::evaluation`), with the entries
    /// it read.
    Unsigned(Scalar, Vec<String>),
    /// A stored cell withdrawn as of the asof (8.1): no value, with the withdrawal.
    Withdrawn(Arc<Withdrawn>),
}

/// A withdrawal that answers a stored cell (store 0.6.0): its canonical bytes and reason.
#[derive(Debug)]
pub(crate) struct Withdrawn {
    pub(crate) bytes: Arc<Vec<u8>>,
    pub(crate) reason: String,
}

/// What looking a cell up gives.
enum Lookup {
    Ready(Done),
    /// A computed cell not answered yet: it needs a frame.
    Eval(Arc<FunctionDescriptor>),
}

/// A cell to evaluate as of an asof.
#[derive(Clone, Debug)]
pub(crate) struct Pend {
    cell: Cell,
    id: String,
    desc: Arc<FunctionDescriptor>,
    asof: String,
    /// A member of a slice that is looked through whole ([`Req::can_stop`]): one without a value does not end the read,
    /// so those after it stay to be evaluated, unless it stopped.
    whole: bool,
}

/// Why a cell has no value: a fault, or a stop of its own or of a cell below it.
enum Why {
    Fault(Fault),
    Stop(Arc<Stopped>),
}

/// What a runtime read: a cell (as of the asof, or of `at`), or a slice.
#[derive(Clone, Debug)]
enum Rd {
    Cell { ans: Arc<Ans>, at: Option<String> },
    Slice(Arc<SliceRead>),
}

impl Rd {
    fn entry(&self) -> &str {
        match self {
            Rd::Cell { ans, .. } => &ans.hash,
            Rd::Slice(s) => &s.entry,
        }
    }
}

/// Whether `read` is just what the receipt `r` cites.
fn same_way(read: &[Rd], r: &Receipt) -> bool {
    let now: BTreeSet<&str> = read.iter().map(Rd::entry).collect();
    now.len() == r.inputs().len() && r.inputs().iter().all(|i| now.contains(i.as_str()))
}

/// What the evaluation of a cell reads, on its way ([`Req::way`]).
#[derive(Clone, Debug)]
pub(crate) enum Passed {
    /// A cell, as of the evaluation's asof or of `at`, one without a value included. `pinned`: by its hash (`super`).
    Cell { id: String, cell: Cell, at: Option<String>, pinned: bool },
    /// A list.
    Slice(Arc<SliceRead>),
}

/// What a scenario's evaluation found, for its checks to go on from ([`Req::resume`]).
pub(crate) struct Evaluated {
    scope: Arc<Scope>,
    issued: String,
    done: HashMap<String, HashMap<String, Done>>,
    slices: HashMap<(String, String), Arc<SliceRead>>,
}

struct Fresh {
    cell_id: String,
    tx: String,
    hash: String,
    bytes: Arc<Vec<u8>>,
    /// Kept as a computed version (validated by later requests).
    computed: bool,
    /// Its lineage check, as written with it: the lineage, the born order number and as-of instant.
    check: Option<(datumesh_store::Lineage, i64, String)>,
    /// The asof it was computed as of, and the inputs it read (checked by [`Req::flush`] before it is
    /// stored when one came from the memo; since 0.8.1).
    asof: String,
    inputs: Vec<Use>,
}

/// The lineage check of a stored computed version that a recheck found still valid and that has none (store 0.7.4):
/// written by the request's flush, once (`put_check_if_absent`), with the lineage and born values the computation
/// would have written.
struct Backfill {
    cell_id: String,
    tx: String,
    hash: String,
    check: (datumesh_store::Lineage, i64, String),
}

/// A lineage check to move: the version it is of, where the check was read, the horizon and as-of instant the version was
/// proved at (taken before the proof read anything, so that it holds whenever it is written), and what the proof rested
/// on when the check does not name all of it.
struct Moved {
    cell_id: String,
    tx: String,
    asof: String,
    read: (i64, String),
    checked: (i64, String),
    lineage: Option<datumesh_store::Lineage>,
}

/// A slice entry found to stand by this request: the read, and the name and function hash its reader relies on.
type Proved = (Arc<SliceRead>, Option<(String, Option<String>)>, String);

enum State {
    /// Not looked at yet: an answer the memo dropped (a stored version it rested on changed)
    /// is rechecked first; else the store's computed version answering as of the asof.
    Start,
    /// Rechecking a dropped answer: inputs before `idx` gave the same receipt or value.
    Recheck { ans: Arc<Ans>, idx: usize, read: Vec<Rd>, names: Names },
    /// The store's computed version answering as of the asof, to validate; else evaluate.
    FromStore,
    /// Validating that version: inputs before `idx` gave the same receipt or value.
    Validate { cand: Arc<Parsed>, idx: usize, read: Vec<Rd>, names: Names },
    /// Evaluating the function; `cand` is the version that did not validate, if any.
    Eval { cand: Option<Arc<Parsed>> },
}

struct Frame {
    cell: Cell,
    id: String,
    asof: String,
    desc: Arc<FunctionDescriptor>,
    state: State,
    /// Evaluate without signing (the top cell of `Resolver::evaluation`).
    unsigned: bool,
    /// Cells to evaluate before the frame steps again, last first.
    pending: Vec<Pend>,
    /// The frame's cell is to be proved from what is held, itself and all below it, and never evaluated: a cell that a
    /// version read at given places, which its function may not ask for any more. One that cannot be proved, for whatever
    /// reason, leaves the version to be judged as if it differed: its function runs and asks for its own cells.
    prove: bool,
    /// The pending cells are to be proved, though the frame's own may be evaluated.
    proving: bool,
    /// The fuel of the frame's last suspended attempt: its next one charges at least as much.
    floor: u64,
    /// The order number horizon (store 0.7.4) taken before the frame first read anything it could
    /// validate or compute from: a check at or below it has seen every version that is in the store
    /// now. None when the store has no horizon (or the request stores nothing).
    seq0: Option<i64>,
    /// The stored version this frame found has no lineage check row (store 0.7.4): a recheck that keeps it
    /// queues the row (see [`Req::keep_check`]).
    unchecked: bool,
    /// The check row of the stored version this frame found, when it has one: the check moves only when it names what the
    /// proof rested on, and from where it was read (see [`Req::keep_check`]).
    held: Option<datumesh_store::CheckRow>,
}

/// A publisher's declarations, and when its key document was validated.
type Publisher = (Option<Arc<Declarations>>, String);

/// One request: its asof, its clock reading, and what it has answered so far.
pub(crate) struct Req<'e> {
    eng: &'e Engine,
    asof: String,
    issued: String,
    /// Names resolved, by instant then name: the function hash and the start of the binding.
    names: HashMap<String, HashMap<String, Option<(String, String)>>>,
    /// Cells answered, by asof then cell id.
    done: HashMap<String, HashMap<String, Done>>,
    /// Slices read, by (asof, key: [`SliceRead::key`]).
    slices: HashMap<(String, String), Arc<SliceRead>>,
    fresh: Vec<Fresh>,
    /// The lineage checks to write for stored versions found fresh that have none (see [`Backfill`]).
    backfill: Vec<Backfill>,
    /// The checks to move, written together ([`Req::write_moves`]).
    moves: Vec<Moved>,
    /// The slice entries this request found to stand, by asof and entry: proved once, however many readers cite one.
    proved: HashMap<(String, String), Proved>,
    /// What a frame opened to look at an input that is pending, for when it looks again: the input's receipt by hash, and
    /// the cells of a list read at given ones by entry. At most one for each frame on the stack.
    waiting: HashMap<String, Arc<Parsed>>,
    waiting_given: HashMap<String, Given>,
    /// The cells that could not be proved without evaluating them (see [`Frame::prove`]), by asof and cell id.
    unproved: HashMap<String, HashSet<String>>,
    /// The slices the request read fresh, by entry (and keys: [`Req::note_slice`]): their manifests and member-set rows are
    /// written by [`Req::flush`] under the engine's manifest policy.
    slice_reads: BTreeMap<String, Arc<SliceRead>>,
    /// How many new receipts [`Req::flush`] stored.
    written: usize,
    /// How many held versions were evaluated again, gave the same value, and have their check to write: the next question
    /// finds them held, as it finds a new one.
    stood_again: usize,
    /// The declarations of each publisher host (SPEC 9.2), read from the store once per
    /// request: `None` when the store has no key document for the host, or one without.
    publishers: HashMap<String, Publisher>,
    /// The answers this request made (not taken from the memo), inputs first: for the memo.
    pub(crate) learned: Vec<Entry>,
    budget: Budget,
    /// The overrides of a scenario ([`Engine::whatif`](crate::Engine::whatif)): the request
    /// evaluates in its scope, and writes nothing.
    scope: Option<Arc<Scope>>,
    /// Whether a list of a stored function that it reads as of its asof may be kept in memory: a request outside a scenario
    /// keeps by its own rule and does not ask. Of a scenario, one as of now that has passed the store's barrier.
    keeps: bool,
    /// The function names each function (its name and hash) reaches, itself included, as of the request's asof (see [`Req::dependent`]).
    closures: HashMap<(String, String), Arc<HashSet<String>>>,
    /// The functions a name was ever bound to at or before an instant, once asked ([`Req::reads_below`]).
    bound: HashMap<(String, String), Arc<Vec<String>>>,
    /// Whether the functions read by a name as of an instant can stop, once asked ([`Req::can_stop`]).
    stops: HashMap<(String, String), bool>,
    /// A current read (CONTRACT-guard-patch G10): stores as one, whatever its asof.
    current: bool,
    /// Reads nothing kept in memory by other requests, and writes nothing ([`Req::apart`]).
    apart: bool,
    /// The order number horizon of the store, taken once for the request (see [`Frame::seq0`]): taken
    /// before any frame reads, it is at or below every frame's reads, so a check against it is conservative.
    horizon: Option<Option<i64>>,
    /// Whether the horizon was taken before the request had any answer: a list may stand by it.
    horizon_first: bool,
    /// A held version was found fresh as of an instant, not as of now: it may hold only until a version that is already
    /// stored, and its answer does not say so ([`Req::held_ans`], [`Req::holds_until`]).
    held_at_instant: bool,
    /// The lists over computed functions to keep once the request has stored what it made, with the count of clears.
    to_keep: Vec<(u64, Arc<SliceRead>)>,
    /// The order number through which the memo knew every stored version when the request began
    /// ([`Engine::memo_known_through`]); the request's horizon is never above it. Since 0.8.1.
    through: Option<i64>,
    /// The hashes of the answers this request took from the memo: before a result reading one is
    /// stored, the store is asked whether it is still the input's version (since 0.8.1).
    from_memo: HashSet<String>,
    /// The other cells the runtimes said their evaluations also computed
    /// ([`also_computed`](crate::also_computed)): answered in this request once its cell is (see
    /// [`Req::run_companions`]). Since 0.8.1.
    companions: Vec<Pend>,
    /// While the way of a figure is walked ([`Req::begin_walk`]), and only then: what the bodies run on it read, by asof
    /// and cell id. The request then stores nothing.
    ways: Option<HashMap<(String, String), Vec<Passed>>>,
    /// The functions (by name) below which the walk looks for checks: of their cells the way is asked, so none is
    /// answered from its lineage check alone, nor by a fault held in memory, which do not say what was read.
    below: Arc<HashSet<String>>,
    /// The cells that the last read of a list which failed had looked at, while a way is walked.
    looked: Vec<(String, Cell)>,
}

/// How a cell was read by the answer that rests on it.
#[derive(Clone, Copy)]
enum ReadBy<'a> {
    /// By the answer's receipt, of this asof: by name when the name meant the cell's function then, else pinned.
    Receipt(&'a str),
    /// By the names the answer recorded.
    Known { named: bool },
}

/// How an input of a version compares as of the asof.
enum Check {
    /// The same: the read, the name it relied on (none for a pinned read) and its function hash.
    Same(Rd, Option<(String, Option<String>)>, String),
    Pending(Vec<Pend>),
    /// Cells the version read at given places, not answered yet: to be proved, never evaluated (see [`Frame::prove`]).
    Prove(Vec<Pend>),
    Differs,
}

/// What reading a slice as of an asof gives.
enum SliceOutcome {
    Ready(Arc<SliceRead>),
    Pending(Vec<Pend>),
    /// A member over a computed function has no value (since the instant given).
    Absent(String),
    /// A member over a computed function stopped, the first in key order.
    Stopped(Arc<FaultAns>),
    /// A key of a stored function's slice read at keys has no member; with the latest tx and asof of the withdrawals at the
    /// keys, which count for the time of whatever is put in its place (SPEC 8.2).
    NoMember(Option<(String, String)>),
}

/// What [`Req::kept_slice`] found.
struct KeptSlice {
    /// The count of clears when it was looked for.
    cleared: u64,
    held: Option<Arc<SliceRead>>,
    /// The slice's seq, when it was read.
    seq: Option<i64>,
}

/// What a frame's step leads to.
enum Step {
    /// The frame changed state: step it again.
    Again,
    Done(Done),
    Push(Vec<Pend>),
    /// Cells to prove before the frame steps again (see [`Frame::prove`]).
    Prove(Vec<Pend>),
    /// The frame's cell, one to be proved, was not.
    Unproved,
}

/// The facts an answer derives from what it read.
struct Facts {
    tx: Option<String>,
    /// The latest input asof (members, `T` and `to` included).
    latest: String,
    lo: String,
    hi: Option<String>,
    names: Arc<Names>,
    inputs: Vec<Use>,
    memo: bool,
    entries: BTreeSet<String>,
    /// The lineage of the answer (see [`Lin`]); none when it is not known.
    lin: Option<Lin>,
}

impl Facts {
    /// Adds what the caught faults `deps` rest on: the names, the time they hold until and the lineage. A value that a
    /// runtime gives in place of a fault (`otherwise`) changes when the fault does.
    fn rest_on_faults(&mut self, deps: &[Arc<FaultAns>]) {
        for d in deps {
            if let Some(h) = &d.hi {
                if self.hi.as_ref().is_none_or(|x| h < x) {
                    self.hi = Some(h.clone());
                }
            }
            if d.names.keys().any(|k| !self.names.contains_key(k)) {
                let m = Arc::make_mut(&mut self.names);
                for (k, v) in d.names.iter() {
                    m.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            join_lin(&mut self.lin, d.lin.as_ref());
        }
    }
}

/// Whether the check with the lineage `held` sees every change that one with `now` would: it names every stored
/// function, host and input licence of `now`, and every function name with the same function.
fn names_all(held: &datumesh_store::Lineage, now: &datumesh_store::Lineage) -> bool {
    let has = |all: &[String], some: &[String]| {
        let all: HashSet<&String> = all.iter().collect();
        some.iter().all(|x| all.contains(x))
    };
    let bound: HashMap<&String, &String> = held.names.iter().zip(&held.name_fns).collect();
    has(&held.fns, &now.fns)
        && has(&held.hosts, &now.hosts)
        && has(&held.input_licences, &now.input_licences)
        && now.names.iter().zip(&now.name_fns).all(|(n, h)| bound.get(n) == Some(&h))
}

/// How an evaluated answer is kept.
struct How {
    /// Asof-dependent: its receipt's asof is the evaluation asof, and it holds there only.
    dependent: bool,
    /// Kept as a computed version, for later requests to validate.
    computed: bool,
    /// Kept in the memo.
    memo: bool,
    /// A further asof candidate: where a fault a read returned holds from, and the latest
    /// time `asof_compare` found at or before the asof.
    known: Option<String>,
    /// The latest tx of the withdrawals that a failed read met ([`SliceOutcome::NoMember`]).
    tx: Option<String>,
    /// The faulted cells read, whose faults the runtime caught: the value rests on what they rest on.
    caught: Vec<Arc<FaultAns>>,
    /// Whether what the value rests on is known: not when a slice read had a member without a value.
    traced: bool,
}

fn store_err(op: &'static str) -> impl Fn(datumesh_store::Error) -> EvalError {
    move |e| EvalError::Store(StoreError::new(op, e))
}

impl<'e> Req<'e> {
    /// Sets the request apart from the engine's memory: it reads no answer or list kept from other requests and keeps none,
    /// and it writes nothing, whatever it finds ([`Engine::recheck`](crate::Engine::recheck)).
    pub(crate) fn apart(mut self) -> Self {
        self.apart = true;
        self.through = None;
        self
    }

    /// The answer of `cell` in a request set apart.
    pub(crate) fn answer_apart(&mut self, cell: &Cell, desc: &Arc<FunctionDescriptor>) -> Result<Done, EngineError> {
        let (id, asof) = (cell.id(), self.asof.clone());
        match self.lookup(cell, &id, desc.clone(), &asof).map_err(|e| engine_error(e, &id))? {
            Lookup::Ready(d) => Ok(d),
            Lookup::Eval(desc) => self.run(cell.clone(), desc, false),
        }
    }

    /// How many cells the request has answered.
    pub(crate) fn answered(&self) -> usize {
        self.done.values().map(HashMap::len).sum()
    }

    /// Drops every answer of the request, to begin afresh as of the same instant.
    pub(crate) fn forget_answers(&mut self) {
        self.done.clear();
        self.slices.clear();
        self.proved.clear();
    }

    /// Begins the walk of a figure's way (SPEC 16.10): until [`Req::end_walk`] the request stores nothing and moves no
    /// check, and of the cells of the functions `below` it learns what they read. `budget` is the walk's.
    pub(crate) fn begin_walk(&mut self, below: Arc<HashSet<String>>, budget: Budget) {
        self.ways = Some(HashMap::new());
        self.below = below;
        self.budget = budget;
    }

    /// Ends the walk. What it signed is not stored, so no answer nor list that cites it stays: the request goes on as one
    /// that has only looked up what is held.
    pub(crate) fn end_walk(&mut self) {
        self.ways = None;
        self.below = Arc::new(HashSet::new());
        let dropped: HashSet<String> = self.fresh.drain(..).map(|f| f.hash).collect();
        self.forget_unwritten();
        if dropped.is_empty() {
            return;
        }
        let made = |a: &Ans| dropped.contains(&a.hash);
        for answers in self.done.values_mut() {
            answers.retain(|_, d| !matches!(&*d, Done::Value(a) if made(a)));
        }
        let cites = |s: &SliceRead| s.members.iter().any(|m| dropped.contains(&m.hash));
        self.slices.retain(|_, s| !cites(s));
        self.to_keep.retain(|(_, s)| !cites(s));
        self.proved.clear();
        self.learned.retain(|e| !matches!(e, Entry::Value(a) if made(a)));
    }

    /// Whether the walk asks for the way of `cell` ([`Req::below`]).
    fn shows(&self, cell: &Cell) -> bool {
        self.ways.is_some() && self.below.contains(&cell.function_name())
    }

    /// What the evaluation of the computed cell `cell` (its id `id`, its descriptor `desc`) reads as of `asof`, while a way
    /// is walked; and whether its body said so in a run of now.
    ///
    /// An answer proved in this request, or held in memory, rests on the inputs it was last proved with, which are those of
    /// today: a version kept because its value came out equal has there what it read then, not what its receipt cites. When
    /// every input has the same value, the body reads the same cells. Where the answer does not say it (a fault was caught,
    /// or there is no value), or with `again`, the body is run once more: nothing is signed for it.
    pub(crate) fn way(
        &mut self,
        cell: &Cell,
        id: &str,
        desc: &Arc<FunctionDescriptor>,
        asof: &str,
        again: bool,
    ) -> Result<(Vec<Passed>, bool), EngineError> {
        let key = (asof.to_string(), id.to_string());
        let run = |req: &mut Self| req.ways.as_mut().and_then(|w| w.remove(&key));
        if let Some(passed) = run(self) {
            return Ok((passed, true));
        }
        let done = self.ask(cell, desc, asof)?;
        if let Some(passed) = run(self) {
            return Ok((passed, true));
        }
        if let (Done::Value(a), false) = (&done, again) {
            if a.listed {
                let passed = a.inputs.iter().map(|u| match u {
                    // Whether it was read by its hash an input does not say: the caller asks `again` where it matters.
                    Use::Cell { id, cell, at, .. } => {
                        Passed::Cell { id: id.clone(), cell: cell.clone(), at: at.clone(), pinned: false }
                    }
                    Use::Slice(s) => Passed::Slice(s.clone()),
                });
                return Ok((passed.collect(), false));
            }
        }
        if let Some(answers) = self.done.get_mut(asof) {
            answers.remove(id);
        }
        let (cell, desc) = (cell.clone(), desc.clone());
        let root = Pend { cell, id: id.to_string(), desc, asof: asof.to_string(), whole: false };
        let ran = self.run_roots(vec![root], true);
        // The answer is the one it had: the run was for what it read.
        self.set_done(asof, id, done);
        ran?;
        Ok((run(self).unwrap_or_default(), true))
    }

    /// The cells of the list `s`, read as of `asof`, with their ids; of the versions of a cell, that cell.
    pub(crate) fn listed_cells(&mut self, s: &Arc<SliceRead>, asof: &str) -> Result<Vec<(String, Cell)>, EngineError> {
        if s.computed {
            return Ok(s.member_ans.iter().map(|a| (a.id.clone(), a.cell.clone())).collect());
        }
        if let Some(cell) = versions_cell(&s.slice) {
            return Ok(vec![(cell.id(), cell)]);
        }
        let mut s = s.clone();
        // Found to stand by its row, no member was read.
        if s.set.is_none() {
            let (Some(desc), Some(spec)) = (self.eng.descriptor_of(&s.fn_hash)?, spec_of(&s.slice)) else {
                return Ok(Vec::new());
            };
            let read = self.slice_at(&s.fn_name, s.slice.clone(), desc, spec, None, asof, false);
            match read.map_err(|e| engine_error(e, &s.entry))? {
                SliceOutcome::Ready(whole) => s = whole,
                _ => return Ok(Vec::new()),
            }
        }
        Ok(members_cells(&s.slice, &s.members))
    }

    /// Notes the members found of a list whose read failed, while a way is walked.
    fn look_at(&mut self, slice: &Slice, members: &[MemberRec]) {
        if self.ways.is_some() {
            self.looked = members_cells(slice, members);
        }
    }

    /// The answer of `cell` as of `asof`, from what is held or worked out.
    pub(crate) fn ask(&mut self, cell: &Cell, desc: &Arc<FunctionDescriptor>, asof: &str) -> Result<Done, EngineError> {
        let id = cell.id();
        match self.lookup(cell, &id, desc.clone(), asof).map_err(|e| engine_error(e, &id))? {
            Lookup::Ready(d) => Ok(d),
            Lookup::Eval(desc) => {
                let root = Pend { cell: cell.clone(), id: id.clone(), desc, asof: asof.to_string(), whole: false };
                self.run_roots(vec![root], false)?;
                self.done_at(asof, &id)
                    .cloned()
                    .ok_or_else(|| EngineError::Runtime { cell_id: id, message: "no answer".into() })
            }
        }
    }

    /// Whether the function `fn_name` means as of `at` is `fn_hash`.
    pub(crate) fn means(&mut self, fn_name: &str, at: &str, fn_hash: &str) -> Result<bool, EngineError> {
        self.resolves_to(fn_name, at, fn_hash).map_err(|e| engine_error(e, fn_name))
    }

    /// Gives the request `budget` for what it does next.
    pub(crate) fn set_budget(&mut self, budget: Budget) {
        self.budget = budget;
    }

    /// The hashes of the receipts it made and has not stored.
    pub(crate) fn unwritten(&self) -> HashSet<String> {
        self.fresh.iter().map(|f| f.hash.clone()).collect()
    }

    /// What a scenario's request found, for [`Req::resume`]; none for any other request.
    pub(crate) fn into_evaluated(self) -> Option<Evaluated> {
        Some(Evaluated { scope: self.scope?, issued: self.issued, done: self.done, slices: self.slices })
    }

    /// A request in the scope of a scenario that was evaluated as of `asof`, with all that was found.
    pub(crate) fn resume(eng: &'e Engine, asof: &str, found: &Evaluated) -> Req<'e> {
        let budget = Budget::with_work(eng.fuel, eng.work_limit);
        let mut req = Req::scoped(eng, asof, &found.issued, found.scope.clone(), &budget);
        // It has not passed the barrier itself.
        req.keeps = false;
        req.done = found.done.clone();
        req.slices = found.slices.clone();
        req
    }

    /// Drops what the request made beside its answers: a request set apart writes none of it.
    pub(crate) fn forget_made(&mut self) {
        self.fresh.clear();
        self.forget_unwritten();
        self.learned.clear();
    }

    /// Drops what the request had still to write or to answer, its receipts left out.
    fn forget_unwritten(&mut self) {
        self.backfill.clear();
        self.moves.clear();
        self.slice_reads.clear();
        self.companions.clear();
    }

    /// Marks the request a current read (CONTRACT-guard-patch G10): it stores as one, whatever its
    /// asof against `issued`.
    pub(crate) fn with_current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    pub(crate) fn new(eng: &'e Engine, asof: &str, issued: &str) -> Req<'e> {
        Req {
            eng,
            asof: asof.to_string(),
            issued: issued.to_string(),
            names: HashMap::new(),
            done: HashMap::new(),
            slices: HashMap::new(),
            fresh: Vec::new(),
            backfill: Vec::new(),
            moves: Vec::new(),
            proved: HashMap::new(),
            waiting: HashMap::new(),
            waiting_given: HashMap::new(),
            unproved: HashMap::new(),
            slice_reads: BTreeMap::new(),
            written: 0,
            stood_again: 0,
            publishers: HashMap::new(),
            learned: Vec::new(),
            budget: Budget::with_work(eng.fuel, eng.work_limit),
            scope: None,
            keeps: false,
            closures: HashMap::new(),
            bound: HashMap::new(),
            stops: HashMap::new(),
            current: false,
            apart: false,
            horizon: None,
            horizon_first: false,
            held_at_instant: false,
            to_keep: Vec::new(),
            through: eng.memo_through(),
            from_memo: HashSet::new(),
            companions: Vec::new(),
            ways: None,
            below: Arc::new(HashSet::new()),
            looked: Vec::new(),
        }
    }

    /// A request in the scope of a scenario, sharing `budget` (a solve's iterations share one).
    pub(crate) fn scoped(eng: &'e Engine, asof: &str, issued: &str, scope: Arc<Scope>, budget: &Budget) -> Req<'e> {
        let mut req = Req::new(eng, asof, issued);
        req.budget = budget.share();
        req.keeps = scope.current;
        req.scope = Some(scope);
        req
    }

    /// A new budget of the engine's fuel and work, for the next of several cells asked in one request.
    pub(crate) fn renew_budget(&mut self) {
        self.budget = Budget::with_work(self.eng.fuel, self.eng.work_limit);
    }

    /// Whether the cell's value may change under the scenario's overrides: a computed cell
    /// whose function reaches a function of a changed cell at any depth, a function a name meant earlier and one read by its
    /// hash included. Such a cell is evaluated in the scope and never answered from the memo
    /// or the store: whether what it was found to rest on is changed does not decide it, since a row that enters a list is
    /// in no receipt. Always false outside a scenario, and for a stored cell (its own override
    /// is the only change it can have).
    fn dependent(&mut self, cell: &Cell, desc: &FunctionDescriptor) -> Result<bool, EvalError> {
        self.reaches(&cell.function_name(), &cell.fn_hash, desc)
    }

    /// [`dependent`](Req::dependent), for every cell of the function `fn_name` at `fn_hash`.
    fn reaches(&mut self, fn_name: &str, fn_hash: &str, desc: &FunctionDescriptor) -> Result<bool, EvalError> {
        let Some(scope) = self.scope.clone() else { return Ok(false) };
        if scope.recalculated {
            return Ok(desc.lang != STORED);
        }
        if desc.lang == STORED || scope.is_empty() {
            return Ok(false);
        }
        let reached = self.closure(fn_name, fn_hash)?;
        Ok(scope.changes_one_of(&reached))
    }

    /// The function names that `fn_name` reaches (itself included), by any function it meant and as `fn_hash`, as of the
    /// request's asof; cached per request.
    fn closure(&mut self, fn_name: &str, fn_hash: &str) -> Result<Arc<HashSet<String>>, EvalError> {
        let key = (fn_name.to_string(), fn_hash.to_string());
        if let Some(c) = self.closures.get(&key) {
            return Ok(c.clone());
        }
        let asof = self.asof.clone();
        // The function itself too: one read by its hash may be bound to the name by no binding known here.
        let names = self.reads_below(fn_name, Some(fn_hash), &asof, |_| false)?.unwrap_or_default();
        let closure = Arc::new(names);
        self.closures.insert(key, closure.clone());
        Ok(closure)
    }

    /// Whether a function read by the name `fn_name` as of `asof` can stop (SPEC 15.12): its body has a `stop`, or it reads
    /// a function that can, by a name (any function bound to it at or before `asof`) or by a pin. Asked only once a member
    /// of a slice has no value, and kept for the request.
    fn can_stop(&mut self, fn_name: &str, asof: &str) -> Result<bool, EvalError> {
        let key = (fn_name.to_string(), asof.to_string());
        if let Some(known) = self.stops.get(&key) {
            return Ok(*known);
        }
        // What another mesh's function reads may not all be known here: it is taken as one that can (SPEC 9.6).
        let can = self.reads_below(fn_name, None, asof, |body| body.is_none_or(|b| b.own))?.is_none();
        self.stops.insert(key, can);
        Ok(can)
    }

    /// The names of what a read by the name `fn_name` as of `asof` may reach at any depth, itself included: by a name, any
    /// function bound to it at or before `asof` (a read as of an earlier time meets one), and by a pin, the function of that
    /// hash; and by the function `pinned`, if any. Each name and each computed function once. `ends` is told what each body
    /// says, or `None` for a function that is not known here, and ends the walk when it says so: then none is given.
    fn reads_below(
        &mut self,
        fn_name: &str,
        pinned: Option<&str>,
        asof: &str,
        ends: impl Fn(Option<&Stopping>) -> bool,
    ) -> Result<Option<HashSet<String>>, EvalError> {
        let mut names: HashSet<String> = HashSet::from([fn_name.to_string()]);
        let mut hashes: HashSet<String> = HashSet::new();
        let mut read = vec![fn_name.to_string()];
        let mut pinned = pinned.map(str::to_string);
        while let Some(name) = read.pop() {
            let mut todo = self.bound_to(&name, asof)?.to_vec();
            todo.extend(pinned.take());
            if todo.is_empty() && host_of(&name) != self.eng.host && ends(None) {
                return Ok(None);
            }
            while let Some(hash) = todo.pop() {
                if !hashes.insert(hash.clone()) {
                    continue;
                }
                let Some(desc) = self.eng.descriptor_of(&hash).map_err(eng_eval)? else {
                    if ends(None) {
                        return Ok(None);
                    }
                    continue;
                };
                if desc.lang == STORED {
                    continue;
                }
                let body = self.eng.stopping(&hash, &desc);
                if ends(Some(&*body)) {
                    return Ok(None);
                }
                todo.extend(body.pinned.iter().cloned());
                read.extend(desc.inputs.iter().filter(|n| names.insert((*n).clone())).cloned());
            }
        }
        Ok(Some(names))
    }

    /// The functions the name `fn_name` was ever bound to at or before `asof` (one query for each in a request).
    fn bound_to(&mut self, fn_name: &str, asof: &str) -> Result<Arc<Vec<String>>, EvalError> {
        let key = (fn_name.to_string(), asof.to_string());
        if let Some(known) = self.bound.get(&key) {
            return Ok(known.clone());
        }
        let found = self.eng.store.bound_functions(fn_name, asof).map_err(store_err("bound_functions"))?;
        let found = Arc::new(found);
        self.bound.insert(key, found.clone());
        Ok(found)
    }

    /// The scenario it evaluates in, if any.
    pub(crate) fn scenario(&self) -> Option<&Scope> {
        self.scope.as_deref()
    }

    /// The answer the scenario itself gives `cell`, its id `id`, as of `asof`: the value it holds there, or that it holds none,
    /// as a withdrawn one. None for a cell the scenario does not change.
    fn scenario_done(&self, cell: &Cell, id: &str, asof: &str) -> Option<Done> {
        let scope = self.scenario()?;
        match scope.value_of(id) {
            Some(value) => Some(Done::Value(self.override_answer(cell, value.clone(), asof))),
            None => scope.empties(id, cell).then_some(Done::NotCovered),
        }
    }

    /// The answer of an overridden cell: its value, unsigned, valid from the asof on.
    fn override_answer(&self, cell: &Cell, value: Scalar, asof: &str) -> Arc<Ans> {
        let id = cell.id();
        Arc::new(Ans {
            hash: scoped_hash(&id, &value),
            id,
            bytes: Arc::new(Vec::new()),
            value,
            tx: MIN_INSTANT.to_string(),
            asof: asof.to_string(),
            licence: self.eng.licence.clone(),
            lo: asof.to_string(),
            hi: None,
            names: Arc::new(Names::new()),
            cell: cell.clone(),
            inputs: Vec::new(),
            caught: Vec::new(),
            memo: false,
            lin: None,
            judged: None,
            listed: true,
        })
    }

    /// The binding `fn_name` has as of `at`, its function hash and when it began (one query
    /// per name and instant per request).
    fn binding(&mut self, fn_name: &str, at: &str) -> Result<Option<(String, String)>, EvalError> {
        Ok(self.binding_ref(fn_name, at)?.clone())
    }

    /// [`binding`](Req::binding), borrowed (no allocation when it is known).
    fn binding_ref(&mut self, fn_name: &str, at: &str) -> Result<&Option<(String, String)>, EvalError> {
        let known = self.names.get(at).is_some_and(|m| m.contains_key(fn_name));
        if !known {
            let b = self
                .eng
                .store
                .resolve_binding(fn_name, at)
                .map_err(store_err("resolve_binding"))?
                .map(|b| (b.fn_hash, b.tx));
            self.names.entry(at.to_string()).or_default().insert(fn_name.to_string(), b);
        }
        Ok(self.names.get(at).and_then(|m| m.get(fn_name)).unwrap_or(&None))
    }

    /// The function hash `fn_name` resolves to as of `at`.
    fn resolve(&mut self, fn_name: &str, at: &str) -> Result<Option<String>, EvalError> {
        Ok(self.binding_ref(fn_name, at)?.as_ref().map(|(h, _)| h.clone()))
    }

    /// Whether `fn_name` resolves to `hash` as of `at`.
    fn resolves_to(&mut self, fn_name: &str, at: &str, hash: &str) -> Result<bool, EvalError> {
        Ok(self.binding_ref(fn_name, at)?.as_ref().is_some_and(|(h, _)| h == hash))
    }

    /// Whether every name of `names` still resolves as recorded, as of `asof` (or its own
    /// transaction time).
    fn names_hold(&mut self, names: &Names, asof: &str) -> Result<bool, EvalError> {
        for ((name, at), hash) in names {
            if !self.resolves_to(name, at.as_deref().unwrap_or(asof), hash)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn set_done(&mut self, asof: &str, id: &str, d: Done) {
        match self.done.get_mut(asof) {
            Some(m) => {
                m.insert(id.to_string(), d);
            }
            None => {
                self.done.entry(asof.to_string()).or_default().insert(id.to_string(), d);
            }
        }
    }

    pub(crate) fn done_at(&self, asof: &str, id: &str) -> Option<&Done> {
        self.done.get(asof).and_then(|m| m.get(id))
    }

    /// A cell's answer as of `asof` if it can be had without evaluating a function.
    fn lookup(
        &mut self,
        cell: &Cell,
        id: &str,
        desc: Arc<FunctionDescriptor>,
        asof: &str,
    ) -> Result<Lookup, EvalError> {
        if let Some(d) = self.done_at(asof, id) {
            return Ok(Lookup::Ready(d.clone()));
        }
        if let Some(d) = self.scenario_done(cell, id, asof) {
            self.set_done(asof, id, d.clone());
            return Ok(Lookup::Ready(d));
        }
        if self.dependent(cell, &desc)? {
            return Ok(Lookup::Eval(desc));
        }
        let kept = match self.apart {
            true => None,
            false if self.shows(cell) => self.memo_hit(id, asof)?.map(Done::Value),
            false => self.memo_done(id, asof)?,
        };
        if let Some(d) = kept {
            if let Done::Value(a) = &d {
                self.from_memo.insert(a.hash.clone());
            }
            self.set_done(asof, id, d.clone());
            return Ok(Lookup::Ready(d));
        }
        if desc.lang == STORED {
            let d = self.stored(cell, id, asof)?;
            self.set_done(asof, id, d.clone());
            return Ok(Lookup::Ready(d));
        }
        Ok(Lookup::Eval(desc))
    }

    /// A memoised answer holding at `asof` whose names still resolve as recorded.
    pub(crate) fn memo_hit(&mut self, id: &str, asof: &str) -> Result<Option<Arc<Ans>>, EvalError> {
        let Some(a) = self.eng.memo.get(id, asof) else { return Ok(None) };
        if !self.names_hold(&a.names, asof)? {
            return Ok(None);
        }
        // A publisher's declaration may have gone, or come, since the licence was judged: judged again.
        if a.judged.is_some() && self.judged(&a.licence, &a.names, a.lin.as_ref(), &a.cell)? != a.judged {
            self.eng.memo.drop_cell(id);
            return Ok(None);
        }
        Ok(Some(a))
    }

    /// What a computed answer's licence was judged by, when it is not an open one: the latest validation of the key
    /// documents of the publishers of `cell`, of the functions it rests on (`names`) and of its lineage `lin` (a pinned
    /// function has no name there), whose declarations a restricted licence needs (SPEC 8.5). One store read for each host
    /// in a request; none for an open licence.
    fn judged(
        &mut self,
        licence: &str,
        names: &Names,
        lin: Option<&Lin>,
        cell: &Cell,
    ) -> Result<Option<String>, EvalError> {
        if is_open(licence) {
            return Ok(None);
        }
        let mut latest = String::new();
        let hosts = lin.into_iter().flat_map(|l| l.hosts.iter().map(String::as_str));
        for ns in names.keys().map(|(n, _)| n.as_str()).chain(hosts).chain([cell.ns.as_str()]) {
            let (_, at) = self.publisher(ns)?;
            if at > latest {
                latest = at;
            }
        }
        Ok(Some(latest))
    }

    /// A memoised fault holding at `asof` whose names still resolve as recorded.
    fn memo_fault_hit(&mut self, id: &str, asof: &str) -> Result<Option<Arc<FaultAns>>, EvalError> {
        let Some(f) = self.eng.memo.get_fault(id, asof) else { return Ok(None) };
        if !self.names_hold(&f.names, asof)? {
            return Ok(None);
        }
        Ok(Some(f))
    }

    /// The memoised answer of a cell as of `asof` (a value or a fault), if any.
    pub(crate) fn memo_done(&mut self, id: &str, asof: &str) -> Result<Option<Done>, EvalError> {
        if let Some(a) = self.memo_hit(id, asof)? {
            return Ok(Some(Done::Value(a)));
        }
        Ok(self.memo_fault_hit(id, asof)?.map(Done::Fault))
    }

    /// The request's asof.
    pub(crate) fn asof(&self) -> String {
        self.asof.clone()
    }

    /// A stored cell's answer: the version answering as of `asof`.
    pub(crate) fn stored(&mut self, cell: &Cell, id: &str, asof: &str) -> Result<Done, EvalError> {
        let found = self.eng.store.stored_asof_with_receipt(id, asof).map_err(store_err("stored_asof"))?;
        let Some((v, bytes)) = found else { return Ok(Done::NotCovered) };
        if v.withdrawn {
            // The null version: no value, so no `Receipt`, and nothing the memo keeps (the
            // next read asks the store again, and sees a later version as soon as it is stored).
            let w = parse_withdrawal(&v.receipt_hash, &bytes).map_err(EvalError::Store)?;
            return Ok(Done::Withdrawn(Arc::new(w)));
        }
        let p = match self.apart {
            // Hashed again: the parsed receipts are found by hash alone.
            true => Arc::new(parse_stored(&v.receipt_hash, &bytes).map_err(EvalError::Store)?),
            false => self.eng.parsed(&v.receipt_hash, &bytes).map_err(EvalError::Store)?,
        };
        // The version answers from its asof (never earlier than its tx) until a version later
        // by tx answers: from that one's asof. Only the memo needs to know.
        // The memo's bound: the first version the store recorded after this one (one row, G9), from
        // the time it answers: the later of its asof and its recording (review item 7).
        // The least start of the versions recorded after this one (decided 27 Nov, A1): one row.
        let hi = if self.eng.memo.enabled() {
            self.eng.store.later_bound(id, &v.recorded).map_err(store_err("later_bound"))?
        } else {
            None
        };
        let r = &p.receipt;
        // The answer holds from the later of its asof and its recording (review item 1).
        let lo = std::cmp::max(r.asof().to_string(), v.recorded.clone());
        let a = Arc::new(Ans {
            id: id.to_string(),
            hash: v.receipt_hash.clone(),
            bytes: p.bytes.clone(),
            value: r.value().clone(),
            tx: r.tx().to_string(),
            asof: r.asof().to_string(),
            licence: r.licence().to_string(),
            lo,
            hi,
            names: Arc::new(Names::new()),
            cell: cell.clone(),
            inputs: Vec::new(),
            caught: Vec::new(),
            memo: true,
            lin: Some(Lin { fns: BTreeSet::from([cell.fn_hash.clone()]), hosts: BTreeSet::from([host_of(&cell.ns)]) }),
            judged: None,
            listed: true,
        });
        self.learned.push(Entry::Value(a.clone()));
        Ok(Done::Value(a))
    }

    /// Answers `cell` (a computed cell with descriptor `desc`) as of the request's asof: its
    /// frames run as one root, and the roots they split off run first (see
    /// [`run_roots`](Req::run_roots)).
    pub(crate) fn run(
        &mut self,
        cell: Cell,
        desc: Arc<FunctionDescriptor>,
        unsigned: bool,
    ) -> Result<Done, EngineError> {
        let id = cell.id();
        let asof = self.asof.clone();
        self.run_roots(vec![Pend { cell, id: id.clone(), desc, asof: asof.clone(), whole: false }], unsigned)?;
        self.done_at(&asof, &id)
            .cloned()
            .ok_or_else(|| EngineError::Runtime { cell_id: id, message: "no answer".into() })
    }

    /// Answers the cells the runtimes said their evaluations also computed
    /// ([`also_computed`](crate::also_computed)), each as a root of its own with a budget of its own (as a
    /// request of its own would have), at the asof the evaluation was made at, so they read what it read: the
    /// slices this request read are read once. A cell already answered is skipped; the first that fails ends
    /// them (the cell asked for is answered already; the rest are answered when asked). Since 0.8.1.
    pub(crate) fn run_companions(&mut self) {
        while !self.companions.is_empty() {
            let list = std::mem::take(&mut self.companions);
            for p in list {
                if self.done_at(&p.asof, &p.id).is_some() {
                    continue;
                }
                self.renew_budget();
                if self.run_roots(vec![p], false).is_err() {
                    self.companions.clear();
                    return;
                }
            }
        }
    }

    /// Runs the roots, the last first. A root whose frames would pass the depth limit is set
    /// aside, and the pending cell that did not fit becomes a root of its own, run first
    /// (trampolining, Build 2 E4). Nothing is lost: the answers the set-aside frames finished
    /// are in the request, and the root runs again and finds them. Fuel and work are charged
    /// throughout, so an unbounded recursion ends in `BudgetExceeded` or `WorkExceeded`.
    fn run_roots(&mut self, mut roots: Vec<Pend>, unsigned: bool) -> Result<(), EngineError> {
        while let Some(root) = roots.last().cloned() {
            if self.done_at(&root.asof, &root.id).is_some() {
                roots.pop();
                continue;
            }
            let top = unsigned && roots.len() == 1;
            match self.run_stack(root, top)? {
                Ended::Done => {
                    roots.pop();
                }
                Ended::Split(p) => roots.push(p),
            }
        }
        Ok(())
    }

    /// One root's frames, from the root to its answer on an explicit stack. Instead of pushing
    /// a frame past the depth limit it returns [`Ended::Split`] with the pending cell: the
    /// frames are dropped, and their suspended attempts' fuel released.
    fn run_stack(&mut self, root: Pend, unsigned: bool) -> Result<Ended, EngineError> {
        let key = |asof: &str, id: &str| format!("{asof} {id}");
        let state = if unsigned { State::Eval { cand: None } } else { State::Start };
        let mut stack = vec![Frame {
            cell: root.cell,
            id: root.id.clone(),
            asof: root.asof.clone(),
            desc: root.desc,
            state,
            unsigned,
            pending: Vec::new(),
            prove: false,
            proving: false,
            floor: 0,
            seq0: None,
            unchecked: false,
            held: None,
        }];
        let mut on_stack: HashSet<String> = HashSet::from([key(&root.asof, &root.id)]);
        loop {
            let depth = stack.len();
            let Some(top) = stack.last_mut() else { return Ok(Ended::Done) };
            if let Some(p) = top.pending.pop() {
                if self.done_at(&p.asof, &p.id).is_some() {
                    continue;
                }
                let prove = top.prove || top.proving;
                // Neither a cycle nor the depth nor the cost of what may not be wanted any more is the question's.
                if prove
                    && (self.is_unproved(&p)
                        || on_stack.contains(&key(&p.asof, &p.id))
                        || depth >= self.eng.depth_limit
                        || self.budget.past_half_work())
                {
                    top.pending.clear();
                    self.unproved.entry(p.asof).or_default().insert(p.id);
                    continue;
                }
                if on_stack.contains(&key(&p.asof, &p.id)) {
                    // The path: the frames from the cell that reappeared, then it again.
                    let at = stack.iter().position(|f| f.id == p.id && f.asof == p.asof).unwrap_or(0);
                    let mut path: Vec<String> = stack[at..].iter().map(|f| canonical_call(&f.cell)).collect();
                    path.push(canonical_call(&p.cell));
                    return Err(EngineError::Cycle { path });
                }
                if stack.len() >= self.eng.depth_limit {
                    for f in &stack {
                        self.budget.release(f.floor);
                    }
                    return Ok(Ended::Split(p));
                }
                on_stack.insert(key(&p.asof, &p.id));
                stack.push(Frame {
                    cell: p.cell,
                    id: p.id,
                    asof: p.asof,
                    desc: p.desc,
                    state: State::Start,
                    unsigned: false,
                    pending: Vec::new(),
                    prove,
                    proving: false,
                    floor: 0,
                    seq0: None,
                    unchecked: false,
                    held: None,
                });
                continue;
            }
            let evaluating = matches!(top.state, State::Eval { .. });
            let step = match (top.prove, evaluating) {
                (false, _) => self.step_frame(top)?,
                (true, true) => Step::Unproved,
                (true, false) => match self.step_frame(top) {
                    Ok(Step::Push(list) | Step::Prove(list)) if list.iter().any(|p| self.is_unproved(p)) => {
                        Step::Unproved
                    }
                    Ok(step) => step,
                    Err(_) => Step::Unproved,
                },
            };
            match step {
                Step::Again => {}
                Step::Done(d) => {
                    if let Some(f) = stack.pop() {
                        on_stack.remove(&key(&f.asof, &f.id));
                        match &d {
                            Done::Value(a) => self.learned.push(Entry::Value(a.clone())),
                            // A member without a value ends a computed slice's read: the members
                            // after it (in key order) are not evaluated, unless the slice is looked
                            // through whole and this one did not stop.
                            _ => {
                                let mut stopped = false;
                                if let Done::Fault(fa) = &d {
                                    stopped = fa.stop.is_some();
                                    self.learned.push(Entry::Fault(fa.clone()));
                                }
                                if let Some(parent) = stack.last_mut() {
                                    if stopped || !parent.pending.last().is_some_and(|p| p.whole) {
                                        parent.pending.clear();
                                    }
                                }
                            }
                        }
                        self.set_done(&f.asof, &f.id, d);
                    }
                }
                Step::Push(mut list) => {
                    list.reverse();
                    if let Some(top) = stack.last_mut() {
                        top.pending = list;
                        top.proving = false;
                    }
                }
                Step::Prove(mut list) => {
                    list.reverse();
                    if let Some(top) = stack.last_mut() {
                        top.pending = list;
                        top.proving = true;
                    }
                }
                Step::Unproved => {
                    if let Some(f) = stack.pop() {
                        on_stack.remove(&key(&f.asof, &f.id));
                        self.unproved.entry(f.asof).or_default().insert(f.id);
                        // One is enough: what read it is not proved either.
                        if let Some(parent) = stack.last_mut() {
                            parent.pending.clear();
                        }
                    }
                }
            }
        }
    }

    /// One step of a frame.
    fn step_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        match f.state {
            State::Start => self.start_frame(f),
            State::Recheck { .. } => self.recheck_frame(f),
            State::FromStore => self.store_frame(f),
            State::Validate { .. } => self.validate_frame(f),
            State::Eval { .. } => self.eval_frame(f),
        }
    }

    /// Whether the request tried to prove the cell and could not.
    fn is_unproved(&self, p: &Pend) -> bool {
        self.unproved.get(&p.asof).is_some_and(|ids| ids.contains(&p.id))
    }

    /// A scenario's answer for `cell` (its descriptor `desc`) as of the request's asof. Before
    /// the cell runs, the dependent cells below it are evaluated in dependency order (from the
    /// receipts of its latest computed version), so that it reads them without suspending.
    pub(crate) fn scope_run(&mut self, cell: Cell, desc: Arc<FunctionDescriptor>) -> Result<Done, EngineError> {
        let id = cell.id();
        let asof = self.asof.clone();
        // Another cell of the request may have needed it already.
        if let Some(d) = self.done_at(&asof, &id) {
            return Ok(d.clone());
        }
        for p in self.scope_order(&cell)? {
            // A changed cell's answer is the scenario's, given by `lookup` (not evaluated here).
            if self.done_at(&p.asof, &p.id).is_some() || self.scenario_done(&p.cell, &p.id, &p.asof).is_some() {
                continue;
            }
            // A cycle here is an artifact of the order (the receipts were made at other
            // instants): the cell is then run as it is, and reports the cycle if it has one.
            match self.run_roots(vec![p], false) {
                Ok(()) | Err(EngineError::Cycle { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        match self.lookup(&cell, &id, desc.clone(), &asof).map_err(|e| engine_error(e, &id))? {
            Lookup::Ready(d) => Ok(d),
            Lookup::Eval(desc) => self.run(cell, desc, false),
        }
    }

    /// The dependent computed cells in the lineage of `top`'s latest computed version, inputs
    /// first (a post-order walk of the receipts, which are acyclic). Only an order: a cell left
    /// out of it is evaluated when its reader asks for it.
    fn scope_order(&mut self, top: &Cell) -> Result<Vec<Pend>, EngineError> {
        let asof = self.asof.clone();
        let Some((v, bytes)) = self
            .eng
            .store
            .computed_asof_with_receipt(&top.id(), &asof)
            .map_err(|e| StoreError::new("computed_asof", e))?
        else {
            return Ok(Vec::new());
        };
        let root = self.eng.parsed(&v.receipt_hash, &bytes)?;
        let mut seen: HashSet<String> = HashSet::from([top.id()]);
        let mut out = Vec::new();
        let mut lists: HashMap<String, Vec<Arc<Child>>> = HashMap::new();
        let mut stack: Vec<(Arc<Child>, bool)> = Vec::new();
        self.scope_children(&root, &mut lists, &mut stack)?;
        while let Some((c, expanded)) = stack.pop() {
            if expanded {
                let cell = c.receipt.receipt.cell().clone();
                out.push(Pend { cell, id: c.id.clone(), desc: c.desc.clone(), asof: asof.clone(), whole: false });
                continue;
            }
            // One answered for another cell of the request needs nothing below it.
            if !seen.insert(c.id.clone()) || self.done_at(&asof, &c.id).is_some() {
                continue;
            }
            stack.push((c.clone(), true));
            self.scope_children(&c.receipt, &mut lists, &mut stack)?;
        }
        Ok(out)
    }

    /// Puts on `stack` the dependent computed cells among what `r` reads: its inputs, and the members of the slices it
    /// cites. The members of a function that reaches no override (a stored one always) are none of them, and are not
    /// listed; those of another slice are listed once for each entry (`lists`), however many receipts cite it.
    fn scope_children(
        &mut self,
        r: &Parsed,
        lists: &mut HashMap<String, Vec<Arc<Child>>>,
        stack: &mut Vec<(Arc<Child>, bool)>,
    ) -> Result<(), EngineError> {
        for entry in r.receipt.inputs() {
            if !entry.starts_with("slice:") {
                stack.extend(self.scope_child(entry)?.map(|c| (c, false)));
                continue;
            }
            if !lists.contains_key(entry) {
                let mut found = Vec::new();
                for h in self.scope_members(entry)? {
                    found.extend(self.scope_child(&h)?);
                }
                lists.insert(entry.clone(), found);
            }
            stack.extend(lists[entry].iter().map(|c| (c.clone(), false)));
        }
        Ok(())
    }

    /// The receipts of the members of the slice `entry`, when its function reaches an override; else none.
    fn scope_members(&mut self, entry: &str) -> Result<Vec<String>, EngineError> {
        // The row says which slice it is, without its members (a store before 0.6.5 has the manifest alone).
        if let Some(row) = self.member_set(entry)? {
            let slice = Slice::from_json(&row.slice).map_err(EngineError::Invalid)?;
            if !self.scope_lists(&slice)? {
                return Ok(Vec::new());
            }
        }
        let Some(bytes) = self.eng.manifest_bytes(entry)? else { return Ok(Vec::new()) };
        let m = Manifest::from_json(&bytes).map_err(EngineError::Invalid)?;
        Ok(if self.scope_lists(m.slice())? { m.members().to_vec() } else { Vec::new() })
    }

    /// Whether the members of `slice` are dependent computed cells.
    fn scope_lists(&mut self, slice: &Slice) -> Result<bool, EngineError> {
        let Some(d) = self.eng.descriptor_of(slice.fn_hash())? else { return Ok(false) };
        let name = slice.function_name();
        self.reaches(&name, slice.fn_hash(), &d).map_err(|e| engine_error(e, slice.id()))
    }

    /// The cell of the receipt `hash`, when it is a dependent computed one.
    fn scope_child(&mut self, hash: &str) -> Result<Option<Arc<Child>>, EngineError> {
        let Some(receipt) = self.receipt(hash)? else { return Ok(None) };
        let cell = receipt.receipt.cell();
        let Some(desc) = self.eng.descriptor_of(&cell.fn_hash)? else { return Ok(None) };
        let id = cell.id();
        let dependent = self.dependent(cell, &desc).map_err(|e| engine_error(e, &id))?;
        Ok(dependent.then(|| Arc::new(Child { receipt, id, desc })))
    }

    /// A dropped answer to recheck, if the memo has one holding at the asof.
    fn start_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        if self.dependent(&f.cell, &f.desc).map_err(|e| engine_error(e, &f.id))? {
            f.state = State::Eval { cand: None };
            return Ok(Step::Again);
        }
        let dropped = if self.apart { None } else { self.eng.memo.stale(&f.id, &f.asof) };
        f.state = match dropped {
            Some(ans) => State::Recheck { ans, idx: 0, read: Vec::new(), names: Names::new() },
            None => State::FromStore,
        };
        Ok(Step::Again)
    }

    /// Rechecks a dropped answer as a version is validated (same receipt or value from each
    /// input it rested on, names resolving the same), from memory: no store query unless an
    /// input needs one. Differing: the store's version is looked at as usual.
    fn recheck_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        self.early_horizon()?;
        let State::Recheck { ans, idx, read, names } = &mut f.state else { return Ok(Step::Again) };
        let ans = ans.clone();
        let asof = f.asof.clone();
        while let Some(u) = ans.inputs.get(*idx) {
            let check = match u {
                Use::Cell { id, cell, hash, value, at } => {
                    // By the names the answer recorded, not by its receipt's asof: a version kept across a change may rest on
                    // a function bound to the name only since, and that asof would make its read a pinned one.
                    let named = ans.names.get(&(cell.function_name(), None)) == Some(&cell.fn_hash);
                    self.check_use(cell, id, hash, value, at.as_deref(), &asof, ReadBy::Known { named })?
                }
                Use::Slice(old) => {
                    let old_members: Vec<(String, Scalar)> =
                        old.members.iter().map(|m| (m.id.clone(), m.value.clone())).collect();
                    {
                        let given = old.given_cells();
                        self.check_slice(&old.entry, &old.slice, given.as_ref(), Some(&old_members), &asof)?
                    }
                }
            };
            match check {
                Check::Same(rd, name, hash) => {
                    read.push(rd);
                    if let Some(name) = name {
                        names.insert(name, hash);
                    }
                    *idx += 1;
                }
                Check::Pending(list) => return Ok(Step::Push(list)),
                Check::Prove(list) => return Ok(Step::Prove(list)),
                Check::Differs => {
                    f.state = State::FromStore;
                    return Ok(Step::Again);
                }
            }
        }
        let read = std::mem::take(read);
        let names = std::mem::take(names);
        // Licence inheritance (SPEC 8.5): kept only while the rule allows its licence. Its inputs did not change when they
        // are those it last stood on, which need not be those its receipt cites.
        let parsed = self.eng.parsed(&ans.hash, &ans.bytes)?;
        let unchanged = ans.inputs.len() == read.len()
            && ans.inputs.iter().zip(&read).all(|(u, now)| match u {
                Use::Cell { hash, .. } => hash == now.entry(),
                Use::Slice(s) => s.entry == now.entry(),
            });
        if !self.reusable(f, &read, &parsed.receipt, unchanged)? {
            f.state = State::FromStore;
            return Ok(Step::Again);
        }
        let mut facts = self.facts(&read, names);
        count_publisher(&mut facts.lin, &f.cell, &ans.licence);
        // By the lineage the answer will carry: an asof-dependent one has none.
        let lin = facts.lin.as_ref().filter(|_| !self.eng.asof_dependent(&f.cell.fn_hash, &f.desc));
        let judged = self.judged(&ans.licence, &facts.names, lin, &f.cell).map_err(|e| engine_error(e, &f.id))?;
        Ok(Step::Done(Done::Value(self.kept(
            f,
            facts,
            &ans.hash,
            &ans.bytes,
            &ans.value,
            (&ans.tx, &ans.asof),
            &ans.licence,
            judged,
        ))))
    }

    /// The answer of a version kept: rechecked or validated.
    #[allow(clippy::too_many_arguments)]
    fn kept(
        &self,
        f: &Frame,
        facts: Facts,
        hash: &str,
        bytes: &Arc<Vec<u8>>,
        value: &Scalar,
        (tx, asof): (&str, &str),
        licence: &str,
        judged: Option<String>,
    ) -> Arc<Ans> {
        let (lo, hi) = if self.asof_dependent(f) {
            (f.asof.clone(), Some(just_after(&f.asof)))
        } else {
            (facts.lo.as_str().max(asof).to_string(), facts.hi.clone())
        };
        Arc::new(Ans {
            id: f.id.clone(),
            hash: hash.to_string(),
            bytes: bytes.clone(),
            value: value.clone(),
            tx: tx.to_string(),
            asof: asof.to_string(),
            licence: licence.to_string(),
            lo,
            hi,
            names: facts.names,
            cell: f.cell.clone(),
            inputs: facts.inputs,
            caught: Vec::new(),
            memo: facts.memo,
            // An asof-dependent answer is not judged by a lineage check: its readers walk it.
            lin: if self.asof_dependent(f) { None } else { facts.lin },
            judged,
            listed: true,
        })
    }

    /// Whether the frame's function is declared asof-dependent by its runtime.
    fn asof_dependent(&self, f: &Frame) -> bool {
        self.eng.asof_dependent(&f.cell.fn_hash, &f.desc)
    }

    /// The store's computed version answering as of the asof, to validate; else evaluate.
    /// An asof-dependent function's version is reused only as of its own asof.
    fn store_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        // The version answering as of the asof and its check, in one statement (store 0.7.4); a store without
        // checks answers with the version alone (the walk judges it).
        let (version, check, bytes) = match self.eng.store.held_check(&f.id, &f.asof) {
            Ok(Some((v, check))) => {
                let bytes = self
                    .eng
                    .store
                    .receipt(&v.receipt_hash)
                    .ok_or_else(|| {
                        StoreError::new(
                            "receipt",
                            datumesh_store::Error::NotFound { what: "receipt", key: v.receipt_hash.clone() },
                        )
                    })?
                    .into_owned();
                (Some(v), check, bytes)
            }
            Ok(None) => (None, None, Vec::new()),
            Err(datumesh_store::Error::Unsupported(_)) => {
                let found = self
                    .eng
                    .store
                    .computed_asof_with_receipt(&f.id, &f.asof)
                    .map_err(|e| StoreError::new("computed_asof", e))?;
                match found {
                    Some((v, bytes)) => (Some(v), None, bytes.into_owned()),
                    None => (None, None, Vec::new()),
                }
            }
            Err(e) => return Err(StoreError::new("held_check", e).into()),
        };
        f.unchecked = version.is_some() && check.is_none();
        f.held = check.clone();
        f.state = match version {
            Some(v) => {
                let cand = self.eng.parsed(&v.receipt_hash, &bytes)?;
                if self.asof_dependent(f) && cand.receipt.asof() != f.asof {
                    State::Eval { cand: None }
                } else {
                    if let Some(row) = check.as_ref().filter(|_| !self.shows(&f.cell)) {
                        if let Some(a) = self.held_ans(f, &cand, row)? {
                            return Ok(Step::Done(Done::Value(a)));
                        }
                    }
                    if self.scope.is_none() && self.current && f.seq0.is_none() {
                        f.seq0 = self.horizon()?;
                    }
                    State::Validate { cand, idx: 0, read: Vec::new(), names: Names::new() }
                }
            }
            None => State::Eval { cand: None },
        };
        Ok(Step::Again)
    }

    /// Takes the horizon before a check of inputs that may lead to an evaluation, so that the lists read can be kept
    /// (see [`Req::stands`]).
    fn early_horizon(&mut self) -> Result<(), EngineError> {
        if self.scope.is_none() && self.through.is_some() && self.eng.memo.keeps_lists() {
            self.horizon()?;
        }
        Ok(())
    }

    /// The order number horizon of the store (see [`Frame::seq0`]); none when the store has no
    /// horizon (a store before 0.7.4).
    fn horizon(&mut self) -> Result<Option<i64>, EngineError> {
        if let Some(h) = self.horizon {
            return Ok(h);
        }
        let h = match self.eng.store.seq_horizon() {
            // Never above what the memo knew when the request began (since 0.8.1): an answer the
            // request took from the memo may predate a version above that.
            Ok(h) => Some(self.through.map_or(h, |t| h.min(t))),
            Err(datumesh_store::Error::Unsupported(_)) => None,
            Err(e) => return Err(StoreError::new("seq_horizon", e).into()),
        };
        self.horizon = Some(h);
        self.horizon_first = self.done.values().all(HashMap::is_empty);
        Ok(h)
    }

    /// The held answer of the stored computed version `v` (its receipt `cand`), when its lineage check
    /// (migration 21) finds it fresh with no walk. CONTRACT-freshness-walk section 2: the version is fresh
    /// when no function, name binding or host of its lineage has moved since the check's point, and its
    /// direct inputs' licences still entitle it. A current read (as of the moment) uses the last check;
    /// a read as of an instant before that check, or one of the past, uses the version's born values.
    /// The check and the high-water are read as of the asof: a write recorded later than the check, or
    /// later in order, is not in the check, so the walk decides. Nothing is stored. `None`: walk it.
    ///
    /// Since 0.8.1 the check is not taken on its word alone: each direct input the receipt cites must
    /// still be its input's version as of the asof, unless the version answering now was recorded after
    /// the computation began ([`Req::inputs_hold`]). A check written by a process whose memo held an input
    /// another process had replaced (engine 0.8.0 and earlier) is so found stale, whatever its order
    /// numbers say, and the walk computes the cell again.
    fn held_ans(
        &mut self,
        f: &Frame,
        cand: &Parsed,
        row: &datumesh_store::CheckRow,
    ) -> Result<Option<Arc<Ans>>, EngineError> {
        if self.scope.is_some() || self.asof_dependent(f) {
            return Ok(None);
        }
        if !self.row_fresh(&f.asof, row)? {
            return Ok(None);
        }
        if !self.inputs_hold(&f.asof, cand, row)? {
            return Ok(None);
        }
        let r = &cand.receipt;
        if !self.entitled_with(f, &row.lineage.input_licences, r)? {
            return Ok(None);
        }
        let names: Names =
            row.lineage.names.iter().zip(&row.lineage.name_fns).map(|(n, h)| ((n.clone(), None), h.clone())).collect();
        let lin =
            Lin { fns: row.lineage.fns.iter().cloned().collect(), hosts: row.lineage.hosts.iter().cloned().collect() };
        // Judged by the versions recorded up to the asof: one after it, stored already, ends the answer, and nobody asked for
        // one. Judged as a current read is, there is none that the check has not seen.
        self.held_at_instant |= !(self.current && f.asof.as_str() >= row.checked_recorded.as_str());
        // Not memoised: its inputs are not listed (the memo's dependents index takes them from them), so an
        // answer resting on it is not memoised either.
        Ok(Some(Arc::new(Ans {
            id: f.id.clone(),
            hash: r.hash().to_string(),
            bytes: cand.bytes.clone(),
            value: r.value().clone(),
            tx: r.tx().to_string(),
            asof: r.asof().to_string(),
            licence: r.licence().to_string(),
            lo: r.asof().to_string(),
            hi: None,
            names: Arc::new(names),
            cell: f.cell.clone(),
            inputs: Vec::new(),
            caught: Vec::new(),
            memo: false,
            lin: Some(lin),
            judged: None,
            listed: false,
        })))
    }

    /// Whether the lineage check `row` of a computed version finds it fresh as of `asof`: no function,
    /// or host of its lineage moved since the check's point, and its names resolve as they did (see
    /// [`Req::held_ans`]). One statement ([`datumesh_store::Store::standing`]); a store without it answers no.
    fn row_fresh(&mut self, asof: &str, row: &datumesh_store::CheckRow) -> Result<bool, EngineError> {
        let moved = asof >= row.checked_recorded.as_str();
        let (seq, rec) = if moved {
            (row.checked_seq, row.checked_recorded.as_str())
        } else {
            (row.born_seq, row.born_recorded.as_str())
        };
        // The current high-water is read from the function table; an instant reads the versions it saw.
        let current = moved && self.current;
        // The names by what they resolve to, not by when they were bound: a store without a recording clock records a
        // binding at its own time, so a definition of the past stored after the check carries an earlier time.
        let (hw, names) = match self.eng.store.standing(&row.lineage, asof, current) {
            Ok(standing) => standing,
            Err(datumesh_store::Error::Unsupported(_)) => return Ok(false),
            Err(e) => return Err(StoreError::new("standing", e).into()),
        };
        Ok(names && hw.fn_seq <= seq && (current || hw.fn_recorded.as_str() <= rec) && hw.host_at.as_str() <= rec)
    }

    /// Whether every direct input the receipt `cand` cites still stands as of `asof`, for a version
    /// whose lineage check `row` found it fresh (since 0.8.1, the stale read of 0.7.0). An input stands
    /// when it is still its cell's version as of the asof, or when the version answering now was
    /// recorded after the computation began (its order number above `born_seq`): such a change is the
    /// lineage check's to judge, and early cutoff may have kept the version across it. An input
    /// replaced by a version that was already in the store when the computation began was not read
    /// from the store: the computation took it from a memo that did not know of the change.
    ///
    /// - A stored input: its version as of the asof (one statement).
    /// - A computed input: its computed version as of the asof and that version's own lineage check,
    ///   which must find it fresh too (two statements). A computed version records no order number;
    ///   another version answering stands when its check was born after this one's.
    /// - A slice is not looked into: its lineage check judges it (early cutoff keeps a version across a
    ///   change of members, and a row a recheck backfills is born after that change).
    ///
    /// A stored input replaced by a version of the same value stands too (a recheck that kept the
    /// version and backfilled its row is born after the correction). A version without a row that a
    /// recheck kept by early cutoff across a change of a stored input's value is walked on each read
    /// in a fresh engine (it cannot be told from a stale one by its row).
    ///
    /// The cost is bounded by the number of direct inputs, not by the depth or the width of the
    /// lineage. A receipt or descriptor that cannot be read answers no (the walk decides).
    fn inputs_hold(&mut self, asof: &str, cand: &Parsed, row: &datumesh_store::CheckRow) -> Result<bool, EngineError> {
        let born = row.born_seq;
        let inputs: Vec<String> = cand.receipt.inputs().to_vec();
        for h in &inputs {
            if h.starts_with("slice:") {
                // A slice is judged by the lineage check alone: early cutoff keeps a version across a change of
                // its members, and a check row written by a recheck (a backfill) is born after that change, so
                // order numbers cannot tell a stale read from a kept one without reading the members.
                continue;
            }
            let Some(input) = self.receipt(h)? else { return Ok(false) };
            let cell = input.receipt.cell().clone();
            let id = cell.id();
            let Some(desc) = self.eng.descriptor_of(&cell.fn_hash)? else { return Ok(false) };
            if desc.lang == STORED {
                let found = self
                    .eng
                    .store
                    .stored_asof_with_receipt(&id, asof)
                    .map_err(|e| StoreError::new("stored_asof", e))?;
                match found {
                    Some((v, _)) if v.receipt_hash == *h || v.seq > born => {}
                    // A correction to the same value (a recheck that kept the version may be born after it).
                    Some((v, bytes)) if !v.withdrawn => {
                        if self.eng.parsed(&v.receipt_hash, &bytes)?.receipt.value() != input.receipt.value() {
                            return Ok(false);
                        }
                    }
                    _ => return Ok(false),
                }
                continue;
            }
            match self.eng.store.held_check(&id, asof) {
                Ok(Some((v, Some(check)))) if v.receipt_hash == *h => {
                    if !self.row_fresh(asof, &check)? {
                        return Ok(false);
                    }
                }
                Ok(Some((_, Some(check)))) if check.born_seq > born => {}
                Ok(_) | Err(datumesh_store::Error::Unsupported(_)) => return Ok(false),
                Err(e) => return Err(StoreError::new("held_check", e).into()),
            }
        }
        Ok(true)
    }

    /// Keeps the lineage check of the stored version `r`, which frame `f` found to stand (it validated, or early cutoff
    /// kept it): only for a current read, and never where the answer is known to hold only until a later time
    /// ([`Req::holds_until`], asked by the caller).
    ///
    /// The check is moved to the frame's horizon only with everything this proof rested on. A version kept because its
    /// value came out equal keeps the receipt of the inputs it was first computed from, though it now rests on others
    /// (`if a then b else c`, `a` changed, `b` and `c` equal): moved with the lineage it was born with, the check would not
    /// see a change of the new inputs, and the version, and every version above it, would be served for good. What the
    /// check does not name is added to it ([`datumesh_store::CheckMove::widen`]). A store that cannot leaves the check as
    /// it is: what changed keeps it from being fresh, so later requests walk, which is right however often.
    ///
    /// A version without a check gets the one the computation would have written ([`Req::check_for`]), by the flush.
    ///
    /// Gives whether a check is to be written.
    fn keep_check(
        &mut self,
        f: &Frame,
        r: &datumesh_core::Receipt,
        facts: &Facts,
        licences: &[String],
        dependent: bool,
    ) -> Result<bool, EngineError> {
        if !self.current || self.scope.is_some() || self.apart || self.ways.is_some() {
            return Ok(false);
        }
        let Some(check) = Self::check_for(f, facts.lin.as_ref(), &facts.names, licences, dependent, false) else {
            return Ok(false);
        };
        let Some(held) = &f.held else {
            if f.unchecked {
                self.backfill.push(Backfill {
                    cell_id: f.id.clone(),
                    tx: r.tx().to_string(),
                    hash: r.hash().to_string(),
                    check,
                });
            }
            return Ok(f.unchecked);
        };
        let (lineage, seq, at) = check;
        self.moves.push(Moved {
            cell_id: f.id.clone(),
            tx: r.tx().to_string(),
            asof: r.asof().to_string(),
            read: (held.checked_seq, held.checked_recorded.clone()),
            checked: (seq, at),
            lineage: (!names_all(&held.lineage, &lineage)).then_some(lineage),
        });
        if self.moves.len() >= VERSIONS_AT_ONCE {
            self.write_moves()?;
        }
        Ok(true)
    }

    /// Writes the checks to move, together: a commit for each figure proved again cost more than the proof. What was
    /// proved holds whatever becomes of the request, so one that ends in an error writes them too.
    pub(crate) fn write_moves(&mut self) -> Result<(), EngineError> {
        let moves = std::mem::take(&mut self.moves);
        for chunk in moves.chunks(VERSIONS_AT_ONCE) {
            let items: Vec<datumesh_store::CheckMove<'_>> = chunk
                .iter()
                .map(|m| {
                    let (read, checked) = ((m.read.0, m.read.1.as_str()), (m.checked.0, m.checked.1.as_str()));
                    let item = datumesh_store::CheckMove::new(&m.cell_id, &m.tx, &m.asof, read, checked);
                    match &m.lineage {
                        Some(l) => item.widen(l),
                        None => item,
                    }
                })
                .collect();
            match self.eng.store.record_checked_many(&items) {
                Ok(()) => {}
                Err(datumesh_store::Error::Unsupported(_)) => return Ok(()),
                Err(e) => {
                    self.stood_again = 0;
                    return Err(StoreError::new("record_checked_many", e).into());
                }
            }
        }
        Ok(())
    }

    /// Writes the checks of stored versions that have none, or one the store no longer trusts, once each: the version is there
    /// with the same receipt, so only its check is written. As with [`Req::write_moves`], a request that ends in an error
    /// writes them too: else a figure over the limit, asked again after its checks became void, would never get further.
    pub(crate) fn write_backfill(&mut self) -> Result<(), EngineError> {
        let backfill = std::mem::take(&mut self.backfill);
        for chunk in backfill.chunks(VERSIONS_AT_ONCE) {
            let items: Vec<datumesh_store::ComputedWrite<'_>> = chunk
                .iter()
                .map(|b| {
                    let (lineage, born, born_asof) = &b.check;
                    datumesh_store::ComputedWrite::new(&b.cell_id, &b.tx, &b.hash, lineage, (*born, born_asof))
                })
                .collect();
            self.eng.store.put_computed_many(&items).map_err(|e| StoreError::new("put_check_if_absent", e))?;
        }
        Ok(())
    }

    /// The lineage check written with a new computed version of frame `f` (none for a dependent
    /// function, a scenario, a lineage not known, or a frame with no horizon).
    fn check_for(
        f: &Frame,
        lin: Option<&Lin>,
        names: &Names,
        licences: &[String],
        dependent: bool,
        scoped: bool,
    ) -> Option<(datumesh_store::Lineage, i64, String)> {
        if dependent || scoped {
            return None;
        }
        let lin = lin?;
        let born = f.seq0?;
        let named: Vec<(&String, &String)> =
            names.iter().filter(|((_, a), _)| a.is_none()).map(|((n, _), h)| (n, h)).collect();
        // The licences as a set (CONTRACT-freshness-walk section 2): each distinct licence once, sorted. The licence
        // judgment depends on the set only.
        let mut input_licences = licences.to_vec();
        input_licences.sort();
        input_licences.dedup();
        let lineage = datumesh_store::Lineage {
            fns: lin.fns.iter().cloned().collect(),
            names: named.iter().map(|(n, _)| (*n).clone()).collect(),
            name_fns: named.iter().map(|(_, h)| (*h).clone()).collect(),
            hosts: lin.hosts.iter().cloned().collect(),
            input_licences,
        };
        Some((lineage, born, f.asof.clone()))
    }

    /// Validates the candidate version: valid as of the asof when each input, its name
    /// resolving to the same function, gives the same receipt or the same value (early
    /// cutoff), and each slice entry the same members hash or the same members' values. An
    /// input not answered yet is pushed first.
    fn validate_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        self.early_horizon()?;
        let State::Validate { cand, idx, read, names } = &mut f.state else { return Ok(Step::Again) };
        let cand = cand.clone();
        let asof = f.asof.clone();
        while let Some(h) = cand.receipt.inputs().get(*idx) {
            let check = if h.starts_with("slice:") {
                self.check_entry(h, cand.receipt.hash(), &asof)?
            } else {
                self.check_input(h, &asof, cand.receipt.asof())?
            };
            match check {
                Check::Same(rd, name, hash) => {
                    read.push(rd);
                    if let Some(name) = name {
                        names.insert(name, hash);
                    }
                    *idx += 1;
                }
                Check::Pending(list) => return Ok(Step::Push(list)),
                Check::Prove(list) => return Ok(Step::Prove(list)),
                Check::Differs => {
                    f.state = State::Eval { cand: Some(cand) };
                    return Ok(Step::Again);
                }
            }
        }
        let read = std::mem::take(read);
        let names = std::mem::take(names);
        // Licence inheritance (SPEC 8.5): a version whose licence the rule no longer gives
        // (a receipt signed before 0.4.1, an input now under another licence), or that would be
        // kept over changed inputs whose licence is not open any more, is evaluated
        // again, then signed again or refused. A refusal the rule gives now, over the same
        // members' licences, is given without evaluating again (G3: the row's licences).
        if !self.reusable(f, &read, &cand.receipt, same_way(&read, &cand.receipt))? {
            let licences = self.licences(&read)?;
            let issued = self.issued.clone();
            let rule = self.inherit(f, &licences, &issued, &self.eng.licence.clone())?;
            if rule.licence.is_none() {
                return Err(EngineError::Unlicensed { cell_id: f.id.clone(), reason: rule.reason });
            }
            f.state = State::Eval { cand: Some(cand) };
            return Ok(Step::Again);
        }
        let mut facts = self.facts(&read, names);
        let r = &cand.receipt;
        count_publisher(&mut facts.lin, &f.cell, r.licence());
        // Only a current read keeps a check.
        if self.current && !self.holds_until(f, &facts.hi, facts.lin.as_ref(), &facts.names)? {
            let licences = self.licences(&read)?;
            let dependent = self.asof_dependent(f);
            self.keep_check(f, r, &facts, &licences, dependent)?;
        }
        let lin = facts.lin.as_ref().filter(|_| !self.eng.asof_dependent(&f.cell.fn_hash, &f.desc));
        let judged = self.judged(r.licence(), &facts.names, lin, &f.cell).map_err(|e| engine_error(e, &f.id))?;
        Ok(Step::Done(Done::Value(self.kept(
            f,
            facts,
            r.hash(),
            &cand.bytes,
            r.value(),
            (r.tx(), r.asof()),
            r.licence(),
            judged,
        ))))
    }

    /// Whether input receipt `h` of a version made as of `reader` still answers as of the asof.
    fn check_input(&mut self, h: &str, asof: &str, reader: &str) -> Result<Check, EngineError> {
        let held = self.waiting.remove(h);
        let Some(input) = (if held.is_some() { held } else { self.receipt(h)? }) else { return Ok(Check::Differs) };
        let r = &input.receipt;
        let check = self.check_use(r.cell(), &r.cell().id(), h, r.value(), None, asof, ReadBy::Receipt(reader))?;
        if matches!(check, Check::Pending(_) | Check::Prove(_)) {
            self.waiting.insert(h.to_string(), input);
        }
        Ok(check)
    }

    /// Whether `cell`, its name resolving to its function, gives receipt `h` or value `value`
    /// as of `at` (a transaction-time read), else as of `asof`. `by`: how it was read. A receipt does not say it, but
    /// a read of a name resolved the name as of the receipt's asof (the
    /// binding then starts no later than it: see [`Req::binding_asof`]); a pinned read
    /// (`read_pinned`, SPEC 16.3) did not, relies on no binding, and is checked by its hash
    /// alone, with no name recorded.
    #[allow(clippy::too_many_arguments)]
    fn check_use(
        &mut self,
        cell: &Cell,
        id: &str,
        h: &str,
        value: &Scalar,
        at: Option<&str>,
        asof: &str,
        by: ReadBy<'_>,
    ) -> Result<Check, EngineError> {
        let when = at.unwrap_or(asof).to_string();
        let name = cell.function_name();
        let fail = |e: EvalError| engine_error(e, id);
        // Pinned: the name did not resolve to the hash as of the reader's asof. The binding
        // current as of `when` answers for the reader's asof too when it began no later (no
        // binding starts in between): the store is asked only otherwise.
        let pinned = match (at, by) {
            (Some(_), _) => false,
            (None, ReadBy::Known { named }) => !named,
            (None, ReadBy::Receipt(reader)) => {
                let current = self.binding_ref(&name, &when).map_err(fail)?.clone();
                let at_reader = match current {
                    None => None,
                    Some((bound, start)) if start.as_str() <= reader => Some(bound),
                    Some(_) => self.resolve(&name, reader).map_err(fail)?,
                };
                at_reader.as_deref() != Some(cell.fn_hash.as_str())
            }
        };
        if !pinned && !self.resolves_to(&name, &when, &cell.fn_hash).map_err(fail)? {
            return Ok(Check::Differs);
        }
        self.budget.work(1).map_err(|e| engine_error(e, id))?;
        let Some(desc) = self.eng.descriptor_of(&cell.fn_hash)? else { return Ok(Check::Differs) };
        match self.lookup(cell, id, desc, &when).map_err(|e| engine_error(e, id))? {
            Lookup::Ready(Done::Value(a)) if a.hash == h || &a.value == value => Ok(Check::Same(
                Rd::Cell { ans: a, at: at.map(str::to_string) },
                (!pinned).then(|| (name, at.map(str::to_string))),
                cell.fn_hash.clone(),
            )),
            Lookup::Ready(_) => Ok(Check::Differs),
            Lookup::Eval(desc) => {
                let p = Pend { cell: cell.clone(), id: id.to_string(), desc, asof: when, whole: false };
                Ok(Check::Pending(vec![p]))
            }
        }
    }

    /// Whether the slice entry `entry` of the version `reader`, a receipt (its manifest from the store), has the
    /// same members, or members with the same values, as of `asof`.
    fn check_entry(&mut self, entry: &str, reader: &str, asof: &str) -> Result<Check, EngineError> {
        if self.scope.is_some() {
            return self.prove_entry(entry, reader, asof);
        }
        let key = (asof.to_string(), entry.to_string());
        if let Some((read, name, hash)) = self.proved.get(&key).cloned() {
            // The work a check of it counts, for each reader.
            self.budget.work(1 + read.members.len() as u64).map_err(|e| engine_error(e, entry))?;
            return Ok(Check::Same(Rd::Slice(read), name, hash));
        }
        let check = self.prove_entry(entry, reader, asof)?;
        // What was proved of the whole slice holds for every reader of the entry; at keys, for this one alone.
        if let Check::Same(Rd::Slice(read), name, hash) = &check {
            if read.keys().is_none() {
                self.proved.insert(key, (read.clone(), name.clone(), hash.clone()));
            }
        }
        Ok(check)
    }

    /// [`Req::check_entry`], for the first reader that asks.
    fn prove_entry(&mut self, entry: &str, reader: &str, asof: &str) -> Result<Check, EngineError> {
        // A scenario never reuses a row.
        let row = if self.scope.is_some() { None } else { self.member_set(entry)? };
        if let Some(row) = &row {
            if let Some(check) = self.reuse_entry(entry, row, asof)? {
                return Ok(check);
            }
        }
        let Some(bytes) = self.eng.store.manifest(entry) else {
            // No manifest held (MemberSetOnly, or stored before 0.6.2 under another policy): the
            // member-set row gives the slice; its members are read again, and the version stands
            // when they are the same set (the reuse without a member read is G3, not yet made).
            let row = if row.is_some() { row } else { self.member_set(entry)? };
            let Some(row) = row else { return Ok(Check::Differs) };
            let Ok(slice) = Slice::from_json(&row.slice) else { return Ok(Check::Differs) };
            let slice = Arc::new(slice);
            return match self.check_slice(entry, &slice, None, None, asof)? {
                Check::Same(Rd::Slice(now), name, hash) if now.entry == entry => {
                    Ok(Check::Same(Rd::Slice(now), name, hash))
                }
                _ => Ok(Check::Differs),
            };
        };
        let Ok(m) = Manifest::from_json(&bytes) else { return Ok(Check::Differs) };
        let slice = Arc::new(m.slice().clone());
        let given = match self.waiting_given.remove(entry) {
            Some(given) => Some(given),
            None => match self.given_members(entry, reader, &m, row.as_ref())? {
                Ok(given) => given,
                Err(()) => return Ok(Check::Differs),
            },
        };
        let check = self.check_slice(entry, &slice, given.as_ref(), None, asof)?;
        if let (Check::Prove(_), Some(given)) = (&check, given) {
            self.waiting_given.insert(entry.to_string(), given);
        }
        let Check::Same(Rd::Slice(now), name, hash) = check else { return Ok(check) };
        if now.entry == entry {
            return Ok(Check::Same(Rd::Slice(now), name, hash));
        }
        // Early cutoff: the same cells with the same values. The old members not among the
        // new ones are read from their receipts.
        let by_hash: HashMap<&str, &MemberRec> = now.members.iter().map(|x| (x.hash.as_str(), x)).collect();
        let mut old: Vec<(String, Scalar)> = Vec::with_capacity(m.members().len());
        for h in m.members() {
            match by_hash.get(h.as_str()) {
                Some(x) => old.push((x.id.clone(), x.value.clone())),
                None => match self.receipt(h)? {
                    Some(p) => old.push((p.receipt.cell().id(), p.receipt.value().clone())),
                    None => return Ok(Check::Differs),
                },
            }
        }
        Ok(if same_members(&old, &now) { Check::Same(Rd::Slice(now), name, hash) } else { Check::Differs })
    }

    /// The member-set row of a slice entry.
    fn member_set(&self, entry: &str) -> Result<Option<datumesh_store::MemberSet>, EngineError> {
        Ok(self.eng.store.member_set(entry).map_err(|e| StoreError::new("member_set", e))?)
    }

    /// The cells to look at again for the manifest `m` of a slice over a computed function: `None` when they are its
    /// extent's (as many as it has members, and its `row` does not say they were given), else
    /// those of its members, which the runtime gave. Of a stored function: the keys at which `reader` read it, when the store
    /// says that it did ([`Req::read_at_keys`]). An error: a member's receipt is not held.
    #[allow(clippy::type_complexity)]
    fn given_members(
        &mut self,
        entry: &str,
        reader: &str,
        m: &Manifest,
        row: Option<&datumesh_store::MemberSet>,
    ) -> Result<Result<Option<Given>, ()>, EngineError> {
        let slice = m.slice();
        let Some(desc) = self.eng.descriptor_of(slice.fn_hash())? else { return Ok(Ok(None)) };
        if desc.lang == STORED {
            // A row is written by a read of the whole slice only, so with one the entry is taken for that.
            return if row.is_some() { Ok(Ok(None)) } else { self.read_at_keys(entry, reader, m, &desc) };
        }
        let Some(Spec::Cells { pattern }) = spec_of(slice).filter(|_| desc.lang != STORED) else { return Ok(Ok(None)) };
        let extent = extent_cells(&slice.function_name(), slice.fn_hash(), &desc, &pattern);
        if extent.is_ok_and(|cells| cells.len() == m.members().len()) {
            let given = match row {
                Some(row) => row.seen_seq == GIVEN,
                // Not looked at yet in a scenario.
                None => self.member_set(entry)?.is_some_and(|row| row.seen_seq == GIVEN),
            };
            if !given {
                return Ok(Ok(None));
            }
        }
        let mut cells = Vec::with_capacity(m.members().len());
        for h in m.members() {
            let Some(p) = self.receipt(h)? else { return Ok(Err(())) };
            cells.push(p.receipt.cell().args.clone());
        }
        Ok(Given::new(slice, &desc, &pattern, &cells).map(Some).map_err(|_| ()))
    }

    /// The keys at which the receipt `reader` read the slice entry `entry` of a stored function (its manifest `m`): the store
    /// has the arguments, and every key is a member's. `None` when it does not say so: the entry then counts as the whole
    /// slice, which finds a difference where there is none, never the reverse. An error: as in [`Req::given_members`].
    #[allow(clippy::type_complexity)]
    fn read_at_keys(
        &mut self,
        entry: &str,
        reader: &str,
        m: &Manifest,
        desc: &FunctionDescriptor,
    ) -> Result<Result<Option<Given>, ()>, EngineError> {
        let Some(Spec::Cells { pattern }) = spec_of(m.slice()) else { return Ok(Ok(None)) };
        let names = match self.eng.store.keyed_read(reader, entry) {
            Ok(Some(names)) => names,
            Ok(None) | Err(datumesh_store::Error::Unsupported(_)) => return Ok(Ok(None)),
            Err(e) => return Err(StoreError::new("keyed_read", e).into()),
        };
        let mut keys = Vec::with_capacity(m.members().len());
        for h in m.members() {
            let Some(p) = self.receipt(h)? else { return Ok(Err(())) };
            let args = &p.receipt.cell().args;
            let key: Option<Vec<Scalar>> = names.iter().map(|n| args.get(n).and_then(Arg::scalar).cloned()).collect();
            let Some(key) = key else { return Ok(Ok(None)) };
            keys.push(key);
        }
        let Ok(keys) = KeySet::new(names, keys) else { return Ok(Ok(None)) };
        Ok(Given::at_keys(m.slice(), desc, &pattern, keys).map(Some).map_err(|_| ()))
    }

    /// G3, "inserted since" (decided 26 Nov): a stored-function slice's row stands for a read as of
    /// `asof` when the asof is the row's own or later, no version of the slice was inserted since
    /// the row's `seen_seq` (`fn_seq` at or below it, else `slice_seq` still equal to it), and the row
    /// is not marked 0 (a change was recorded after its asof when it was read). The shell carries
    /// the row's licences and reads no member; it is never memoised nor written. `None`: the caller
    /// reads the members. The seq of a value slice is that of every cell that ever had the value, so it moves when a row comes
    /// in, leaves or is recorded late. A row is of the whole slice: it stands for a reader at keys too.
    fn reuse_entry(
        &mut self,
        entry: &str,
        row: &datumesh_store::MemberSet,
        asof: &str,
    ) -> Result<Option<Check>, EngineError> {
        if row.seen_seq <= 0 || asof < row.asof.as_str() {
            return Ok(None);
        }
        let Ok(slice) = Slice::from_json(&row.slice) else { return Ok(None) };
        let slice = Arc::new(slice);
        let name = slice.function_name();
        let fail = |e: EvalError| engine_error(e, entry);
        if !self.resolves_to(&name, asof, slice.fn_hash()).map_err(fail)? {
            return Ok(None);
        }
        let Some(desc) = self.eng.descriptor_of(slice.fn_hash())? else { return Ok(None) };
        if desc.lang != STORED {
            return Ok(None);
        }
        // The quick check: no version of the function since the row was read (no candidate walk).
        if self.eng.store.fn_seq(slice.fn_hash()).map_err(|e| StoreError::new("fn_seq", e))? > row.seen_seq {
            let now = self.eng.store.slice_seq(&slice).map_err(|e| StoreError::new("slice_seq", e))?;
            if now != row.seen_seq {
                return Ok(None);
            }
        }
        self.budget.work(1).map_err(fail)?;
        let fn_hash = slice.fn_hash().to_string();
        let watch = Watch { key: slice.id().to_string(), slice: slice.clone(), keys: None };
        let shell = SliceRead {
            key: slice.id().to_string(),
            watch: Arc::new(watch),
            given: false,
            entry: entry.to_string(),
            manifest: Arc::new(Vec::new()),
            set: None,
            seen_seq: row.seen_seq,
            licences: OnceLock::from(row.licences.clone()),
            withdrawn: None,
            stands: None,
            recorded: AtomicBool::new(false),
            asof: row.asof.clone(),
            fn_name: name.clone(),
            fn_hash: fn_hash.clone(),
            computed: false,
            members: Vec::new(),
            member_ans: Vec::new(),
            lo: row.tx.clone(),
            hi: None,
            tx: row.tx.clone(),
            memo: false,
            slice,
        };
        Ok(Some(Check::Same(Rd::Slice(Arc::new(shell)), Some((name, None)), fn_hash)))
    }

    /// Reads `slice` again as of `asof` (its name resolving to its function). With `old`
    /// (the old members' cell ids and values) it is the same when the entry is, or when the
    /// cells and values are; without, the caller compares. `given`: at those cells, as it was read, when all are
    /// answered already: every other input being the same, the runtime would give them again, and a list that changed is
    /// another input that differs.
    fn check_slice(
        &mut self,
        entry: &str,
        slice: &Arc<Slice>,
        given: Option<&Given>,
        old: Option<&[(String, Scalar)]>,
        asof: &str,
    ) -> Result<Check, EngineError> {
        let fail = |e: EvalError| engine_error(e, entry);
        let name = slice.function_name();
        if !self.resolves_to(&name, asof, slice.fn_hash()).map_err(fail)? {
            return Ok(Check::Differs);
        }
        let Some(desc) = self.eng.descriptor_of(slice.fn_hash())? else { return Ok(Check::Differs) };
        let Some(spec) = spec_of(slice) else { return Ok(Check::Differs) };
        if let (Spec::Cells { pattern }, None, true) = (&spec, given, desc.lang != STORED) {
            // Read at given cells that are not known any more: no extent says which.
            if extent_cells(&name, slice.fn_hash(), &desc, pattern).is_err() {
                return Ok(Check::Differs);
            }
        }
        // Not looked through whole: a member without a value says that it differs, whatever those after it give.
        let now = match self.slice_at(&name, slice.clone(), desc, spec, given, asof, false).map_err(fail)? {
            SliceOutcome::Ready(s) => s,
            // Of given cells, none is evaluated for a check: the list may have changed, and an old cell that the runtime
            // would not ask for any more must neither fail the request nor cost an evaluation. They are proved from what is
            // held; when one cannot be, the function runs instead, and asks for its own; a version of the same value is kept.
            SliceOutcome::Pending(list) if given.is_some() => {
                let differs = list.iter().any(|p| self.is_unproved(p));
                return Ok(if differs { Check::Differs } else { Check::Prove(list) });
            }
            SliceOutcome::Pending(list) => return Ok(Check::Pending(list)),
            SliceOutcome::Absent(..) | SliceOutcome::Stopped(..) | SliceOutcome::NoMember(..) => {
                return Ok(Check::Differs)
            }
        };
        self.budget.work(1 + now.members.len() as u64).map_err(fail)?;
        let same = match old {
            None => true,
            Some(o) => now.entry == entry || same_members(o, &now),
        };
        let fn_hash = slice.fn_hash().to_string();
        Ok(if same { Check::Same(Rd::Slice(now), Some((name, None)), fn_hash) } else { Check::Differs })
    }

    /// The slice `slice` of function `fn_name` (descriptor `desc`) as of `asof`: for a
    /// stored function its members from the store; for a computed one the cells of its
    /// extent, or the cells `given`, each answered (pending when one is not yet); a version slice's versions. Of a stored
    /// function, `given` has the keys to read it at, and such a read is not kept as a list.
    /// `whole`: a read, for which a member without a value does not end the slice when its function can stop.
    #[allow(clippy::too_many_arguments)]
    fn slice_at(
        &mut self,
        fn_name: &str,
        slice: Arc<Slice>,
        desc: Arc<FunctionDescriptor>,
        spec: Spec,
        given: Option<&Given>,
        asof: &str,
        whole: bool,
    ) -> Result<SliceOutcome, EvalError> {
        // Every place that keeps or finds the read goes by this key, never by the slice id alone.
        let id = given.map_or_else(|| slice.id().to_string(), |g| g.key.clone());
        let key = (asof.to_string(), id.clone());
        if let Some(s) = self.slices.get(&key) {
            return Ok(SliceOutcome::Ready(s.clone()));
        }
        let fn_hash = slice.fn_hash().to_string();
        let computed = desc.lang != STORED;
        let keys: Option<Arc<KeySet>> = given.and_then(|g| g.keys.clone());
        if !computed && self.scope.as_ref().is_some_and(|s| s.recalculated) {
            // Worked out anew, a value slice and a read at keys come from the versions of the slice of cells, not from what
            // the store keeps by value.
            let cells = slice.value_part().map(|(cells, _)| cells.clone());
            if keys.is_some() || cells.is_some() {
                let cells = Arc::new(cells.unwrap_or_else(|| (*slice).clone()));
                return self.taken_from_whole(fn_name, slice, cells, desc, spec, keys, id, asof);
            }
        }
        let mut members = Vec::new();
        let mut member_ans = Vec::new();
        let (lo, hi, memo);
        let mut seen_seq = 0i64;
        // What left the slice without a member, as (tx, asof) (SPEC 8.2), when there is such.
        let mut withdrawn_at: Option<(String, String)> = None;
        // The read is kept for later requests, unless the lists were cleared since (the count of clears).
        let mut keep: Option<u64> = None;
        let mut stands: Option<Stands> = None;
        match (&spec, computed) {
            (Spec::Cells { pattern }, true) => {
                // Kept only for an engine told what its memo knows (`memo_known_through`): otherwise a member from the
                // memo may be older than the horizon the list would stand by.
                let mut cleared = None;
                if self.scope.is_none() && self.through.is_some() && self.eng.memo.keeps_lists() {
                    self.horizon().map_err(eng_eval)?;
                    let (count, found) = self.eng.memo.list(&id);
                    cleared = Some(count);
                    if let Some((s, _)) = found.filter(|(s, _)| s.asof.as_str() <= asof) {
                        if self.list_stands(&s, asof)? {
                            self.slices.insert(key, s.clone());
                            return Ok(SliceOutcome::Ready(s));
                        }
                    }
                }
                let cells = match given {
                    Some(g) => g.cells.clone(),
                    None => extent_cells(fn_name, &fn_hash, &desc, pattern).map_err(EvalError::InvalidInput)?,
                };
                let mut pending: Vec<Pend> = Vec::new();
                let mut absent: Option<String> = None;
                let mut stopped: Option<Arc<FaultAns>> = None;
                // In key order, up to the first member without a value (SPEC 15.13, 15.12):
                // members after it are neither evaluated nor charged. Members not answered yet
                // before it are evaluated first (in key order; the run stops pushing them at
                // the first that has no value). Where the function can stop, an ordinary member without
                // a value does not end it (15.12): one after it may stop, and no fault hides that. A
                // member that stopped ends it, once those before it are answered: the first in key order
                // is the answer.
                let mut through = false;
                // What was looked at, for the walk of a way, when the read fails.
                let mut looked = Vec::new();
                for cell in cells {
                    let id = cell.id();
                    let found = self.lookup(&cell, &id, desc.clone(), asof)?;
                    if self.ways.is_some() {
                        looked.push((id.clone(), cell.clone()));
                    }
                    let known = match found {
                        Lookup::Ready(Done::Value(a)) => {
                            member_ans.push(a);
                            continue;
                        }
                        Lookup::Eval(d) => {
                            pending.push(Pend { cell, id, desc: d, asof: asof.to_string(), whole: false });
                            continue;
                        }
                        Lookup::Ready(Done::Fault(fa)) if fa.stop.is_some() => {
                            stopped = Some(fa);
                            break;
                        }
                        Lookup::Ready(Done::Fault(fa)) => fa.known.clone(),
                        Lookup::Ready(_) => MIN_INSTANT.to_string(),
                    };
                    if absent.is_none() {
                        through = whole && self.can_stop(fn_name, asof)?;
                    }
                    absent = Some(absent.map_or(known.clone(), |k| k.max(known)));
                    if !through {
                        break;
                    }
                }
                if !pending.is_empty() {
                    pending.iter_mut().for_each(|p| p.whole = through);
                    return Ok(SliceOutcome::Pending(pending));
                }
                if let Some(fa) = stopped {
                    self.looked = looked;
                    return Ok(SliceOutcome::Stopped(fa));
                }
                if let Some(mut known) = absent {
                    self.looked = looked;
                    // It rests on every member that was looked at to see that none stopped.
                    if through {
                        known = member_ans.iter().map(|a| a.lo.clone()).fold(known, String::max);
                    }
                    return Ok(SliceOutcome::Absent(known));
                }
                for a in &member_ans {
                    members.push(MemberRec {
                        id: a.id.clone(),
                        hash: a.hash.clone(),
                        value: a.value.clone(),
                        args: a.cell.args.clone(),
                        tx: a.tx.clone(),
                        asof: a.asof.clone(),
                        recorded: a.tx.clone(),
                        scoped: false,
                        licence: None,
                    });
                }
                lo = member_ans.iter().map(|a| a.lo.clone()).max();
                hi = member_ans.iter().filter_map(|a| a.hi.clone()).min();
                memo = member_ans.iter().all(|a| a.memo);
                if cleared.is_some() && hi.is_none() {
                    stands = self.stands(fn_name, &member_ans, asof)?;
                    keep = cleared.filter(|_| stands.is_some());
                }
            }
            (_, true) => {
                return Err(EvalError::InvalidInput(CoreError::new(
                    ErrorCode::Slice,
                    "$",
                    "versions() of a computed function: versions are of stored cells",
                )))
            }
            (Spec::Cells { .. } | Spec::Versions { .. } | Spec::Valued { .. }, false) => {
                // Values, hashes, tx and asof from the store's columns and its typed-argument
                // index (store 0.3.2): no receipt bytes; the receipts are not needed to read a
                // slice, only to sign what is read.
                // The request's horizon before its first list: a recheck reads a list before any frame evaluates, and
                // the evaluation takes that reading. Born after it, the result would hide a version stored in between
                // from its lineage check, and the old value would be answered from then on.
                if self.scope.is_none() {
                    self.horizon().map_err(eng_eval)?;
                }
                let looked = match &spec {
                    Spec::Cells { .. } | Spec::Valued { .. }
                        if keys.is_none() && self.eng.memo.keeps_lists() && !self.apart =>
                    {
                        Some(self.kept_slice(&slice, asof)?)
                    }
                    _ => None,
                };
                let (cleared, held, seq) = match looked {
                    Some(k) => (Some(k.cleared), k.held, k.seq),
                    None => (None, None, None),
                };
                let changed = match held {
                    Some(s) => {
                        let s = self.in_scope(&spec, s, asof)?;
                        self.slices.insert(key, s.clone());
                        return Ok(SliceOutcome::Ready(s));
                    }
                    None => {
                        // The slice's seq is read before its members (G3): a change after it is one the
                        // row does not hold, and the reuse check sees it as an insertion since. Read at keys it is never
                        // reused by its seq.
                        seen_seq = match seq {
                            Some(seq) => seq,
                            None if keys.is_some() => 0,
                            None => self.eng.store.slice_seq(&slice).map_err(store_err("slice_seq"))?,
                        };
                        let looked_at = self.value_candidates(&slice)?;
                        let store = &self.eng.store;
                        let found = match &keys {
                            Some(k) => store.slice_values_at(&slice, k, asof).map_err(store_err("slice_values_at"))?,
                            None => store.slice_values(&slice, asof).map_err(store_err("slice_values"))?,
                        };
                        // The rows that once had the value and are looked at for it: this engine's work, not the
                        // figure's fuel (SPEC 15.12); those found are charged by the reader.
                        self.budget.work(looked_at.saturating_sub(found.len() as u64))?;
                        for v in found {
                            // The member's answer is not before the time the store recorded it (G9): a
                            // backfill signed earlier is an answer from its recording on.
                            let asof = std::cmp::max(v.version.asof.clone(), v.version.recorded.clone());
                            members.push(MemberRec {
                                id: v.version.cell_id,
                                hash: v.version.receipt_hash,
                                value: v.value,
                                args: v.cell.args,
                                tx: v.version.tx,
                                asof,
                                recorded: v.version.recorded,
                                scoped: false,
                                licence: Some(MemberLicence::default()),
                            });
                        }
                        // SPEC 8.2: a withdrawal that left a member out counts for the reader's time, and so does every
                        // departure from a value.
                        withdrawn_at = self.left_out(&slice, keys.as_deref(), asof)?;
                        let store = &self.eng.store;
                        match &keys {
                            Some(k) => store
                                .slice_changed_after_at(&slice, k, asof)
                                .map_err(store_err("slice_changed_after_at"))?,
                            None => {
                                store.slice_changed_after(&slice, asof).map_err(store_err("slice_changed_after"))?
                            }
                        }
                    }
                };
                // Holding past the asof: when no version of a matching cell answers later, else
                // at the asof only. Versions stored later are the dirty set's.
                // A version recorded (or answering) after the asof: the members as of a later
                // asof may differ from these, so the row is not reused (G3), nor the list kept.
                if changed {
                    seen_seq = 0;
                }
                hi = if self.eng.memo.enabled() && changed { Some(just_after(asof)) } else { None };
                // The members are those recorded: a scenario's changes are laid over the list below, once it is kept. A
                // scenario keeps only what it reads as of its own now, and nothing when its asof was named (G10).
                if !changed && (self.scope.is_none() || (self.keeps && asof == self.asof)) {
                    keep = cleared;
                }
                lo = holds_from(&spec, &members, withdrawn_at.as_ref());
                memo = true;
            }
        }
        let mut hashes: Vec<String> = members.iter().map(|m| m.hash.clone()).collect();
        hashes.sort();
        hashes.dedup();
        let manifest = Manifest::new((*slice).clone(), hashes).map_err(EvalError::InvalidInput)?;
        let s = Arc::new(SliceRead {
            watch: Arc::new(Watch { key: id.clone(), slice: slice.clone(), keys }),
            key: id,
            given: given.is_some() && computed,
            entry: manifest.entry(),
            manifest: Arc::new(manifest.canonical()),
            fn_name: fn_name.to_string(),
            fn_hash,
            computed,
            tx: members.iter().map(|m| m.recorded.clone()).chain(withdrawn_at.as_ref().map(|w| w.0.clone())).max(),
            set: Some(manifest),
            seen_seq,
            licences: OnceLock::new(),
            withdrawn: withdrawn_at,
            stands,
            recorded: AtomicBool::new(false),
            asof: asof.to_string(),
            members,
            member_ans,
            lo,
            hi,
            memo,
            slice,
        });
        let s = match keep {
            // Its members may be receipts this request has not stored yet: kept once it has.
            Some(cleared) if s.computed => {
                self.to_keep.push((cleared, s.clone()));
                s
            }
            Some(cleared) => self.eng.memo.put_list(cleared, s),
            None if s.computed && self.scope.is_none() && !self.apart => self.eng.memo.share(s),
            None => s,
        };
        let s = self.in_scope(&spec, s, asof)?;
        if s.keys().is_some_and(|k| lacks_member(k, &s.members)) {
            self.look_at(&s.slice, &s.members);
            return Ok(SliceOutcome::NoMember(s.withdrawn.clone()));
        }
        self.slices.insert(key, s.clone());
        Ok(SliceOutcome::Ready(s))
    }

    /// The list `read` of a stored function (`spec`), as recorded, as this request reads it as of `asof`: itself outside a
    /// scenario, and in one that changes nothing in it; else a copy with the changes in it, the request's own. `read` may
    /// be the one kept for every question, so it is never changed.
    fn in_scope(&self, spec: &Spec, read: Arc<SliceRead>, asof: &str) -> Result<Arc<SliceRead>, EvalError> {
        let Some(scope) = self.scope.as_deref().filter(|_| !read.computed) else { return Ok(read) };
        let Some(members) = apply_scope(scope, &read, spec, asof) else { return Ok(read) };
        let mut hashes: Vec<String> = members.iter().map(|m| m.hash.clone()).collect();
        hashes.sort();
        hashes.dedup();
        let manifest = Manifest::new((*read.slice).clone(), hashes).map_err(EvalError::InvalidInput)?;
        let left = read.withdrawn.as_ref();
        Ok(Arc::new(SliceRead {
            key: read.key.clone(),
            watch: read.watch.clone(),
            given: false,
            entry: manifest.entry(),
            manifest: Arc::new(manifest.canonical()),
            set: Some(manifest),
            seen_seq: read.seen_seq,
            licences: OnceLock::new(),
            withdrawn: read.withdrawn.clone(),
            stands: None,
            recorded: AtomicBool::new(false),
            asof: asof.to_string(),
            slice: read.slice.clone(),
            fn_name: read.fn_name.clone(),
            fn_hash: read.fn_hash.clone(),
            computed: false,
            member_ans: Vec::new(),
            lo: holds_from(spec, &members, left),
            hi: read.hi.clone(),
            tx: members.iter().map(|m| m.recorded.clone()).chain(left.map(|w| w.0.clone())).max(),
            memo: true,
            members,
        }))
    }

    /// What left `slice` of a stored function without a member as of `asof` (SPEC 8.2): the latest tx and the latest asof of
    /// the withdrawals (at `keys`, when it is read there), or of the departures from the value of a value slice.
    fn left_out(
        &self,
        slice: &Slice,
        keys: Option<&KeySet>,
        asof: &str,
    ) -> Result<Option<(String, String)>, EvalError> {
        let store = &self.eng.store;
        match keys {
            Some(k) => store.slice_withdrawn_latest_at(slice, k, asof).map_err(store_err("slice_withdrawn_latest_at")),
            None if slice.value_part().is_some() => {
                store.slice_departed_latest(slice, asof).map_err(store_err("slice_departed_latest"))
            }
            None => store.slice_withdrawn_latest(slice, asof).map_err(store_err("slice_withdrawn_latest")),
        }
    }

    /// How many rows the store looks at for a value slice, those that ever had the value; 0 for another slice, or when the
    /// store does not say. More than the work left is an error before they are looked at.
    fn value_candidates(&self, slice: &Slice) -> Result<u64, EvalError> {
        if slice.value_part().is_none() {
            return Ok(0);
        }
        let left = self.budget.work_left();
        let most = usize::try_from(left).unwrap_or(usize::MAX).saturating_add(1);
        let n = match self.eng.store.value_candidates(slice, most) {
            Ok(n) => n as u64,
            Err(datumesh_store::Error::Unsupported(_)) => 0,
            Err(e) => return Err(store_err("value_candidates")(e)),
        };
        if n > left {
            self.budget.work(n)?;
        }
        Ok(n)
    }

    /// The value slice `slice`, or the slice `slice` at `keys`, in a request that works everything out anew
    /// ([`Engine::recheck`]): of the members of the slice of cells `cells` those with the value or at
    /// the keys. `id` is the key it is found by in the request. The members passed over count as work.
    #[allow(clippy::too_many_arguments)]
    fn taken_from_whole(
        &mut self,
        fn_name: &str,
        slice: Arc<Slice>,
        cells: Arc<Slice>,
        desc: Arc<FunctionDescriptor>,
        spec: Spec,
        keys: Option<Arc<KeySet>>,
        id: String,
        asof: &str,
    ) -> Result<SliceOutcome, EvalError> {
        let (Spec::Cells { pattern } | Spec::Valued { pattern }) = spec else {
            return Err(EvalError::Runtime("a version slice has neither a value nor keys".into()));
        };
        let all = match self.slice_at(fn_name, cells, desc, Spec::Cells { pattern }, None, asof, false)? {
            SliceOutcome::Ready(all) => all,
            other => return Ok(other),
        };
        let value = slice.value_part().map(|(_, value)| value);
        let taken =
            |m: &&MemberRec| value.is_none_or(|v| m.value == *v) && keys.as_ref().is_none_or(|k| k.contains(&m.args));
        let members: Vec<MemberRec> = all.members.iter().filter(taken).cloned().collect();
        self.budget.work((all.members.len() - members.len()) as u64)?;
        if keys.as_ref().is_some_and(|k| lacks_member(k, &members)) {
            self.look_at(&slice, &members);
            return Ok(SliceOutcome::NoMember(None));
        }
        let mut hashes: Vec<String> = members.iter().map(|m| m.hash.clone()).collect();
        hashes.sort();
        hashes.dedup();
        let manifest = Manifest::new((*slice).clone(), hashes).map_err(EvalError::InvalidInput)?;
        let place = (asof.to_string(), id.clone());
        // Nothing reads the times of one worked out anew: what left it is not asked.
        let s = Arc::new(SliceRead {
            watch: Arc::new(Watch { key: id.clone(), slice: slice.clone(), keys }),
            key: id,
            given: false,
            entry: manifest.entry(),
            manifest: Arc::new(manifest.canonical()),
            fn_name: fn_name.to_string(),
            fn_hash: slice.fn_hash().to_string(),
            computed: false,
            tx: members.iter().map(|m| m.recorded.clone()).max(),
            lo: members.iter().map(|m| m.asof.clone()).max(),
            hi: all.hi.clone(),
            set: Some(manifest),
            seen_seq: 0,
            licences: OnceLock::new(),
            withdrawn: None,
            stands: None,
            recorded: AtomicBool::new(false),
            asof: asof.to_string(),
            members,
            member_ans: Vec::new(),
            memo: false,
            slice,
        });
        self.slices.insert(place, s.clone());
        Ok(SliceOutcome::Ready(s))
    }

    /// Notes a slice read for [`Req::flush`]. Of two reads with one entry, one at given cells stays: its manifest is
    /// stored whatever the policy. One at keys has a place of its own: the whole slice writes its row beside it.
    fn note_slice(&mut self, s: &Arc<SliceRead>) {
        let place = match s.keys() {
            Some(_) => format!("{}@{}", s.entry, s.key),
            None => s.entry.clone(),
        };
        if s.given || !self.slice_reads.get(&place).is_some_and(|held| held.given) {
            self.slice_reads.insert(place, s.clone());
        }
    }

    /// Keeps the lists over computed functions read by a request that succeeded and stored what it made.
    pub(crate) fn keep_lists(&mut self) {
        for (cleared, s) in std::mem::take(&mut self.to_keep) {
            self.eng.memo.put_list(cleared, s);
        }
    }

    /// What the list of `answers` of the function `fn_name`, read as of `asof`, stands by; `None` when it cannot be kept:
    /// the request had answers before its horizon, a member's lineage is not known, two members read a name as different
    /// functions, or a version already stored answers only after the asof (the list may differ with the asof alone).
    fn stands(&mut self, fn_name: &str, answers: &[Arc<Ans>], asof: &str) -> Result<Option<Stands>, EvalError> {
        let Some(born) = self.horizon.flatten().filter(|h| *h > 0 && self.horizon_first) else { return Ok(None) };
        let mut lin = Some(Lin::default());
        let mut names: Arc<Names> = answers.first().map(|a| a.names.clone()).unwrap_or_default();
        for a in answers {
            join_lin(&mut lin, a.lin.as_ref());
            if Arc::ptr_eq(&names, &a.names) {
                continue;
            }
            for (k, v) in a.names.iter() {
                match names.get(k) {
                    Some(h) if h == v => {}
                    Some(_) => return Ok(None),
                    None => {
                        Arc::make_mut(&mut names).insert(k.clone(), v.clone());
                    }
                }
            }
        }
        let Some(lin) = lin else { return Ok(None) };
        if names.keys().any(|(_, at)| at.is_some()) {
            return Ok(None);
        }
        if self.changes_later(&lin, &names, asof)? {
            return Ok(None);
        }
        // A key document counts for the licences of what was read and of what was computed (its declarations).
        let mut hosts = lin.hosts.clone();
        hosts.insert(host_of(fn_name));
        hosts.extend(names.keys().map(|(n, _)| host_of(n)));
        let lineage = datumesh_store::Lineage {
            fns: lin.fns.iter().cloned().collect(),
            names: Vec::new(),
            name_fns: Vec::new(),
            hosts: hosts.into_iter().collect(),
            input_licences: Vec::new(),
        };
        let host_at = match self.eng.store.high_water(&lineage, None) {
            // A document validated after the asof may have changed while the members were read.
            Ok(hw) if hw.host_at.as_str() <= asof => hw.host_at,
            Ok(_) | Err(datumesh_store::Error::Unsupported(_)) => return Ok(None),
            Err(e) => return Err(store_err("high_water")(e)),
        };
        Ok(Some(Stands { lineage, lin, names, born, host_at }))
    }

    /// Whether a version already stored of a function of the lineage `lin` (its names in `names`) answers only after
    /// `asof` (signed ahead, or a later one than a past asof): what rests on it may change with no version stored since.
    /// One statement for each function; true when a function cannot be asked.
    fn changes_later(&self, lin: &Lin, names: &Names, asof: &str) -> Result<bool, EvalError> {
        for f in &lin.fns {
            let Some(((name, _), _)) = names.iter().find(|(_, h)| *h == f) else { return Ok(true) };
            let Some(desc) = self.eng.descriptor_of(f).map_err(eng_eval)? else { return Ok(true) };
            let all = if desc.signature.args.is_empty() {
                // One cell: its versions.
                versions_slice(&cell_named(name, f.clone(), &Args::new()), MIN_INSTANT, MAX_INSTANT)
            } else {
                let open: SlicePattern = desc.signature.args.keys().map(|k| (k.clone(), Pattern::Open)).collect();
                cells_slice(name, f, &desc, &open)
            }
            .map_err(EvalError::InvalidInput)?;
            if self.eng.store.slice_changed_after(&all, asof).map_err(store_err("slice_changed_after"))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the answer of frame `f` is known to hold only until a later time (`hi`): a lineage check sees what is
    /// stored after it, not a version stored before it that answers later, so none is written nor moved, and later reads
    /// walk. An engine without a memo does not follow `hi` and asks the store, where a check would be written; so does a
    /// request that took a held version as of an instant, whose `hi` is not known. A check written over one said that every
    /// version up to the horizon was seen, though the later ones were not, and the figure of the past was then answered as
    /// of now.
    fn holds_until(
        &self,
        f: &Frame,
        hi: &Option<String>,
        lin: Option<&Lin>,
        names: &Names,
    ) -> Result<bool, EngineError> {
        if hi.is_some() || (self.eng.memo.enabled() && !self.held_at_instant) {
            return Ok(hi.is_some());
        }
        match (lin, f.seq0) {
            (Some(lin), Some(_)) => self.changes_later(lin, names, &f.asof).map_err(|e| engine_error(e, &f.id)),
            _ => Ok(false),
        }
    }

    /// Whether the kept list `s` over a computed function is still the slice as of `asof`, its own or later: its names
    /// resolve the same, no version of a stored function it rests on was stored since it was read, and no key document
    /// it counts on changed (one statement, [`datumesh_store::Store::high_water`]).
    fn list_stands(&mut self, s: &Arc<SliceRead>, asof: &str) -> Result<bool, EvalError> {
        let Some(st) = &s.stands else { return Ok(false) };
        if !self.names_hold(&st.names, asof)? {
            return Ok(false);
        }
        let hw = match self.eng.store.high_water(&st.lineage, None) {
            Ok(hw) => hw,
            Err(datumesh_store::Error::Unsupported(_)) => return Ok(false),
            Err(e) => return Err(store_err("high_water")(e)),
        };
        if hw.fn_seq > st.born {
            self.eng.memo.forget_list(&s.key, s);
            return Ok(false);
        }
        Ok(hw.host_at == st.host_at)
    }

    /// The list kept of `slice` by an earlier request, when it is the slice as of `asof`: it was read as of `asof` or
    /// earlier, no version answered after that read's asof, and none of the slice was stored since (the check of
    /// [`reuse_entry`](Req::reuse_entry): the function's seq as it was, else the slice's). The seqs are read in this
    /// request, after the barrier, and a version takes its number and commits under the store's one lock: one stored
    /// since, by whomever and however early its times, has moved them.
    fn kept_slice(&self, slice: &Slice, asof: &str) -> Result<KeptSlice, EvalError> {
        let (cleared, found) = self.eng.memo.list(slice.id());
        let Some((s, at)) = found.filter(|(s, _)| s.asof.as_str() <= asof) else {
            return Ok(KeptSlice { cleared, held: None, seq: None });
        };
        let now = self.eng.store.fn_seq(slice.fn_hash()).map_err(store_err("fn_seq"))?;
        if now != at {
            let seq = self.eng.store.slice_seq(slice).map_err(store_err("slice_seq"))?;
            if seq != s.seen_seq {
                self.eng.memo.forget_list(slice.id(), &s);
                return Ok(KeptSlice { cleared, held: None, seq: Some(seq) });
            }
            self.eng.memo.confirm_list(slice.id(), &s, now);
        }
        Ok(KeptSlice { cleared, held: Some(s), seq: None })
    }

    /// A stored receipt by hash, parsed (cached).
    fn receipt(&self, hash: &str) -> Result<Option<Arc<Parsed>>, EngineError> {
        if let Some(p) = self.eng.receipts.get(hash) {
            return Ok(Some(p));
        }
        match self.eng.store.receipt(hash) {
            Some(bytes) => Ok(Some(self.eng.parsed(hash, &bytes)?)),
            None => Ok(None),
        }
    }

    /// What answers resting on `read` derive: tx, the latest input asof, the interval, names,
    /// the inputs and whether the memo may keep them.
    fn facts(&self, read: &[Rd], own: Names) -> Facts {
        fn raise(slot: &mut String, v: &str) {
            if v > slot.as_str() {
                *slot = v.to_string();
            }
        }
        fn lower(hi: &mut Option<String>, v: &Option<String>) {
            if let Some(v) = v {
                if hi.as_ref().is_none_or(|h| v < h) {
                    *hi = Some(v.clone());
                }
            }
        }
        let mut tx: Option<String> = None;
        let mut latest = MIN_INSTANT.to_string();
        let mut lo = MIN_INSTANT.to_string();
        let mut hi: Option<String> = None;
        // The names, sharing an input's map when nothing is added to it.
        let mut names: Option<Arc<Names>> = None;
        let add = |names: &mut Option<Arc<Names>>, from: &Arc<Names>| match names {
            None => *names = Some(from.clone()),
            Some(acc) => {
                if from.keys().any(|k| !acc.contains_key(k)) {
                    let m = Arc::make_mut(acc);
                    for (k, v) in from.iter() {
                        m.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
            }
        };
        let mut extra = Names::new();
        let mut inputs = Vec::new();
        let mut memo = true;
        let mut entries = BTreeSet::new();
        let mut lin: Option<Lin> = Some(Lin::default());
        for rd in read {
            entries.insert(rd.entry().to_string());
            match rd {
                Rd::Cell { ans, at } => {
                    if tx.as_ref().is_none_or(|t| ans.tx > *t) {
                        tx = Some(ans.tx.clone());
                    }
                    memo &= ans.memo;
                    join_lin(&mut lin, ans.lin.as_ref());
                    match at {
                        None => {
                            raise(&mut latest, &ans.lo);
                            raise(&mut lo, &ans.lo);
                            lower(&mut hi, &ans.hi);
                            add(&mut names, &ans.names);
                        }
                        Some(t) => {
                            raise(&mut latest, t);
                            raise(&mut latest, &ans.asof);
                            for ((n, a), v) in ans.names.iter() {
                                let at = a.clone().unwrap_or_else(|| t.clone());
                                extra.entry((n.clone(), Some(at))).or_insert_with(|| v.clone());
                            }
                        }
                    }
                    inputs.push(Use::Cell {
                        id: ans.id.clone(),
                        cell: ans.cell.clone(),
                        hash: ans.hash.clone(),
                        value: ans.value.clone(),
                        at: at.clone(),
                    });
                }
                Rd::Slice(s) => {
                    if let Some(t) = &s.tx {
                        if tx.as_ref().is_none_or(|x| t > x) {
                            tx = Some(t.clone());
                        }
                    }
                    if let Some(l) = &s.lo {
                        raise(&mut latest, l);
                        raise(&mut lo, l);
                    }
                    lower(&mut hi, &s.hi);
                    memo &= s.memo;
                    extra.entry((s.fn_name.clone(), None)).or_insert_with(|| s.fn_hash.clone());
                    if let Some(st) = &s.stands {
                        // What its members rest on, together.
                        add(&mut names, &st.names);
                        join_lin(&mut lin, Some(&st.lin));
                        inputs.push(Use::Slice(s.clone()));
                        continue;
                    }
                    for a in &s.member_ans {
                        add(&mut names, &a.names);
                    }
                    if s.computed {
                        for a in &s.member_ans {
                            join_lin(&mut lin, a.lin.as_ref());
                        }
                    } else {
                        join_lin(
                            &mut lin,
                            Some(&Lin {
                                fns: BTreeSet::from([s.fn_hash.clone()]),
                                hosts: BTreeSet::from([host_of(&s.fn_name)]),
                            }),
                        );
                    }
                    inputs.push(Use::Slice(s.clone()));
                }
            }
        }
        // Own names first (as before: the first recorded wins), then what the inputs add.
        let mut names = names.unwrap_or_default();
        let missing = |m: &Names, from: &Names| from.keys().any(|k| !m.contains_key(k));
        if missing(&names, &own) || missing(&names, &extra) {
            let m = Arc::make_mut(&mut names);
            for (k, v) in own.into_iter().chain(extra) {
                m.insert(k, v);
            }
        }
        // A name read as of its own transaction time is not in a lineage (its resolution is not checked by it).
        if names.keys().any(|(_, a)| a.is_some()) {
            lin = None;
        }
        Facts { tx, latest, lo, hi, names, inputs, memo, entries, lin }
    }

    /// Runs a frame's runtime once.
    fn eval_frame(&mut self, f: &mut Frame) -> Result<Step, EngineError> {
        let Some(rt) = self.eng.runtimes.get(&f.desc.lang).cloned() else {
            return Err(EngineError::NoRuntime { lang: f.desc.lang.clone(), fn_hash: f.cell.fn_hash.clone() });
        };
        if f.seq0.is_none() && self.scope.is_none() {
            f.seq0 = self.horizon()?;
        }
        let declared = self.eng.asof_dependent(&f.cell.fn_hash, &f.desc);
        let mut budget = self.budget.share();
        let floor = std::mem::take(&mut f.floor);
        budget.begin_attempt(floor);
        let passed = self.shows(&f.cell).then(Vec::new);
        let mut reader = Reader {
            budget: self.budget.share(),
            asof: f.asof.clone(),
            req: self,
            desc: &f.desc,
            read: BTreeMap::new(),
            names: Names::new(),
            stop: None,
            faulted: false,
            fault_known: MIN_INSTANT.to_string(),
            fault_tx: None,
            compared: MIN_INSTANT.to_string(),
            future_seen: false,
            at_read: false,
            asof_read: false,
            fault_deps: Vec::new(),
            unmemo: false,
            passed,
        };
        let (result, also) =
            crate::runtime::collecting_also(|| rt.evaluate(&f.desc, &f.cell, &mut reader, &mut budget));
        let Reader {
            read,
            names,
            stop,
            faulted,
            fault_known,
            fault_tx,
            compared,
            future_seen,
            at_read,
            asof_read,
            fault_deps,
            unmemo,
            passed,
            ..
        } = reader;
        // The other rows the evaluation computed (`also_computed`): answered after the request's cell, where the
        // request stores what it answers.
        if !also.is_empty() && !self.stores_nothing() && stop.is_none() {
            for args in also {
                if args == f.cell.args {
                    continue;
                }
                let cell = Cell { args, ..f.cell.clone() };
                if check_args(&cell, &f.desc).is_err() {
                    continue;
                }
                let id = cell.id();
                self.companions.push(Pend { cell, id, desc: f.desc.clone(), asof: f.asof.clone(), whole: false });
            }
        }
        let fail = |e: EvalError| engine_error(e, &f.id);
        // Exhaustion wins over anything the runtime made of it.
        if budget.is_exhausted() {
            return Err(exhausted(&budget));
        }
        // The run went to its end, with a value or without: what it read is the cell's way.
        if !matches!(stop, Some(Stop::Pending(_) | Stop::Fatal(_))) {
            if let (Some(ways), Some(passed)) = (&mut self.ways, passed) {
                ways.insert((f.asof.clone(), f.id.clone()), passed);
            }
        }
        match stop {
            Some(Stop::Pending(list)) => {
                f.floor = budget.suspend_attempt();
                return Ok(Step::Push(list));
            }
            Some(Stop::NotCovered) => {
                budget.finish_attempt();
                // The times come before the cells (SPEC 15.13): E_FORMULA_FUTURE the runtime
                // established (a time found after the asof) stands over an input without a
                // value. Either way the cell has no value; this is which code it reports. Not
                // memoised: the input without a value has no memo entry to follow.
                if matches!(result, Err(EvalError::Fault(Fault::Future))) && (future_seen || asof_read) {
                    let read: Vec<Rd> = read.into_values().collect();
                    let facts = self.facts(&read, names);
                    let fa = self.fault_answer(f, facts, &fault_deps, Why::Fault(Fault::Future), None, false)?;
                    return Ok(Step::Done(Done::Fault(fa)));
                }
                return Ok(Step::Done(Done::NotCovered));
            }
            Some(Stop::Stopped(stopped)) => {
                budget.finish_attempt();
                // The cell has stopped too, whatever the runtime made of it. The times come before the cells
                // here as well (SPEC 15.13).
                let future = matches!(result, Err(EvalError::Fault(Fault::Future))) && (future_seen || asof_read);
                let read: Vec<Rd> = read.into_values().collect();
                let facts = self.facts(&read, names);
                let fa = if future {
                    self.fault_answer(f, facts, &fault_deps, Why::Fault(Fault::Future), None, false)?
                } else {
                    let latest = facts.latest.clone().max(fault_known).max(compared);
                    let latest = (!(declared || asof_read)).then_some(latest);
                    let memo = !unmemo && !at_read;
                    self.fault_answer(f, facts, &fault_deps, Why::Stop(stopped), latest.as_deref(), memo)?
                };
                return Ok(Step::Done(Done::Fault(fa)));
            }
            Some(Stop::Fatal(e)) => return Err(fail(e)),
            None => {}
        }
        budget.finish_attempt();
        let read: Vec<Rd> = read.into_values().collect();
        let value = match result {
            Ok(v) => v,
            Err(EvalError::Fault(Fault::Stop)) => {
                return Err(EngineError::Runtime {
                    cell_id: f.id.clone(),
                    message: "the runtime returned a stop without its text, and no cell it read stopped".into(),
                })
            }
            Err(e @ (EvalError::Fault(_) | EvalError::Stopped(_) | EvalError::StoppedElsewhere(_))) => {
                let why = match e {
                    EvalError::Fault(code) => Why::Fault(code),
                    EvalError::Stopped(text) => {
                        if let Err(e) = datumesh_core::Stopped::new(&text) {
                            return Err(EngineError::Runtime {
                                cell_id: f.id.clone(),
                                message: format!("the runtime returned a stop whose text no envelope carries: {e}"),
                            });
                        }
                        Why::Stop(Arc::new(Stopped { cell: f.cell.clone(), text, said: None }))
                    }
                    EvalError::StoppedElsewhere(said) => {
                        let (cell, text) = (f.cell.clone(), said.text.clone());
                        Why::Stop(Arc::new(Stopped { cell, text, said: Some(said) }))
                    }
                    e => return Err(fail(e)),
                };
                // Where the fault holds from: as a receipt's asof would be, had it a value. A
                // fault a read returned (caught or not) is a cell's: memoised as its own.
                let facts = self.facts(&read, names);
                let latest = facts.latest.clone().max(fault_known).max(compared);
                // What another mesh said rests on nothing kept here: it holds for this instant only, and is asked again.
                let elsewhere = matches!(&why, Why::Stop(s) if s.said.is_some());
                let memo = !unmemo && !at_read && !elsewhere;
                let latest = (!(declared || asof_read || elsewhere)).then_some(latest);
                let fa = self.fault_answer(f, facts, &fault_deps, why, latest.as_deref(), memo)?;
                return Ok(Step::Done(Done::Fault(fa)));
            }
            Err(EvalError::Suspended | EvalError::InputNotCovered { .. }) => {
                return Err(EngineError::Runtime {
                    cell_id: f.id.clone(),
                    message: "the runtime returned an input's error for an input it did not read".into(),
                })
            }
            Err(e) => return Err(fail(e)),
        };
        if value.ty() != f.desc.signature.returns.ty {
            return Err(EngineError::Runtime {
                cell_id: f.id.clone(),
                message: format!(
                    "returned a {} where the function declares {}",
                    value.ty().as_str(),
                    f.desc.signature.returns.ty.as_str()
                ),
            });
        }
        if f.unsigned {
            for rd in &read {
                if let Rd::Slice(s) = rd {
                    self.note_slice(s);
                }
            }
            let entries: BTreeSet<String> = read.iter().map(|r| r.entry().to_string()).collect();
            return Ok(Step::Done(Done::Unsigned(value, entries.into_iter().collect())));
        }
        let cand = match &f.state {
            State::Eval { cand } => cand.clone(),
            _ => None,
        };
        let how = How {
            dependent: declared || asof_read,
            // A version is kept for later requests to validate only when its receipt says
            // everything validation needs: not when the value rests on a caught fault, on a
            // read at a transaction time, or on the asof read undeclared.
            computed: !faulted && !at_read && !(asof_read && !declared),
            memo: !faulted,
            known: Some(if faulted { fault_known.max(compared) } else { compared }),
            tx: fault_tx,
            caught: fault_deps,
            traced: !unmemo,
        };
        let ans = self.answer_with(f, cand, value, &read, names, how)?;
        Ok(Step::Done(Done::Value(ans)))
    }

    /// The answer of a faulted cell (SPEC 15.12) for frame `f`: the fault or the stop, which holds from
    /// the instant its receipt's asof would have, and rests on what the evaluation read
    /// (`facts`) and on the faulted cells `deps` and their names. `latest` is the latest
    /// instant of what it read and relied on, from which the instant is found; `None` for a
    /// fault asof-dependent (16.7), which holds as of the frame's asof only. Kept by the memo
    /// when `memo` and nothing it rests on says otherwise.
    fn fault_answer(
        &mut self,
        f: &Frame,
        mut facts: Facts,
        deps: &[Arc<FaultAns>],
        why: Why,
        latest: Option<&str>,
        memo: bool,
    ) -> Result<Arc<FaultAns>, EngineError> {
        let (fault, stop) = match why {
            Why::Fault(fault) => (fault, None),
            Why::Stop(stopped) => (Fault::Stop, Some(stopped)),
        };
        facts.memo &= deps.iter().all(|d| d.memo);
        facts.rest_on_faults(deps);
        let faulted: Vec<String> = deps.iter().map(|d| d.id.clone()).collect();
        // Not known where the fault holds as of its asof only, or rests on what is no cell's.
        let lin = if latest.is_some() && memo { facts.lin.clone() } else { None };
        let (known, lo, hi) = match latest {
            None => (f.asof.clone(), f.asof.clone(), Some(just_after(&f.asof))),
            Some(latest) => {
                let tx = facts.tx.clone().unwrap_or_else(|| MIN_INSTANT.to_string());
                let known = self
                    .binding_asof(latest.to_string(), &facts.names, &f.asof)
                    .map_err(|e| engine_error(e, &f.id))?
                    .max(tx);
                (known.clone(), known, facts.hi.clone())
            }
        };
        Ok(Arc::new(FaultAns {
            id: f.id.clone(),
            cell: f.cell.clone(),
            fault,
            stop,
            known,
            lo,
            hi,
            names: facts.names,
            inputs: facts.inputs,
            faulted,
            memo: memo && facts.memo,
            lin,
        }))
    }

    /// The answer for frame `f`'s cell, evaluated to `value` from `read`: the version that
    /// did not validate, `cand`, when its value is the same (early cutoff: keep the current
    /// version); a receipt already signed for exactly these inputs; else a new receipt.
    fn answer_with(
        &mut self,
        f: &Frame,
        cand: Option<Arc<Parsed>>,
        value: Scalar,
        read: &[Rd],
        own: Names,
        how: How,
    ) -> Result<Arc<Ans>, EngineError> {
        let mut facts = self.facts(read, own);
        facts.rest_on_faults(&how.caught);
        if !how.traced {
            facts.lin = None;
        }
        if let Some(k) = &how.known {
            if *k > facts.latest {
                facts.latest = k.clone();
            }
        }
        // Later than what was read when a withdrawal made a read fail whose fault the runtime caught.
        let tx = facts.tx.clone().max(how.tx.clone()).unwrap_or_else(|| MIN_INSTANT.to_string());
        // Each input's answer holds from its `lo` on (its receipt's asof, or later when the
        // answer is a version validated or kept across a change of its own inputs). The latest
        // of these, of the members' asofs, of the transaction times read, and of the start of
        // every name binding relied on, is where this value is known (SPEC 8.2 rule 2); for an
        // asof-dependent function, the evaluation asof.
        let asof = if how.dependent {
            f.asof.clone()
        } else {
            let a =
                self.binding_asof(facts.latest.clone(), &facts.names, &f.asof).map_err(|e| engine_error(e, &f.id))?;
            a.max(tx.clone())
        };
        let (lo, hi) = if how.dependent {
            (f.asof.clone(), Some(just_after(&f.asof)))
        } else {
            (facts.lo.as_str().max(asof.as_str()).to_string(), facts.hi.clone())
        };
        let memo = how.memo && facts.memo;
        let licences = self.licences(read)?;
        let mut existing = None;
        if let Some(c) = &cand {
            if c.receipt.value() == &value
                && (!how.dependent || c.receipt.asof() == f.asof)
                && self.keepable(f, read, &licences, &c.receipt, same_way(read, &c.receipt), how.computed)?
            {
                existing = Some(c.clone());
            } else if self.scope.is_none() && c.receipt.tx() == tx && c.receipt.asof() == asof {
                // The new version would share the old one's (tx, asof), which the store's key
                // holds once (an input corrected with a tx earlier than another input's; a
                // version signed again for its licence): a receipt signed before for exactly
                // these inputs, with a licence the rule allows, is reused rather than signing
                // another.
                existing = self.signed_before(f, &facts.entries, &value, &licences)?;
            }
        }
        if let Some(p) = existing {
            count_publisher(&mut facts.lin, &f.cell, p.receipt.licence());
            // The stored version stands for this answer: its check is moved as a recheck's is, when this evaluation is
            // one a check can speak for (as for a new version below).
            if how.computed
                && self.current
                && cand.as_ref().is_some_and(|c| c.receipt.hash() == p.receipt.hash())
                && !self.holds_until(f, &facts.hi, facts.lin.as_ref(), &facts.names)?
            {
                let kept = self.keep_check(f, &p.receipt, &facts, &licences, how.dependent)?;
                self.stood_again += usize::from(kept);
            }
            let r = &p.receipt;
            let lin = facts.lin.as_ref().filter(|_| !how.dependent);
            let judged = self.judged(r.licence(), &facts.names, lin, &f.cell).map_err(|e| engine_error(e, &f.id))?;
            return Ok(Arc::new(Ans {
                id: f.id.clone(),
                hash: r.hash().to_string(),
                bytes: p.bytes.clone(),
                value,
                tx: r.tx().to_string(),
                asof: r.asof().to_string(),
                licence: r.licence().to_string(),
                lo: lo.as_str().max(r.asof()).to_string(),
                hi,
                names: facts.names,
                cell: f.cell.clone(),
                inputs: facts.inputs,
                caught: how.caught.iter().map(|f| f.id.clone()).collect(),
                memo,
                lin: if how.dependent { None } else { facts.lin },
                judged,
                listed: how.memo,
            }));
        }
        // Licence inheritance (SPEC 8.5): the licence of the receipt to be issued now, or a
        // refusal (nothing is signed; the request fails, and with it every reader).
        let issued = self.issued.clone();
        let rule = self.inherit(f, &licences, &issued, &self.eng.licence.clone())?;
        let Some(licence) = rule.licence else {
            return Err(EngineError::Unlicensed { cell_id: f.id.clone(), reason: rule.reason });
        };
        count_publisher(&mut facts.lin, &f.cell, &licence);
        let lin = facts.lin.as_ref().filter(|_| !how.dependent);
        let judged = self.judged(&licence, &facts.names, lin, &f.cell).map_err(|e| engine_error(e, &f.id))?;
        if self.scope.is_some() {
            // A scenario writes nothing: its answer is unsigned, and nothing is kept.
            return Ok(Arc::new(Ans {
                id: f.id.clone(),
                hash: scoped_hash(&f.id, &value),
                bytes: Arc::new(Vec::new()),
                value,
                tx,
                asof,
                licence,
                lo,
                hi,
                names: facts.names,
                cell: f.cell.clone(),
                inputs: facts.inputs,
                caught: how.caught.iter().map(|f| f.id.clone()).collect(),
                memo: false,
                lin: if how.dependent { None } else { facts.lin },
                judged,
                listed: how.memo,
            }));
        }
        let summary = match &self.eng.summary {
            Some(s) => s(&f.cell),
            None => format!("{} computed by {}.", f.cell.function_name(), self.eng.host),
        };
        let receipt = ReceiptBuilder::new()
            .cell(f.cell.clone())
            .value(value.clone())
            .valid(valid_args(&f.cell, &f.desc))
            .asof(asof.clone())
            .tx(tx.clone())
            .issued(self.issued.clone())
            .publisher(f.cell.ns.clone())
            .signer_host(self.eng.host.clone())
            .inputs(facts.entries.iter().cloned())
            .licence(licence.clone())
            .summary(summary)
            .sign(&self.eng.key)
            .map_err(EngineError::Sign)?;
        let bytes = Arc::new(receipt_json(&receipt));
        let hash = receipt.hash().to_string();
        for rd in read {
            if let Rd::Slice(s) = rd {
                self.note_slice(s);
            }
        }
        let written = how.computed && !how.dependent && !self.stores_nothing();
        let check = if written && !self.holds_until(f, &facts.hi, facts.lin.as_ref(), &facts.names)? {
            Self::check_for(f, facts.lin.as_ref(), &facts.names, &licences, how.dependent, false)
        } else {
            None
        };
        self.fresh.push(Fresh {
            cell_id: f.id.clone(),
            tx: tx.clone(),
            hash: hash.clone(),
            bytes: bytes.clone(),
            computed: how.computed,
            check,
            asof: f.asof.clone(),
            inputs: facts.inputs.clone(),
        });
        Ok(Arc::new(Ans {
            id: f.id.clone(),
            hash,
            bytes,
            value,
            tx,
            asof,
            licence,
            lo,
            hi,
            names: facts.names,
            cell: f.cell.clone(),
            inputs: facts.inputs,
            caught: how.caught.iter().map(|f| f.id.clone()).collect(),
            memo,
            lin: if how.dependent { None } else { facts.lin },
            judged,
            listed: how.memo,
        }))
    }

    /// The asof of a new receipt: the latest of `latest` and the start of every name binding
    /// the value relied on (`names`: the names read, transitively, as of `asof` or of their
    /// own transaction time). From then on, up to the asof, the inputs and the names are as
    /// they were read, so the receipt's value is the cell's value as of its own asof.
    fn binding_asof(&mut self, latest: String, names: &Names, asof: &str) -> Result<String, EvalError> {
        let mut out = latest;
        for ((name, at), hash) in names {
            match self.binding(name, at.as_deref().unwrap_or(asof))? {
                Some((h, start)) if h == *hash => {
                    if start > out {
                        out = start;
                    }
                }
                // Not as recorded (cannot happen: every name was resolved in this request):
                // the asof, at which the names are known.
                _ => return Ok(asof.to_string()),
            }
        }
        Ok(out)
    }

    /// A stored receipt of frame `f`'s cell by this mesh with exactly the inputs `entries`
    /// and `value`, and a licence the rule allows for the input licences `licences`
    /// ([`entitled_with`](Req::entitled_with)).
    fn signed_before(
        &mut self,
        f: &Frame,
        entries: &BTreeSet<String>,
        value: &Scalar,
        licences: &[String],
    ) -> Result<Option<Arc<Parsed>>, EngineError> {
        let id = f.id.as_str();
        let Some(first) = entries.iter().next() else { return Ok(None) };
        let candidates = if first.starts_with("slice:") {
            self.eng.store.slice_dependents(first).map_err(|e| StoreError::new("slice_dependents", e))?
        } else {
            self.eng.store.dependents(first).map_err(|e| StoreError::new("dependents", e))?
        };
        for h in candidates {
            let Some(p) = self.receipt(&h)? else { continue };
            let r = &p.receipt;
            if r.signer_host() == self.eng.host
                && r.value() == value
                && r.inputs().len() == entries.len()
                && r.inputs().iter().zip(entries.iter()).all(|(a, b)| a == b)
                && r.cell().id() == id
                && self.entitled_with(f, licences, r)?
            {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    /// The licences of the input receipts of `read` (SPEC 8.5): one per cell read, and a slice's members' distinct
    /// licences ([`slice_licences`](Req::slice_licences)). The rule depends on the set only.
    fn licences(&mut self, read: &[Rd]) -> Result<Vec<String>, EngineError> {
        let mut out = Vec::new();
        for rd in read {
            match rd {
                Rd::Cell { ans, .. } => out.push(ans.licence.clone()),
                Rd::Slice(s) => out.extend_from_slice(self.slice_licences(s)?),
            }
        }
        Ok(out)
    }

    /// The declarations of the publisher of namespace `ns` (the host of `ns`, SPEC 8.5), from
    /// its key document in the store; none when the store has no document for the host, or
    /// one without declarations.
    fn declarations(&mut self, ns: &str) -> Result<Option<Arc<Declarations>>, EngineError> {
        match self.publisher(ns) {
            Ok((d, _)) => Ok(d),
            Err(EvalError::Store(e)) => Err(e.into()),
            Err(e) => Err(engine_error(e, ns)),
        }
    }

    /// The declarations of the host of `ns` and when its key document was validated (empty with no document), both from
    /// one read of the store for the request.
    fn publisher(&mut self, ns: &str) -> Result<Publisher, EvalError> {
        let host = ns.split('/').next().unwrap_or(ns);
        if let Some(p) = self.publishers.get(host) {
            return Ok(p.clone());
        }
        let p = match self.eng.store.namespace(host).map_err(store_err("namespace"))? {
            // The store checked the document when it was recorded (SPEC 9.2).
            Some(n) => (
                KeyDocument::from_json(host, &n.keydoc).ok().and_then(|k| k.declarations).map(Arc::new),
                n.validated_at,
            ),
            None => (None, String::new()),
        };
        self.publishers.insert(host.to_string(), p.clone());
        Ok(p)
    }

    /// Licence inheritance (SPEC 8.5, core's `inherit_licence`) for frame `f`'s cell over the
    /// input licences `licences`, for a receipt issued at `issued`; `mesh_licence` for a cell
    /// with no input. The publisher's declarations are read only when the rule needs them (a
    /// restricted input). Then the local acceptance rule (E1) applies to a refusal it may
    /// override (`accept`).
    fn inherit(
        &mut self,
        f: &Frame,
        licences: &[String],
        issued: &str,
        mesh_licence: &str,
    ) -> Result<Rule, EngineError> {
        let function = f.cell.function_name();
        let without = inherit_licence(licences, None, &function, issued, mesh_licence);
        let core = if matches!(without.reason, LicenceReason::NotDeclared | LicenceReason::DeclarationNotOpen) {
            let d = self.declarations(&f.cell.ns)?;
            inherit_licence(licences, d.as_deref(), &function, issued, mesh_licence)
        } else {
            without
        };
        self.accept(f, licences, Rule { licence: core.licence, reason: core.reason })
    }

    /// The local acceptance policy (engine 0.6.1, E1; D4.1): on an unrooted host, a refusal of
    /// core over restricted input licences (`not_declared`, `declaration_not_open`,
    /// `restricted_conflict`) is computed when every restricted input licence is accepted, under
    /// the one licence or LOCAL_DERIVATION_LICENCE. Otherwise the refusal stands for a
    /// rooted host, and `NotAccepted` names the restricted licences not accepted. The accepted
    /// set is read now, so a memoised receipt is judged under the current set.
    fn accept(&self, f: &Frame, licences: &[String], rule: Rule) -> Result<Rule, EngineError> {
        if rule.licence.is_some() || !is_unrooted(&self.eng.host) || !overridable(rule.reason) {
            return Ok(rule);
        }
        if licences.iter().all(|l| is_open(l)) {
            return Ok(rule);
        }
        let accepted = self.eng.accepted.read().unwrap_or_else(|p| p.into_inner());
        match decide(licences, &accepted) {
            Verdict::Give(licence) => Ok(Rule { licence: Some(licence), reason: rule.reason }),
            Verdict::Missing(licences) => Err(EngineError::NotAccepted { cell_id: f.id.clone(), licences }),
        }
    }

    /// Whether receipt `r` of frame `f`'s cell may be reused over inputs with licences
    /// `licences`: entitled at its own `issued` (its licence is the rule's then, as the
    /// entitlement check judges it, SPEC 10.3; a declaration closed since does not matter),
    /// or its licence is the one the rule gives now.
    fn entitled_with(&mut self, f: &Frame, licences: &[String], r: &Receipt) -> Result<bool, EngineError> {
        let then = self.inherit(f, licences, r.issued(), r.licence())?;
        if then.licence.as_deref() == Some(r.licence()) {
            return Ok(true);
        }
        let issued = self.issued.clone();
        let now = self.inherit(f, licences, &issued, &self.eng.licence.clone())?;
        Ok(now.licence.as_deref() == Some(r.licence()))
    }

    /// [`keepable`](Req::keepable) over the licences of `read`, of which each gave its value.
    fn reusable(&mut self, f: &Frame, read: &[Rd], r: &Receipt, unchanged: bool) -> Result<bool, EngineError> {
        if r.inputs().is_empty() {
            return Ok(true);
        }
        let licences = self.licences(read)?;
        self.keepable(f, read, &licences, r, unchanged, true)
    }

    /// Whether receipt `r` of frame `f`'s cell may be given for the value over `read`, whose licences are `licences`: it is
    /// [entitled](Req::entitled_with), and, unless its inputs are `unchanged`, the rule allows a computation over them now.
    /// To say that the value also comes from other inputs is a new statement (SPEC 8.5): a permission closed since covers
    /// what was issued while it was open, not that. `whole`: nothing the evaluation read failed.
    fn keepable(
        &mut self,
        f: &Frame,
        read: &[Rd],
        licences: &[String],
        r: &Receipt,
        unchanged: bool,
        whole: bool,
    ) -> Result<bool, EngineError> {
        if !self.entitled_with(f, licences, r)? {
            return Ok(false);
        }
        if unchanged || licences.iter().all(|l| is_open(l)) {
            return Ok(true);
        }
        let issued = self.issued.clone();
        let now = self.inherit(f, licences, &issued, &self.eng.licence.clone())?;
        Ok(now.licence.is_some() || (whole && self.stood_on(f, read)?))
    }

    /// Whether the held version of frame `f` was last found to stand on just these inputs: each was in the store then, at the
    /// check kept with the version, and means what it did. That statement was made when it was allowed. What cannot be
    /// told from the store (no check, a list read at keys, a pinned read, one at another time) is no.
    fn stood_on(&mut self, f: &Frame, read: &[Rd]) -> Result<bool, EngineError> {
        let Some(row) = f.held.clone() else { return Ok(false) };
        if self.scope.is_some() || f.asof < row.checked_recorded {
            return Ok(false);
        }
        let named = |name: &str, hash: &str| {
            let mut names = row.lineage.names.iter().zip(&row.lineage.name_fns);
            names.any(|(n, h)| n == name && h == hash)
        };
        for rd in read {
            let stood = match rd {
                Rd::Cell { ans, at: None } => {
                    named(&ans.cell.function_name(), &ans.cell.fn_hash) && self.stood_at(ans, &row, &f.asof)?
                }
                Rd::Cell { .. } => false,
                Rd::Slice(s) if !named(&s.fn_name, &s.fn_hash) => false,
                Rd::Slice(s) if s.computed => {
                    let mut all = true;
                    for a in &s.member_ans {
                        all = all && self.stood_at(a, &row, &f.asof)?;
                    }
                    all
                }
                Rd::Slice(s) => s.seen_seq > 0 && s.seen_seq <= row.checked_seq,
            };
            if !stood {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the receipt of `ans` answered already at the check `row` of a version that reads it.
    fn stood_at(&self, ans: &Ans, row: &datumesh_store::CheckRow, asof: &str) -> Result<bool, EngineError> {
        let Some(desc) = self.eng.descriptor_of(&ans.cell.fn_hash)? else { return Ok(false) };
        if desc.lang == STORED {
            let found = self
                .eng
                .store
                .stored_asof_with_receipt(&ans.id, asof)
                .map_err(|e| StoreError::new("stored_asof", e))?;
            return Ok(found.is_some_and(|(v, _)| v.receipt_hash == ans.hash && v.seq <= row.checked_seq));
        }
        match self.eng.store.held_check(&ans.id, asof) {
            Ok(Some((v, Some(own)))) => Ok(v.receipt_hash == ans.hash
                && own.born_seq <= row.checked_seq
                && own.born_recorded <= row.checked_recorded),
            Ok(_) | Err(datumesh_store::Error::Unsupported(_)) => Ok(false),
            Err(e) => Err(StoreError::new("held_check", e).into()),
        }
    }

    /// The distinct licences of a slice read's members, as the licence rule reads them (a stored member's from its
    /// receipt; a scoped member counts with the mesh's own licence). Found once for each read and kept with it:
    /// receipts never change, and with each member, for the copies a scenario makes of the list. No receipt is read but those of
    /// `s`'s own members. What the licences allow is judged by each request.
    fn slice_licences<'s>(&self, s: &'s SliceRead) -> Result<&'s [String], EngineError> {
        if let Some(l) = s.licences.get() {
            return Ok(l);
        }
        let mut seen: HashSet<Arc<str>> = HashSet::new();
        let mut out: Vec<String> = Vec::new();
        // The licence's one text in this list.
        let mut add = |l: &str| -> Arc<str> {
            if let Some(held) = seen.get(l) {
                return held.clone();
            }
            let l: Arc<str> = Arc::from(l);
            seen.insert(l.clone());
            out.push(l.to_string());
            l
        };
        if s.computed {
            for a in &s.member_ans {
                add(&a.licence);
            }
        } else {
            for m in &s.members {
                if m.scoped {
                    add(&self.eng.licence);
                    continue;
                }
                if let Some(l) = m.licence.as_ref().and_then(|l| l.get()) {
                    add(l);
                    continue;
                }
                let Some(p) = self.receipt(&m.hash)? else {
                    return Err(StoreError::new(
                        "receipt",
                        datumesh_store::Error::NotFound { what: "receipt", key: m.hash.clone() },
                    )
                    .into());
                };
                let found = add(p.receipt.licence());
                if let Some(l) = &m.licence {
                    // Set meanwhile by another request: the same receipt's.
                    let _ = l.set(found);
                }
            }
        }
        Ok(s.licences.get_or_init(|| out))
    }

    /// Whether the request writes nothing but slice definitions: a read as of a past time when
    /// the engine does not store those (`store_past_reads`), a scenario, or the walk of a figure's way.
    pub(crate) fn stores_nothing(&self) -> bool {
        self.scope.is_some() || self.apart || self.ways.is_some() || (!self.current && !self.eng.store_past_reads)
    }

    /// Before anything is stored (since 0.8.1, the stale read of 0.7.0): a new receipt that read a
    /// stored cell from the memo is kept only while that cell's version as of the asof it was read at
    /// is still the one read (or one of the same value). Otherwise another process wrote a version the
    /// memo did not know of: the receipt is not stored, nor any new receipt that read it, the value is
    /// answered all the same (it is computed again by the next request), and the memo is cleared
    /// (what this request learned goes with it, [`crate::memo`]). Inputs read from the store in this
    /// request are not asked again: the order number the result is born at is below any version they
    /// missed, so later reads judge it by its lineage check. One statement for each distinct stored
    /// input taken from the memo by a request that makes a new receipt; none otherwise.
    fn drop_stale_fresh(&mut self) -> Result<(), EngineError> {
        if self.from_memo.is_empty() || self.fresh.is_empty() {
            return Ok(());
        }
        let mut dropped: HashSet<String> = HashSet::new();
        let mut stands: HashMap<String, bool> = HashMap::new();
        let mut stale = false;
        for f in std::mem::take(&mut self.fresh) {
            let mut keep = true;
            for u in &f.inputs {
                let Use::Cell { id, cell, hash, value, at: None } = u else { continue };
                if dropped.contains(hash) {
                    keep = false;
                    break;
                }
                if !self.from_memo.contains(hash) {
                    continue;
                }
                let ok = match stands.get(hash) {
                    Some(ok) => *ok,
                    None => {
                        let ok = self.memo_input_stands(id, cell, hash, value, &f.asof)?;
                        stands.insert(hash.clone(), ok);
                        ok
                    }
                };
                if !ok {
                    stale = true;
                    keep = false;
                    break;
                }
            }
            if keep {
                self.fresh.push(f);
            } else {
                dropped.insert(f.hash.clone());
            }
        }
        if stale {
            tracing::warn!(target: "datumesh_engine", dropped = dropped.len(),
                "an input read from the memo was replaced in the store: nothing it reached is stored; memo cleared");
            self.backfill.clear();
            self.eng.memo.clear();
            self.eng.memo.clear_lists(true);
        }
        Ok(())
    }

    /// Whether the memo's answer `hash` (value `value`) of the cell `id` is still its version as of
    /// `asof` in the store, or one of the same value. Only a stored cell is asked; a computed one
    /// stands (its stored inputs are asked where they were read).
    fn memo_input_stands(
        &mut self,
        id: &str,
        cell: &Cell,
        hash: &str,
        value: &Scalar,
        asof: &str,
    ) -> Result<bool, EngineError> {
        match self.eng.descriptor_of(&cell.fn_hash)? {
            Some(d) if d.lang == STORED => {}
            _ => return Ok(true),
        }
        match self.eng.store.stored_asof(id, asof).map_err(|e| StoreError::new("stored_asof", e))? {
            Some(v) if v.receipt_hash == hash => Ok(true),
            Some(v) if !v.withdrawn => Ok(self.receipt(&v.receipt_hash)?.is_some_and(|p| p.receipt.value() == value)),
            _ => Ok(false),
        }
    }

    /// Stores the cells this request had finished when it stopped at its limit, at most `most` of them, as
    /// [`flush`](Req::flush) stores those of a request that ends; how many. The first finished: a cell's inputs are finished
    /// before it, so they are always among them. What waited, and the cell it stopped at, never got here. Cells held
    /// before are not among them: they are not made anew. But one that had to be evaluated again, gave the same value and has
    /// its check written now counts: the next question finds it held.
    pub(crate) fn keep_finished(&mut self, most: usize) -> Result<usize, EngineError> {
        if self.stores_nothing() {
            return Ok(0);
        }
        if self.fresh.len() > most {
            let dropped: HashSet<String> = self.fresh.drain(most..).map(|f| f.hash).collect();
            // Only the lists that a kept receipt cites.
            let cited: HashSet<&str> = self
                .fresh
                .iter()
                .flat_map(|f| &f.inputs)
                .filter_map(|u| match u {
                    Use::Slice(s) => Some(s.entry.as_str()),
                    Use::Cell { .. } => None,
                })
                .collect();
            self.slice_reads.retain(|_, s| cited.contains(s.entry.as_str()));
            // Nothing memoised rests on a receipt that is not stored.
            self.learned.retain(|e| matches!(e, Entry::Value(a) if !dropped.contains(&a.hash)));
            self.to_keep.clear();
            self.backfill.clear();
            self.stood_again = 0;
        }
        self.flush()?;
        Ok(self.written + self.stood_again)
    }

    /// Writes the request's new manifests, receipts and computed versions: manifests and
    /// receipts first (inputs before the receipts reading them), then the versions.
    pub(crate) fn flush(&mut self) -> Result<(), EngineError> {
        if self.scope.is_some() {
            self.fresh.clear();
            self.backfill.clear();
            self.slice_reads.clear();
            return Ok(());
        }
        // A slice's definition is kept once per distinct slice, a read as of a past time
        // included (CONTRACT-guard-patch G10); nothing else is stored by a past read when the
        // engine does not store those (`store_past_reads`, G10 and the mesh's setting).
        for s in self.slice_reads.values() {
            self.eng.store.put_slice_definition(&s.slice).map_err(|e| StoreError::new("put_slice_definition", e))?;
        }
        if self.stores_nothing() {
            // What a past read made is handed to a caller that asks for it (`keep_unstored`, since 0.8.1); a
            // scenario's is not (its values are the scenario's).
            if self.scope.is_none() && crate::unstored::keeping() {
                crate::unstored::keep(
                    self.fresh.iter().map(|f| (f.hash.as_str(), f.bytes.as_slice())),
                    self.slice_reads
                        .values()
                        .filter(|s| s.set.is_some())
                        .map(|s| (s.entry.as_str(), s.manifest.as_slice())),
                );
            }
            self.fresh.clear();
            self.backfill.clear();
            self.slice_reads.clear();
            return Ok(());
        }
        self.write_moves()?;
        self.drop_stale_fresh()?;
        // Nothing is written when a receipt would be (SPEC 9.9): the store refuses the receipts
        // under a suspended namespace, and the manifests (not refused) are not written before.
        if !self.fresh.is_empty() {
            if let Some(ns) = self.eng.store.namespace(&self.eng.host).map_err(|e| StoreError::new("namespace", e))? {
                if let Some(since) = ns.suspended_at {
                    return Err(EngineError::NamespaceSuspended { host: self.eng.host.clone(), suspended_at: since });
                }
            }
        }
        // The member-set row of every slice read (G2), and its manifest under the policy (G1).
        let reads: Vec<Arc<SliceRead>> = self.slice_reads.values().cloned().collect();
        for s in reads {
            let Some(set) = &s.set else { continue };
            // Written by this engine already: a kept list's record is not written again.
            if s.recorded.load(Ordering::Acquire) {
                continue;
            }
            let stored = match self.eng.manifests {
                // No extent gives these members again, and at keys the whole slice would be listed.
                _ if s.given || s.keys().is_some() => true,
                ManifestPolicy::Store => true,
                ManifestPolicy::MemberSetOnly => false,
                ManifestPolicy::StoreUpTo(n) => set.members().len() <= n,
            };
            if stored {
                self.eng.store.put_manifest(&s.manifest).map_err(|e| StoreError::new("put_manifest", e))?;
            }
            // Read at keys it has no row: one entry has one row, by which a reader of the whole slice would be judged.
            if s.keys().is_some() {
                s.recorded.store(true, Ordering::Release);
                continue;
            }
            // The members' distinct licences (G3): from their receipts, as the rule reads them.
            let mut row = datumesh_store::MemberSet::from_manifest(set, s.tx.as_deref(), &s.asof);
            row.licences = self.slice_licences(&s)?.to_vec();
            row.seen_seq = if s.given { GIVEN } else { s.seen_seq };
            self.eng.store.put_member_set(&row).map_err(|e| StoreError::new("put_member_set", e))?;
            // Each put has committed.
            s.recorded.store(true, Ordering::Release);
        }
        // Inputs first, many in one transaction (`put_cells` without versions checks each as `put_receipt` does); all of
        // them before the first version below, which names one.
        for chunk in self.fresh.chunks(RECEIPTS_AT_ONCE) {
            let put = match chunk {
                [one] => self.eng.store.put_receipt(&one.bytes).map(|_| ()),
                many => {
                    let items: Vec<datumesh_store::CellWrite<'_>> =
                        many.iter().map(|f| datumesh_store::CellWrite::new(&f.bytes, None)).collect();
                    self.eng.store.put_cells(&items).map(|_| ())
                }
            };
            put.map_err(|e| StoreError::new("put_receipt", e))?;
        }
        // Which entries were read at keys, before the version that a later request judges by them.
        let keyed: Vec<KeyedRead> = self.fresh.iter().filter(|f| f.computed).flat_map(keyed_reads).collect();
        if !keyed.is_empty() {
            match self.eng.store.put_keyed_reads(&keyed) {
                Ok(()) | Err(datumesh_store::Error::Unsupported(_)) => {}
                Err(e) => return Err(StoreError::new("put_keyed_reads", e).into()),
            }
        }
        // The versions, those with a check many in one transaction. Another receipt at a version's cell, tx and asof is
        // kept: the answer stands, as a receipt in the store that is not a computed version.
        let kept_other = |f: &Fresh| {
            tracing::warn!(target: "datumesh_engine", cell_id = %f.cell_id, receipt = %f.hash,
                "another computed receipt is recorded for this cell at the same tx and asof; kept that one");
        };
        let versions: Vec<&Fresh> = self.fresh.iter().filter(|f| f.computed).collect();
        for f in versions.iter().copied().filter(|f| f.check.is_none()) {
            match self.eng.store.put_computed(&f.cell_id, &f.tx, &f.hash) {
                Ok(()) => {}
                Err(datumesh_store::Error::Conflict { .. }) => kept_other(f),
                Err(e) => return Err(StoreError::new("put_computed", e).into()),
            }
        }
        let checked: Vec<(&Fresh, datumesh_store::ComputedWrite<'_>)> = versions
            .iter()
            .filter_map(|f| {
                let (lineage, born, born_asof) = f.check.as_ref()?;
                let born = (*born, born_asof.as_str());
                Some((*f, datumesh_store::ComputedWrite::new(&f.cell_id, &f.tx, &f.hash, lineage, born)))
            })
            .collect();
        for chunk in checked.chunks(VERSIONS_AT_ONCE) {
            let items: Vec<datumesh_store::ComputedWrite<'_>> = chunk.iter().map(|(_, w)| *w).collect();
            let outcomes = self.eng.store.put_computed_many(&items).map_err(|e| StoreError::new("put_computed", e))?;
            for (&(f, _), o) in chunk.iter().zip(outcomes) {
                if o == datumesh_store::ComputedOutcome::Conflict {
                    kept_other(f);
                }
            }
        }
        self.write_backfill()?;
        self.written = self.fresh.len();
        self.fresh.clear();
        self.slice_reads.clear();
        Ok(())
    }
}

/// The entries of a new receipt that were read at keys, and in no other way beside that.
fn keyed_reads(f: &Fresh) -> Vec<KeyedRead> {
    let slices: Vec<&Arc<SliceRead>> = f
        .inputs
        .iter()
        .filter_map(|u| match u {
            Use::Slice(s) => Some(s),
            Use::Cell { .. } => None,
        })
        .collect();
    let alone = |s: &SliceRead| slices.iter().filter(|o| o.entry == s.entry).count() == 1;
    let at = |s: &&Arc<SliceRead>| s.keys().filter(|_| alone(s)).map(|k| KeyedRead::new(&f.hash, &s.entry, k.names()));
    slices.iter().filter_map(at).collect()
}

/// The cells of `members`, those of the slice `slice` of a stored function, with their ids.
fn members_cells(slice: &Slice, members: &[MemberRec]) -> Vec<(String, Cell)> {
    let name = slice.function_name();
    members.iter().map(|m| (m.id.clone(), cell_named(&name, slice.fn_hash().to_string(), &m.args))).collect()
}

/// Whether one of the keys has none of `members`.
fn lacks_member(keys: &KeySet, members: &[MemberRec]) -> bool {
    let found: HashSet<Vec<Scalar>> = members.iter().filter_map(|m| keys.key_of(&m.args)).collect();
    keys.keys().any(|k| !found.contains(k))
}

/// A dependent computed cell a receipt reads ([`Req::scope_order`]).
struct Child {
    receipt: Arc<Parsed>,
    id: String,
    desc: Arc<FunctionDescriptor>,
}

/// Where the list `spec` of a stored function with these members holds from: the latest asof of a member, of a version
/// slice's end, and of what left it (`left`, as [`SliceRead::withdrawn`]).
fn holds_from(spec: &Spec, members: &[MemberRec], left: Option<&(String, String)>) -> Option<String> {
    let to = match spec {
        Spec::Versions { to } => Some(to.clone()),
        Spec::Cells { .. } | Spec::Valued { .. } => None,
    };
    members.iter().map(|m| m.asof.clone()).chain(to).chain(left.map(|w| w.1.clone())).max()
}

/// The members of the list `read` of a stored function (`spec`), as recorded, with a scenario's changes as of `asof`: those
/// recorded without every cell the scenario changes, and every cell it gives a value that belongs to the slice, by its
/// arguments, its value and its keys; in key order, as the store gives them. The versions of a cell stay as recorded, but
/// for the value given to the cell. None when the scenario changes nothing in the list: then no member is copied.
fn apply_scope(scope: &Scope, read: &SliceRead, spec: &Spec, asof: &str) -> Option<Vec<MemberRec>> {
    let pattern = match spec {
        Spec::Cells { pattern } | Spec::Valued { pattern } => pattern,
        Spec::Versions { .. } => {
            if !read.members.iter().any(|m| scope.value_of(&m.id).is_some()) {
                return None;
            }
            let mut members = read.members.clone();
            for m in &mut members {
                if let Some(v) = scope.value_of(&m.id) {
                    m.value = v.clone();
                    m.hash = scoped_hash(&m.id, v);
                    m.scoped = true;
                }
            }
            return Some(members);
        }
    };
    let value = read.slice.value_part().map(|(_, value)| value);
    let mut given = Vec::new();
    for c in scope.given_to(&read.slice, pattern) {
        let Some(v) = &c.value else { continue };
        if value.is_some_and(|value| v != value) || read.keys().is_some_and(|k| !k.contains(&c.cell.args)) {
            continue;
        }
        let id = c.cell.id();
        given.push(MemberRec {
            hash: scoped_hash(&id, v),
            id,
            value: v.clone(),
            args: c.cell.args.clone(),
            tx: asof.to_string(),
            asof: asof.to_string(),
            recorded: asof.to_string(),
            scoped: true,
            licence: None,
        });
    }
    let leaves = scope.leaves(&read.slice);
    if given.is_empty() && read.members.iter().all(|m| leaves(&m.id, &m.args)) {
        return None;
    }
    let mut members: Vec<MemberRec> = read.members.iter().filter(|m| leaves(&m.id, &m.args)).cloned().collect();
    members.extend(given);
    members.sort_by(|a, b| cmp_keys(pattern, &a.args, &b.args).then_with(|| a.id.cmp(&b.id)));
    Some(members)
}

/// A cell's canonical call, as a cycle's path names it (SPEC 5.8): `<ns>/<fn>(<label>: <literal>,
/// ...)`, labels ascending, strings quoted with `"` doubled; no arguments: `()`.
pub(crate) fn canonical_call(cell: &Cell) -> String {
    let args: Vec<String> = cell
        .args
        .iter()
        .map(|(k, a)| {
            let literal = match a {
                Arg::Value(Scalar::String(s)) => format!("\"{}\"", s.replace('"', "\"\"")),
                Arg::Value(v) => v.lexical().to_string(),
                Arg::Slice => "*".to_string(),
            };
            format!("{k}: {literal}")
        })
        .collect();
    format!("{}/{}({})", cell.ns, cell.fn_name, args.join(", "))
}

/// An evaluation error from the engine's own lookups, as an evaluation sees it.
fn eng_eval(e: EngineError) -> EvalError {
    match e {
        EngineError::Store(e) => EvalError::Store(e),
        EngineError::Invalid(e) => EvalError::InvalidInput(e),
        other => EvalError::Runtime(other.to_string()),
    }
}

/// What running a root's frames ended with.
enum Ended {
    /// The root has its answer.
    Done,
    /// The root's stack would pass the depth limit at this pending cell: it runs first.
    Split(Pend),
}

/// Whether the members `old` (cell id, value) are the cells of `now` with the same values.
fn same_members(old: &[(String, Scalar)], now: &SliceRead) -> bool {
    if old.len() != now.members.len() {
        return false;
    }
    let mut a: Vec<(&str, &Scalar)> = old.iter().map(|(i, v)| (i.as_str(), v)).collect();
    let mut b: Vec<(&str, &Scalar)> = now.members.iter().map(|m| (m.id.as_str(), &m.value)).collect();
    a.sort_by(|x, y| x.0.cmp(y.0));
    b.sort_by(|x, y| x.0.cmp(y.0));
    a == b
}

/// Why a frame's runtime cannot finish this run, recorded at the first read that says so; it
/// wins over whatever the runtime returns.
enum Stop {
    /// Inputs to evaluate first.
    Pending(Vec<Pend>),
    /// An input with no value: neither has this cell.
    NotCovered,
    /// A cell read stopped, or a member of a slice read: so has this cell.
    Stopped(Arc<Stopped>),
    Fatal(EvalError),
}

/// The [`Inputs`] of one run of a frame's runtime.
struct Reader<'r, 'e> {
    req: &'r mut Req<'e>,
    asof: String,
    desc: &'r FunctionDescriptor,
    budget: Budget,
    /// What was read, by entry (and the transaction time of a cell read at one, or the key of a slice read at keys: beside
    /// it the same entry may be the whole slice, and the answer rests on both).
    read: BTreeMap<(String, Option<String>), Rd>,
    /// The names relied on, with their hashes.
    names: Names,
    stop: Option<Stop>,
    /// A read returned a fault (the runtime may have caught it), and since when it holds.
    faulted: bool,
    fault_known: String,
    /// The latest tx of the withdrawals a failed read met ([`SliceOutcome::NoMember`]).
    fault_tx: Option<String>,
    /// The latest instant `asof_compare` found at or before the asof: an asof candidate.
    compared: String,
    /// A time after the asof was established (`E_FORMULA_FUTURE` may be reported).
    future_seen: bool,
    /// A cell was read at a transaction time.
    at_read: bool,
    /// The asof was read.
    asof_read: bool,
    /// The faulted cells read, whose faults the answer rests on.
    fault_deps: Vec<Arc<FaultAns>>,
    /// A fault rests on something that is not a cell's fault (an absent slice member, which
    /// has no memo entry of its own): not memoised.
    unmemo: bool,
    /// While a way is walked: what was read, that which gave no value included.
    passed: Option<Vec<Passed>>,
}

impl Reader<'_, '_> {
    /// A read returned a fault that holds from `known` on: the faulted cell `dep`, or none
    /// when the fault is not a cell's (then the answer is not memoised).
    fn fault(&mut self, known: &str, dep: Option<Arc<FaultAns>>) {
        self.faulted = true;
        if known > self.fault_known.as_str() {
            self.fault_known = known.to_string();
        }
        match dep {
            Some(d) => self.fault_deps.push(d),
            None => self.unmemo = true,
        }
    }

    /// A read returned `E_FORMULA_FUTURE`: a fault that depends on the asof itself.
    fn future(&mut self) -> EvalError {
        self.faulted = true;
        self.asof_read = true;
        self.future_seen = true;
        EvalError::Fault(Fault::Future)
    }

    fn declared(&self, fn_name: &str) -> Result<(), EvalError> {
        if !self.desc.inputs.iter().any(|i| i == fn_name) || !fn_name.contains('/') {
            return Err(EvalError::UndeclaredInput { fn_name: fn_name.to_string() });
        }
        Ok(())
    }

    /// The descriptor stored under `fn_hash`: a hash with none is a store failure.
    fn descriptor_for(&self, fn_hash: &str) -> Result<Arc<FunctionDescriptor>, EvalError> {
        match self.req.eng.descriptor_of(fn_hash) {
            Ok(Some(d)) => Ok(d),
            Ok(None) => Err(EvalError::Store(StoreError::new(
                "descriptor",
                datumesh_store::Error::NotFound { what: "descriptor", key: fn_hash.to_string() },
            ))),
            Err(EngineError::Store(e)) => Err(EvalError::Store(e)),
            Err(EngineError::Invalid(e)) => Err(EvalError::InvalidInput(e)),
            Err(e) => Err(EvalError::Runtime(e.to_string())),
        }
    }

    /// The function `fn_name` means as of `at`, recorded as relied on (`key_at`: the
    /// transaction time it is read at, none for the evaluation's asof).
    fn function(
        &mut self,
        fn_name: &str,
        at: &str,
        key_at: Option<&str>,
    ) -> Result<(String, Arc<FunctionDescriptor>), EvalError> {
        let Some(fn_hash) = self.req.resolve(fn_name, at)? else {
            return Err(EvalError::NameUnresolved { fn_name: fn_name.to_string(), asof: at.to_string() });
        };
        self.names.insert((fn_name.to_string(), key_at.map(str::to_string)), fn_hash.clone());
        let desc = self.descriptor_for(&fn_hash)?;
        Ok((fn_hash, desc))
    }

    /// A single-cell read as of the evaluation's asof, or as of `at`.
    fn read_at(&mut self, fn_name: &str, args: &Args, at: Option<&str>) -> Result<Input, EvalError> {
        self.budget.charge_shared(1)?;
        self.declared(fn_name)?;
        let when = at.unwrap_or(&self.asof).to_string();
        let (fn_hash, desc) = self.function(fn_name, &when, at)?;
        let cell = cell_named(fn_name, fn_hash, args);
        self.cell_read(cell, desc, at, false)
    }

    /// A pinned read (SPEC 16.3 `super`): the cell of `fn_name` at `fn_hash`, with the
    /// descriptor stored under that hash, as of the evaluation's asof. The name is not resolved
    /// and no binding is recorded: the receipt is an input as any read's is.
    fn read_pinned_at(&mut self, fn_name: &str, fn_hash: &str, args: &Args) -> Result<Input, EvalError> {
        self.budget.charge_shared(1)?;
        self.declared(fn_name)?;
        let desc = self.descriptor_for(fn_hash)?;
        let cell = cell_named(fn_name, fn_hash.to_string(), args);
        self.cell_read(cell, desc, None, true)
    }

    /// Reads `cell` (its descriptor `desc`) as of the evaluation's asof, or as of `at`: a value
    /// is an input, a fault is returned (and recorded), a cell with no value or one to evaluate
    /// stops the run. `pinned`: read by its hash.
    fn cell_read(
        &mut self,
        cell: Cell,
        desc: Arc<FunctionDescriptor>,
        at: Option<&str>,
        pinned: bool,
    ) -> Result<Input, EvalError> {
        let when = at.unwrap_or(&self.asof).to_string();
        if let Some((k, _)) = cell.args.iter().find(|(_, a)| a.scalar().is_none()) {
            return Err(EvalError::InvalidInput(CoreError::new(
                ErrorCode::Slice,
                format!("$.args.{k}"),
                "an input is a cell, not a slice",
            )));
        }
        check_args(&cell, &desc).map_err(EvalError::InvalidInput)?;
        let id = cell.id();
        if at.is_some() {
            self.at_read = true;
        }
        if let Some(passed) = &mut self.passed {
            passed.push(Passed::Cell { id: id.clone(), cell: cell.clone(), at: at.map(str::to_string), pinned });
        }
        let found = self.req.lookup(&cell, &id, desc, &when)?;
        match found {
            Lookup::Ready(Done::Value(a)) => {
                let input = Input::new(a.value.clone(), a.hash.clone(), a.tx.clone(), a.asof.clone());
                let at = at.map(str::to_string);
                self.read.insert((a.hash.clone(), at.clone()), Rd::Cell { ans: a, at });
                Ok(input)
            }
            Lookup::Ready(Done::Fault(fa)) => {
                let known = fa.known.clone();
                self.fault(&known, Some(fa.clone()));
                self.stop = fa.stop.clone().map(Stop::Stopped);
                Err(EvalError::Fault(fa.fault))
            }
            Lookup::Ready(Done::NotCovered | Done::Unsigned(..) | Done::Withdrawn(_)) => {
                self.stop = Some(Stop::NotCovered);
                Err(EvalError::InputNotCovered { cell_id: id })
            }
            Lookup::Eval(desc) => {
                self.stop = Some(Stop::Pending(vec![Pend { cell, id, desc, asof: when, whole: false }]));
                Err(EvalError::Suspended)
            }
        }
    }

    fn slice_read(
        &mut self,
        fn_name: &str,
        slice: Arc<Slice>,
        desc: Arc<FunctionDescriptor>,
        spec: Spec,
        given: Option<&Given>,
    ) -> Result<Arc<SliceRead>, EvalError> {
        let asof = self.asof.clone();
        let outcome = self.req.slice_at(fn_name, slice, desc, spec, given, &asof, true)?;
        if let Some(passed) = &mut self.passed {
            match &outcome {
                SliceOutcome::Ready(s) => passed.push(Passed::Slice(s.clone())),
                SliceOutcome::Pending(_) => {}
                // No list: the cells looked at, up to the one that made it fail.
                _ => passed.extend(std::mem::take(&mut self.req.looked).into_iter().map(|(id, cell)| Passed::Cell {
                    id,
                    cell,
                    at: None,
                    pinned: false,
                })),
            }
        }
        match outcome {
            SliceOutcome::Ready(s) => {
                // 1 + members, once the members are obtained.
                self.budget.charge_shared(1 + s.members.len() as u64)?;
                self.read.insert((s.entry.clone(), s.keys().map(|_| s.key.clone())), Rd::Slice(s.clone()));
                Ok(s)
            }
            SliceOutcome::Pending(list) => {
                self.stop = Some(Stop::Pending(list));
                Err(EvalError::Suspended)
            }
            SliceOutcome::Absent(known) => {
                self.fault(&known, None);
                Err(EvalError::Fault(Fault::Absent))
            }
            // The fault rests on what no input names: on there being no such cell at the keys. So neither it nor what a runtime
            // puts in its place is kept, in the memo or as a computed version (`Reader::fault` with no cell).
            SliceOutcome::NoMember(left) => {
                let (tx, known) = left.unzip();
                self.fault_tx = self.fault_tx.take().max(tx);
                self.fault(known.as_deref().unwrap_or(MIN_INSTANT), None);
                Err(EvalError::Fault(Fault::Absent))
            }
            SliceOutcome::Stopped(fa) => {
                // It rests on the members before the one that stopped as well, which have no entry here: not memoised.
                self.unmemo = true;
                self.fault(&fa.known, Some(fa.clone()));
                self.stop = fa.stop.clone().map(Stop::Stopped);
                Err(EvalError::Fault(Fault::Stop))
            }
        }
    }

    /// Records the first error that must stop the run.
    fn guard<T>(&mut self, r: Result<T, EvalError>) -> Result<T, EvalError> {
        if let Err(e) = &r {
            if !matches!(e, EvalError::Suspended | EvalError::InputNotCovered { .. } | EvalError::Fault(_)) {
                self.stop = Some(Stop::Fatal(e.clone()));
            }
        }
        r
    }

    /// The error of a read made after the run had to stop.
    fn stopped(&self) -> Option<EvalError> {
        match &self.stop {
            Some(Stop::Pending(..)) => Some(EvalError::Suspended),
            Some(Stop::NotCovered) => Some(EvalError::InputNotCovered { cell_id: String::new() }),
            Some(Stop::Stopped(_)) => Some(EvalError::Fault(Fault::Stop)),
            Some(Stop::Fatal(e)) => Some(e.clone()),
            None => None,
        }
    }
}

fn instant_arg(s: &str, what: &str) -> Result<(), EvalError> {
    lexical::check_instant(s, what).map_err(EvalError::InvalidInput)
}

impl Inputs for Reader<'_, '_> {
    fn receipt_terms(&mut self, receipt: &str) -> Result<Option<ReceiptTerms>, EvalError> {
        let found = self.req.receipt(receipt).map_err(|e| match e {
            EngineError::Store(e) => EvalError::Store(e),
            e => EvalError::Runtime(e.to_string()),
        })?;
        Ok(found.map(|p| ReceiptTerms {
            licence: p.receipt.licence().to_string(),
            signer_host: p.receipt.signer_host().to_string(),
        }))
    }

    fn read(&mut self, fn_name: &str, args: &Args) -> Result<Scalar, EvalError> {
        self.read_cell(fn_name, args).map(|i| i.value)
    }

    fn read_cell(&mut self, fn_name: &str, args: &Args) -> Result<Input, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = self.read_at(fn_name, args, None);
        self.guard(r)
    }

    fn read_asof(&mut self, fn_name: &str, args: &Args, t: &str) -> Result<Input, EvalError> {
        // The time first, even after the run had to stop (SPEC 15.13).
        if let Some(e) = self.stopped().filter(|_| is_instant(t) && t <= self.asof.as_str()) {
            return Err(e);
        }
        let r = (|| {
            instant_arg(t, "$.t")?;
            if t > self.asof.as_str() {
                return Err(self.future());
            }
            self.read_at(fn_name, args, Some(t))
        })();
        self.guard(r)
    }

    fn read_pinned(&mut self, fn_name: &str, fn_hash: &str, args: &Args) -> Result<Input, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = self.read_pinned_at(fn_name, fn_hash, args);
        self.guard(r)
    }

    fn read_slice(&mut self, fn_name: &str, pattern: &SlicePattern) -> Result<Vec<Member>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            let asof = self.asof.clone();
            let (fn_hash, desc) = self.function(fn_name, &asof, None)?;
            let slice = cells_slice(fn_name, &fn_hash, &desc, pattern).map_err(EvalError::InvalidInput)?;
            let s = self.slice_read(fn_name, Arc::new(slice), desc, Spec::Cells { pattern: pattern.clone() }, None)?;
            Ok(s.members.iter().map(|m| Member::new(m.args.clone(), m.input())).collect())
        })();
        self.guard(r)
    }

    fn read_slice_at(
        &mut self,
        fn_name: &str,
        pattern: &SlicePattern,
        cells: &[Args],
    ) -> Result<Vec<Member>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            let asof = self.asof.clone();
            let (fn_hash, desc) = self.function(fn_name, &asof, None)?;
            let slice = cells_slice(fn_name, &fn_hash, &desc, pattern).map_err(EvalError::InvalidInput)?;
            if desc.lang == STORED {
                return Err(EvalError::Runtime(format!("{fn_name} is stored: its slice has the cells recorded")));
            }
            let given = Given::new(&slice, &desc, pattern, cells).map_err(EvalError::InvalidInput)?;
            let spec = Spec::Cells { pattern: pattern.clone() };
            let s = self.slice_read(fn_name, Arc::new(slice), desc, spec, Some(&given))?;
            Ok(s.members.iter().map(|m| Member::new(m.args.clone(), m.input())).collect())
        })();
        self.guard(r)
    }

    fn read_where(&mut self, fn_name: &str, pattern: &SlicePattern, value: &Scalar) -> Result<Vec<Member>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            let asof = self.asof.clone();
            let (fn_hash, desc) = self.function(fn_name, &asof, None)?;
            let cells = cells_slice(fn_name, &fn_hash, &desc, pattern).map_err(EvalError::InvalidInput)?;
            if desc.lang != STORED {
                return Err(EvalError::Runtime(format!("{fn_name} is computed: its cells have no recorded values")));
            }
            // A row recorded with a value of another type than the declared one does not have the value (SPEC 15.13).
            if value.ty() != desc.signature.returns.ty {
                return Err(EvalError::InvalidInput(CoreError::new(
                    ErrorCode::CanonType,
                    "$.value.type",
                    "the value is not of the function's return type",
                )));
            }
            let slice = Slice::by_value(cells, value.clone()).map_err(EvalError::InvalidInput)?;
            let spec = Spec::Valued { pattern: pattern.clone() };
            let s = self.slice_read(fn_name, Arc::new(slice), desc, spec, None)?;
            Ok(s.members.iter().map(|m| Member::new(m.args.clone(), m.input())).collect())
        })();
        self.guard(r)
    }

    fn read_slice_at_keys(
        &mut self,
        fn_name: &str,
        pattern: &SlicePattern,
        keys: &KeySet,
    ) -> Result<Vec<Member>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            let asof = self.asof.clone();
            let (fn_hash, desc) = self.function(fn_name, &asof, None)?;
            let slice = cells_slice(fn_name, &fn_hash, &desc, pattern).map_err(EvalError::InvalidInput)?;
            if desc.lang != STORED {
                return Err(EvalError::Runtime(format!("{fn_name} is computed: its slice is read at given cells")));
            }
            let given = Given::at_keys(&slice, &desc, pattern, keys.clone()).map_err(EvalError::InvalidInput)?;
            let spec = Spec::Cells { pattern: pattern.clone() };
            let s = self.slice_read(fn_name, Arc::new(slice), desc, spec, Some(&given))?;
            Ok(s.members.iter().map(|m| Member::new(m.args.clone(), m.input())).collect())
        })();
        self.guard(r)
    }

    fn read_versions(&mut self, fn_name: &str, args: &Args, from: &str, to: &str) -> Result<Vec<Input>, EvalError> {
        // The times first, even after the run had to stop (SPEC 15.13).
        let times_ok = is_instant(from) && is_instant(to) && to <= self.asof.as_str();
        if let Some(e) = self.stopped().filter(|_| times_ok) {
            return Err(e);
        }
        let r = (|| {
            instant_arg(from, "$.from")?;
            instant_arg(to, "$.to")?;
            if to > self.asof.as_str() {
                return Err(self.future());
            }
            self.declared(fn_name)?;
            let asof = self.asof.clone();
            let (fn_hash, desc) = self.function(fn_name, &asof, None)?;
            let (ns, f) = fn_name.rsplit_once('/').unwrap_or(("", fn_name));
            let cell = Cell { ns: ns.to_string(), fn_name: f.to_string(), fn_hash, args: args.clone() };
            check_args(&cell, &desc).map_err(EvalError::InvalidInput)?;
            if desc.lang != STORED {
                return Err(EvalError::InvalidInput(CoreError::new(
                    ErrorCode::Slice,
                    "$",
                    "versions() of a computed function: versions are of stored cells",
                )));
            }
            let slice = versions_slice(&cell, from, to).map_err(EvalError::InvalidInput)?;
            let spec = Spec::Versions { to: to.to_string() };
            let s = self.slice_read(fn_name, Arc::new(slice), desc, spec, None)?;
            Ok(s.members.iter().map(MemberRec::input).collect())
        })();
        self.guard(r)
    }

    fn binding(&mut self, fn_name: &str, at: Option<&str>) -> Result<Option<FnBinding>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            if let Some(t) = at {
                instant_arg(t, "$.at")?;
            }
            let when = at.unwrap_or(&self.asof).to_string();
            let Some((fn_hash, start)) = self.req.binding(fn_name, &when)? else { return Ok(None) };
            let (_, descriptor) = self.function(fn_name, &when, at)?;
            Ok(Some(FnBinding { fn_hash, start, descriptor }))
        })();
        self.guard(r)
    }

    fn asof(&mut self) -> String {
        self.asof_read = true;
        self.asof.clone()
    }

    fn binding_peek(&mut self, fn_name: &str, at: Option<&str>) -> Result<Option<FnBinding>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            self.declared(fn_name)?;
            if let Some(t) = at {
                instant_arg(t, "$.at")?;
            }
            let when = at.unwrap_or(&self.asof).to_string();
            let Some((fn_hash, start)) = self.req.binding(fn_name, &when)? else { return Ok(None) };
            let descriptor = match self.req.eng.descriptor_of(&fn_hash) {
                Ok(Some(d)) => d,
                Ok(None) => {
                    return Err(EvalError::Store(StoreError::new(
                        "descriptor",
                        datumesh_store::Error::NotFound { what: "descriptor", key: fn_hash },
                    )))
                }
                Err(EngineError::Store(e)) => return Err(EvalError::Store(e)),
                Err(EngineError::Invalid(e)) => return Err(EvalError::InvalidInput(e)),
                Err(e) => return Err(EvalError::Runtime(e.to_string())),
            };
            Ok(Some(FnBinding::new(fn_hash, start, descriptor)))
        })();
        self.guard(r)
    }

    fn read_blob(&mut self, sha256: &str, length: u64) -> Result<Vec<u8>, EvalError> {
        if let Some(e) = self.stopped() {
            return Err(e);
        }
        let r = (|| {
            lexical::check_hex(sha256, 64, "$.sha256").map_err(EvalError::InvalidInput)?;
            let unavailable = |reason: String| EvalError::BlobUnavailable { sha256: sha256.to_string(), reason };
            let Some(bytes) = self.req.eng.store.blob(sha256).map_err(store_err("blob"))? else {
                return Err(unavailable("the store has no content for it".into()));
            };
            if bytes.len() as u64 != length {
                return Err(unavailable(format!("the content has {} bytes, the blob {length}", bytes.len())));
            }
            if datumesh_core::sha256_hex(&bytes) != sha256 {
                return Err(unavailable("the content has another SHA-256".into()));
            }
            Ok(bytes.into_owned())
        })();
        self.guard(r)
    }

    fn asof_compare(&mut self, t: &str) -> Result<std::cmp::Ordering, EvalError> {
        instant_arg(t, "$.t")?;
        let ord = t.cmp(self.asof.as_str());
        if ord == std::cmp::Ordering::Greater {
            // Changes once the asof reaches t: asof-dependent.
            self.asof_read = true;
            self.future_seen = true;
        } else if t > self.compared.as_str() {
            self.compared = t.to_string();
        }
        Ok(ord)
    }
}

/// The cell `fn_name` (`ns/name`) at `fn_hash`, with `args`.
fn cell_named(fn_name: &str, fn_hash: String, args: &Args) -> Cell {
    let (ns, f) = fn_name.rsplit_once('/').unwrap_or(("", fn_name));
    Cell { ns: ns.to_string(), fn_name: f.to_string(), fn_hash, args: args.clone() }
}

/// The request's error for an exhausted budget: its fuel, or its work.
pub(crate) fn exhausted(b: &Budget) -> EngineError {
    match b.exhausted() {
        crate::runtime::Exhausted::Work => EngineError::WorkExceeded { limit: b.work_limit() },
        _ => EngineError::BudgetExceeded { fuel: b.limit() },
    }
}

/// An evaluation error as the request's error, for the cell being evaluated.
pub(crate) fn engine_error(e: EvalError, cell_id: &str) -> EngineError {
    match e {
        EvalError::NoRuntime { lang } => EngineError::NoRuntime { lang, fn_hash: String::new() },
        EvalError::UndeclaredInput { fn_name } => EngineError::UndeclaredInput { fn_name },
        EvalError::Cycle { path } => EngineError::Cycle { path },
        EvalError::DepthExceeded { limit } => EngineError::DepthExceeded { limit },
        EvalError::BudgetExceeded { fuel } => EngineError::BudgetExceeded { fuel },
        EvalError::NameUnresolved { fn_name, asof } => EngineError::NameUnresolved { fn_name, asof },
        EvalError::Store(e) => e.into(),
        EvalError::InvalidInput(e) => EngineError::Invalid(e),
        EvalError::BlobUnavailable { sha256, reason } => EngineError::BlobUnavailable { sha256, reason },
        other => EngineError::Runtime { cell_id: cell_id.to_string(), message: other.to_string() },
    }
}

/// Parses a receipt the store returned (its canonical bytes).
pub(crate) fn parse_stored(hash: &str, bytes: &[u8]) -> Result<Parsed, StoreError> {
    match Receipt::from_json(bytes) {
        Ok(r) if r.hash() == hash => Ok(Parsed { bytes: Arc::new(bytes.to_vec()), receipt: r }),
        Ok(_) | Err(_) => Err(StoreError::new(
            "receipt",
            datumesh_store::Error::Invalid(CoreError::new(
                ErrorCode::InputInvalid,
                "$",
                format!("the store's receipt {hash} does not parse to that hash"),
            )),
        )),
    }
}

/// Parses a withdrawal the store returned (its canonical bytes): its reason and canonical
/// bytes, as the store gives them (`Withdrawal`, never a `Receipt`).
pub(crate) fn parse_withdrawal(hash: &str, bytes: &[u8]) -> Result<Withdrawn, StoreError> {
    match Withdrawal::from_json(bytes) {
        Ok(w) if w.hash() == hash => {
            Ok(Withdrawn { bytes: Arc::new(w.canonical().to_vec()), reason: w.withdrawn().to_string() })
        }
        Ok(_) | Err(_) => Err(StoreError::new(
            "receipt",
            datumesh_store::Error::Invalid(CoreError::new(
                ErrorCode::InputInvalid,
                "$",
                format!("the store's withdrawal {hash} does not parse to that hash"),
            )),
        )),
    }
}

/// Whether `s` is an instant (for the asof of `Resolver::evaluate`).
pub(crate) fn is_instant(s: &str) -> bool {
    lexical::check_instant(s, "$").is_ok()
}
