//! The freshness walk (item 8; RULINGS-2026-11-30 "3 Dec, later: item 8 reproduced", items 3, 4 and 6;
//! CONTRACT-freshness-walk.md). Written first: the tests marked FAILS fail on engine 0.7.0.
//!
//! Engine 0.7.0 decides whether a held computed version is still fresh by walking its whole transitive
//! input graph: for every computed cell under it, the store's computed version is read and its receipt
//! parsed and hashed, and every stored input is read with its next-version bound (REPORT-item8-diagnosis.md
//! section 1). In a process whose memo is empty (a CLI read, a mesh after a restart, after the memo is
//! cleared, a past-time read on a mesh) a read of a held cell therefore costs work that grows with the
//! data under it. The user's standing rule: a public request causes no work or storage that grows with
//! the data.
//!
//! The case: `rate(m)` stored for m = 0..=240; `chain(m) = chain(m - 1) + rate(m)` (chain(0) = rate(0));
//! `top(m) = chain(m) + 100`. top(m)'s graph holds m + 2 computed cells and m + 1 stored ones, as the
//! loan book's `cft(m)` holds about 100 m (item8/handover). Costs are counted in store statements
//! (the wire counter of common/wire.rs), not wall time, so CI is stable. Every "fresh engine" is a new
//! `Engine` on the same database: an empty memo and receipt cache, as a new CLI process or a mesh after
//! a restart.
//!
//! The requirements:
//! * item 3: a held computed cell's read costs the same at any depth: held at month 240 <= 2x held at
//!   month 1, and a held read's statement count does not grow with the month;
//! * item 4: a new read costs in proportion to the cells it adds: arm A's cost a read (read top(m) when
//!   top(m - 1) is held) at month 240 is within 20% of month 10's;
//! * item 6: answers and receipts unchanged (byte-identical to engine 0.7.0's; the receipt hashes pinned
//!   below were made by 0.7.0), and a public request still causes no storage that grows with the data;
//!   what a first read after a write costs and writes is pinned;
//! * the mesh path: a current request with the mesh's settings (`store_past_reads(false)`,
//!   `get_cell_current`) for a deep held cell, after a restart (a fresh engine) or with the memo
//!   cleared, and a past-time request, cost statements independent of depth.
//!
//! Not pinned here (left to the implementer, CONTRACT-freshness-walk.md): which design, and the exact
//! constant. A design that answers a held read in a fixed number of statements passes every test.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::wire::{matching, Wire};
use common::*;
use datumesh_core::Cell;
use datumesh_engine::{Answer, Engine, EngineBuilder};

const RATE: &str = "rates.example.org/rate";
const OTHER: &str = "rates.example.org/other";
const CHAIN: &str = "calc.example.net/chain";
const TOP: &str = "calc.example.net/top";
const N: &str = r#"{"type":"number","unit":"1","valid":false}"#;

/// The months the tests read at.
const DEEPEST: u32 = 240;

/// Day `d` of January 2026 at midnight: the clock of the reads (after every tx of the case).
fn c(day: u32) -> String {
    format!("2026-01-{day:02}T00:00:00.000000Z")
}

fn m_args(m: u32) -> Vec<(&'static str, datumesh_core::Scalar)> {
    vec![("m", num(&m.to_string()))]
}

/// rate(m) = m mod 7 + 1, published at t(10, 0) for m = 0..=months; chain and top as above.
fn world(months: u32) -> World {
    let mut w = World::new();
    w.stored_fn(RATE, &[("m", N)]);
    // OTHER must be a different function, not RATE under a second name: a descriptor's hash does not
    // include the name, so an identical declaration would bind both names to one function.
    w.stored_fn(OTHER, &[("k", N)]);
    w.native_fn(CHAIN, &[CHAIN, RATE], &[("m", N)], |c, i, _| {
        let m = int(c.args["m"].scalar().unwrap());
        let r = i.read(RATE, &args(&[("m", num(&m.to_string()))]))?;
        if m == 0 {
            return Ok(r);
        }
        Ok(add(&i.read(CHAIN, &args(&[("m", num(&(m - 1).to_string()))]))?, &r))
    });
    w.native_fn(TOP, &[CHAIN], &[("m", N)], |c, i, _| {
        let m = int(c.args["m"].scalar().unwrap());
        Ok(add(&i.read(CHAIN, &args(&[("m", num(&m.to_string()))]))?, &num("100")))
    });
    for m in 0..=months {
        let cell = w.cell(RATE, &m_args(m));
        w.publish(&cell, &(m % 7 + 1).to_string(), &t(10, 0));
    }
    w
}

/// chain(m)'s value: the sum of rate(0..=m).
fn chain_value(m: u32) -> u32 {
    (0..=m).map(|k| k % 7 + 1).sum()
}

/// A fresh engine (empty memo and caches) whose store's statements are counted.
fn wired(w: &World, f: impl FnOnce(EngineBuilder) -> EngineBuilder) -> (Wire, Arc<Engine>) {
    let wire = Wire::start(&w.db().config);
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let b = Engine::builder(store, MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(SharedNative(w.native.clone())));
    let e = Arc::new(f(b).build().unwrap());
    w.engines.lock().unwrap().push(Arc::downgrade(&e));
    wire.take();
    (wire, e)
}

/// The mesh's engine settings (http `mesh.rs`: past reads store nothing).
fn mesh_settings(b: EngineBuilder) -> EngineBuilder {
    b.store_past_reads(false)
}

fn total(sql: &BTreeMap<String, usize>) -> usize {
    sql.values().sum()
}

fn writes(sql: &BTreeMap<String, usize>) -> usize {
    matching(sql, "INSERT") + matching(sql, "UPDATE ") + matching(sql, "DELETE")
}

/// The rows of every table of the database, by table: storage, whatever table a fix adds.
fn all_rows(w: &World) -> BTreeMap<String, i64> {
    let mut c = w.db().client();
    let tables: Vec<String> = c
        .query("SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    tables
        .into_iter()
        .map(|t| {
            let n: i64 = c.query_one(&format!("SELECT count(*) FROM \"{t}\""), &[]).unwrap().get(0);
            (t, n)
        })
        .collect()
}

/// The tables whose row count changed, with the change.
fn grown(before: &BTreeMap<String, i64>, after: &BTreeMap<String, i64>) -> BTreeMap<String, i64> {
    after
        .iter()
        .filter_map(|(t, n)| {
            let d = n - before.get(t).copied().unwrap_or(0);
            (d != 0).then(|| (t.clone(), d))
        })
        .collect()
}

/// The receipt hash of the store's latest computed version of `cell`.
fn version_hash(w: &World, cell: &Cell) -> String {
    w.db()
        .client()
        .query_one(
            "SELECT receipt_hash FROM computed_versions WHERE cell_id = $1 ORDER BY tx DESC, asof DESC LIMIT 1",
            &[&cell.id()],
        )
        .unwrap()
        .get(0)
}

/// Holds top(m) for every m of `ms` (the clock at c(1)), with an engine of its own; returns the answers.
fn hold(w: &World, ms: &[u32]) -> BTreeMap<u32, Answer> {
    w.clock.set(&c(1));
    let e = w.engine();
    ms.iter().map(|&m| (m, e.get(&w.cellref(TOP, &m_args(m)), None).unwrap())).collect()
}

/// A held read of top(m) in a fresh engine (a CLI `get`, current): (statements, answer).
fn held_read(w: &World, m: u32) -> (usize, Answer, BTreeMap<String, usize>) {
    let (wire, e) = wired(w, |b| b);
    let a = e.get(&w.cellref(TOP, &m_args(m)), None).unwrap();
    let sql = wire.take();
    (total(&sql), a, sql)
}

// ---- item 3: a held read costs the same at any depth ----------------------------------------------

/// FAILS on 0.7.0: the held read walks top(m)'s graph (about 2 statements a computed cell and 2 a stored one).
#[test]
fn a_held_read_costs_the_same_at_any_depth() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let ms = [1, 60, 120, DEEPEST];
        let held = hold(&w, &ms);
        w.clock.set(&c(2));
        let rows = all_rows(&w);
        let mut n = BTreeMap::new();
        for m in ms {
            let (count, a, _) = held_read(&w, m);
            assert_eq!(a, held[&m], "top({m}): the held answer, byte for byte");
            assert_eq!(receipt_of(&a).value(), &num(&(chain_value(m) + 100).to_string()));
            n.insert(m, count);
        }
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a held read stores nothing");
        assert!(n[&DEEPEST] <= 2 * n[&1], "held at month 240 <= 2x held at month 1: statements {n:?}");
        assert!(
            n[&120] <= n[&60] && n[&DEEPEST] <= n[&60],
            "a held read's statement count does not grow with the month: {n:?}"
        );
    });
}

/// The same for a read as of a time after the version and before the clock (a past read, as the local
/// command makes with `--asof`). FAILS on 0.7.0.
#[test]
fn a_held_read_as_of_a_past_time_costs_the_same_at_any_depth() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let ms = [1, 60, DEEPEST];
        let held = hold(&w, &ms);
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        let past = c(2);
        let mut n = BTreeMap::new();
        for m in ms {
            let (wire, e) = wired(&w, |b| b);
            let a = e.get(&w.cellref(TOP, &m_args(m)), Some(&past)).unwrap();
            assert_eq!(a, held[&m], "top({m}) as of {past}: the held answer");
            n.insert(m, total(&wire.take()));
        }
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a past held read stores nothing");
        assert!(n[&DEEPEST] <= 2 * n[&1], "past held read, month 240 <= 2x month 1: {n:?}");
        assert!(n[&DEEPEST] <= n[&60], "does not grow with the month: {n:?}");
    });
}

/// An unrelated write (a stored cell outside the graph) leaves a held read as cheap as before: on a mesh
/// some write happens between almost any two reads. FAILS on 0.7.0 (the walk), and fails a design whose
/// fast path needs a store-wide marker that has not moved.
#[test]
fn an_unrelated_write_leaves_a_held_read_cheap() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[1, DEEPEST]);
        w.clock.set(&c(2));
        let (shallow, _, _) = held_read(&w, 1);
        let other = w.cell(OTHER, &[("k", num("1"))]);
        w.publish(&other, "5", &t(20, 0));
        // and a computed cell outside the graph, written by an earlier request
        w.clock.set(&c(3));
        w.engine().get(&w.cellref(TOP, &m_args(0)), None).unwrap();
        w.clock.set(&c(4));
        let rows = all_rows(&w);
        let (deep, a, sql) = held_read(&w, DEEPEST);
        assert_eq!(a, held[&DEEPEST]);
        assert_eq!(writes(&sql), 0, "{sql:#?}");
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(deep <= 2 * shallow, "held top(240) after unrelated writes: {deep} statements, top(1) {shallow}");
    });
}

// ---- item 4: a new read costs in proportion to the cells it adds ----------------------------------

/// Arm A: top(m) read in a fresh engine when top(m - 1) (and so everything under it) is held. Each such
/// read adds the same cells, chain(m) and top(m). FAILS on 0.7.0 (the walk of the held part).
#[test]
fn a_new_read_costs_in_proportion_to_the_cells_it_adds() {
    on_thread(900, || {
        let w = world(DEEPEST);
        w.clock.set(&c(1));
        let setup = w.engine();
        let mut n = BTreeMap::new();
        let mut added = BTreeMap::new();
        for m in [10, 60, 120, DEEPEST] {
            setup.get(&w.cellref(TOP, &m_args(m - 1)), None).unwrap();
            let rows = all_rows(&w);
            let (wire, e) = wired(&w, |b| b);
            let a = e.get(&w.cellref(TOP, &m_args(m)), None).unwrap();
            assert_eq!(receipt_of(&a).value(), &num(&(chain_value(m) + 100).to_string()));
            n.insert(m, total(&wire.take()));
            added.insert(m, grown(&rows, &all_rows(&w)));
        }
        // the same rows at every month: two computed versions and their receipts (whatever else a fix writes
        // with a version, the same amount at every month)
        let first = added[&10].clone();
        assert_eq!(first.get("computed_versions"), Some(&2), "{first:?}");
        assert_eq!(first.get("receipts"), Some(&2), "{first:?}");
        for (m, a) in &added {
            assert_eq!(a, &first, "the rows a new read adds at month {m} are month 10's");
        }
        let (lo, hi) = (n[&10] as f64, n[&DEEPEST] as f64);
        assert!(hi <= 1.2 * lo && lo <= 1.2 * hi, "arm A, statements a read, month 10 vs 240 within 20%: {n:?}");
    });
}

// ---- item 6: answers, receipts, storage; the first read after a write -----------------------------

/// Receipt hashes made by engine 0.7.0 for this case (top(240) and chain(120) held at c(1); top(240) after
/// rate(230) is corrected to 9 at t(20, 0), read at c(2)). Byte-identical receipts give identical hashes.
const TOP240_HASH: &str = "f13dcca8ff0b66362721f12f68d51a2d4e8b2c34c07f7e2e2cb3c428da526b4f";
const CHAIN120_HASH: &str = "8e9a223edb8ae6828ed90a5680c9cdfe7828aeef88130308f27ab4a1aaf5257e";
const TOP240_AFTER_WRITE_HASH: &str = "0641795ddde573684309756dddac221d2457767dca8f5f1cad3fbc2d5a60d785";

#[test]
fn answers_and_receipts_are_byte_identical_to_engine_0_7_0() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[DEEPEST]);
        let top = w.cell(TOP, &m_args(DEEPEST));
        let chain = w.cell(CHAIN, &m_args(120));
        assert_eq!(version_hash(&w, &top), TOP240_HASH, "top(240)'s receipt");
        assert_eq!(version_hash(&w, &chain), CHAIN120_HASH, "chain(120)'s receipt");
        // a fresh engine answers with the same bytes, current and past, and the receipt verifies recomputed
        w.clock.set(&c(3));
        let (_, e) = wired(&w, |b| b);
        assert_eq!(e.get(&w.cellref(TOP, &m_args(DEEPEST)), None).unwrap(), held[&DEEPEST]);
        assert_eq!(e.get(&w.cellref(TOP, &m_args(DEEPEST)), Some(&c(2))).unwrap(), held[&DEEPEST]);
        let fresh = w.engine();
        let out = datumesh_core::verify(
            &bytes_of(&held[&DEEPEST]),
            &all_keys(),
            Some(&*fresh as &dyn datumesh_core::Resolver),
            None,
        );
        assert_eq!(out.level, Some(datumesh_core::Level::Recomputed), "{out:?}");
        // after a write under it: the new answer, signed as 0.7.0 signs it
        let r230 = w.cell(RATE, &m_args(230));
        w.publish(&r230, "9", &t(20, 0));
        w.clock.set(&c(4));
        let (_, e) = wired(&w, |b| b);
        let a = e.get(&w.cellref(TOP, &m_args(DEEPEST)), None).unwrap();
        let expect = chain_value(DEEPEST) - (230 % 7 + 1) + 9 + 100;
        assert_eq!(receipt_of(&a).value(), &num(&expect.to_string()));
        assert_eq!(version_hash(&w, &top), TOP240_AFTER_WRITE_HASH, "top(240)'s receipt after the write");
    });
}

/// A first read after a write under a deep held cell: what it writes is the changed cells' new versions
/// (and nothing for the cells the write does not reach); the next reader, in a fresh engine, pays the held
/// cost again. FAILS on 0.7.0 at the second reader (it walks again).
#[test]
fn the_first_read_after_a_write_writes_the_changed_cells_and_the_next_reader_pays_the_held_cost() {
    on_thread(900, || {
        let w = world(DEEPEST);
        hold(&w, &[1, DEEPEST]);
        w.clock.set(&c(2));
        let (shallow, _, _) = held_read(&w, 1);
        let r230 = w.cell(RATE, &m_args(230));
        w.publish(&r230, "9", &t(20, 0));
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        let (first, a, _) = held_read(&w, DEEPEST);
        let expect = chain_value(DEEPEST) - (230 % 7 + 1) + 9 + 100;
        assert_eq!(receipt_of(&a).value(), &num(&expect.to_string()));
        let wrote = grown(&rows, &all_rows(&w));
        // chain(230..=240) and top(240) changed value: 12 new computed versions and receipts
        assert_eq!(wrote.get("computed_versions"), Some(&12), "{wrote:?}");
        assert_eq!(wrote.get("receipts"), Some(&12), "{wrote:?}");
        eprintln!("first read after the write: {first} statements, wrote {wrote:?}");
        // the next reader
        let rows = all_rows(&w);
        let (second, b, sql) = held_read(&w, DEEPEST);
        assert_eq!(b, a);
        assert_eq!(writes(&sql), 0);
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(second <= 2 * shallow, "the next reader: {second} statements, held top(1) {shallow}");
    });
}

/// A correction that leaves every value equal (early cutoff keeps every version): each cell under the top
/// is checked once, not once for each reader (the user's design, item 5). The first reader may record that
/// it checked (bounded: no receipt, no computed version, at most one row a held cell checked); the second reader,
/// in a fresh engine, pays the held cost. FAILS on 0.7.0 (every reader walks).
#[test]
fn an_equal_correction_is_checked_once_not_once_for_each_reader() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[1, DEEPEST]);
        w.clock.set(&c(2));
        let (shallow, _, _) = held_read(&w, 1);
        let r230 = w.cell(RATE, &m_args(230));
        w.publish(&r230, &(230 % 7 + 1).to_string(), &t(20, 0));
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        let (first, a, _) = held_read(&w, DEEPEST);
        assert_eq!(a, held[&DEEPEST], "early cutoff: the held receipt");
        let wrote = grown(&rows, &all_rows(&w));
        assert_eq!(wrote.get("receipts"), None, "nothing signed: {wrote:?}");
        assert_eq!(wrote.get("computed_versions"), None, "no version: {wrote:?}");
        let rows_written: i64 = wrote.values().sum();
        // at most one "last checked at" record a held computed cell under top(240) (chain(0..=240) and the top):
        // the recheck may visit every cell that reads the written function, not only the 12 the write reaches
        assert!(rows_written <= 242, "at most one row a held cell checked: {wrote:?}");
        eprintln!("first read after an equal correction: {first} statements, wrote {wrote:?}");
        let rows = all_rows(&w);
        let (second, b, sql) = held_read(&w, DEEPEST);
        assert_eq!(b, held[&DEEPEST]);
        assert_eq!(writes(&sql), 0);
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(second <= 2 * shallow, "the second reader: {second} statements, held top(1) {shallow}");
    });
}

/// A read as of a time before a write is not changed by it: the write is recorded later. Answers as before,
/// at the held cost, storing nothing. FAILS on 0.7.0 (the walk).
#[test]
fn a_past_read_before_a_write_is_unaffected_by_it() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[1, DEEPEST]);
        w.clock.set(&c(2));
        let (shallow, _, _) = held_read(&w, 1);
        let r230 = w.cell(RATE, &m_args(230));
        // the correction's tx is after c(1): as of c(1) + 12 h it does not exist
        w.publish(&r230, "9", "2026-01-02T12:00:00.000000Z");
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        let (wire, e) = wired(&w, mesh_settings);
        let a = e.get(&w.cellref(TOP, &m_args(DEEPEST)), Some("2026-01-01T12:00:00.000000Z")).unwrap();
        let n = total(&wire.take());
        assert_eq!(a, held[&DEEPEST]);
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(n <= 2 * shallow, "past read before the write: {n} statements, held top(1) {shallow}");
    });
}

// ---- the mesh path ---------------------------------------------------------------------------------

/// A current request with the mesh's settings, as http's `answer_target` makes it (`get_cell_current`),
/// for a held cell: after a restart (a fresh engine), with the memo cleared (the mesh clears it whole at
/// capacity), and as of a past time (never memoised on a mesh). Statements independent of depth, nothing
/// stored. FAILS on 0.7.0.
#[test]
fn a_mesh_request_for_a_deep_held_cell_costs_the_same_after_a_restart_or_a_cleared_memo() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[1, DEEPEST]);
        let top1 = w.cell(TOP, &m_args(1));
        let top240 = w.cell(TOP, &m_args(DEEPEST));
        w.clock.set(&c(2));
        let arrival = c(2);
        let rows = all_rows(&w);
        let mut n = BTreeMap::new();
        // after a restart
        for (name, cell, m) in [("restart top(1)", &top1, 1), ("restart top(240)", &top240, DEEPEST)] {
            let (wire, e) = wired(&w, mesh_settings);
            assert_eq!(e.get_cell_current(cell, &arrival).unwrap(), held[&m], "{name}");
            n.insert(name, total(&wire.take()));
        }
        // the memo cleared: the same engine, after it answered once
        let (wire, e) = wired(&w, mesh_settings);
        e.get_cell_current(&top240, &arrival).unwrap();
        e.clear_memo();
        wire.take();
        assert_eq!(e.get_cell_current(&top240, &arrival).unwrap(), held[&DEEPEST]);
        n.insert("cleared top(240)", total(&wire.take()));
        // as of a past time, twice in one engine (a mesh does not memoise it)
        let past = "2026-01-01T12:00:00.000000Z";
        let (wire, e) = wired(&w, mesh_settings);
        assert_eq!(e.get_cell(&top1, Some(past)).unwrap(), held[&1]);
        n.insert("past top(1)", total(&wire.take()));
        assert_eq!(e.get_cell(&top240, Some(past)).unwrap(), held[&DEEPEST]);
        n.insert("past top(240)", total(&wire.take()));
        assert_eq!(e.get_cell(&top240, Some(past)).unwrap(), held[&DEEPEST]);
        n.insert("past top(240) again", total(&wire.take()));
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a public request stores nothing: {n:?}");
        let base = n["restart top(1)"];
        for k in ["restart top(240)", "cleared top(240)"] {
            assert!(n[k] <= 2 * base, "{k} <= 2x restart top(1): {n:?}");
        }
        for k in ["past top(240)", "past top(240) again"] {
            assert!(n[k] <= 2 * n["past top(1)"], "{k} <= 2x past top(1): {n:?}");
        }
    });
}

/// A read as of a past time is not "always fresh" for any version held then: as of a time after a write under
/// the cell, the answer is the one the write makes, though the version held before the write is older than that
/// time. (Passes on 0.7.0: a guard for any shortcut on past reads, CONTRACT-freshness-walk.md.) The verdict for
/// a version as of a past time never changes once that time has passed; that is what may be kept, in memory.
#[test]
fn a_past_read_after_a_write_answers_with_the_write() {
    on_thread(900, || {
        let w = world(DEEPEST);
        let held = hold(&w, &[DEEPEST]);
        let r230 = w.cell(RATE, &m_args(230));
        w.publish(&r230, "9", "2026-01-02T00:00:00.000000Z");
        w.clock.set(&c(4));
        let rows = all_rows(&w);
        let (_, e) = wired(&w, mesh_settings);
        let a = e.get(&w.cellref(TOP, &m_args(DEEPEST)), Some("2026-01-03T00:00:00.000000Z")).unwrap();
        let expect = chain_value(DEEPEST) - (230 % 7 + 1) + 9 + 100;
        assert_ne!(a, held[&DEEPEST]);
        assert_eq!(receipt_of(&a).value(), &num(&expect.to_string()));
        // and as of a time before the write: the held answer
        let b = e.get(&w.cellref(TOP, &m_args(DEEPEST)), Some("2026-01-01T12:00:00.000000Z")).unwrap();
        assert_eq!(b, held[&DEEPEST]);
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "past reads store nothing on a mesh");
    });
}

// ---- the same rule across a slice's width (found on production's copy, 5 Dec) ---------------------

const TEMP: &str = "rates.example.org/temp";
const TOTAL: &str = "calc.example.net/total";
const S_ARG: &str = r#"{"type":"string","valid":false}"#;

/// A held computed cell over a stored slice costs the same whatever the slice's width, after a restart, with
/// the mesh's settings (the member-set row only, `DATUMESH_MANIFEST_STORE_MAX=0`): passes on 0.7.0 (rule G3's
/// sequence check). Then a member is added that leaves the value equal (as a new daily Bank Rate leaves a
/// `bank_rate_change` over an earlier range equal): the first reader rechecks the slice (early cutoff keeps the
/// version); the next reader, in a fresh engine, pays the held cost again. On production's copy every first
/// read after a restart of a held `bank_rate_change` over 13,121 members read each member's receipt by hash
/// (13,126 statements, nothing written; CONTRACT-freshness-walk.md, Part A). FAILS on 0.7.0 at the next reader.
#[test]
fn a_held_read_over_a_slice_costs_the_same_at_any_width_and_an_equal_member_is_checked_once() {
    on_thread(900, || {
        let mut w = World::new();
        w.stored_fn(TEMP, &[("region", S_ARG), ("station", S_ARG)]);
        w.native_fn(TOTAL, &[TEMP], &[("region", S_ARG)], |c, i, b| {
            let region = c.args["region"].scalar().unwrap().clone();
            let members = i.read_slice(TEMP, &pattern(&[("region", bound(region)), ("station", open())]))?;
            b.charge(members.len() as u64)?;
            Ok(sum(members.iter().map(|m| &m.input.value)))
        });
        for (region, n) in [("narrow", 10), ("wide", 2_000)] {
            for s in 0..n {
                let cell = w.cell(TEMP, &[("region", text(region)), ("station", text(&format!("s{s:05}")))]);
                w.publish(&cell, &(s % 10).to_string(), &t(10, 0));
            }
        }
        let mesh = |b: EngineBuilder| mesh_settings(b).manifests(datumesh_engine::ManifestPolicy::MemberSetOnly);
        let total = |r: &str| w.cell(TOTAL, &[("region", text(r))]);
        w.clock.set(&c(1));
        let setup = w.engine_with(mesh);
        let held: BTreeMap<&str, Answer> =
            ["narrow", "wide"].into_iter().map(|r| (r, setup.get_cell_current(&total(r), &c(1)).unwrap())).collect();
        w.clock.set(&c(2));
        let rows = all_rows(&w);
        let mut n = BTreeMap::new();
        for r in ["narrow", "wide"] {
            let (wire, e) = wired(&w, mesh);
            assert_eq!(e.get_cell_current(&total(r), &c(2)).unwrap(), held[r], "{r}: the held answer");
            n.insert(r, total_of(&wire.take()));
        }
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a held read stores nothing: {n:?}");
        assert!(n["wide"] <= 2 * n["narrow"], "held over 2,000 members <= 2x over 10: statements {n:?}");
        // a new member of value 0: the slice changes, the total does not
        let extra = w.cell(TEMP, &[("region", text("wide")), ("station", text("s99999"))]);
        w.publish(&extra, "0", &t(20, 0));
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        for reader in ["first reader", "next reader"] {
            let (wire, e) = wired(&w, mesh);
            assert_eq!(e.get_cell_current(&total("wide"), &c(3)).unwrap(), held["wide"], "{reader}: early cutoff");
            n.insert(reader, total_of(&wire.take()));
        }
        let wrote = grown(&rows, &all_rows(&w));
        assert_eq!(wrote.get("receipts"), None, "nothing signed: {wrote:?}");
        assert_eq!(wrote.get("computed_versions"), None, "no version: {wrote:?}");
        assert!(n["next reader"] <= 2 * n["narrow"], "the next reader after an equal member: statements {n:?}");
    });
}

fn total_of(sql: &BTreeMap<String, usize>) -> usize {
    total(sql)
}

// ---- found on the rehearsal of production's copy (5 Dec, after 2dae37a) -----------------------------------
//
// Gap 1: the licences of a version's lineage are a list, one entry per receipt read, not the set the contract asks
// for ("the restricted licences in its lineage, a set bounded by the number of licences", CONTRACT-freshness-walk.md
// section 2). On the copy, `bank_rate_change` over the open `bank_rate(*)` slice stored 13,126 entries, all
// OGL-UK-3.0, and every held read fetched them: the warm repeat read went from 0.2-0.6 DB ms (0.6.3) to 2.8-2.95 ms.
//
// Gap 2: a computed version made before migration 21 has no check row, and nothing ever makes one, so it is walked
// at every restart (about 13,270 statements and 2-2.7 s for `bank_rate_change`, each time). The coordinator's ruling
// (5 Dec): a recheck that finds an existing version still valid, and finds it has no check row, writes one, once
// (`ON CONFLICT DO NOTHING`), with its summary and licences built as at a computation and its born and checked order
// numbers the counter at the recheck's start (the writers-in-flight horizon). Not when the walk cannot build a summary
// (the asof-dependent and scoped cases where `check_for` gives none). A past read stores nothing, as before.

const OGL: &str = "OGL-UK-3.0";
/// The licence `World::publish` signs under.
const CC_BY: &str = "CC-BY-4.0";
const PICK: &str = "calc.example.net/pick";

/// TEMP and TOTAL as in the slice test above: TOTAL(region) is the sum of TEMP(region, *).
fn slice_world() -> World {
    let mut w = World::new();
    w.stored_fn(TEMP, &[("region", S_ARG), ("station", S_ARG)]);
    w.native_fn(TOTAL, &[TEMP], &[("region", S_ARG)], |c, i, b| {
        let region = c.args["region"].scalar().unwrap().clone();
        let members = i.read_slice(TEMP, &pattern(&[("region", bound(region)), ("station", open())]))?;
        b.charge(members.len() as u64)?;
        Ok(sum(members.iter().map(|m| &m.input.value)))
    });
    w
}

fn station(w: &World, region: &str, s: u32) -> Cell {
    w.cell(TEMP, &[("region", text(region)), ("station", text(&format!("s{s:05}")))])
}

/// `n` members of TEMP(region, *), each of value 1, published at t(10, 0), member `s` under `licence(s)`.
fn members(w: &World, region: &str, n: u32, licence: impl Fn(u32) -> &'static str) {
    for s in 0..n {
        w.publish_licensed(&station(w, region, s), "1", &t(10, 0), licence(s));
    }
}

/// The first three members under OGL-UK-3.0, the rest under CC-BY-4.0: two distinct licences at any width.
fn three_ogl(s: u32) -> &'static str {
    if s < 3 {
        OGL
    } else {
        CC_BY
    }
}

fn total_cell(w: &World, region: &str) -> Cell {
    w.cell(TOTAL, &[("region", text(region))])
}

/// The mesh's settings, member-set rows only (as on production).
fn mesh_slices(b: EngineBuilder) -> EngineBuilder {
    mesh_settings(b).manifests(datumesh_engine::ManifestPolicy::MemberSetOnly)
}

/// A lineage's columns: fns, names, name_fns, hosts, licences.
type LineageCols = (Vec<String>, Vec<String>, Vec<String>, Vec<String>, Vec<String>);

/// A check row of `computed_checks`, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckRowOf {
    receipt_hash: String,
    fns: Vec<String>,
    names: Vec<String>,
    name_fns: Vec<String>,
    hosts: Vec<String>,
    licences: Vec<String>,
    born_seq: i64,
    born_recorded: String,
    checked_seq: i64,
    checked_recorded: String,
}

impl CheckRowOf {
    /// The lineage part (what a computation builds), the licences sorted.
    fn lineage(&self) -> LineageCols {
        let mut l = self.licences.clone();
        l.sort();
        (self.fns.clone(), self.names.clone(), self.name_fns.clone(), self.hosts.clone(), l)
    }
}

/// Every check row of `cell`, by version (tx, asof).
fn check_rows(w: &World, cell: &Cell) -> Vec<CheckRowOf> {
    w.db()
        .client()
        .query(
            "SELECT receipt_hash, fns, names, name_fns, hosts, input_licences, born_seq, born_recorded, checked_seq, \
             checked_recorded FROM computed_checks WHERE cell_id = $1 ORDER BY tx, asof",
            &[&cell.id()],
        )
        .unwrap()
        .iter()
        .map(|r| CheckRowOf {
            receipt_hash: r.get(0),
            fns: r.get(1),
            names: r.get(2),
            name_fns: r.get(3),
            hosts: r.get(4),
            licences: r.get(5),
            born_seq: r.get(6),
            born_recorded: r.get(7),
            checked_seq: r.get(8),
            checked_recorded: r.get(9),
        })
        .collect()
}

/// The highest order number of any stored version.
fn max_seq(w: &World) -> i64 {
    w.db().client().query_one("SELECT coalesce(max(seq), 0) FROM versions", &[]).unwrap().get(0)
}

/// Makes the version of `cell` look as one computed before migration 21: its check row deleted.
fn drop_check(w: &World, cell: &Cell) {
    let n = w.db().client().execute("DELETE FROM computed_checks WHERE cell_id = $1", &[&cell.id()]).unwrap();
    assert_eq!(n, 1, "the version had its check row before the test removed it");
}

// ---- gap 1: the lineage's licences are a set ----------------------------------------------------------------

/// A computed cell over a slice of 200 members, 197 under CC-BY-4.0 and 3 under OGL-UK-3.0, stores the two distinct
/// licences, not 200 entries; a cell reading 30 single cells under one licence stores that one licence. Read back by
/// SQL from `computed_checks.input_licences`, whatever the order. FAILS after 2dae37a: `check_for` stores
/// `licences.to_vec()`, one entry per receipt read (200 and 30).
#[test]
fn a_lineage_holds_each_input_licence_once_whatever_the_number_of_inputs() {
    on_thread(900, || {
        let mut w = slice_world();
        members(&w, "wide", 200, three_ogl);
        w.native_fn(PICK, &[TEMP], &[("n", N)], |c, i, _| {
            let n = int(c.args["n"].scalar().unwrap()) as u32;
            let mut values = Vec::new();
            for s in 100..100 + n {
                let a = args(&[("region", text("wide")), ("station", text(&format!("s{s:05}")))]);
                values.push(i.read(TEMP, &a)?);
            }
            Ok(sum(&values))
        });
        w.clock.set(&c(1));
        let e = w.engine_with(mesh_slices);
        let total = total_cell(&w, "wide");
        let pick = w.cell(PICK, &[("n", num("30"))]);
        assert_eq!(receipt_of(&e.get_cell_current(&total, &c(1)).unwrap()).value(), &num("200"));
        assert_eq!(receipt_of(&e.get_cell_current(&pick, &c(1)).unwrap()).value(), &num("30"));
        for (name, cell, want) in [("total(wide)", &total, vec![CC_BY, OGL]), ("pick(30)", &pick, vec![CC_BY])] {
            let rows = check_rows(&w, cell);
            assert_eq!(rows.len(), 1, "{name}: one check row for its one version");
            let mut distinct = rows[0].licences.clone();
            distinct.sort();
            distinct.dedup();
            assert_eq!(distinct, want, "{name}: the lineage holds the inputs' licences");
            assert_eq!(
                rows[0].licences.len(),
                want.len(),
                "{name}: each licence once, the distinct set {want:?}, not one entry an input read"
            );
        }
    });
}

/// What a held read fetches does not grow with the slice's width: total over 200 members against total over 20, the
/// same two licences in each. Measured, after a restart and on the warm repeat read in the same engine (the
/// rehearsal's case), as the bytes of the rows PostgreSQL sends back (the wire counter's DataRow bodies) and as the
/// statements.
///
/// Why bytes on the wire: the cost found on the copy was not an extra statement (8 against 6-8) but the size of the
/// held check's row, so a statement count alone cannot see it. A size read by SQL (`pg_column_size`) would see the
/// stored, possibly compressed, array (a list of one repeated licence compresses well) and not what the read
/// transfers and the engine parses; the wire bytes are what every held read pays. The two cells differ only in their
/// region's text ("narrow" is the longer) and their value (one digit), so a list that grows by one entry a member
/// (180 entries, about 2.3 kB) is far beyond the 64 bytes allowed. FAILS after 2dae37a.
#[test]
fn a_held_read_fetches_a_lineage_that_does_not_grow_with_the_slice_width() {
    on_thread(900, || {
        let w = slice_world();
        members(&w, "narrow", 20, three_ogl);
        members(&w, "wide", 200, three_ogl);
        w.clock.set(&c(1));
        let setup = w.engine_with(mesh_slices);
        let held: BTreeMap<&str, Answer> = ["narrow", "wide"]
            .into_iter()
            .map(|r| (r, setup.get_cell_current(&total_cell(&w, r), &c(1)).unwrap()))
            .collect();
        w.clock.set(&c(2));
        let rows = all_rows(&w);
        // (statements, bytes) by region, after a restart and warm
        let mut restart = BTreeMap::new();
        let mut warm = BTreeMap::new();
        for r in ["narrow", "wide"] {
            let (wire, e) = wired(&w, mesh_slices);
            wire.take_row_bytes();
            assert_eq!(e.get_cell_current(&total_cell(&w, r), &c(2)).unwrap(), held[r], "{r}: the held answer");
            restart.insert(r, (total(&wire.take()), wire.take_row_bytes()));
            assert_eq!(e.get_cell_current(&total_cell(&w, r), &c(2)).unwrap(), held[r], "{r}: again");
            warm.insert(r, (total(&wire.take()), wire.take_row_bytes()));
        }
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a held read stores nothing");
        for (when, m) in [("after a restart", &restart), ("warm", &warm)] {
            let ((n20, b20), (n200, b200)) = (m["narrow"], m["wide"]);
            assert!(n200 <= n20, "{when}: statements over 200 members <= over 20: {m:?}");
            assert!(
                b200 <= b20 + 64,
                "{when}: bytes fetched over 200 members ({b200}) within 64 of over 20 ({b20}): {m:?} (restart \
                 {restart:?}, warm {warm:?})"
            );
        }
    });
}

/// The licence judgment of a held read is unchanged when its lineage holds each licence once: on an unrooted host
/// (engine 0.6.1's local acceptance), total over 200 members, 2 under R1, 2 under R2 and the rest open, is computed
/// under the local derivation licence when both are accepted; a fresh engine (the held read, judged from the stored
/// licences) answers it again when both are accepted, refuses it naming exactly the missing licence(s) when not, and
/// answers the same receipt once both are accepted again. A guard: passes after 2dae37a and must still pass with the
/// set. The licence suite (`licence.rs`, `engine_061_local_acceptance.rs`) judges the same rule, but within one
/// engine (the memo) over a handful of distinct inputs; this judges it from the stored check across many repeated
/// licences, which is what the set changes.
#[test]
fn the_licence_judgment_of_a_held_read_over_a_wide_slice_is_unchanged() {
    const R1: &str = "https://rates.example.org/licences/restricted";
    const R2: &str = "https://rates.example.org/licences/other-restricted";
    const LOCAL: &str = "local.invalid";
    on_thread(900, || {
        let w = slice_world();
        w.store.put_namespace(LOCAL, &key_doc(LOCAL, &key_for(LOCAL)), "2020-01-01T00:00:00.000000Z").unwrap();
        members(&w, "wide", 200, |s| match s {
            0 | 1 => R1,
            2 | 3 => R2,
            _ => CC_BY,
        });
        let local = |accepted: &[&str]| -> Arc<Engine> {
            let e = Arc::new(
                Engine::builder(w.store.clone(), LOCAL)
                    .signing_key(key_for(LOCAL))
                    .clock(Arc::new(w.clock.clone()))
                    .runtime(Arc::new(SharedNative(w.native.clone())))
                    .accepted_licences(accepted.iter().map(|s| s.to_string()))
                    .build()
                    .unwrap(),
            );
            w.engines.lock().unwrap().push(Arc::downgrade(&e));
            e
        };
        let refused = |r: Result<Answer, datumesh_engine::EngineError>, want: &[&str]| match r {
            Err(datumesh_engine::EngineError::NotAccepted { licences, .. }) => {
                let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
                want.sort();
                assert_eq!(licences, want, "refused naming exactly the licences not accepted");
            }
            other => panic!("not refused as NotAccepted: {other:?}"),
        };
        let cell = total_cell(&w, "wide");
        w.clock.set(&c(1));
        let first = local(&[R1, R2]).get_cell_current(&cell, &c(1)).unwrap();
        assert_eq!(receipt_of(&first).licence(), datumesh_engine::LOCAL_DERIVATION_LICENCE);
        assert_eq!(check_rows(&w, &cell).len(), 1, "the version has its check");
        w.clock.set(&c(2));
        assert_eq!(local(&[R1, R2]).get_cell_current(&cell, &c(2)).unwrap(), first, "held, both accepted");
        refused(local(&[R1]).get_cell_current(&cell, &c(2)), &[R2]);
        refused(local(&[R2]).get_cell_current(&cell, &c(2)), &[R1]);
        refused(local(&[]).get_cell_current(&cell, &c(2)), &[R1, R2]);
        assert_eq!(local(&[R1, R2]).get_cell_current(&cell, &c(2)).unwrap(), first, "accepted again: the same");
        let versions: i64 = w
            .db()
            .client()
            .query_one("SELECT count(*) FROM computed_versions WHERE cell_id = $1", &[&cell.id()])
            .unwrap()
            .get(0);
        assert_eq!(versions, 1, "nothing signed but the first answer");
    });
}

// ---- gap 2: a version without a check row gains one on its first recheck ------------------------------------

/// A version computed before migration 21 (simulated: its check row deleted): a past read stores nothing; the next
/// current read in a fresh engine walks it, keeps the same receipt, and writes its check row (and nothing else): the
/// lineage as the computation built it, born = checked = the counter at the recheck's start, as of the recheck. A
/// second fresh engine, with no write in between, pays the held read's statements (those of a same-shape cell that
/// always had its row), not the walk's (200 members). FAILS after 2dae37a: no row is written, and every fresh engine
/// walks.
#[test]
fn a_version_without_a_check_row_gains_one_on_its_first_recheck_and_is_then_held() {
    on_thread(900, || {
        let w = slice_world();
        members(&w, "wide", 200, three_ogl);
        members(&w, "base", 200, three_ogl);
        let (wide, base) = (total_cell(&w, "wide"), total_cell(&w, "base"));
        w.clock.set(&c(1));
        let setup = w.engine_with(mesh_slices);
        let held = setup.get_cell_current(&wide, &c(1)).unwrap();
        setup.get_cell_current(&base, &c(1)).unwrap();
        let computed = check_rows(&w, &wide);
        assert_eq!(computed.len(), 1);
        drop_check(&w, &wide);
        w.clock.set(&c(2));
        // the held cost: a fresh engine's read of a cell of the same shape that has its row
        let (wire, e) = wired(&w, mesh_slices);
        e.get_cell_current(&base, &c(2)).unwrap();
        let held_cost = total(&wire.take());
        // a past read stores nothing
        let rows = all_rows(&w);
        let (_, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell(&wide, Some("2026-01-01T12:00:00.000000Z")).unwrap(), held);
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "a past read stores nothing");
        assert_eq!(check_rows(&w, &wide), Vec::new());
        // the first current read: the walk, then one row
        let horizon = max_seq(&w);
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(2)).unwrap(), held, "the same receipt");
        let walk = total(&wire.take());
        assert_eq!(version_hash(&w, &wide), receipt_of(&held).hash());
        let wrote = grown(&rows, &all_rows(&w));
        assert_eq!(
            wrote,
            BTreeMap::from([("computed_checks".to_string(), 1)]),
            "the recheck writes the version's check row and nothing else (walk: {walk} statements)"
        );
        let row = check_rows(&w, &wide);
        assert_eq!(row.len(), 1);
        let row = &row[0];
        assert_eq!(row.receipt_hash, receipt_of(&held).hash(), "the row is the held version's");
        assert_eq!(row.lineage(), computed[0].lineage(), "the lineage as the computation built it");
        assert!(row.born_seq >= horizon, "born at the counter at the recheck's start: {row:?}, max seq {horizon}");
        assert_eq!((row.checked_seq, row.checked_recorded.as_str()), (row.born_seq, row.born_recorded.as_str()));
        assert_eq!(row.born_recorded, c(2), "as of the recheck");
        // the next fresh engine: the held cost
        let rows = all_rows(&w);
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(2)).unwrap(), held);
        let sql = wire.take();
        let next = total(&sql);
        assert_eq!(writes(&sql), 0, "{sql:#?}");
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(next <= held_cost, "the next fresh engine: {next} statements; held {held_cost}; the walk {walk}");
        // and once only: a third leaves the row as it is
        let (_, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(2)).unwrap(), held);
        assert_eq!(check_rows(&w, &wide), vec![row.clone()]);
    });
}

/// The daily Bank Rate case on a version without a check row: a new member leaves the value equal, so the recheck
/// re-evaluates and early cutoff keeps the version (the path that calls `record_checked`, as a validation does). That
/// is a version found still valid: it gains its row, once, and nothing is signed; the next fresh engine pays the held
/// cost. (The coordinator's ruling names "a recheck that finds an existing version still valid"; the version kept by
/// early cutoff is the one production's `bank_rate_change` cells take every day.) FAILS after 2dae37a.
#[test]
fn an_equal_new_member_gives_a_version_without_a_row_its_row_once() {
    on_thread(900, || {
        let w = slice_world();
        members(&w, "wide", 200, three_ogl);
        members(&w, "base", 200, three_ogl);
        let (wide, base) = (total_cell(&w, "wide"), total_cell(&w, "base"));
        w.clock.set(&c(1));
        let setup = w.engine_with(mesh_slices);
        let held = setup.get_cell_current(&wide, &c(1)).unwrap();
        setup.get_cell_current(&base, &c(1)).unwrap();
        drop_check(&w, &wide);
        w.clock.set(&c(2));
        let (wire, e) = wired(&w, mesh_slices);
        e.get_cell_current(&base, &c(2)).unwrap();
        let held_cost = total(&wire.take());
        // a new member of value 0: the slice changes, the total does not
        w.publish(&station(&w, "wide", 99_999), "0", &t(20, 0));
        w.clock.set(&c(3));
        let rows = all_rows(&w);
        let horizon = max_seq(&w);
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(3)).unwrap(), held, "early cutoff: the held receipt");
        let first = total(&wire.take());
        let wrote = grown(&rows, &all_rows(&w));
        assert_eq!(wrote.get("receipts"), None, "nothing signed: {wrote:?}");
        assert_eq!(wrote.get("computed_versions"), None, "no version: {wrote:?}");
        assert_eq!(
            wrote.get("computed_checks"),
            Some(&1),
            "the kept version's check row: {wrote:?} (the recheck: {first} statements; held {held_cost})"
        );
        let row = check_rows(&w, &wide);
        assert_eq!(row.len(), 1);
        assert_eq!(row[0].receipt_hash, receipt_of(&held).hash());
        assert!(row[0].born_seq >= horizon && row[0].checked_seq == row[0].born_seq, "{row:?}, max seq {horizon}");
        let rows = all_rows(&w);
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(3)).unwrap(), held);
        let sql = wire.take();
        let next = total(&sql);
        assert_eq!(writes(&sql), 0, "{sql:#?}");
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new());
        assert!(next <= held_cost, "the next fresh engine: {next} statements; held {held_cost}; first {first}");
    });
}

/// A version without a check row that the recheck finds invalid (a new member changes the total) gets no row: the
/// new version gets its row from the compute path, so there is exactly one row a version that has one, and the old
/// version has none. A guard: passes after 2dae37a and must still pass.
#[test]
fn a_version_without_a_row_found_invalid_gets_no_row_and_its_new_version_one() {
    on_thread(900, || {
        let w = slice_world();
        members(&w, "wide", 200, three_ogl);
        let wide = total_cell(&w, "wide");
        w.clock.set(&c(1));
        let held = w.engine_with(mesh_slices).get_cell_current(&wide, &c(1)).unwrap();
        drop_check(&w, &wide);
        w.publish(&station(&w, "wide", 99_999), "5", &t(20, 0));
        w.clock.set(&c(3));
        let (_, e) = wired(&w, mesh_slices);
        let a = e.get_cell_current(&wide, &c(3)).unwrap();
        assert_eq!(receipt_of(&a).value(), &num("205"));
        let versions: i64 = w
            .db()
            .client()
            .query_one("SELECT count(*) FROM computed_versions WHERE cell_id = $1", &[&wide.id()])
            .unwrap()
            .get(0);
        assert_eq!(versions, 2);
        let rows = check_rows(&w, &wide);
        let hashes: Vec<&str> = rows.iter().map(|r| r.receipt_hash.as_str()).collect();
        assert_eq!(
            hashes,
            vec![receipt_of(&a).hash()],
            "one row, the new version's (old {})",
            receipt_of(&held).hash()
        );
    });
}

/// No row where the walk cannot build a summary: an asof-dependent cell, and a reader of one, have no check row after
/// a computation, and a later recheck in a fresh engine (the input evaluated again, the reader kept by value) writes
/// none for either. A guard: passes after 2dae37a and must still pass.
#[test]
fn a_recheck_writes_no_row_where_no_summary_can_be_built() {
    const S: &str = "rates.example.org/s";
    const AGE: &str = "calc.example.net/age";
    const PLUS: &str = "calc.example.net/plus";
    on_thread(900, || {
        let mut w = World::new();
        w.stored_fn(S, &[]);
        let h = w.native_fn(AGE, &[S], &[], |_, i, _| i.read(S, &args(&[])));
        w.native.write().unwrap().set_asof_dependent(h);
        w.native_fn(PLUS, &[AGE], &[], |_, i, _| Ok(add(&i.read(AGE, &args(&[]))?, &num("1"))));
        w.publish(&w.cell(S, &[]), "5", &t(10, 0));
        let (age, plus) = (w.cell(AGE, &[]), w.cell(PLUS, &[]));
        w.clock.set(&c(1));
        let a = w.engine_with(mesh_settings).get_cell_current(&plus, &c(1)).unwrap();
        assert_eq!(receipt_of(&a).value(), &num("6"));
        let before = (check_rows(&w, &age), check_rows(&w, &plus));
        assert_eq!(before.0, Vec::new(), "an asof-dependent version has no check row");
        for day in [2, 3] {
            w.clock.set(&c(day));
            let (_, e) = wired(&w, mesh_settings);
            assert_eq!(receipt_of(&e.get_cell_current(&plus, &c(day)).unwrap()).hash(), receipt_of(&a).hash());
        }
        assert_eq!((check_rows(&w, &age), check_rows(&w, &plus)), before, "no row written by a recheck");
    });
}

// ---- F4 (RULINGS-2026-11-30, 6 Dec): the write-once row is written once -------------------------------------

/// The user's F4: a read that writes, once per version. One version made before migration 21 (simulated: its check
/// row deleted), read 1,000 times, each read in a fresh engine (a restart before every read, the worst case for
/// the write: nothing in memory can remember that the row was written) over one wire counter, with no write in
/// between: exactly one `INSERT INTO computed_checks` across the 1,000 reads, made by the first; reads 2 to 1,000
/// execute no INSERT, UPDATE or DELETE at all; the database gains exactly that one row; every answer is the held
/// receipt. Then a later read (a past one and a current one, each in a fresh engine) writes nothing either.
#[test]
fn a_thousand_reads_of_an_old_version_write_its_check_row_once() {
    const READS: usize = 1_000;
    on_thread(1800, || {
        let w = slice_world();
        members(&w, "wide", 200, three_ogl);
        let wide = total_cell(&w, "wide");
        w.clock.set(&c(1));
        let held = w.engine_with(mesh_slices).get_cell_current(&wide, &c(1)).unwrap();
        drop_check(&w, &wide);
        w.clock.set(&c(2));
        let rows = all_rows(&w);
        let wire = Wire::start(&w.db().config);
        let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
        let mut inserts = Vec::with_capacity(READS);
        let mut other_writes = 0;
        for i in 0..READS {
            let e = mesh_slices(
                Engine::builder(store.clone(), MESH)
                    .signing_key(key_for(MESH))
                    .clock(Arc::new(w.clock.clone()))
                    .runtime(Arc::new(SharedNative(w.native.clone()))),
            )
            .build()
            .unwrap();
            wire.take();
            assert_eq!(e.get_cell_current(&wide, &c(2)).unwrap(), held, "read {}: the held receipt", i + 1);
            let sql = wire.take();
            let n = matching(&sql, "INSERT INTO computed_checks");
            inserts.push(n);
            if i > 0 {
                other_writes += writes(&sql);
            }
        }
        let total_inserts: usize = inserts.iter().sum();
        let at: Vec<usize> = inserts.iter().enumerate().filter(|(_, &n)| n > 0).map(|(i, _)| i + 1).collect();
        assert_eq!(total_inserts, 1, "one INSERT into computed_checks across {READS} reads, at reads {at:?}");
        assert_eq!(inserts[0], 1, "made by the first read (INSERTs at reads {at:?})");
        assert_eq!(other_writes, 0, "reads 2 to {READS} write nothing at all");
        assert_eq!(
            grown(&rows, &all_rows(&w)),
            BTreeMap::from([("computed_checks".to_string(), 1)]),
            "the {READS} reads add one check row and nothing else"
        );
        let row = check_rows(&w, &wide);
        assert_eq!(row.len(), 1);
        assert_eq!(row[0].receipt_hash, receipt_of(&held).hash(), "the row is the held version's");
        // later reads, current and past, in fresh engines: nothing written
        let rows = all_rows(&w);
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell(&wide, Some("2026-01-01T12:00:00.000000Z")).unwrap(), held);
        assert_eq!(writes(&wire.take()), 0, "a later past read writes nothing");
        let (wire, e) = wired(&w, mesh_slices);
        assert_eq!(e.get_cell_current(&wide, &c(2)).unwrap(), held);
        assert_eq!(writes(&wire.take()), 0, "a later current read writes nothing");
        assert_eq!(grown(&rows, &all_rows(&w)), BTreeMap::new(), "later reads store nothing");
        assert_eq!(check_rows(&w, &wide), row, "the row as the first read wrote it");
    });
}
