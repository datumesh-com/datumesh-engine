# Changelog

All notable changes to `datumesh-engine`.

## Unreleased

**A what-if does not read the same recorded lists again.** A scenario as of now keeps the lists of recorded functions it reads, as recorded and
without its changes, among the kept lists (`kept_lists`, `cache_bytes`), and the next question or scenario uses them under the rules of any
kept list. A list the changes do not touch is used without a copy; a touched one is laid over a copy that belongs to the scenario alone. The
members' licences stay with the list, so their receipts are not read again. A scenario with a named asof uses kept lists and keeps none, also when
the asof is the present instant. Computed lists are read as before.

**A what-if as of now waits for a writer in flight**, as a question does: it passes the store's barrier before its first read, and can end in the
same error when the writer takes too long. One with a named asof does not wait, as before.

**`Engine::whatif_current(cell, arrival, overrides, solve)` and `Engine::whatif_many_current(cells, arrival, overrides)`** (provisional), as
`get_cell_current`: a scenario as of now whose instant the caller has pinned. Given to `whatif` as its asof, that instant is a named one.

**Change of behaviour: a list in a what-if is in key order** (SPEC 15.13), as in any other question and as the books would give it; it was in the
order of the cell ids. The value of a Python or native function that depends on the order of the members can change in a what-if; until now it could
differ from the real figure even when the scenario changed nothing in the list. Formulas put their members in order themselves.

**A figure of the past is no longer answered as of now** (in a part of the cases since 0.7.1). A read as of a past time that made a new figure over a held one, for
example one two levels above it, wrote a check saying that every version stored by then was seen, those after that time
too. The next read as of now, by an engine that did not have the figure in memory, answered the past value until something it rests on was
stored. No such check is written now where a stored version answers later.

**Repaired: a long-lived engine could keep a figure over a function that its name no longer means** (since 0.4.2). A figure kept because its
value came out equal when a function it reads was bound anew rests on the new function, while its receipt is older. When a
recorded row below it changed after that name was bound once more, the engine took the read for one pinned by hash (`super`) and kept
the figure by the function of between, as long as it was in memory; a new process answered rightly. It now goes by the names the answer recorded.

**Repaired: a figure over restricted data was kept over other inputs after its permission was closed** (provisional; SPEC 8.5). When an input
changed and the value came out equal, the old receipt was given for the new inputs too, though a new computation over them was refused.
It is refused now (`EngineError::Unlicensed`), and given again when the permission is open again. A figure whose inputs did not change since it
was last found to stand is given as before, also when they changed while the permission was open.

**Checks beside a figure** (provisional; SPEC 16.10): `Engine::checks(figure, asof, reader, limit)` says what the checks on a figure's way
answer (`datumesh_core::Checks`): those that classes name (`checked_by`) for its cell and for every cell its evaluation reads as of that
instant, each once. `figure` is a cell, or a scenario's answer, whose checks are worked out with the overrides in place and from
what the scenario had evaluated, or the cells that a calculation read (`Figure`). `reader` says which check cells this reader may receive, `limit` how many cells are looked at.
`checks_for` takes the same with an arrival, and with who is asked for other meshes' cells (`ChecksRequest`, `Elsewhere`); of another
mesh's cells the topmost on the way is asked for there, once, when a check may be below it. A figure
without a value has none and is the error a scenario gives. No receipt, fuel or stored row of a figure changes because its checks were asked; the checks'
own answers are kept as any. A figure whose functions reach no check costs one statement and no look at a cell. `Runtime::catches` (provided, `true`):
whether a body may catch a fault. Requires the next datumesh-core.
**The rows whose value is this** (provisional; SPEC 15.13). `Inputs::read_where(fn, pattern, value)` gives the members of a slice of a
stored function whose value is `value`; the figure rests on those rows and on what left them, and on no others. `Inputs::read_slice_at_keys(fn,
pattern, keys)` (`KeySet`) reads another stored function only at the keys of such rows. Both are provided methods, `EvalError::Runtime` by default:
a wrapper of the engine's inputs passes them on. A figure is found again when a row comes in, though nothing it cites names the row, when
one leaves, and when one is recorded late: `stored_version_added` asks the store for every value the cell ever had. The rows that once
had the value and are looked at for it count as work, not as fuel. A read at keys is never kept as a list, writes no member-set row and always stores
its manifest; the store records which entry of a receipt was read so, and an entry of which that is not known is judged as the whole list. A
figure that caught the fault of such a read is not kept. A what-if's changes are in both, and `recheck` works a value slice out from the versions. Requires the next datumesh-core and datumesh-store (migration 24, SQLite 20). A figure without them is
read, charged and signed as before, but for one repair: of several withdrawals in a list, the latest `tx` and the latest `asof` count each by
itself (SPEC 8.2).

**A formula can stop** (provisional; SPEC 15.12): a runtime returns `EvalError::Stopped(text)`, and the cell and every cell that
reads it have no value, with that text: `Answer::Stopped(Stopped { cell, text, said })`, `cell` the one whose own formula stopped, and
`EngineError::Stopped` in a scenario. Nothing catches it, whatever a runtime returns after such a read. A stop is memoised as a fault,
and never stored. A slice with a member that stopped is that stop, the first in key order. Where the slice's function can stop, an
ordinary member without a value no longer ends the read: the members after it are evaluated and charged, and all of them count for
the time of what `otherwise` puts in its place. The new provided method `Runtime::stopping` (`Stopping`) says what of a body
decides it; a runtime that wraps another passes it on. A slice of any other function is read as before. Requires the next
datumesh-core and datumesh-store.

**The checks of figures proved again are written together**, up to 256 in a transaction, instead of a commit for each, also when the
question ends in an error (requires the next datumesh-store). So are the checks of figures whose old check the
store no longer trusts: a figure over the limit, built in parts, gets through after an update by being asked again. A list that several figures of a question read is proved once in it.

**What a stopped question kept counts the held figures it had to evaluate again** ([`kept_at_limit`]): a figure whose inputs changed and
whose value came out the same, or whose check the store no longer trusts, keeps its receipt, and only its check is written. The next
question goes on from it, but the count said 0, so a caller was told that asking again stops at the same place.

**After one changed cell, a figure over a list read at given cells is proved, not worked out again.** Its members not yet answered are
proved from what is held, at any depth, before the figure above them is judged; until now a member not yet answered counted as a
difference, and the function ran. Nothing is evaluated for it: a member that cannot be proved ends the proving, and the function runs
and asks for its own cells.

**The memory of opened receipts keeps what is in use**: it goes in two halves in place of emptying itself when full. New, provisional:
`Inputs::receipt_terms(hash)`, the licence and signer's host of a receipt that a read gave, for a runtime that judges its inputs by them.

**A what-if reaches every list** (SPEC 5.9): its answer is the one the books would give if the change were recorded. A cell given a
value is in every list it belongs to, by its arguments, its value and its keys, and a removed one is in none, whichever slice the
change was written under. **Answers of released versions change:**
- a row added under one slice is in every other list, range and whole column of its function too; a removed one is gone from them all;
- a removed row read alone has no value, nor has a figure that needs it (`otherwise` fills it);
- `slice_members`: the recorded members it leaves out are gone everywhere, and its own are in all their lists;
- **a value for a cell that is not recorded puts the cell in its lists**, also a solve's `vary`;
- overrides that contradict each other are refused: `E_CANON_ARG_DUPLICATE` for two different values of one cell, `E_SLICE_MEMBER` for
  one given a value (or varied) and removed, or left out of a members list it belongs to;
- the same value for one cell under two lists, or by a value override and under a list, counts once. Two value overrides of one cell stay
  refused, whatever their values.

As before: `versions(c, ..)` gives what is recorded (with the value of an overridden cell), a list of worked-out figures keeps its
declared members, and a given value of a worked-out cell is that cell's alone. Provisional: `ScenarioAnswer::not_recorded` names the cells
given a value that are not recorded; `Engine::override_conflict` (`OverrideConflict`) says which cell two overrides contradict each other
about; `Engine::whatif_list` gives a list of cells as a scenario leaves it. A scenario asks for each name it reaches what the name ever
meant (`Store::bound_functions`), so a figure read by its hash or as of an earlier time is worked out anew when the change reaches it.

**Whether held figures are right** (provisional): `Engine::recheck(cells, asof)` answers each cell twice as of one instant, as a new
process would answer it today and recalculated from the recorded cells and the definitions, and names where the difference starts (`starts_at`), the lowest figure where the
two differ. The second way reads nothing the engine wrote. Nothing is written. `rechecker` does the same one figure at a
time. New: `Rechecked` (its members `today`, `recalculated`, `starts_at`), `Rechecker`, `Outcome`.

**A slice of a computed function at given cells** (provisional, the class layer; SPEC 15.13): `Inputs::read_slice_at(fn_name,
pattern, cells)` reads the cells the runtime names in place of the function's extent. The entry is a slice's as any other; the
manifest of such a read is always stored, since no extent gives its members again. A provided method: no implementer changes.

**Several figures under one change** (provisional; SPEC 5.9): `Engine::whatif_many(cells, asof, overrides)` gives the scenario of
each cell in the order asked, each with its own error and its own fuel. What they share is evaluated once. One that ran out of
fuel is asked once more after the others. As a scenario, it writes nothing.

**What a question had finished when it stopped at its limit can be kept** (provisional): `EngineBuilder::keep_at_limit(true)`, off
by default. The computed cells that were complete are stored and memoised as a question that ends stores them, at most 10,000 new
ones at a stop, and the same question asked again goes on from them; `kept_at_limit(f)` says how many. The error and the limit are
the same. The texts of `BudgetExceeded` and `WorkExceeded` no longer end with "nothing was stored".

**A scenario no longer lists what its change cannot reach.** Before a what-if evaluates its cell, it puts the cells the change
can reach in order, from the receipts. It listed the members of every slice those receipts cite, once for each receipt; now it
lists no slice of a function that reaches no override (a stored one never does), and any other once. No answer changes.

Speed: many computed cells over one stored list. No answer, receipt or error changes; no store change. One new method.

- **`Budget::is_out_of_fuel`** tells a runtime whether the fuel is what ran out, and not the work: `EvalError::BudgetExceeded`
  is its error for both.
- **A list is read once.** A slice over a stored function is kept between requests as one copy, shared by the memo's
  answers that read it, and used while the store says that no version of the slice was stored since (one probe of the
  function's sequence number; the slice's when that moved). `EngineBuilder::kept_lists(members)` sets how much is kept
  (default 250,000 members in all, about 1 kB each, the least recently used list dropped first; 0 keeps nothing).
  `clear_memo` leaves the lists, as each is checked against the store at every use; `clear_kept` drops them.
- **So is a list over a computed function**, for an engine told what its memo knows (`memo_known_through`, as local and
  the mesh do): the list is used, with no question for each member, while no version of a stored function it rests on
  was stored since, its names resolve the same and no key document it counts on changed (one statement). A memoised
  answer over such a list is dropped by any new version of those functions.
- **A list's record is written once.** The member-set row and the manifest of a kept list are not written again by the
  engine that has written them.
- **A list's licences are found once** and kept with it, instead of from every member's receipt several times for each
  cell. What they allow is judged by each request.
- **What is kept has a limit in bytes.** A long process asked thousands of different questions kept growing: the memo's
  limit was a million answers, and an answer over a list holds the list. `EngineBuilder::cache_bytes(bytes)` (default
  256 MB, `usize::MAX` for none) limits the answers, the lists and the index together, by an estimate that counts each
  shared thing once (`MemoStats::bytes`; `approx_bytes` is the same number). The least recently used go first; the
  memo's limit in entries now drops them so too, instead of starting afresh. Two answers that read the same list over a
  computed function share it, and its members are indexed once. The parsed receipts cached take at most a quarter of
  the limit more.
- **Fixed: a definition that arrived late was missed.** A held computed version compared the time its names' last binding
  was recorded with its own check. In a store without a recording clock that time is the binding's own: a definition
  another host had bound at 09:55, stored here after a figure was worked out at 10:00, looked already seen, and the old
  definition's figure stayed. The names are now judged by the function each resolves to, in the same statement
  (requires the next datumesh-store).
- **Fixed: a held figure was judged by its own publisher's declaration alone** (SPEC 8.5; provisional). When the declaration of a
  figure below it vanished from its publisher's key document, or was rewritten to begin later, that figure was refused and the
  figures over it were still answered from the store, by a new engine too. The publishers of every figure under a licence that is
  not open now count in the lineage: a key document of theirs recorded since has the figures over it walked once. An entry properly
  closed (9.2) changes nothing for what was issued while it was open. Open licences cost nothing more. Requires the next
  datumesh-store, which no longer trusts the lineage checks made before.
- **Fixed: a version signed ahead was missed two steps up.** A stored computed version is trusted by its lineage check
  while nothing was stored since. A version stored before it whose receipt answers only later (an as-of after its
  recording) moves nothing when its time comes, and a figure two or more computed steps above it kept the old value. No
  check is written, nor moved, for an answer known to hold only until a later time: later reads walk its inputs. Checks
  written by earlier releases stay as they are.
- **Fixed: a restricted licence whose declaration went was still answered from memory.** An answer in the memo was not
  judged again when its publisher's key document came back without the declaration (SPEC 8.5), until a clear. A computed
  answer under a licence that is not open now remembers when the key documents behind it were validated, and is judged
  again when that changed: one store read for each publisher in a request, none for open licences.
- **Fixed: an answer kept past a full memo.** A memo that filled up while a request's answers were put in started
  afresh and then kept the later answers without the way to them from their inputs, so a later change of a stored cell
  did not reach them.
- **A request's receipts are stored together**, up to 256 in a transaction, instead of one transaction each, and so are
  its computed versions with their checks, and the checks written for stored versions that have none (requires
  the next datumesh-store). The order is as before: every receipt, inputs first, then the versions.
- **Fixed: a stale total with a reader and a writer at once.** A list read while an older answer was rechecked was used
  by the evaluation that followed, whose born order number was taken after it: a member stored in between was hidden
  from the result's lineage check, and the old value was answered until the list changed again. The order number is now
  taken before a request's first list.

## 0.8.2 (2026-12-25)

**Repaired: a figure kept because its value came out equal could be served for good after its new inputs changed.** With
`if a then b else c`: `a` changes, `b` and `c` are equal, so the stored version is kept; its lineage check was moved with the
functions the version was first computed from, and a later change of `c` was not seen, by the version or by any above it. The same
for a figure two or more levels above one that caught another cell's fault (`otherwise`), once that fault ended. A check is now
moved only when it names everything the new proof rested on, and a caught fault gives its lineage to what rests on it. Seen with
functions of different signatures, a question between the two changes, and a process that did not see the first. Datumesh 0.7.1
has it. **Checks already moved wrongly stay in the store**; datumesh-store 0.8.3, which this version requires, no longer trusts them.

## 0.8.1 (2026-12-22)

Patch: the stale read (datumesh-local 0.7.1, item 1). A long-lived process whose memo held an input that another
process had replaced computed from the old input and stored the result with a lineage check that later readers, even
fresh processes, took as fresh. Same dependencies as 0.8.0; no store change. One new method, one new function
with its type for a past read's lineage (datumesh-local 0.7.1, item 4), and one function for a table computed at once
(item 3).

- **`keep_unstored(f)` and `Unstored`.** A read as of a past time stores nothing when the engine does not store past
  reads (the mesh's setting), so the receipts of the computed cells it evaluated and the manifests of the slices it
  read were lost, and a computed receipt carries its issue time, so asking again gives another hash: the lineage of
  such an answer could not be shown (`calc --asof` over a formula reading formulas). `keep_unstored` runs a closure
  and returns, beside its result, what every such read made on the calling thread: the receipts by hash and the
  manifests by slice entry, in memory. What is stored, memoised and answered is unchanged; a read that stores, and a
  scenario, keep nothing.

- **`also_computed(rows)`: a table at once** (datumesh-local 0.7.1, item 3). A runtime that computes a function's whole
  table in one evaluation (`lang: python`) calls it from `Runtime::evaluate` with the other rows' arguments; the
  engine answers each in the same request once the cell asked for is answered, at the same asof, each as a cell of its
  own (its reads, receipt and a budget of its own), so the slices the request read are read once and the rows' answers
  share them in the memo. A request that stores nothing ignores them. A free function, taken from the calling thread,
  so the wrappers of a runtime's inputs (a mesh's) pass it on unchanged.
- **`Engine::memo_known_through(seq)`.** The caller tells the engine the store's order number through which its memo
  knows every stored version (it compared the store's horizon with the one it last saw and cleared the memo if another
  process wrote). A computation's born order number is then never above it, so a version the memo may have missed is
  above the check and the next read walks. Untold, the engine behaves as 0.8.0.
- **A clear refuses what running evaluations learned.** An evaluation that began before `clear_memo` keeps nothing in
  the memo (it may have read what the clear was for).
- **Not stored when the memo was stale.** Before a request stores a new receipt, each stored input it took from the
  memo is compared with the store's version as of its asof (one statement each, only for inputs from the memo). If it
  was replaced (by a version of another value), that receipt and every new receipt that read it are not stored, the
  value is still answered, and the memo is cleared.
- **A held version's check is not taken on its word.** On the two-statement held path, each direct input the receipt
  cites must still be its input's version as of the asof, unless the version answering now was recorded after the
  computation began (early cutoff keeps a version across such a change): a stored input by its version (one
  statement; a replacement of the same value stands too), a computed input by its computed version and that version's
  own lineage check (two). A slice is judged by the lineage check alone (early cutoff keeps a version across a change
  of members, and a backfilled row is born after it). Otherwise the version is walked,
  and computed again if an input changed. This mends stores that already hold such a version. The cost grows with the
  number of direct inputs, never with depth or width. A stale chain stored by one 0.8.0 request (an inner computed cell
  and its reader, both from the stale memo) is mended when the inner cell is read; a read of the outer cell alone
  looks one level down only.
- **A Python function's cells are read in a build that cannot run it** (datumesh-local 0.7.1, item 8). When core
  refuses a stored descriptor only because it is a Python function's (`code.lang` `python`, core's `python` feature
  off), the engine reads it as a stored function's descriptor with the same signature and inputs: its stored cells are
  answered with their receipts, a cell with no version is not covered, nothing is evaluated. It is cached by the
  stored hash. Any other refusal stands; with core's `python` feature on, nothing changes. No API change.

## 0.8.0 (2026-12-12)

Built on datumesh-core 0.4.0 and datumesh-store 0.8.0 from crates.io.

Minor: the units, integer, year and month types (CONTRACT-units-year-integer 6.3). Requires datumesh-core 0.4.0, datumesh-store 0.8.0 (migrations 21 / 17 for the freshness walk, 22 / 18 for the units types) and datumesh-formula 0.8.0 (its engine tests). A later type of core is additive, as core's `Type` and `Scalar` are `#[non_exhaustive]` from 0.4.0.

It includes 0.7.1's freshness walk (below): a lineage check beside each held computed version, two statements per read.

- **Slices of integers, years and months.** An integer key is ordered and enumerated as a number (a range with no extent: every integer in it). A year key is ordered by its text and enumerated yearly, a month key by its text and enumerated monthly (a range with no extent). `slice.rs` `cmp_lexical` and `enumerate` carry the three types.
- **The asof default.** The engine takes no argument default of its own: the asof default of a year or month is resolved by the formula's call (SPEC 16.7), so the engine changes nothing there.

## 0.7.1

The freshness walk (CONTRACT-freshness-walk; ruling 17 of 5 Dec). Requires datumesh-store 0.7.4 (migrations 21 / 17
before reads). No change of API.

- **A held computed version is checked from its lineage, not walked.** A computation stores its lineage check beside
  the version (`put_computed_checked`). A later read compares the check with the lineage's high-water: two
  statements, whatever the width of the inputs, where the walk read every input.
- **A recheck backfills a missing check.** A stored computed version that has no check (made before migration 21)
  and that a current read finds fresh gets its check written once (`put_check_if_absent`), so later reads take the
  two-statement path. Past reads, scenarios and dependent or scoped computations write nothing.
- **Licences are a set.** A lineage holds each input licence once, sorted, whatever the number of inputs.

## 0.7.0

Requires datumesh-store 0.7.0 (the listing release, CONTRACT-http-listing.md). No change of behaviour or API in the
engine itself: the store's `CatalogSource` gained a variant, and the engine re-exports and takes the store's types, so
moving to the new store is a minor release here too.

## 0.6.2

Guard patch, Part G (CONTRACT-guard-patch.md): member-set rows, a manifest policy, rebuilt manifests,
reuse of stored computed versions, and the fixes from the independent review. Requires datumesh-store
0.6.5 (migrations 17 / 13 before reads).

### Added

- `ManifestPolicy` (`Store`, `MemberSetOnly`, `StoreUpTo(usize)`, the default `Store`) and
  `EngineBuilder::manifests`: how a slice read's manifest is stored. A member-set row is written for
  every slice read, whatever the policy.
- `EngineBuilder::store_past_reads(bool)`: off, a read as of a past time stores only slice definitions.
- `Engine::manifest_asof(entry, asof)`: a manifest rebuilt from its slice as of `asof`, never stored.
  Over the fuel it is refused as the listing goes.
- `Engine::resolver_for(asof)` and `ReceiptResolver`: a per-receipt resolver serving a manifest as of
  the receipt's asof when none is held.
- `Engine::get_cell_current(cell, arrival)`: a current read as of a pinned arrival.

### Changed

- A stored version's memo entry starts at the later of its asof and its recorded time; its validity
  ends at the next version recorded after it (the store's `next_version_after`).
- Each request passes the store's barrier before its first store read.
- Reuse of a stored computed version's slice needs no member read while the slice's `seq` holds.
- A named asof, past or future, stores nothing but the slice definition; only a request with no asof
  (or a pending job, `get_cell_current`) is current.
- `EngineError::InputUnavailable { what }`: the store did not answer in time (a request's barrier, a
  read behind a writer). A rebuild's listing over its deadline is `BudgetExceeded`.

## 0.6.1

Local acceptance of restricted licences (CONTRACT-protocol-part1, E1; DECISIONS-round-protocol D4,
D4.1, D4.2). Nothing changes on a rooted host. On an unrooted host a refusal over restricted input
licences is now `EngineError::NotAccepted` where it was `Unlicensed` (the refusal itself is the same),
and the acceptance can compute it.

### Added

- `EngineBuilder::accepted_licences(impl IntoIterator<Item = String>)`: the restricted licences the
  operator has accepted. Replaces a set given before.
- `Engine::set_accepted_licences(&self, BTreeSet<String>)`: replaces the set for the next request,
  from any thread. It waits for a running evaluation, then drops the memo when the set changes, so
  a memoised answer is judged under the new set. A long-running `serve` or `mcp` picks up an
  acceptance made by another process this way.
- `pub const LOCAL_DERIVATION_LICENCE: &str = "LicenseRef-datumesh-local-derivation"`, re-exported
  at the crate root.
- `EngineError::NotAccepted { cell_id, licences }`: a refusal for a missing acceptance, with the
  restricted input licences not accepted, sorted and each once. Display names them.

### Rule

On an unrooted engine host (`*.invalid`) only, when SPEC 8.5 refuses with `not_declared`,
`declaration_not_open` or `restricted_conflict`, and every restricted input licence is accepted:
one distinct restricted licence gives that licence, two or more give `LOCAL_DERIVATION_LICENCE`.
Open inputs alongside do not change this; a share-alike conflict still refuses. The lineage keeps
every input receipt. A restricted licence not accepted gives `NotAccepted`; a rooted host keeps
`Unlicensed`. Applies to `get`, scoped evaluation (`whatif`) and memo reuse alike.

"Restricted" is anything outside SPEC 8.5's open tiers. Core keeps the tiers private, so the
engine carries its own list (`CC0-1.0`, `PDDL-1.0`, `MIT`, `Apache-2.0`, `CC-BY-4.0`, `OGL-UK-3.0`,
`CC-BY-SA-4.0`, `ODbL-1.0`, and `public:<https URL>`). A unit test checks that core gives each
open identifier, alone, a licence (not a refusal); a change to core's tiers needs this list to
follow.

### Notes

- A receipt signed under acceptance verifies at level `signed`, and recomputes at level
  `recomputed`, with the engine's own key.
- `EngineError` is non-exhaustive and gains a variant; `Unlicensed` keeps its shape. Code that
  matches `Unlicensed` on an unrooted host must also handle `NotAccepted`.

## 0.6.0

Withdrawals (CONTRACT-round-0.7 R1; SPEC 3.6, 8.1, 15.11-15.13 of spec-0.7.0): a stored cell whose
latest version as of the asof is a withdrawal (the null version, `Version.withdrawn`) has no value.
On `datumesh-store` 0.6.0 and `datumesh-core` 0.3.13.

### Added

- `Answer::Withdrawn { receipt, reason }`: `get` and `get_cell` of such a stored cell answer it.
  `receipt` is the withdrawal's canonical bytes (what `Resolver::receipt` gives for its hash),
  `reason` its `withdrawn` text, read with core's `Withdrawal` (never `Receipt::from_json`). The
  HTTP layer answers `not_covered` with the `withdrawn` member.
- Whatif members override (R3; SPEC 5.9): `Overrides::slice_members(slice, members)` replaces a
  stored slice's whole member set with exactly `members` (cells and values; possibly none), and
  `Overrides::slice_full(slice, members: Option<..>, add, remove)` is the general form.
  `members` with `add` or `remove` is `E_SLICE_MEMBER`, as is a member that is not a cell of the
  slice (by its function and arguments) or one given twice. `ScenarioOverride::Members { slice,
  members }` lists it, sorted by cell id and present even when empty. Nothing is written.
- A withdrawal that left a slice member out counts for time (SPEC 8.2, spec-cr 4196c5a): a
  computed receipt whose slice read left out a member because its latest version as of the
  asof is a withdrawal has the withdrawal's `tx` among its candidates for `tx`, and the
  withdrawal's `asof` among those for its `asof`. A read as of before that asof misses the
  memo and recomputes the earlier value (the slice's members, with the withdrawn cell in).
  Uses `Store::slice_withdrawn_latest` (store 0.6.0).

### Changed

- A formula's single-cell read of a withdrawn cell is `EvalError::InputNotCovered`, as for a cell
  with no receipt: the reader answers `NotCovered` (not `Withdrawn`: the withdrawal is the
  input's), `otherwise` does not catch it, and nothing is stored for the read.
- A slice leaves a withdrawn cell out of its members and its manifest (the store's
  `slice_values`); a formula's `at(...)` of it is `E_FORMULA_ABSENT`, which `otherwise` catches.
- Nothing is memoised for a withdrawn read. A withdrawal stored after a memoised answer
  supersedes it from its own asof (`stored_version_added` drops the cell's answers and every
  slice reader); a later valued version ends the withdrawal.
- `Resolver::evaluate` and `whatif` answer no value for a withdrawn cell.

### Dependencies

- `datumesh-store` 0.6.0 (was 0.5.0), `datumesh-core` 0.3.13 (was 0.3.8).

### Tests

- `tests/engine_060_withdrawal.rs`: the four signed withdrawal vectors (`tests/vectors/receipt/`)
  against valued siblings: the answer and its reason, supersession of a memoised answer, a later
  valued version, the single-cell read, `otherwise`, slices (count, sum, lineage) and `at`.

## 0.5.0

Build 2 Part 3 of the engine: scenarios (`whatif`), the solver, cycle paths, and deep recursion
that splits itself (Build 2 E1-E4). On `datumesh-store` 0.5.0 (was 0.4.1; the store adds only).
Breaking (`API-CHANGES-0.5.0.md`): `EngineError::Cycle` and `EvalError::Cycle` carry `path`
instead of `cell_id`.

### Added

- `Engine::whatif(cell, asof, &Overrides, Option<&Solve>) -> Result<ScenarioAnswer, EngineError>`
  (E1): the value of a cell as of an asof with value overrides and stored-slice overrides in
  place. The overridden cells answer their values; a cell that does not depend on the overrides
  answers from the memo and the store as `get` would; a dependent one is evaluated in the
  request's scope. Nothing is written: no receipt, computed version, global memo entry or
  signature. The answer is labelled a scenario (`ScenarioAnswer`, no receipt).
- `Overrides` (`value`, `slice`; at most 64, validated per SPEC 5.9), `ScenarioAnswer`,
  `ScenarioOverride` (`Value`, `Slice`, with `id()`).
- `Solve::new(vary, target, equals, lo, hi)` (E2): bisection of a number cell over `[lo, hi]`
  until `|target - equals|` or the interval is within 1e-12 relative. The value found is
  rounded half-even to 15 significant digits: solve values carry 15 significant digits. The
  bisection runs on binary doubles (the engine has no decimal type), and 15 digits are what a
  double holds deterministically. The answer is the requested cell's value under the solved
  `vary` (the target's, when the requested cell is the target).
  Fuel exhaustion or no sign change is `E_WHATIF_NO_SOLUTION`.
- `EngineError::Override(String)` (the code: `E_CANON_TYPE`, `E_CANON_ARG_DUPLICATE`,
  `E_SLICE_MEMBER`, `E_CANON_LIMIT`), `EngineError::NotCovered { fault }` (a scenario's cell
  with no value, or a fault in scope), `EngineError::WhatifNoSolution`.

### Changed

- A cycle names its path (E3): `EngineError::Cycle { path }`, the canonical calls in read order,
  from the cell that reappeared to its second occurrence (`<ns>/<fn>(<label>: <literal>, ...)`).
- Deep recursion splits itself (E4): an evaluation that would pass the depth limit (default
  10,000, unchanged) evaluates the deepest pending cell first as a root of its own, within the
  same request, and then runs the outer cell again, which finds the answers in the request. The
  answer and its receipts are those of a shallow evaluation. Fuel and work limits still bound it.
  `EngineError::DepthExceeded` is no longer raised by evaluation.

### Dependencies

- `datumesh-store` 0.5.0 (was 0.4.1). A local development `[patch]` of it is in the
  git-ignored `.cargo/config.toml`; the lock needs the registry release.

### Tests

- `tests/recursion.rs`: `a_cell_reappearing_on_the_stack_is_a_cycle` matches the path;
  `the_depth_limit_is_enforced` is `the_depth_limit_splits_a_deep_chain_with_the_same_answer`
  (success, the same receipt as the default limit); new `an_unbounded_recursion_is_stopped_by_its_fuel_and_work_limits`.
  Coordinator-approved, as the test writer noted.
- `tests/slices.rs`: the loop cycle asserts its path (`SUM(), LOOP(n: 2), SUM()`).
- `tests/whatif.rs` `a_scenario_writes_nothing`: the final assertion compared a warm engine with
  the cold snapshot (the test compared a warm engine with the cold snapshot); it now compares
  against the warm snapshot.
- `tests/solver.rs`: the rounding test pins 15 significant digits; new test for the requested
  cell's value under the solved `vary`.

## 0.4.2 (unreleased)

For spec-0.5.0: suspension (SPEC 9.9), faults memoised (SPEC 15.12, formula finding H9),
pinned reads by hash (SPEC 16.3 `super`, finding H8), methods as ordinary functions (SPEC
16.3, 16.7). On `datumesh-core` 0.3.8 (was 0.3.7) and `datumesh-store` 0.4.1 (was 0.4.0).
Additive (`API-CHANGES-0.4.2.md`): nothing removed or changed.

### Added

- `EngineError::NamespaceSuspended { host, suspended_at }` (a variant of a `#[non_exhaustive]`
  enum): a write the engine makes under a suspended namespace is refused by the store
  (`datumesh_store::Error::NamespaceSuspended`), and the engine says so. A request that must
  sign a receipt under the mesh's own suspended namespace fails with it before any write:
  nothing is signed or stored, and the cell's and its readers' answers are not memoised as
  answers. Reads, verification and the receipts already stored go on, served byte for byte;
  `Resolver::evaluate` gives no value where a new receipt would be needed. Other store errors
  stay `EngineError::Store`.
- `Inputs::read_pinned(fn_name, fn_hash, args)` (a provided method of the public `Inputs`
  trait, default `EvalError::Runtime`, so no implementor is affected): the cell of `fn_name`
  at the function hash `fn_hash`, `P/m@<fn_hash>(...)`, evaluated with the descriptor stored
  under that hash and relying on no binding of the name. Its receipt is an input of the reader
  as any read's is. `fn_name` must be declared by the reader's descriptor (the `super` of a
  method lists its parent method as an input). The engine's inputs override it.

### Changed

- **Faults are memoised** (SPEC 15.12 and D58: a fault is a property of the cell). A cell whose
  evaluation faulted is evaluated once while nothing it read has changed, for every fault code
  (`E_FORMULA_KEY` and `E_FORMULA_DISPATCH_KEY` included, as the others), and a reader of a
  faulted cell is answered from the memo. A memoised fault holds for the asofs an answer would
  hold for, and is dropped when a stored version it rests on is added. A fault that rests on an
  absent slice member or on an input with no value is not memoised. `MemoStats::entries` counts
  the faults held as well as the answers.
- The validation of a version's inputs checks a pinned input (`read_pinned`) by its hash alone,
  and records no name for it: a name that did not resolve to the hash at the version's asof was
  not read by name.

### Notes

- The suspension tests run on PostgreSQL only: the engine's test world has no SQLite backend.
  The `sqlite` feature adds no test of it.

## 0.4.1 (unreleased)

For spec-0.4.3: licence inheritance (SPEC 8.5). On `datumesh-core` 0.3.7 (was 0.3.5).
Additive (`API-CHANGES-0.4.1.md`).

### Added

- `EngineError::Unlicensed { cell_id, reason }` (a variant of a `#[non_exhaustive]` enum): the
  mesh may not compute the cell under licence inheritance (`share_alike_conflict`,
  `restricted_conflict`, `not_declared`, `declaration_not_open`, core's `LicenceReason`).
  Nothing is signed or stored for the request; a cell that reads a refused cell is refused
  too (`cell_id` names the refused cell). The HTTP layer answers `unlicensed` (403), with no
  new code.

### Changed

- **A computed receipt's `licence` is the result of SPEC 8.5** (core's `inherit_licence`), no
  longer the configured licence: over the licences of the input receipts it lists, one per
  receipt, every member of a slice entry included, at its `issued`. A restricted input
  licence needs a declaration for the function by its publisher, open at `issued`, read from
  the key document of the host of `cell.ns` in the store (`Store::namespace`; even when the
  mesh signing is another host). A host whose key document the store does not hold declares
  nothing (a restricted input is then `not_declared`). `EngineBuilder::licence` is the mesh's
  own licence: that of a receipt with no input receipt. Stored receipts are untouched.
- **Reuse.** A computed version (from the store or the memo) is reused only while its licence
  is allowed for the input licences read now: entitled at its own `issued` (as the
  entitlement check, SPEC 10.3, judges it: a declaration closed since does not matter), or
  the licence the rule gives now. Otherwise the function is evaluated again and the cell
  signed again with the rule's licence (a receipt signed before for exactly these inputs,
  with an allowed licence, is reused), or refused. This covers receipts signed before 0.4.1
  under the configured licence (they are signed again, or refused, on their next request;
  nothing needs migrating), and an input republished with the same value under another
  licence (early cutoff keeps a value, not a licence).
- Recomputation for a verifier (`Resolver::evaluation`) does not apply the rule to the cell it
  evaluates (SPEC 8.5: never in verification).

### Notes

- The `licence` vectors of spec-0.4.3 (50) run through the engine's own path
  (`tests/licence.rs`, copied into `tests/vectors/licence/`): all 50.
- Cost: the licences of a stored slice's members come from their receipts in the store
  (cached by hash), read when a receipt over the slice is signed or validated.
- Compatibility: a mesh that serves `declarations` is unverifiable by clients on core < 0.3.7
  or datumesh < 0.4.3; publishers should wait for their consumers to upgrade before declaring.
  The same holds for @datumesh/verify < 0.4.3.

## 0.4.0 (unreleased)

On `datumesh-store` 0.4.0 (was 0.3.2), so that an engine can run on its SQLite backend
(`SqliteStore`, feature `sqlite`) as well as on PostgreSQL. Nothing else changed: no code,
no behaviour (`API-CHANGES-0.4.0.md`).

### Changed

- `datumesh-store = "0.4.0"`. Breaking only because the public API names the store's sealed
  `Store` trait (`Engine::builder` takes an `Arc<dyn Store + Send + Sync>`) and its error
  (`StoreError::store_error`), which are now store 0.4's: users move to `datumesh-store` 0.4
  together with this release. Code written for 0.3.2 on store 0.3.2 builds unchanged on 0.4.0
  and store 0.4.0 (store 0.4.0 is additive for `PgStore` users).
- `datumesh-store` with `default-features = false`: the store's SQLite backend is not built
  unless asked for, through the engine's new feature `sqlite` (off by default; it enables
  `datumesh-store/sqlite`). `PgStore` is always built (the store has no feature for it), so
  PostgreSQL users need no feature, as in 0.3.

## 0.3.2 (2026-11-02)

For spec-0.4.2 (`text_of`, `E_NAME_UNBOUND`). On `datumesh-core` 0.3.5. Additive
(`API-CHANGES-0.3.2.md`).

### Added

- `Inputs::read_blob(sha256, length)` (provided: `EvalError::BlobUnavailable`): a blob's
  content. The engine reads it from the store and checks its length and SHA-256; content it
  cannot obtain or that does not match is `EvalError::BlobUnavailable`, which fails the
  request (`EngineError::BlobUnavailable`, an `error` with `E_EVAL_UNAVAILABLE`, never
  `not_covered`) whatever the runtime returns after it. No `inputs` entry; free (the runtime
  charges SPEC 15.12's `1 + bytes / 64`, knowing the length).
- `EvalError::BlobUnavailable`, `EngineError::BlobUnavailable`.
- `Engine::resolve(cell_ref, asof)`: the cell `get` would answer, or `None` when the name has
  no binding then (`E_NAME_UNBOUND`); `get` still answers `NotCovered` for it.

### Notes

- Recomputation through the engine as a resolver (`Resolver::evaluation`) runs the function
  through the engine, so it obtains blob content from the store as the evaluation did.
- Pinned requests (spec-0.4.2's `fn_hash=`) need nothing new: `get_cell` takes the pinned
  cell.

## 0.3.1 (2026-10-26)

The 1.3 follow-ups. Additive (`API-CHANGES-0.3.1.md`).

### Added

- `Inputs::binding_peek(fn_name, at)` (provided: `binding`): a binding looked up without
  being relied on: no asof candidate, no dependency of the answer on the name.
- `Inputs::asof_compare(t)` (provided: through `asof`): `t` against the evaluation asof
  without making the evaluation asof-dependent when the answer cannot change later: a `t` at
  or before the asof becomes a candidate for the receipt's `asof` (so every asof the receipt
  answers or is validated at gives the same answer, and it recomputes at its own); a `t`
  after it makes the evaluation asof-dependent.
- `FnBinding::new`, for a runtime's tests without a store.
- `examples/cutoff.rs`: the early-cutoff case of the benchmark, alone and repeated.

### Changed

- On `datumesh-store` 0.3.2: stored slices (and version slices) are read with
  `slice_values` (each member's value, receipt hash, `tx`, `asof` and cell from the store's
  columns and index: no receipt bytes) and `slice_changed_after` (whether the answer holds
  after A: one indexed query, where 0.3.0 read the slice again as of the end of time).

### Fixed

- A slice over a computed function evaluates its members in key order and stops at the first
  without a value (SPEC 15.12, 15.13): later members are neither evaluated nor charged (the
  vector `formula-eval/member-fault-caught` now has the spec's fuel, 7, through the engine;
  0.3.0 gave 16).
- A charge exceeding both the fuel and the work limit is `BudgetExceeded`, the normative
  error, not `WorkExceeded`.
- `E_FORMULA_FUTURE` is kept when an input has no value: a runtime's `Fault(Future)` stands
  over the absence when the engine saw a time after the asof (`read_asof`, `read_versions`,
  `asof_compare`) or the runtime read the asof; times are checked by `read_asof` and
  `read_versions` even after an absence. (The formula crate's engine fuzz, 100,000 bodies: 0
  such cases, 12 with 0.3.0.)
- The early-cutoff slowdown of 0.3.0: whether a function is asof-dependent is cached per
  function hash (a runtime may take long to say: the native test runtime hashed the
  descriptor on every frame, 15% of the case); answers, names and bindings are found without
  allocating keys; name maps are shared when nothing is added.

## 0.3.0 (2026-10-25)

On `datumesh-store` 0.3.1 and `datumesh-core` 0.3.4 (spec-0.4.0). Breaking
(`API-CHANGES-0.3.0.md`): `Runtime::evaluate` takes a `FunctionDescriptor`; `Inputs` has
new required methods; `Answer` is `#[non_exhaustive]` and `NotCovered` carries a fault.

### Added

- Slice reads (SPEC 15.13): `Inputs::read_slice(fn_name, pattern)` with `Pattern` (`Value`,
  `Open`, `Range`) and `SlicePattern`, giving `Member`s in key order. A stored function's
  members come from `Store::slice_members`; a computed function's from its declared `extent`
  (or, for a range over a `date` or integer `number` argument without one, every day or
  integer), each member evaluated, memoised and checked for cycles like any input, every
  missing member evaluated before the reader runs again (one restart per slice); a member
  without a value makes the read the fault `E_FORMULA_ABSENT`. One `inputs` entry
  `slice:<slice id>:<members hash>` per slice; its manifest is stored with `put_manifest`
  when the request succeeds.
- `Inputs::read_cell` (value, receipt hash, `tx`, `asof`), `Inputs::read_asof(fn, args, T)`
  (the name resolved and the cell answered as of `T`; a computed cell evaluated as of `T`),
  `Inputs::read_versions(fn, args, from, to)` (a version slice), `Inputs::binding(fn, at)`
  (`FnBinding`: hash, start, descriptor), `Inputs::asof()`; `E_FORMULA_FUTURE` for a `T` or
  `to` after the evaluation asof. `Input`, `Member` (`#[non_exhaustive]`, with `new` for a
  runtime's tests).
- `EvalError::Fault(datumesh_core::Fault)`: a runtime's evaluation fault gives
  `Answer::NotCovered { fault: Some(code) }`, no receipt, nothing stored for the cell; a
  reader of a faulted cell gets the fault and may catch it.
- `Runtime::asof_dependent(descriptor)` (provided: `false`) and
  `NativeTest::set_asof_dependent`: an asof-dependent function's receipts have the evaluation
  asof as `asof`, one per requested asof, and are never reused for another asof (memo or
  store). A function that reads `Inputs::asof` is asof-dependent for that evaluation.
- Normative fuel: `Budget::used` (the attempt's fuel); each attempt has its own meter, so a
  cell's fuel is that of its completed attempt whatever the restarts, and the request's fuel
  bounds the sum of the completed attempts. `EngineBuilder::work_limit` (default
  `DEFAULT_WORK_FACTOR` = 16 times the fuel) bounds all work, discarded attempts and
  validation reads included: `EngineError::WorkExceeded`.
- `Resolver::manifest` (from the store) and `Resolver::evaluation` with the lineage of a
  computed cell's evaluation, so that a verifier reports `E_INPUT_SUPERSEDED`.
- `MemoStats::slice_patterns`.

### Changed

- **Breaking:** `Runtime::evaluate` receives the `FunctionDescriptor` (with `order` and
  `extent`); descriptors are stored and read as `FunctionDescriptor`.
- **Breaking:** `Answer` is `#[non_exhaustive]`; `Answer::NotCovered { fault }`
  (`Answer::NOT_COVERED` is the one without a fault).
- A computed receipt's `asof` also counts slice members, every `T` of `read_asof` and every
  `to` of `read_versions`; for an asof-dependent function it is the evaluation asof. Its
  `tx` counts members; with no input receipt (only empty slices) it is the earliest instant.
- Validation compares slice entries by members hash, then by the members' values (early
  cutoff); `stored_version_added` also drops the answers whose slice pattern the new version
  falls into (it reads the version's receipt from the store when slices are memoised).
- Validation reads are work, not normative fuel. A request that 0.2.0 ran within its fuel
  runs within it now (each evaluation is charged once, not once per restart).
- Versions resting on a caught fault, on a read at a transaction time, or on an undeclared
  `asof()` read are signed and stored as receipts but not kept as computed versions.
- A backdated correction of an input: recomputing the old receipt through the engine now
  reports `E_INPUT_SUPERSEDED` (with the lineage), at level signed, where 0.2.0 gave
  `E_VALUE_MISMATCH`.

## 0.2.0 (2026-10-24)

On `datumesh-store` 0.3.0 and `datumesh-core` 0.3.3.

- **Breaking:** the public API names `datumesh-store` 0.3 types (`Engine::builder` takes an
  `Arc<dyn datumesh_store::Store + Send + Sync>`; `StoreError::store_error` returns a
  `datumesh_store::Error`), so engine 0.1 does not take a store 0.3. The listing of the API is unchanged
  (`API-CHANGES-0.2.0.md`). `Store` is sealed
  since store 0.3.0: the store is a `PgStore`.
- A computed receipt's `asof` is the latest of its input asofs and the start of every name
  binding it relied on (the names read, transitively, through `Store::resolve_binding`). In
  0.1.0 a name bound after the inputs' asof made the receipt's asof the request's: a
  receipt per requested asof. Now one receipt answers from the binding's start (fib above
  its base cases: from when `fib` was bound). An input kept across a change of its own
  inputs still counts from where its value is known again.
- One query fewer per name for such receipts: a name and its binding's start come together.
- The core's test kit passes every check under its default answering rule `TxAndAsof`.
- Tests run on `PgStore` only (the in-memory and counting test stores could not implement
  the sealed trait): the 100,000-deep chain on PostgreSQL; statement counts on the wire.

## 0.1.0 (2026-10-24)

The first release: the engine of step 1.2b, on `datumesh-store` 0.2.0 and `datumesh-core`
0.3.2 (spec-0.3.0).

- `Engine::get(&CellRef, asof)` and `Engine::get_cell(&Cell, asof)`: the receipt answering as
  of A (its `tx` and its `asof` both at or before A), or `Answer::NotCovered`. Stored cells:
  the publisher's receipt, unchanged. Computed cells: the computed version with the greatest
  `asof <= A`, validated (each input gives the same receipt or the same value, its name
  resolving to the same function); else evaluated through a `Runtime` and signed by the mesh
  (`computed_by` mesh host#key id; `tx` the latest input tx; `asof` the latest input asof,
  later where needed for the receipt to hold as of it), or the version kept when the value
  is the same. New receipts and versions (`put_computed`) are written only when the request
  succeeded.
- Receipt identity is per computed version (cell, `tx`, `asof`); two valid receipts for the
  same value may exist with different lineage. After a backdated correction, the old receipt
  stays signature-valid but no longer recomputes (documented in the crate docs).
- `Runtime`, `Inputs`, `Budget`: the contract for function languages. Evaluation on an
  explicit stack; a read of an input not computed yet suspends the function, which is run
  again once the input is answered. `Cycle`, a depth limit (default 10,000), fuel per request
  (default 10,000,000).
- The memo: answers with the interval of asofs they hold for and the names they depend on;
  `stored_version_added` drops what rests on a cell (dirty set, revision marks for
  evaluations running meanwhile); dropped answers are rechecked from memory. Single-flight:
  evaluations run one at a time per engine.
- `Engine` is a time-aware `datumesh_core::Resolver` (the engine's answering rule; computed
  cells are evaluated).
- `EngineBuilder`: store, mesh host, signing key (or a seed file), runtimes, depth limit,
  fuel, memo capacity, licence and summary of computed receipts, clock. It checks that the
  store holds the mesh's key document with the signing key.
- Feature `native-test`: `NativeTest`, Rust closures keyed by function hash.
- Errors: `EvalError`, `EngineError` (the brief's variants, plus `Suspended`,
  `InputNotCovered`, `InvalidInput` / `Invalid`, `Sign`), `ConfigError`, `StoreError` (the
  store's error in the engine's words).
