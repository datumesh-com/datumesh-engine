//! [`Engine`], [`EngineBuilder`] and [`Answer`].

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use datumesh_core::{
    lexical, Cell, CellRef, ClassDescriptor, Error as CoreError, ErrorCode, Evaluation, Fault, FunctionDescriptor,
    KeyDoc, Manifest, Resolver, Scalar, SigningKey, Slice,
};
use datumesh_store::Store;

use crate::cache::{Cache, Parsed};
use crate::check::{check_args, check_no_slice};
use crate::clock::{Clock, SystemClock};
use crate::error::{ConfigError, EngineError, EvalError, Stopped, StoreError};
use crate::eval::{exhausted, is_instant, parse_stored, Done, Req, Use};
use crate::memo::{Added, Limits, Memo};
use crate::runtime::{Budget, Runtime, Stopping};
use crate::slice::{extent_cells, spec_of, Spec};

/// How the engine stores the manifests of the slices its receipts read (CONTRACT-guard-patch G1).
/// A member-set row (G2) is written for every slice read, whatever the policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManifestPolicy {
    /// The manifest is stored, as today (datumesh-local keeps this one).
    #[default]
    Store,
    /// No manifest is stored: the member-set row only; the members are rebuilt on demand.
    MemberSetOnly,
    /// The manifest is stored when the slice has at most this many members; a longer one is not.
    StoreUpTo(usize),
}

/// The default depth limit: frames on the evaluation stack.
pub const DEFAULT_DEPTH_LIMIT: usize = 10_000;
/// The default fuel of a request: runtime steps plus input reads.
pub const DEFAULT_FUEL: u64 = 10_000_000;
/// The default work limit of a request, as a multiple of its fuel.
pub const DEFAULT_WORK_FACTOR: u64 = 16;
/// The default memo capacity, in entries.
pub const DEFAULT_MEMO_CAPACITY: usize = 1_000_000;
/// The members of stored lists kept between requests by default ([`EngineBuilder::kept_lists`]): about 1 kB each.
const DEFAULT_KEPT_MEMBERS: usize = 250_000;
/// The bytes of answers and lists kept between requests by default ([`EngineBuilder::cache_bytes`]).
const DEFAULT_CACHE_BYTES: usize = 256 << 20;

/// The answer to "the value of this cell as of A".
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The receipt that answers, canonical JSON text: for a stored cell the publisher's
    /// receipt as the store holds it; for a computed cell one signed by the engine.
    Receipt(Vec<u8>),
    /// Nothing answers as of A, and no receipt is given.
    ///
    /// `fault: None`: the function is unknown then, a stored cell has no version answering
    /// then, or a computed cell reads such an input. `fault: Some(code)`: the cell is a
    /// computed cell whose evaluation faulted (SPEC 15.12): it has no value, deterministically
    /// (the envelope's `fault`, SPEC 5.5). Since 0.3.0 the variant carries `fault`. It is never
    /// `Fault::Stop`: a cell that stopped is [`Stopped`](Answer::Stopped).
    NotCovered {
        /// The evaluation fault, if the cell has no value because of one.
        fault: Option<Fault>,
    },
    /// The cell is withdrawn as of A (SPEC 8.1, store 0.6.0): a stored cell whose latest
    /// version as of A is a withdrawal. It has no value, and no receipt of one: `receipt` is
    /// the withdrawal's canonical bytes (as `Resolver::receipt` gives them for its hash) and
    /// `reason` its `withdrawn` text. Since 0.6.0. A formula reading the cell alone has no
    /// value of it ([`NotCovered`](Answer::NotCovered)), and nothing is stored for the read.
    Withdrawn {
        /// The withdrawal's canonical bytes.
        receipt: Vec<u8>,
        /// The reason: the withdrawal's `withdrawn` member.
        reason: String,
    },
    /// The cell stopped (SPEC 15.12, `E_FORMULA_STOP`): its own formula, or that of a cell it reads at any
    /// depth, said that there is no value, and why. No receipt is given, one from before included: this is the
    /// current answer. Provisional.
    Stopped(Stopped),
}

impl Answer {
    /// `NotCovered` without a fault.
    pub const NOT_COVERED: Answer = Answer::NotCovered { fault: None };
}

/// The function computing a computed receipt's `summary`.
pub type SummaryFn = dyn Fn(&Cell) -> String + Send + Sync;

/// Builds an [`Engine`]: [`Engine::builder`].
pub struct EngineBuilder {
    pub(crate) store: Arc<dyn Store + Send + Sync>,
    pub(crate) host: String,
    pub(crate) key: Option<SigningKey>,
    pub(crate) key_file: Option<PathBuf>,
    pub(crate) runtimes: Vec<Arc<dyn Runtime>>,
    pub(crate) depth_limit: usize,
    pub(crate) fuel: u64,
    pub(crate) work_limit: Option<u64>,
    pub(crate) memo_capacity: usize,
    pub(crate) kept_members: usize,
    pub(crate) cache_bytes: usize,
    pub(crate) licence: String,
    pub(crate) summary: Option<Arc<SummaryFn>>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) accepted: BTreeSet<String>,
    pub(crate) manifests: ManifestPolicy,
    pub(crate) store_past_reads: bool,
    pub(crate) keep_at_limit: bool,
    pub(crate) keep_at_limit_most: usize,
}

impl EngineBuilder {
    /// How the manifests of the slices read are stored (default [`ManifestPolicy::Store`]).
    pub fn manifests(mut self, policy: ManifestPolicy) -> Self {
        self.manifests = policy;
        self
    }

    /// Whether a read as of a time before the clock's now stores what it makes: its receipt,
    /// computed version, member-set row and manifest (default true, as today). Off, such a read
    /// stores only the slice definitions (once per slice) (CONTRACT-guard-patch G10).
    pub fn store_past_reads(mut self, store: bool) -> Self {
        self.store_past_reads = store;
        self
    }

    /// Whether a question that stops at its limit ([`fuel`](EngineBuilder::fuel) or
    /// [`work_limit`](EngineBuilder::work_limit)) keeps the figures it had finished (default false: it stores nothing).
    ///
    /// On, each computed cell that was complete is stored and memoised as a question that ends stores it, its receipt
    /// signed when it was finished; the cell that stopped and those waiting for it are not. The error is the same, and
    /// [`kept_at_limit`](crate::kept_at_limit) says how many were kept. Asked again, the question finds them held and goes
    /// on from there. At most 10,000 cells new in the question are kept at one stop, the first finished. A read that
    /// stores nothing ([`store_past_reads`](EngineBuilder::store_past_reads)) keeps nothing, nor does a scenario, nor a
    /// question that fails for another reason. When keeping fails, the answer is the limit's error all the same.
    /// Provisional.
    pub fn keep_at_limit(mut self, keep: bool) -> Self {
        self.keep_at_limit = keep;
        self
    }

    /// The most cells kept at one stop, in place of 10,000: for tests.
    #[cfg(feature = "native-test")]
    pub fn keep_at_limit_most(mut self, cells: usize) -> Self {
        self.keep_at_limit_most = cells;
        self
    }

    /// The mesh's signing key.
    pub fn signing_key(mut self, key: SigningKey) -> Self {
        self.key = Some(key);
        self.key_file = None;
        self
    }

    /// The mesh's signing key, from a file holding its 32-byte seed: the 32 bytes, or 64 hex
    /// digits (an optional final newline). The only file the engine reads.
    pub fn signing_key_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.key_file = Some(path.into());
        self.key = None;
        self
    }

    /// Adds a runtime, for the language its [`Runtime::lang`] names.
    pub fn runtime(mut self, runtime: Arc<dyn Runtime>) -> Self {
        self.runtimes.push(runtime);
        self
    }

    /// The depth limit: frames on the evaluation stack (default 10,000).
    pub fn depth_limit(mut self, limit: usize) -> Self {
        self.depth_limit = limit;
        self
    }

    /// The fuel of each request: runtime steps plus input reads (default 10,000,000).
    pub fn fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self
    }

    /// The work limit of each request: every evaluation attempt (those discarded by a restart
    /// included) and the engine's validation reads, in fuel units (default 16 times the
    /// fuel). It bounds the total cost of a request beyond its normative fuel
    /// ([`EngineError::WorkExceeded`](crate::EngineError::WorkExceeded)). Since 0.3.0.
    pub fn work_limit(mut self, units: u64) -> Self {
        self.work_limit = Some(units);
        self
    }

    /// How many answers the memo keeps (default 1,000,000), the least recently used dropped first; see also
    /// [`cache_bytes`](EngineBuilder::cache_bytes). 0
    /// turns the memo off: every request then validates through the store.
    pub fn memo_capacity(mut self, entries: usize) -> Self {
        self.memo_capacity = entries;
        self
    }

    /// How much of the lists read the engine keeps between requests, as one shared copy
    /// each: at most `members` members in all (default 250,000, about 1 kB each; an empty list counts as one), the
    /// list used least recently dropped first. 0 keeps nothing. A kept list is used only while the store says that no
    /// version of the slice was stored since it was read, whoever wrote, so no answer depends on this setting. A list over
    /// a computed function is kept too, when the engine is told what its memo knows ([`Engine::memo_known_through`]):
    /// it is used while no version of a stored function it rests on was stored since.
    pub fn kept_lists(mut self, members: usize) -> Self {
        self.kept_members = members;
        self
    }

    /// The most bytes the engine keeps between requests, answers and lists together, by its own estimate (each shared
    /// thing counted once, the index of what read what included; [`MemoStats::bytes`]): default 256 MB, the least
    /// recently used dropped first, beside the limits in entries. `usize::MAX` sets no bound, 0 keeps nothing. No
    /// answer depends on it: what was dropped is validated from the store or computed again. The parsed receipts the
    /// engine caches take at most a quarter of it more.
    pub fn cache_bytes(mut self, bytes: usize) -> Self {
        self.cache_bytes = bytes;
        self
    }

    /// The mesh's own licence: an SPDX identifier or an https URL (default `CC-BY-4.0`).
    ///
    /// Since 0.4.1 (spec-0.4.3, SPEC 8.5) it is the `licence` of computed receipts with no
    /// input receipt (a constant, or only empty slices); a receipt with inputs inherits its
    /// licence from theirs (see the crate documentation, "Licence inheritance").
    pub fn licence(mut self, licence: impl Into<String>) -> Self {
        self.licence = licence.into();
        self
    }

    /// The `summary` of a computed receipt, from its cell. The default says which function
    /// the mesh computed: `"<namespace>/<function> computed by <mesh host>."`.
    pub fn summary(mut self, f: impl Fn(&Cell) -> String + Send + Sync + 'static) -> Self {
        self.summary = Some(Arc::new(f));
        self
    }

    /// The clock (default [`SystemClock`]).
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// The restricted licences this engine's operator has accepted (engine 0.6.1, E1). Used only
    /// on an unrooted host (`*.invalid`): when SPEC 8.5 refuses a computation over restricted
    /// input licences and every one of them is accepted, the result is computed (see the crate
    /// documentation, "Local acceptance"). On a rooted host the set is ignored. Replaces the
    /// set given before; [`Engine::set_accepted_licences`] changes it later.
    pub fn accepted_licences(mut self, licences: impl IntoIterator<Item = String>) -> Self {
        self.accepted = licences.into_iter().collect();
        self
    }

    /// Checks the configuration and builds the engine.
    pub fn build(self) -> Result<Engine, ConfigError> {
        lexical::check_dns_name(&self.host, "$.host").map_err(ConfigError::Host)?;
        let key = match (self.key, &self.key_file) {
            (Some(k), _) => k,
            (None, Some(path)) => read_seed(path)?,
            (None, None) => return Err(ConfigError::NoSigningKey),
        };
        lexical::check_licence(&self.licence, "$.licence").map_err(ConfigError::Licence)?;
        let mut runtimes: HashMap<String, Arc<dyn Runtime>> = HashMap::new();
        for rt in self.runtimes {
            let lang = rt.lang().to_string();
            if lang == STORED {
                return Err(ConfigError::Runtime("stored is answered by the engine, not a runtime".into()));
            }
            if runtimes.insert(lang.clone(), rt).is_some() {
                return Err(ConfigError::Runtime(format!("two runtimes for {lang}")));
            }
        }
        let published = match self.store.namespace(&self.host) {
            Ok(Some(ns)) => KeyDoc::from_json(&self.host, &ns.keydoc)
                .ok()
                .and_then(|doc| doc.key(key.key_id()).map(|k| k.public == key.public_key()))
                .unwrap_or(false),
            Ok(None) => false,
            Err(e) => return Err(ConfigError::Store(StoreError::new("namespace", e))),
        };
        if !published {
            return Err(ConfigError::KeyNotPublished { host: self.host, key_id: key.key_id().to_string() });
        }
        Ok(Engine {
            store: self.store,
            host: self.host,
            key,
            runtimes,
            depth_limit: self.depth_limit,
            fuel: self.fuel,
            work_limit: self.work_limit.unwrap_or(self.fuel.saturating_mul(DEFAULT_WORK_FACTOR)),
            licence: self.licence,
            summary: self.summary,
            clock: self.clock,
            manifests: self.manifests,
            store_past_reads: self.store_past_reads,
            keep_at_limit: self.keep_at_limit.then_some(self.keep_at_limit_most),
            accepted: RwLock::new(self.accepted),
            memo: Memo::new(Limits {
                entries: self.memo_capacity,
                members: self.kept_members,
                bytes: self.cache_bytes,
            }),
            memo_through: AtomicI64::new(MEMO_THROUGH_UNKNOWN),
            descriptors: Cache::new(DESCRIPTOR_CACHE),
            receipts: Cache::weighed(RECEIPT_CACHE, self.cache_bytes / RECEIPT_SHARE, Parsed::weight),
            receipts_parsed: AtomicU64::new(0),
            asof_dependent: Cache::new(DESCRIPTOR_CACHE),
            stopping: Cache::new(DESCRIPTOR_CACHE),
            classes: Cache::new(DESCRIPTOR_CACHE),
            evaluator: Mutex::new(()),
        })
    }
}

impl fmt::Debug for EngineBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineBuilder").field("host", &self.host).finish_non_exhaustive()
    }
}

/// The engine: answers the value of a cell as of a time. See the crate documentation.
pub struct Engine {
    pub(crate) store: Arc<dyn Store + Send + Sync>,
    pub(crate) host: String,
    pub(crate) key: SigningKey,
    pub(crate) runtimes: HashMap<String, Arc<dyn Runtime>>,
    pub(crate) depth_limit: usize,
    pub(crate) fuel: u64,
    pub(crate) work_limit: u64,
    pub(crate) licence: String,
    pub(crate) summary: Option<Arc<SummaryFn>>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) manifests: ManifestPolicy,
    pub(crate) store_past_reads: bool,
    /// The most cells kept when a question stops at its limit; `None`: nothing is kept.
    pub(crate) keep_at_limit: Option<usize>,
    /// The accepted restricted licences (E1), read by every licence decision and replaced by
    /// [`Engine::set_accepted_licences`].
    pub(crate) accepted: RwLock<BTreeSet<String>>,
    pub(crate) memo: Memo,
    /// The order number through which the memo knows every stored version ([`Engine::memo_known_through`]);
    /// [`MEMO_THROUGH_UNKNOWN`] until told. Since 0.8.1.
    pub(crate) memo_through: AtomicI64,
    /// Parsed descriptors by function hash (immutable: content-addressed).
    pub(crate) descriptors: Cache<Arc<FunctionDescriptor>>,
    /// Parsed receipts by hash (immutable: content-addressed).
    pub(crate) receipts: Cache<Arc<Parsed>>,
    /// How many receipts were parsed from the store's bytes.
    receipts_parsed: AtomicU64,
    /// Whether a function is asof-dependent, by function hash: a pure function of the
    /// descriptor, which a runtime may take long to derive (it is asked on every frame).
    pub(crate) asof_dependent: Cache<bool>,
    /// What each function's body says of stopping, by function hash: a pure function of the descriptor.
    stopping: Cache<Arc<Stopping>>,
    /// Parsed class descriptors by class hash (immutable: content-addressed).
    classes: Cache<Arc<ClassDescriptor>>,
    /// Evaluations run one at a time (single-flight); answers from the memo do not wait.
    pub(crate) evaluator: Mutex<()>,
}

/// The language of stored functions, answered by the engine itself.
pub(crate) const STORED: &str = "stored";

/// The stand-in of a Python function's descriptor that core refuses to parse (a build without core's `python`
/// feature): a stored function's descriptor (`code.lang` `stored`) with the original's `inputs` and `signature`,
/// checked by core. `None` unless the bytes are a JSON object of exactly `code`, `inputs` and `signature` with
/// `code.lang` `python`. Its own hash is not the function's: the caller keys it by the hash it was stored under.
fn python_stand_in(bytes: &[u8]) -> Option<FunctionDescriptor> {
    use datumesh_core::json::{self, Value};
    let Value::Object(members) = json::parse(bytes).ok()? else { return None };
    let get = |k: &str| members.iter().find(|(m, _)| m == k).map(|(_, v)| v);
    if members.len() != 3 || get("code")?.get("lang")?.as_str() != Some("python") {
        return None;
    }
    let code = Value::Object(vec![
        ("body".into(), Value::String(String::new())),
        ("lang".into(), Value::String(STORED.into())),
    ]);
    FunctionDescriptor::from_value(&Value::Object(vec![
        ("code".into(), code),
        ("inputs".into(), get("inputs")?.clone()),
        ("signature".into(), get("signature")?.clone()),
    ]))
    .ok()
}

/// The memo's order number before the engine is told one.
pub(crate) const MEMO_THROUGH_UNKNOWN: i64 = i64::MIN;
const DESCRIPTOR_CACHE: usize = 10_000;
/// The most cells kept at one stop ([`EngineBuilder::keep_at_limit`]): it bounds how long the refused question is held up.
const KEPT_AT_A_STOP: usize = 10_000;
const RECEIPT_CACHE: usize = 100_000;
/// The parsed receipts cached take at most this part of [`EngineBuilder::cache_bytes`], beside it.
const RECEIPT_SHARE: usize = 4;

/// The seed in a key file: 32 bytes, or 64 lowercase hex digits and an optional newline.
fn read_seed(path: &std::path::Path) -> Result<SigningKey, ConfigError> {
    let bytes = std::fs::read(path).map_err(|e| ConfigError::KeyFile(format!("{}: {e}", path.display())))?;
    if let Ok(seed) = <[u8; 32]>::try_from(bytes.as_slice()) {
        return Ok(SigningKey::from_seed(&seed));
    }
    let text = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let hex = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if text.len() == 64 {
        let mut seed = [0u8; 32];
        let mut ok = true;
        for (i, pair) in text.chunks(2).enumerate() {
            match (hex(pair[0]), hex(pair[1])) {
                (Some(h), Some(l)) => seed[i] = h << 4 | l,
                _ => ok = false,
            }
        }
        if ok {
            return Ok(SigningKey::from_seed(&seed));
        }
    }
    Err(ConfigError::KeyFile(format!("{}: not a seed (32 bytes, or 64 lowercase hex digits)", path.display())))
}

impl fmt::Debug for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

/// Sizes of the memo and of the dirty set ([`Engine::memo_stats`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoStats {
    /// Answers held.
    pub entries: usize,
    /// Cells with at least one answer held.
    pub cells: usize,
    /// Edges of the in-memory dependents index (input cell to reading cell).
    pub dependent_edges: usize,
    /// Cells marked dirty and kept to refuse answers of evaluations already running.
    pub dirty: usize,
    /// Answers dropped because a stored version they rested on changed, kept to be rechecked
    /// from memory (early cutoff without store queries for the unchanged part of a graph).
    pub stale: usize,
    /// Slices over stored functions read by answers held (matched by pattern against new
    /// stored versions). Since 0.3.0.
    pub slice_patterns: usize,
    /// The same as `bytes`.
    pub approx_bytes: usize,
    /// An estimate of the bytes kept between requests: these answers, the lists ([`EngineBuilder::kept_lists`]) and the
    /// index, each shared thing once. Never above [`EngineBuilder::cache_bytes`] after a request.
    pub bytes: usize,
}

impl Engine {
    /// A builder for an engine on `store`, signing as the mesh `host`.
    pub fn builder(store: Arc<dyn Store + Send + Sync>, host: impl Into<String>) -> EngineBuilder {
        EngineBuilder {
            store,
            host: host.into(),
            key: None,
            key_file: None,
            runtimes: Vec::new(),
            depth_limit: DEFAULT_DEPTH_LIMIT,
            fuel: DEFAULT_FUEL,
            work_limit: None,
            memo_capacity: DEFAULT_MEMO_CAPACITY,
            kept_members: DEFAULT_KEPT_MEMBERS,
            cache_bytes: DEFAULT_CACHE_BYTES,
            licence: "CC-BY-4.0".into(),
            summary: None,
            clock: Arc::new(SystemClock),
            accepted: BTreeSet::new(),
            manifests: ManifestPolicy::Store,
            store_past_reads: true,
            keep_at_limit: false,
            keep_at_limit_most: KEPT_AT_A_STOP,
        }
    }

    /// Replaces the set of accepted restricted licences (engine 0.6.1, E1), for the next
    /// request: a long-running `serve` or `mcp` picks up an acceptance made by another process
    /// this way. Safe to call from any thread. It waits for a running evaluation to finish, then
    /// drops the memo (its answers were judged under the old set), so a memoised answer whose
    /// licence the new set no longer gives is refused, not answered (see
    /// [`EngineBuilder::accepted_licences`]).
    pub fn set_accepted_licences(&self, licences: BTreeSet<String>) {
        let _evaluating = self.evaluator.lock().unwrap_or_else(|p| p.into_inner());
        let mut accepted = self.accepted.write().unwrap_or_else(|p| p.into_inner());
        if *accepted != licences {
            *accepted = licences;
            self.memo.clear();
            self.memo.clear_lists(true);
        }
    }

    /// The value of the cell `cell` denotes, as of `asof` (else `cell.asof`, else now).
    ///
    /// The function name resolves as of the asof; with no binding then, the answer is
    /// [`Answer::NotCovered`]. See the crate documentation for the answers and errors.
    ///
    /// Past or current (CONTRACT-guard-patch G10): a read with no asof is current; a named asof
    /// earlier than the clock at the call's start is a past read, which stores nothing but slice
    /// definitions (when `store_past_reads` is off). For a request fixed before it is evaluated, see
    /// [`get_cell_current`](Engine::get_cell_current).
    pub fn get(&self, cell: &CellRef, asof: Option<&str>) -> Result<Answer, EngineError> {
        let now = self.clock.now();
        let a = asof.or(cell.asof.as_deref()).unwrap_or(&now).to_string();
        lexical::check_instant(&a, "$.asof").map_err(EngineError::Invalid)?;
        check_no_slice(&cell.args)?;
        let fn_name = format!("{}/{}", cell.ns, cell.fn_name);
        self.barrier()?;
        let Some(fn_hash) = self.store.resolve_name(&fn_name, &a).map_err(|e| StoreError::new("resolve_name", e))?
        else {
            return Ok(Answer::NOT_COVERED);
        };
        let resolved = cell.resolve(&fn_hash).map_err(EngineError::Invalid)?;
        // Current only when no asof is named (decided 27 Nov, B1): a named asof, past or future, stores
        // nothing but the slice definition.
        self.answer(&resolved, &a, &now, asof.is_none() && cell.asof.is_none())
    }

    /// The cell `cell` denotes, its function name resolved as of `asof` (else `cell.asof`,
    /// else now), as [`get`](Engine::get) resolves it; `None` when the name has no binding
    /// then (SPEC 5.5 `E_NAME_UNBOUND`: it may be bound later), where `get` answers
    /// [`Answer::NotCovered`]. With the cell, [`get_cell`](Engine::get_cell) answers as `get`
    /// would. Malformed requests are the errors `get` gives. Since 0.3.2.
    pub fn resolve(&self, cell: &CellRef, asof: Option<&str>) -> Result<Option<Cell>, EngineError> {
        let now;
        let a = match asof.or(cell.asof.as_deref()) {
            Some(a) => a,
            None => {
                now = self.clock.now();
                &now
            }
        };
        lexical::check_instant(a, "$.asof").map_err(EngineError::Invalid)?;
        check_no_slice(&cell.args)?;
        let fn_name = format!("{}/{}", cell.ns, cell.fn_name);
        let Some(fn_hash) = self.store.resolve_name(&fn_name, a).map_err(|e| StoreError::new("resolve_name", e))?
        else {
            return Ok(None);
        };
        cell.resolve(&fn_hash).map(Some).map_err(EngineError::Invalid)
    }

    /// The value of `cell` (its function pinned by `fn_hash`), as of `asof` (else now). The
    /// form for a reference that already carries the function hash. An unknown function
    /// hash is [`Answer::NotCovered`].
    pub fn get_cell(&self, cell: &Cell, asof: Option<&str>) -> Result<Answer, EngineError> {
        let now = self.clock.now();
        let a = asof.unwrap_or(&now).to_string();
        lexical::check_instant(&a, "$.asof").map_err(EngineError::Invalid)?;
        check_no_slice(&cell.args)?;
        self.barrier()?;
        self.answer(cell, &a, &now, asof.is_none())
    }

    /// The value of `cell` as of `arrival`, a current read whatever the clock reads when it is
    /// evaluated: it stores as a current read does (its version and its member-set row, as of the
    /// arrival), though the clock has moved on (CONTRACT-guard-patch G10; the mesh's requests pin
    /// their arrival). `get_cell` with a named asof before the clock is a past read instead.
    pub fn get_cell_current(&self, cell: &Cell, arrival: &str) -> Result<Answer, EngineError> {
        let now = self.clock.now();
        lexical::check_instant(arrival, "$.arrival").map_err(EngineError::Invalid)?;
        check_no_slice(&cell.args)?;
        self.barrier()?;
        self.answer(cell, arrival, &now, true)
    }

    /// The answer for a resolved cell as of `a`; `now` is the request's clock reading.
    pub(crate) fn answer(&self, cell: &Cell, a: &str, now: &str, current: bool) -> Result<Answer, EngineError> {
        let Some(desc) = self.descriptor_of(&cell.fn_hash)? else {
            return Ok(Answer::NOT_COVERED);
        };
        check_args(cell, &desc).map_err(EngineError::Invalid)?;
        let id = cell.id();
        let store_err = |e: EvalError| match e {
            EvalError::Store(e) => e.into(),
            other => EngineError::Runtime { cell_id: id.clone(), message: other.to_string() },
        };
        // From the memo (a value or a fault), without waiting for the evaluator.
        let done = match Req::new(self, a, now).with_current(current).memo_done(&id, a).map_err(store_err)? {
            Some(d) => d,
            None if desc.lang == STORED => {
                let start = self.memo.begin();
                let mut req = Req::new(self, a, now).with_current(current);
                match req.stored(cell, &id, a) {
                    Ok(d) => {
                        self.memo.end(start, &req.learned);
                        d
                    }
                    Err(e) => {
                        self.memo.abort(start);
                        return Err(store_err(e));
                    }
                }
            }
            None => {
                let _single = self.evaluator.lock().unwrap_or_else(|p| p.into_inner());
                self.evaluate_cell(cell, desc, a, now, false, current)?
            }
        };
        Ok(match done {
            Done::Value(ans) => Answer::Receipt(ans.bytes.to_vec()),
            Done::Fault(fa) => match &fa.stop {
                Some(s) => Answer::Stopped(Stopped::clone(s)),
                None => Answer::NotCovered { fault: Some(fa.fault) },
            },
            Done::Withdrawn(w) => Answer::Withdrawn { receipt: w.bytes.to_vec(), reason: w.reason.clone() },
            Done::NotCovered | Done::Unsigned(..) => Answer::NOT_COVERED,
        })
    }

    /// Evaluates a computed cell in a request of its own (the caller holds the evaluator):
    /// memo first, then the store's version validated, else the function; writes what is new
    /// and keeps the answers in the memo.
    fn evaluate_cell(
        &self,
        cell: &Cell,
        desc: Arc<FunctionDescriptor>,
        a: &str,
        now: &str,
        unsigned: bool,
        current: bool,
    ) -> Result<Done, EngineError> {
        let start = self.memo.begin();
        let mut req = Req::new(self, a, now).with_current(current);
        let result = (|| {
            if !unsigned {
                if let Some(done) =
                    req.memo_done(&cell.id(), &req.asof()).map_err(|e| crate::eval::engine_error(e, &cell.id()))?
                {
                    return Ok(done);
                }
            }
            let done = req.run(cell.clone(), desc, unsigned)?;
            // The other cells the evaluation computed (a table at once): answered and stored by this request.
            if !unsigned {
                req.run_companions();
            }
            req.flush()?;
            Ok(done)
        })();
        // A question that ended in an error still moves the checks it had proved: asked again, it goes on from there.
        if result.is_err() {
            if let Err(e) = req.write_moves().and_then(|()| req.write_backfill()) {
                tracing::warn!(target: "datumesh_engine", error = %e, "the checks the question had proved are not written");
            }
        }
        // Stopped at the limit: what was finished is kept, when the engine keeps it, and the error stands.
        let stopped = matches!(result, Err(EngineError::BudgetExceeded { .. } | EngineError::WorkExceeded { .. }));
        if let Some(most) = self.keep_at_limit.filter(|_| stopped && !unsigned) {
            let kept = req.keep_finished(most).unwrap_or_else(|e| {
                tracing::warn!(target: "datumesh_engine", error = %e, "what the stopped question had finished is not kept");
                0
            });
            crate::unstored::stopped(kept);
            if kept > 0 {
                self.memo.end(start, &req.learned);
                req.keep_lists();
            } else {
                self.memo.abort(start);
            }
            return result;
        }
        // An answer a past read made and did not store is not memoised: a later read must make
        // and store its own (CONTRACT-guard-patch G10).
        match &result {
            Ok(_) if !req.stores_nothing() => {
                self.memo.end(start, &req.learned);
                req.keep_lists();
            }
            _ => self.memo.abort(start),
        }
        result
    }

    /// A receipt the store returned, parsed (cached by hash).
    pub(crate) fn parsed(&self, hash: &str, bytes: &[u8]) -> Result<Arc<Parsed>, StoreError> {
        if let Some(p) = self.receipts.get(hash) {
            return Ok(p);
        }
        let p = Arc::new(parse_stored(hash, bytes)?);
        self.receipts_parsed.fetch_add(1, Ordering::Relaxed);
        self.receipts.insert(hash.to_string(), p.clone());
        Ok(p)
    }

    /// How many receipts the engine has parsed from the store's bytes since it was built.
    #[cfg(feature = "native-test")]
    pub fn receipts_parsed(&self) -> u64 {
        self.receipts_parsed.load(Ordering::Relaxed)
    }

    /// The value of `cell` as of `asof`, evaluated (a computed cell's function is run, not
    /// looked up); for `Resolver::evaluate`.
    fn evaluate_value(&self, cell: &Cell, asof: &str) -> Result<Option<Evaluation>, EngineError> {
        if !is_instant(asof) || cell.is_slice() {
            return Ok(None);
        }
        let Some(desc) = self.descriptor_of(&cell.fn_hash)? else { return Ok(None) };
        if check_args(cell, &desc).is_err() {
            return Ok(None);
        }
        let now = self.clock.now();
        let done = if desc.lang == STORED {
            Req::new(self, asof, &now)
                .stored(cell, &cell.id(), asof)
                .map_err(|e| EngineError::Runtime { cell_id: cell.id(), message: e.to_string() })?
        } else {
            let _single = self.evaluator.lock().unwrap_or_else(|p| p.into_inner());
            // Under a suspended mesh namespace (SPEC 9.9) nothing is signed: the cell is
            // evaluated as `get` would, so a value needing a new receipt is none, and a
            // receipt already signed (or one the store validates) gives its value.
            let suspended = self.store.namespace(&self.host).map_err(|e| StoreError::new("namespace", e))?;
            if suspended.is_some_and(|n| n.suspended_at.is_some()) {
                match self.evaluate_cell(cell, desc, asof, &now, false, false)? {
                    Done::Value(ans) => {
                        let lineage: BTreeSet<String> = ans
                            .inputs
                            .iter()
                            .map(|u| match u {
                                Use::Cell { hash, .. } => hash.clone(),
                                Use::Slice(s) => s.entry.clone(),
                            })
                            .collect();
                        return Ok(Some(Evaluation::with_lineage(ans.value.clone(), lineage.into_iter().collect())));
                    }
                    _ => return Ok(None),
                }
            }
            self.evaluate_cell(cell, desc, asof, &now, true, false)?
        };
        Ok(match done {
            Done::Value(ans) => Some(Evaluation::new(ans.value.clone())),
            Done::Unsigned(v, lineage) => Some(Evaluation::with_lineage(v, lineage)),
            Done::NotCovered | Done::Fault(_) | Done::Withdrawn(_) => None,
        })
    }

    /// Whether the function `fn_hash` (descriptor `desc`) is declared asof-dependent by its
    /// runtime, cached by hash.
    pub(crate) fn asof_dependent(&self, fn_hash: &str, desc: &FunctionDescriptor) -> bool {
        if let Some(b) = self.asof_dependent.get(fn_hash) {
            return b;
        }
        let b = self.runtimes.get(&desc.lang).is_some_and(|rt| rt.asof_dependent(desc));
        self.asof_dependent.insert(fn_hash.to_string(), b);
        b
    }

    /// What the body of the function `fn_hash` (descriptor `desc`) says of stopping, cached by hash.
    pub(crate) fn stopping(&self, fn_hash: &str, desc: &FunctionDescriptor) -> Arc<Stopping> {
        if let Some(s) = self.stopping.get(fn_hash) {
            return s;
        }
        let s = Arc::new(self.runtimes.get(&desc.lang).map(|rt| rt.stopping(desc)).unwrap_or_default());
        self.stopping.insert(fn_hash.to_string(), s.clone());
        s
    }

    /// The parsed class descriptor stored under `class_hash`, cached.
    pub(crate) fn class_of(&self, class_hash: &str) -> Result<Option<Arc<ClassDescriptor>>, EngineError> {
        if let Some(c) = self.classes.get(class_hash) {
            return Ok(Some(c));
        }
        let Some(bytes) = self.store.class(class_hash).map_err(|e| StoreError::new("class", e))? else {
            return Ok(None);
        };
        let c = Arc::new(ClassDescriptor::from_json(&bytes).map_err(EngineError::Invalid)?);
        self.classes.insert(class_hash.to_string(), c.clone());
        Ok(Some(c))
    }

    /// The parsed descriptor of `fn_hash`, cached.
    pub(crate) fn descriptor_of(&self, fn_hash: &str) -> Result<Option<Arc<FunctionDescriptor>>, EngineError> {
        if let Some(d) = self.descriptors.get(fn_hash) {
            return Ok(Some(d));
        }
        let Some(bytes) = self.store.descriptor(fn_hash) else { return Ok(None) };
        let d = match FunctionDescriptor::from_json(&bytes) {
            Ok(d) => d,
            // A Python function's descriptor that this build of core does not parse (its `python` feature off): the
            // function's stored cells are answered as a stored function's, and nothing is evaluated (0.8.1, for
            // datumesh-local 0.7.1 item 8). Cached by the stored hash, never the stand-in's.
            Err(e) => python_stand_in(&bytes).ok_or(EngineError::Invalid(e))?,
        };
        let d = Arc::new(d);
        self.descriptors.insert(fn_hash.to_string(), d.clone());
        Ok(Some(d))
    }

    /// Tells the engine that a stored version of `cell_id` was added: the memoised answers
    /// that depend on the cell are dropped.
    ///
    /// Since 0.3.0 also the answers that read a slice the cell falls into (a late sample, a
    /// correction, a new member), and nothing else: when some memoised answer read a slice
    /// over a stored function (or an evaluation is running), the engine reads the cell's
    /// latest receipt from the store to match it against their patterns. If that read fails,
    /// every answer that read such a slice is dropped.
    ///
    /// An answer over the rows of a value (provisional) is found by every value the cell's versions ever recorded, asked of
    /// the store and not taken from the latest: the row may have left the value, or have had it for a while between two others.
    pub fn stored_version_added(&self, cell_id: &str) {
        let receipt = if self.memo.wants_receipts() {
            self.store
                .latest(cell_id)
                .ok()
                .flatten()
                // A withdrawal is no `Receipt` (it has no value): none is read for it, and
                // every slice reader is dropped.
                .filter(|v| !v.withdrawn)
                .and_then(|v| self.store.receipt(&v.receipt_hash).map(|b| b.into_owned()))
                .and_then(|b| datumesh_core::Receipt::from_json(&b).ok())
        } else {
            None
        };
        let added = receipt.map(|receipt| {
            // Not known: every answer over the rows of a value that the cell may have had is dropped.
            let values = if self.memo.wants_values() { self.store.cell_values(cell_id).ok() } else { None };
            Arc::new(Added { receipt, values })
        });
        self.memo.invalidate(cell_id, added);
    }

    /// The manifest of the slice entry `entry` as of `asof` (CONTRACT-guard-patch G5, G10): the held
    /// bytes when a manifest is stored, else the members rebuilt from the slice's definition as of
    /// `asof` (the canonical bytes a stored manifest holds). Nothing is stored. `Ok(None)` when no
    /// manifest is held and the mesh has no definition of the slice (or the entry is malformed).
    /// Errors: `BudgetExceeded` over the fuel; `Invalid` when the members do not hash to the
    /// entry's members hash, or a member cannot be listed (a false `asof` is refused, not guessed).
    pub fn manifest_asof(&self, entry: &str, asof: &str) -> Result<Option<Vec<u8>>, EngineError> {
        self.barrier()?;
        self.manifest_asof_inner(entry, asof, None)
    }

    /// [`manifest_asof`](Engine::manifest_asof) with a deadline (CONTRACT-guard-patch, the time budget of
    /// a request, `DATUMESH_BUDGET_MS`): `BudgetExceeded` once `deadline` has passed, checked before and
    /// after the listing and while listing or hashing the members. Nothing is stored.
    pub fn manifest_asof_until(
        &self,
        entry: &str,
        asof: &str,
        deadline: std::time::Instant,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        self.barrier()?;
        self.manifest_asof_inner(entry, asof, Some(deadline))
    }

    /// The store's barrier (CONTRACT-guard-patch review item 2): called once per request, before its
    /// first store read, so that a version recorded at or before the request's asof is seen.
    pub(crate) fn barrier(&self) -> Result<(), EngineError> {
        self.store.barrier().map_err(|e| StoreError::new("barrier", e).into())
    }

    /// [`manifest_asof`](Engine::manifest_asof) within a request that has passed the barrier.
    fn manifest_asof_inner(
        &self,
        entry: &str,
        asof: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        let late = || deadline.is_some_and(|d| std::time::Instant::now() >= d);
        if late() {
            return Err(EngineError::BudgetExceeded { fuel: self.fuel });
        }
        if let Some(b) = self.store.manifest(entry) {
            return Ok(Some(b.into_owned()));
        }
        let Some((slice_id, members_hash)) = entry.strip_prefix("slice:").and_then(|r| r.split_once(':')) else {
            return Ok(None);
        };
        // The slice's definition, kept once per slice; else the member-set row's copy of it (R3).
        let slice = match self.store.slice_definition(slice_id).map_err(|e| StoreError::new("slice_definition", e))? {
            Some(s) => s,
            None => match self.store.member_set(entry).map_err(|e| StoreError::new("member_set", e))? {
                Some(row) => Slice::from_json(&row.slice).map_err(EngineError::Invalid)?,
                None => return Ok(None),
            },
        };
        let Some(desc) = self.descriptor_of(slice.fn_hash())? else { return Ok(None) };
        let mut budget = Budget::with_work(self.fuel, self.work_limit);
        let mut hashes: Vec<String> = Vec::new();
        // Over the fuel is refused as the listing goes: only receipt hashes are read, bounded at
        // fuel + 1 (review item 5); no member's value is loaded.
        let over = || EngineError::BudgetExceeded { fuel: self.fuel };
        if desc.lang == STORED {
            let limit = usize::try_from(self.fuel.saturating_add(1)).unwrap_or(usize::MAX);
            // Under the deadline the listing runs within the time left (decided 27 Nov, B6); a store
            // timeout is the budget's, and so is a deadline already passed.
            let listed = match deadline {
                None => self.store.slice_member_hashes(&slice, asof, limit),
                Some(d) => {
                    let left = d.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Err(over());
                    }
                    self.store.slice_member_hashes_within(&slice, asof, limit, left)
                }
            };
            let found = listed.map_err(|e| match e {
                datumesh_store::Error::Timeout(_) => over(),
                other => StoreError::new("slice_member_hashes", other).into(),
            })?;
            if found.len() as u64 > self.fuel || late() {
                return Err(over());
            }
            hashes.extend(found);
        } else {
            let not_listed = || {
                EngineError::Invalid(CoreError::new(
                    ErrorCode::Slice,
                    "$",
                    "a member of the slice has no computed version as of the asof",
                ))
            };
            let Some(Spec::Cells { pattern }) = spec_of(&slice) else { return Err(not_listed()) };
            // With no extent the slice was read at cells the runtime gave: only the stored manifest says which.
            let cells = match extent_cells(&slice.function_name(), slice.fn_hash(), &desc, &pattern) {
                Ok(cells) => cells,
                Err(e) if e.code() == ErrorCode::Slice => return Ok(None),
                Err(e) => return Err(EngineError::Invalid(e)),
            };
            for cell in cells {
                let v = self.store.computed_asof(&cell.id(), asof).map_err(|e| StoreError::new("computed_asof", e))?;
                hashes.push(v.ok_or_else(not_listed)?.receipt_hash);
                if hashes.len() as u64 > self.fuel || late() {
                    return Err(over());
                }
            }
        }
        if budget.charge(1 + hashes.len() as u64).is_err() {
            return Err(exhausted(&budget));
        }
        if late() {
            return Err(over());
        }
        hashes.sort();
        hashes.dedup();
        let m = Manifest::new(slice, hashes).map_err(EngineError::Invalid)?;
        if m.members_hash() != members_hash || m.entry() != entry {
            return Err(EngineError::Invalid(CoreError::new(
                ErrorCode::Slice,
                "$",
                "the members do not hash to the entry's members hash",
            )));
        }
        Ok(Some(m.canonical()))
    }

    /// The manifest of `entry` as the engine serves it: the held bytes, else the rebuild as of
    /// the member-set row's `asof` (G6). `Ok(None)` when neither is there.
    pub(crate) fn manifest_bytes(&self, entry: &str) -> Result<Option<Vec<u8>>, EngineError> {
        if let Some(b) = self.store.manifest(entry) {
            return Ok(Some(b.into_owned()));
        }
        let Some(row) = self.store.member_set(entry).map_err(|e| StoreError::new("member_set", e))? else {
            return Ok(None);
        };
        self.manifest_asof_inner(entry, &row.asof, None)
    }

    /// The resolver for one receipt being verified, whose `asof` is the receipt's (R2): the public
    /// [`Resolver`] of the engine, with a manifest held, else the rebuild from the member-set row,
    /// else the rebuild as of this `asof` (so a receipt with no row, such as a past read's, verifies).
    /// Nothing is stored. The engine's own `Resolver` keeps its row-only answer.
    pub fn resolver_for(&self, asof: &str) -> ReceiptResolver<'_> {
        ReceiptResolver { eng: self, asof: asof.to_string(), ready: std::sync::OnceLock::new() }
    }

    /// Drops every memoised answer. Since 0.8.1 the evaluations running when it is called keep
    /// nothing in the memo either (they began before the clear). The lists kept between requests
    /// ([`EngineBuilder::kept_lists`]) stay: each is checked against the store whenever it is used, so what another
    /// process wrote is seen without a clear. After the store itself was replaced by another (a restored copy), call
    /// [`clear_kept`](Engine::clear_kept) too: its order numbers may repeat.
    pub fn clear_memo(&self) {
        self.memo.clear();
    }

    /// Drops the lists kept between requests ([`EngineBuilder::kept_lists`]); the memoised answers stay, and those of a
    /// list hold it until they go.
    pub fn clear_kept(&self) {
        self.memo.clear_lists(false);
    }

    /// Tells the engine that its memo knows every stored version whose order number
    /// ([`Store::seq_horizon`]) is at or below `seq`: each was either reported with
    /// [`stored_version_added`](Engine::stored_version_added) or written before the memo was last
    /// cleared. Since 0.8.1.
    ///
    /// A process that shares its store with other writers calls it at the start of each request,
    /// after it has compared the store's horizon with the one it last saw and cleared the memo if
    /// another process wrote (datumesh-local 0.7.1 does). Once told, a computation records as its
    /// born order number (the lineage check, [`Store::put_computed_checked`]) the lesser of the
    /// store's horizon and the `seq` it was last told before the request began: a version
    /// written after the memo last caught up, and that the memo may not know, is then above it,
    /// and later reads judge the result by it instead of trusting it. Untold (the default), the
    /// born order number is the store's horizon, as before 0.8.1.
    pub fn memo_known_through(&self, seq: i64) {
        self.memo_through.store(seq, Ordering::SeqCst);
    }

    /// The order number last given to [`memo_known_through`](Engine::memo_known_through), if any.
    pub(crate) fn memo_through(&self) -> Option<i64> {
        match self.memo_through.load(Ordering::SeqCst) {
            MEMO_THROUGH_UNKNOWN => None,
            s => Some(s),
        }
    }

    /// Sizes of the memo and of the dirty set.
    pub fn memo_stats(&self) -> MemoStats {
        self.memo.stats()
    }
}

/// The resolver of one receipt, from [`Engine::resolver_for`]: the engine's, with the manifest as of
/// the receipt's `asof` when none is held and there is no member-set row. Its first call passes the
/// store's barrier (review item 2), so the reads that follow see every version recorded at or before
/// the asof; a barrier that fails answers nothing.
pub struct ReceiptResolver<'e> {
    eng: &'e Engine,
    asof: String,
    ready: std::sync::OnceLock<bool>,
}

impl ReceiptResolver<'_> {
    fn ready(&self) -> bool {
        *self.ready.get_or_init(|| self.eng.barrier().is_ok())
    }
}

impl Resolver for ReceiptResolver<'_> {
    fn descriptor(&self, fn_hash: &str) -> Option<Cow<'_, [u8]>> {
        if !self.ready() {
            return None;
        }
        self.eng.descriptor(fn_hash)
    }

    fn receipt(&self, hash: &str) -> Option<Cow<'_, [u8]>> {
        if !self.ready() {
            return None;
        }
        self.eng.receipt(hash)
    }

    fn manifest(&self, entry: &str) -> Option<Cow<'_, [u8]>> {
        if !self.ready() {
            return None;
        }
        if let Some(b) = self.eng.store.manifest(entry) {
            return Some(b);
        }
        if let Ok(Some(b)) = self.eng.manifest_bytes(entry) {
            return Some(Cow::Owned(b));
        }
        self.eng.manifest_asof_inner(entry, &self.asof, None).ok().flatten().map(Cow::Owned)
    }

    fn evaluate(&self, cell: &Cell, asof: &str) -> Option<Scalar> {
        if !self.ready() {
            return None;
        }
        self.eng.evaluate(cell, asof)
    }

    fn evaluation(&self, cell: &Cell, asof: &str) -> Option<Evaluation> {
        if !self.ready() {
            return None;
        }
        self.eng.evaluation(cell, asof)
    }
}

impl Resolver for Engine {
    fn descriptor(&self, fn_hash: &str) -> Option<Cow<'_, [u8]>> {
        self.store.descriptor(fn_hash)
    }

    fn receipt(&self, hash: &str) -> Option<Cow<'_, [u8]>> {
        self.store.receipt(hash)
    }

    /// The manifest of a slice entry, from the store (the engine stores the manifest of every
    /// slice its receipts and evaluations read).
    fn manifest(&self, entry: &str) -> Option<Cow<'_, [u8]>> {
        if let Some(b) = self.store.manifest(entry) {
            return Some(b);
        }
        // With none held, the list rebuilt as of the member-set row's asof (G6).
        self.manifest_bytes(entry).ok().flatten().map(Cow::Owned)
    }

    /// The value of `cell` as of `asof` by the engine's answering rule (a receipt answers at
    /// A when its tx and its asof are both at or before A): a stored cell's is looked up; a
    /// computed cell's function is evaluated (its inputs answered as for `get`, and stored
    /// when new), never read back from its own receipts. `None` when there is none or the
    /// evaluation fails (logged with `tracing`, target `datumesh_engine`).
    fn evaluate(&self, cell: &Cell, asof: &str) -> Option<Scalar> {
        self.evaluation(cell, asof).map(|e| e.value)
    }

    /// [`evaluate`](Resolver::evaluate)'s value with, for a computed cell, its lineage: the
    /// `inputs` entries the evaluation read (receipt hashes and slice entries, whose receipts
    /// and manifests the engine serves), so that a verifier can report `E_INPUT_SUPERSEDED`
    /// (SPEC 10.1 step 7.6). A stored cell's has none.
    fn evaluation(&self, cell: &Cell, asof: &str) -> Option<Evaluation> {
        match self.evaluate_value(cell, asof) {
            Ok(v) => v,
            Err(e) => {
                tracing::debug!(target: "datumesh_engine", cell_id = %cell.id(), asof, error = %e, "evaluate failed");
                None
            }
        }
    }
}

#[cfg(test)]
mod python_stand_in_tests {
    use super::*;

    const SIG: &str = r#"{"args": {"customer": {"type": "string", "valid": false}}, "order": ["customer"], "returns": {"type": "number", "unit": "1"}}"#;

    fn python(lang: &str, extra: &str) -> Vec<u8> {
        let text = format!(
            r#"{{{extra}"code": {{"body": "def f():\n    return []\n", "lang": "{lang}", "sandbox_checksum": "sha256:{}"}}, "inputs": ["example.org/a"], "signature": {SIG}}}"#,
            "0".repeat(64)
        );
        text.into_bytes()
    }

    #[test]
    fn a_python_descriptor_stands_in_as_stored_with_its_signature_and_inputs() {
        let d = python_stand_in(&python("python", "")).unwrap();
        assert_eq!(d.lang, STORED);
        assert_eq!(d.inputs, vec!["example.org/a".to_string()]);
        assert!(d.signature.args.contains_key("customer"));
    }

    #[test]
    fn nothing_else_stands_in() {
        assert!(python_stand_in(b"not json").is_none());
        assert!(python_stand_in(&python("formula", "")).is_none());
        assert!(python_stand_in(&python("python", r#""x": 1, "#)).is_none());
    }
}
