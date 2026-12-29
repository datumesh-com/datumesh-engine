//! The [Datumesh](https://datumesh.com) engine: the value of a cell as of a time.
//!
//! [`Engine::get`] answers "the value of this cell as of A" with a receipt: for a stored
//! cell, the publisher's receipt from the store, unchanged; for a computed cell, a receipt the
//! engine signs with the mesh's key after evaluating the cell's function through a
//! [`Runtime`], from the receipts of the cells it reads. Answers are memoised; computed
//! versions are kept in the store (`put_computed`) and validated before they are reused. The
//! store is a [`datumesh_store::Store`] (a `PgStore`: the trait is sealed); the API is
//! synchronous and [`Engine`] is `Send + Sync`.
//!
//! # Answering as of A
//!
//! A receipt answers as of A only when its `tx` and its `asof` are both at or before A. A
//! stored cell's answer is `stored_asof(cell, A)`. A computed cell's is its computed version
//! with the greatest `asof <= A` (`computed_asof`), once it is validated as of A; when none
//! validates, the function is evaluated as of A and, unless the value equals that version's
//! (which is then kept), a new receipt is signed and stored. No asof means now: the clock
//! reading taken once at the start of the request, which is also the `issued` of every
//! receipt the request signs.
//!
//! Function names resolve (`resolve_name`) as of A: the requested reference's name, and every
//! input name a function reads. [`Engine::get_cell`] takes a cell whose function hash is
//! already pinned (the core's [`CellRef`](datumesh_core::CellRef) carries no hash).
//!
//! A read as of a past time stores nothing when the engine does not store past reads
//! ([`EngineBuilder::store_past_reads`]); [`keep_unstored`] hands its caller, in memory, the
//! receipts and manifests such a read made, so the answer's lineage can be shown (since 0.8.1).
//!
//! # Computed receipts
//!
//! `computed_by` is `<mesh host>#<key id>`, `publisher` the cell's namespace, `inputs` the
//! hashes of the receipts read, `tx` the latest input `tx` (SPEC 8.2), `issued` the request's
//! clock reading, `valid` the cell's valid-time arguments, `summary` from the engine's
//! configuration ([`EngineBuilder::summary`]: the descriptor has none, and adding one would
//! change function hashes), and `licence` by licence inheritance (below; since 0.4.1).
//!
//! `asof` is the latest of its input asofs (slice members included), the start of every name
//! binding it relied on, every `T` of a transaction-time read and every `to` of a version
//! read (SPEC 8.2 rule 2), so that the receipt is true as of its own `asof` and recomputes
//! there; for an asof-dependent function, the evaluation asof (below). `tx` is the latest
//! input `tx`, members included (the earliest instant when there is none, as when the only
//! inputs are empty slices):
//!
//! * an input's asof is where its answer starts: its receipt's `asof`, except for an input
//!   answered by a version that was kept or validated across a change of its own inputs,
//!   which counts from where its value was established again;
//! * the names relied on are the function names read, transitively (an input's own inputs'
//!   names included, and a function's own name when it reads itself, as fib does); each
//!   binding's start is when the binding answering as of A began
//!   ([`Store::resolve_binding`](datumesh_store::Store::resolve_binding)): a name bound
//!   again, even to the same function, begins again. The requested cell's own name is not
//!   among them: its receipt pins the function hash.
//!
//! * a value that rests on a fault a read returned and the runtime caught (SPEC 15.12:
//!   `otherwise` over a computed slice with a faulting member) counts from where that fault
//!   holds: the latest input asof and binding start of the faulted evaluation. (SPEC 8.2
//!   names no candidate for it; without one the receipt would not recompute at its asof.)
//!
//! The asof is never later than A. Between it and A the inputs and the bindings are those
//! read, so the one receipt answers every request in between (and later ones, after
//! validation).
//!
//! # Licence inheritance (spec-0.4.3, since 0.4.1)
//!
//! A computed receipt's `licence` is the result of SPEC 8.5 (`datumesh_core::inherit_licence`)
//! over the licences of the input receipts it lists, one per receipt, every member of a slice
//! entry included, at its `issued`: no inputs, the mesh's own licence
//! ([`EngineBuilder::licence`]); open inputs only, the highest tier and within it the
//! identifier listed last; one restricted licence, only if the function's publisher declared
//! it for the function, open at `issued`. The declarations are those of the key document of
//! the host of `cell.ns` (even when the mesh signing is another host), read from the store
//! (`Store::namespace`) and only when a restricted input needs them; a host whose key document
//! the store does not hold declares nothing. Stored receipts are untouched.
//!
//! A refusal (`share_alike_conflict`, `restricted_conflict`, `not_declared`,
//! `declaration_not_open`) is [`EngineError::Unlicensed`], with the refused cell and the
//! reason: nothing is signed or stored for the request, and a cell that reads a refused cell
//! is refused too (the same error). The HTTP layer answers `unlicensed` (403). Since 0.6.1 the
//! local acceptance below may apply first.
//!
//! # Local acceptance (since 0.6.1)
//!
//! On an unrooted engine host (`*.invalid`, SPEC 2.5) only, a refusal of `not_declared`,
//! `declaration_not_open` or `restricted_conflict` is overridden when every restricted input
//! licence is accepted ([`EngineBuilder::accepted_licences`], [`Engine::set_accepted_licences`]).
//! The cell is then computed under the one restricted licence, or under
//! [`LOCAL_DERIVATION_LICENCE`] when there are two or more distinct ones. "Restricted" is
//! anything outside SPEC 8.5's open tiers, an https URL included (the open identifiers are
//! listed in the engine's own copy, checked against core's rule by its unit tests). Open inputs
//! alongside do not change this; a share-alike conflict still refuses. The lineage keeps every
//! input receipt, so the inputs' own licences stay readable.
//!
//! A restricted licence not accepted is [`EngineError::NotAccepted`], naming the licences (sorted),
//! and nothing is signed or stored. On a rooted host, and where the acceptance does not apply, the
//! refusal is `Unlicensed` as before. The rule is judged on every request, including reuse of a
//! memoised answer; a change of the accepted set drops the memo. A receipt signed under
//! acceptance verifies with the engine's key, at level `signed`, and recomputes at level
//! `recomputed` (verification never applies the rule, SPEC 8.5).
//!
//! A computed version from the store (or the memo) is reused only while its licence is
//! allowed: the rule over the input licences now read, judged at the version's own `issued`
//! (as the entitlement check, SPEC 10.3, judges it: a declaration closed since does not
//! matter), or giving that licence now. Otherwise the function is evaluated again and the
//! cell is signed again with the rule's licence (a receipt signed before for exactly these
//! inputs with an allowed licence is reused), or refused: a receipt signed before 0.4.1 under
//! the configured licence over inputs that give another, or an input republished with the
//! same value under another licence (early cutoff keeps the value, not the licence).
//! Recomputation for a verifier ([`Resolver::evaluation`](datumesh_core::Resolver)) signs
//! nothing and does not apply the rule to the cell it evaluates (SPEC 8.5: never in
//! verification).
//!
//! Cost: the licences of a stored slice's members come from their receipts, read from the
//! store (cached by hash) when a receipt over the slice is signed or validated.
//!
//! # Slices and transaction-time reads (spec-0.4.0)
//!
//! [`Inputs::read_slice`] reads the members of a slice as of A, in SPEC 15.13 key order: of a
//! stored function, its cells matching the pattern with a version answering then
//! (`Store::slice_members`); of a computed one, the cells of its declared `extent` within the
//! pattern (a range over a `date` or integer `number` argument without an extent: every day
//! or integer), each a computed cell the engine answers like any input, memoised, with the
//! cycle and depth rules (a member on the evaluation stack is a [`EngineError::Cycle`]),
//! evaluated in key order up to the first without a value, which makes the read the fault
//! `E_FORMULA_ABSENT` (later members are neither evaluated nor charged). A slice read is one `inputs`
//! entry `slice:<slice id>:<members hash>`; its manifest is stored (`put_manifest`) with the
//! receipts, and served by [`Engine`] as a resolver. [`Inputs::read_versions`] reads a
//! version slice of a stored cell, [`Inputs::read_asof`] a cell as of a transaction time `T`
//! (its name resolved as of `T`; a computed cell evaluated as of `T`), `E_FORMULA_FUTURE` when
//! `T` (or `to`) is after A.
//!
//! # Blob content (spec-0.4.2)
//!
//! [`Inputs::read_blob`] gives a blob's content (for `text_of`, SPEC 15.7) from the store,
//! checked against the blob's length and SHA-256. Content the engine cannot obtain or check
//! is [`EngineError::BlobUnavailable`], the evaluator's failure (`E_EVAL_UNAVAILABLE`), never
//! `not_covered`. The content is no `inputs` entry; the runtime charges its fuel. Recomputing
//! through [`Engine`] as a resolver obtains it again from the store.
//!
//! # Faults
//!
//! A runtime's [`EvalError::Fault`] (`E_FORMULA_DIV_ZERO`, `E_FORMULA_DOMAIN`,
//! `E_FORMULA_RANGE`, `E_FORMULA_EMPTY`, `E_FORMULA_ABSENT`, `E_FORMULA_FUTURE`) gives the cell
//! no value: [`Answer::NotCovered`] with the fault, no receipt, nothing stored for the cell
//! (what the request computed before it is kept, as for an input with no value). A reader of
//! a faulted cell gets the same fault, which it may catch. A value that rests on a caught
//! fault is signed, but its version is not kept for validation, nor in the memo: no receipt
//! lists what the fault rested on.
//!
//! A fault is memoised as the cell's answer is (SPEC 15.12, since 0.4.2): the cell is evaluated
//! once while nothing it read has changed, and a reader of a faulted cell is answered from the
//! memo too. A fault that rests on an absent slice member or on an input with no value is not
//! memoised.
//!
//! # Stops (provisional)
//!
//! A runtime's [`EvalError::Stopped`] (SPEC 15.12, `stop`) gives the cell no value, and no cell above it: every cell
//! that reads it has stopped with the same [`Stopped`], the cell whose own function stopped and its text. The engine
//! makes sure of it, whatever a runtime returns after the read. The answer is [`Answer::Stopped`] ([`EngineError::Stopped`]
//! in a scenario); there is no receipt, nothing is stored, and a receipt from before is not given in its place. It is
//! memoised as a fault is. A slice with a member that stopped is the first such stop in key order. Where the slice's
//! function can stop ([`Runtime::stopping`], followed through the functions it reads), a member without a value does
//! not end the read: the members after it are evaluated and charged, and the slice is `E_FORMULA_ABSENT` only when none
//! of them stopped.
//!
//! # Checks beside a figure (provisional)
//!
//! [`Engine::checks`] says what the checks on a figure's way answer (SPEC 16.10): those that the classes name (`checked_by`)
//! for the figure's cell and for every cell its evaluation reads, at any depth, as of its instant. It is asked apart, and
//! nothing of the figure changes for it: not its receipt, its fuel or what is stored; the checks' own answers are kept as
//! any answer is. Which functions have a check at all is looked at first, so a figure that can reach none costs a statement
//! and the names of its functions. The way is taken from what each answer rests on now, not from what its receipt cites; where
//! an answer does not say it (a caught fault, a cell without a value), its body is run once more, unsigned.
//!
//! # Suspension
//!
//! A request that must sign a receipt under a suspended mesh namespace (SPEC 9.9) fails with
//! [`EngineError::NamespaceSuspended`] before any write: nothing is signed or stored. Reads,
//! verification and the receipts already stored go on, and [`datumesh_core::Resolver::evaluate`] gives no
//! value where a new receipt would be needed. Since 0.4.2.
//!
//! # Asof-dependent functions
//!
//! A function whose value may change with the asof alone (SPEC 15.12: `asof()`, a bounded
//! `latest`), as its runtime declares ([`Runtime::asof_dependent`]) or as it shows by reading
//! [`Inputs::asof`], has the evaluation asof as its receipt's `asof`: one receipt per
//! requested asof. The memo keeps it for that asof only, and a stored version is reused only
//! as of its own asof (SPEC 5.5: a mesh MUST NOT serve it as `ok` for another). A function
//! that reads the asof without declaring it is not kept as a computed version at all. A
//! reader of such a cell is not itself asof-dependent: its version validates by its inputs.
//!
//! [`Inputs::asof_compare`] compares a time with the asof without that dependence when the
//! answer cannot change later (a time at or before the asof becomes an asof candidate of the
//! receipt; a time after it makes the evaluation asof-dependent), and
//! [`Inputs::binding_peek`] looks a binding up without relying on it (since 0.3.1).
//!
//! A function that reads nothing has `tx` = `asof` = `0001-01-01T00:00:00.000000Z`: its value
//! does not depend on time.
//!
//! ## Receipt identity
//!
//! Receipt identity is per computed version, keyed on (cell, `tx`, `asof`). Two valid
//! receipts for the same value may exist with different lineage: when an input changes and
//! changes back, validation by value (early cutoff) can accept either version, so which one
//! answers depends on which versions earlier requests stored. The value is always the same.
//!
//! A backdated correction (an input superseded at a `tx` earlier than the receipt's own `tx`)
//! would give a second version under an existing key, which the store refuses. The engine
//! keeps the stored version, which answers correctly, and reuses a receipt it signed before
//! for exactly the current inputs. The old receipt stays signature-valid and answers the
//! asofs it was issued for; it no longer recomputes, because one of its inputs has been
//! superseded. Recomputation verifies "given these exact inputs", and the inputs it cites are
//! still the ones it used: the receipt is historical, not wrong.
//!
//! # Memo, validation and early cutoff
//!
//! A version is valid as of A when every input receipt it lists, its name still resolving to
//! its function, gives as of A the same receipt or the same value (early cutoff), and every
//! slice entry, its function's name still resolving to the slice's function, has as of A the
//! same members hash, or members that are the same cells with the same values. Validation
//! reads only the store (manifests included), so it is always available, and correctness
//! rests on it alone. Versions whose receipts do not say all validation needs are not kept as
//! computed versions: those resting on a caught fault, on a read at a transaction time (which
//! a receipt does not mark), or on the asof read by a function not declared
//! asof-dependent; they are evaluated again by later requests (their inputs memoised).
//!
//! The memo keeps each answer with the interval of asofs it holds for (a stored version from
//! its asof to the next version's; a computed answer the intersection of its inputs') and the
//! names it depends on, which are resolved again on every use. Adding a stored version must be
//! reported with [`Engine::stored_version_added`]: it drops the cell's answers and those of
//! every cell that read them (the dirty set, through the memo's own index of the cell-level
//! dependents of the answers it holds), and those of every answer that read a slice the cell
//! falls into (a correction of a member, a late sample, a new member), matched by the slice's
//! pattern: a correction to day ten of a running total drops days ten onwards only. Dropped answers are rechecked from memory before the
//! store is asked, so after a change that early cutoff stops, the unchanged part of a graph
//! costs no store query. Evaluations running across an invalidation cannot keep what they
//! read (revision marks), nor can those running across [`Engine::clear_memo`] (since 0.8.1).
//! A process that writes versions without telling the engine leaves its memo stale until
//! [`Engine::clear_memo`]; [`EngineBuilder::memo_capacity`]`(0)` validates every request through
//! the store instead. A process sharing its store with other writers (datumesh-local's `serve`
//! and `mcp`) compares the store's order-number horizon ([`datumesh_store::Store::seq_horizon`])
//! with the one it last saw at the start of each request, clears the memo when another process
//! wrote, and tells the engine with [`Engine::memo_known_through`]; a computation's lineage check
//! is then born no later than that point, so a version the memo may have missed is above it.
//!
//! A slice is read once and kept between requests, as one copy shared by the
//! answers that read it ([`EngineBuilder::kept_lists`]). It is not part of the memo and does not depend on what the
//! engine is told: each request uses it only after the store has said that no version of the slice was stored since,
//! by whomever, and only as of the asof it was read at or later. Names, licences accepted, declarations and a
//! scenario's overrides are judged by each request.
//!
//! What is kept has a limit in bytes, by the engine's estimate ([`EngineBuilder::cache_bytes`], 256 MB by default,
//! answers and lists together): past it what was used least recently goes ([`MemoStats::bytes`]).
//!
//! Since 0.8.1 three guards keep a stale memo from reaching the store (the stale read of
//! datumesh-local 0.7.0): (1) the born order number above; (2) a new receipt that read a stored
//! cell from the memo is not stored when that cell's version is no longer the one read (or one
//! of its value), and the memo is cleared; (3) a held version's lineage check is not taken on its
//! word: each direct input its receipt cites must still be its input's version as of the asof,
//! unless the version answering now was recorded after the computation began. (3) also mends a
//! store that already holds such a version: it is computed again on its next read.
//!
//! Early-cutoff records need not be persisted: a version kept because its recomputed value is
//! the same stays the version in the store, so a fresh engine (after a restart) validates the
//! readers above it by receipt hash and recomputes only the cell whose inputs changed, as the
//! first engine did (`tests/early_cutoff.rs`).
//!
//! # Recursion and suspension
//!
//! A function may read its own name with other arguments (fib(n) reads fib(n - 1)).
//! Evaluation runs on an explicit stack of frames on the heap, never native recursion. When a
//! runtime reads a computed input not answered yet, [`Inputs::read`] returns
//! [`EvalError::Suspended`]; the engine pushes a frame for the input and, once it is answered,
//! runs the suspended function again from the start, its earlier reads now answered at once
//! from the request. A cell reappearing on the stack is [`EngineError::Cycle`], which names
//! its path (since 0.5.0). Past the depth limit (default 10,000) the evaluation does not fail:
//! it evaluates the deepest pending cell first as a root of its own, within the same request
//! (since 0.5.0), so the answer and its receipts are those of a shallow evaluation; fuel and
//! work still bound it ([`EngineError::BudgetExceeded`], [`EngineError::WorkExceeded`]).
//!
//! # Scenarios
//!
//! [`Engine::whatif`] (since 0.5.0) evaluates a cell with overrides in place, as a labelled
//! scenario: nothing is written, signed or memoised, and the answer has no receipt. The answer is the one the
//! cell would have if the change were recorded: a changed cell is seen so by every read it belongs to, whichever slice the
//! change was written under. A solve
//! ([`Solve`]) finds the value of one number cell by bisection. [`Engine::whatif_many`] (provisional)
//! answers several cells under one set of overrides, each with its own error, evaluating what they
//! share once. [`Engine::whatif_current`] and [`Engine::whatif_many_current`] (provisional) are the same as of now, at an
//! instant the caller has pinned. A scenario as of now keeps the lists of recorded functions it reads in memory, as recorded.
//!
//! The cost of the restart scheme: a function whose k computed inputs are all missing when it
//! starts runs up to k + 1 times and re-reads its earlier inputs each time (O(k^2) reads at
//! worst). A chain runs each link twice; fib(n) runs fib(2) three times and every other fib(k)
//! twice. Validating a stored version first makes its inputs available before the function
//! runs, so a recomputation after a change usually runs once.
//!
//! A slice read over a computed function whose members are not answered yet suspends once:
//! the engine evaluates every missing member in turn, then runs the reader again.
//!
//! # Budget and single-flight
//!
//! Fuel is normative (SPEC 15.12): each read costs what the fuel table says (a single-cell
//! read 1, a slice read 1 + members once the members are obtained, a version read 1 +
//! versions) and the runtime charges its own steps ([`Budget::charge`]). Each run of a
//! runtime is an attempt with a meter of its own; the fuel of a cell's evaluation is that of
//! its last, completed attempt ([`Budget::used`]), so it does not depend on how many times
//! the engine restarted it. A request's fuel ([`EngineBuilder::fuel`], default 10,000,000)
//! bounds the sum over the evaluations it completes; at every charge the engine checks a
//! lower bound of that sum (a suspended attempt's re-run charges at least as much), so the
//! request fails with [`EngineError::BudgetExceeded`] exactly when its normative fuel exceeds
//! the limit. The total work, discarded attempts and validation reads included, has its own
//! limit ([`EngineBuilder::work_limit`], default 16 times the fuel:
//! [`EngineError::WorkExceeded`]). When either runs out nothing is stored: new receipts,
//! manifests and versions are written only after a request has succeeded. An engine told to
//! ([`EngineBuilder::keep_at_limit`], provisional) stores the cells that were finished when it
//! stopped, so that the same request asked again goes on from them ([`kept_at_limit`]).
//!
//! Evaluations run one at a time per engine, so concurrent requests for the same uncomputed
//! cell evaluate it once: the second finds the first's answer. Answers from the memo and of
//! stored cells do not wait.
//!
//! # For the HTTP layer
//!
//! | `Engine::get` result | Meaning | Envelope (SPEC 5.5), in spirit |
//! |---|---|---|
//! | `Ok(Answer::Receipt(bytes))` | the receipt answering as of A (`asof <= A`) | `ok`; `trust` `primary` when the host of `computed_by` is the host of `cell.ns` and `inputs` is empty, `verified` for a receipt the engine computed |
//! | `Ok(Answer::NotCovered { fault: None })` | the name has no binding as of A, the function hash is unknown, a stored cell has no version answering as of A, or a computed cell read an input with none | `not_covered` |
//! | `Ok(Answer::Withdrawn { receipt, reason })` | a stored cell whose latest version as of A is a withdrawal (8.1; since 0.6.0): no value, the withdrawal's bytes and reason | `not_covered` with the `withdrawn` member |
//! | `Ok(Answer::NotCovered { fault: Some(f) })` | the cell's evaluation faulted (SPEC 15.12): it has no value, deterministically | `not_covered`, `fault` = `f.as_str()` (`E_FORMULA_DIV_ZERO`, ...) |
//! | `Ok(Answer::Stopped(s))` | the cell's formula, or that of a cell below it, stopped (SPEC 15.12; provisional) | `not_covered`, `fault` = `E_FORMULA_STOP`, `stop` with `s.text` and the call of `s.cell`; never `stale` |
//! | `Err(Invalid(e))` | a malformed request (asof, slice, arguments against the signature) | `bad_request`, `error` = `e.code()` |
//! | `Err(NameUnresolved { .. })` | an input's name has no binding as of A | `error`, `E_FN_UNAVAILABLE` |
//! | `Err(UndeclaredInput { .. })` | a function read a name it does not declare | `error`, `E_INPUT_UNDECLARED` |
//! | `Err(NoRuntime { .. })`, `Runtime`, `Cycle`, `DepthExceeded`, `BudgetExceeded`, `WorkExceeded`, `BlobUnavailable` | the mesh could not evaluate the function | `error`, `E_EVAL_UNAVAILABLE` (or `stale` with an earlier receipt; never for an asof-dependent cell's receipt of another asof) |
//! | `Err(Unlicensed { .. })` | licence inheritance refuses the cell, or a cell it reads (SPEC 8.5; since 0.4.1) | `unlicensed` (403) |
//! | `Err(NotAccepted { .. })` | an unrooted host would compute the cell over restricted input licences not accepted (since 0.6.1) | the embedding decides how to answer it |
//! | `Err(Sign(e))` | an input's `asof` is later than the clock (`E_TIME_ORDER`) | `error`, `E_TIME_ORDER` |
//! | `Err(Store(e))` | the store failed | `error`, `E_INPUT_UNAVAILABLE` (or `stale`) |
//!
//! Since spec-0.4.2: a request pinned to a function hash (`fn_hash=`) is
//! [`Engine::get_cell`] with that hash (an unknown hash is plain `not_covered`); an unbound
//! name (`not_covered` with `E_NAME_UNBOUND`) is told apart with [`Engine::resolve`], which
//! gives the cell `get` would answer, or `None`; `trust` for a receipt this mesh computed and
//! signed is `computed` (the HTTP layer's to say: the receipt's `computed_by` is the mesh).
//! Before spec-0.4.2, `trust` for an engine-computed receipt was `verified`. A receipt of an asof-dependent
//! function answers only the asof it was made for, which is what `get` returns.
//!
//! [`Engine`] is also a time-aware [`datumesh_core::Resolver`], with the answering rule above:
//! `descriptor`, `receipt` and `manifest` from the store; `evaluate` looks a stored cell up
//! and evaluates a computed cell's function (never reading its own receipts back), and
//! `evaluation` gives that value with its lineage (the entries read), so that a verifier can
//! report `E_INPUT_SUPERSEDED` (SPEC 10.1 step 7.6).
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use datumesh_core::{CellRef, SigningKey};
//! use datumesh_engine::{Answer, Engine};
//! use datumesh_store::{PgStore, Store};
//!
//! let store: Arc<dyn Store + Send + Sync> = Arc::new(PgStore::connect("postgres://localhost/datumesh").unwrap());
//! // The store must hold the mesh's key document: it verifies every receipt stored.
//! let engine = Engine::builder(store, "mesh.example.com").signing_key(SigningKey::from_seed(&[2; 32])).build().unwrap();
//! let cell = CellRef::from_json(br#"{"args":{},"fn":"total","ns":"shop.example.com"}"#).unwrap();
//! match engine.get(&cell, None).unwrap() {
//!     Answer::Receipt(bytes) => println!("{}", String::from_utf8_lossy(&bytes)),
//!     Answer::NotCovered { fault: Some(f) } => println!("no value: {f}"),
//!     _ => println!("not covered"),
//! }
//! ```
//!
//! Feature `native-test` adds `native_test::NativeTest`, a runtime of Rust closures keyed by
//! function hash, for tests.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod acceptance;
mod cache;
mod check;
mod checks;
mod clock;
mod engine;
mod error;
mod eval;
mod memo;
#[cfg(feature = "native-test")]
pub mod native_test;
mod recheck;
mod runtime;
mod sign;
mod size;
mod slice;
mod unstored;
mod whatif;

pub use acceptance::LOCAL_DERIVATION_LICENCE;
pub use checks::{ChecksRequest, Elsewhere, Figure};
pub use clock::{Clock, SystemClock};
/// The keys a runtime reads a slice at ([`Inputs::read_slice_at_keys`]). Provisional.
pub use datumesh_store::KeySet;
pub use engine::{
    Answer, Engine, EngineBuilder, ManifestPolicy, MemoStats, ReceiptResolver, SummaryFn, DEFAULT_DEPTH_LIMIT,
    DEFAULT_FUEL, DEFAULT_MEMO_CAPACITY, DEFAULT_WORK_FACTOR,
};
pub use error::{ConfigError, EngineError, EvalError, Stopped, StoreError};
pub use recheck::{Outcome, Rechecked, Rechecker};
pub use runtime::{
    also_computed, Budget, FnBinding, Input, Inputs, Member, Pattern, ReceiptTerms, Runtime, SlicePattern, Stopping,
};
pub use unstored::{keep_unstored, kept_at_limit, Unstored};
pub use whatif::{OverrideConflict, Overrides, ScenarioAnswer, ScenarioOverride, Solve};
