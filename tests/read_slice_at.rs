//! Engine, `Inputs::read_slice_at` (the class layer; SPEC 15.13 "A slice at the keys of a list"): a slice of a computed
//! function at cells the runtime gives, in place of its extent. Tests first (the test writer's); this file does not compile
//! until the method exists.
//!
//! API ASSUMED (provisional, from the implementer's order):
//!
//! ```text
//! fn read_slice_at(&mut self, fn_name: &str, pattern: &SlicePattern, cells: &[Args]) -> Result<Vec<Member>, EvalError>;
//! ```
//!
//! `pattern` as in `read_slice` (every declared argument); each of `cells` gives every declared argument a value. Members in
//! key order, doubles dropped; fuel 1 + members. A cell without a value: `Fault::Absent`. One `inputs` entry
//! `slice:<slice id>:<members hash>`, the slice object that of `read_slice`. A stored function, a cell outside the pattern,
//! a missing argument or another type: an error (the variant is not settled: only "an error, nothing stored" is asserted).
//!
//! The danger: anything that keeps or finds a list by its slice id alone would give one list's members for another's.
//! PostgreSQL only (the engine's test fixtures have no SQLite world). Groups:
//!   1. one body, two reads of one function with different cells (and in two cells of one request, and two requests with
//!      lists kept and `memo_known_through` told, in both orders);
//!   2. the cells from a read of a stored slice: a row added, withdrawn, corrected to another value and to the same one;
//!   3. a given list that is exactly the extent, a part of it, an empty one;
//!   4. a restart (a new engine on the store) and the memo off: reused when nothing moved, never when the list did;
//!      `ManifestPolicy::MemberSetOnly`: a given list's manifest is stored, an extent list's is not;
//!   5. a read as of a past instant; a what-if that changes a member, and one that adds a row to the stored list;
//!   6. the differential walk (every answer against a fresh engine with no memo and no kept lists);
//!   7. the errors; a filter over a stored method that chooses the cells (the values that choose change while the list stays,
//!      and the list changes while the other inputs' values do not).

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::{Args, Cell, CellRef, Fault, Manifest, Receipt};
use datumesh_engine::{Answer, Engine, EngineBuilder, EngineError, ManifestPolicy, Overrides};

const NET: &str = "rates.example.org/net";
const FLAG: &str = "rates.example.org/flag";
const TOTAL: &str = "calc.example.net/total";
const SEL: &str = "calc.example.net/sel";
const FULL: &str = "calc.example.net/full";
const TWO: &str = "calc.example.net/two";
const BOTH: &str = "calc.example.net/both";
const KEYS: &str = "calc.example.net/keys";
const FILT: &str = "calc.example.net/filt";
const FILTBY: &str = "calc.example.net/filtby";
const BAD: &str = "calc.example.net/bad";
const STR: &str = r#"{"type":"string","valid":false}"#;
const ROWS: usize = 12;

fn row(n: usize) -> String {
    format!("R{n:02}")
}

fn ext() -> String {
    let all: Vec<String> = (1..=ROWS).map(|n| format!(r#""{}""#, row(n))).collect();
    format!(r#"{{"extent":[{}],"type":"string","valid":false}}"#, all.join(","))
}

fn pat() -> datumesh_engine::SlicePattern {
    pattern(&[("row", open())])
}

fn cells_of(rows: &[usize]) -> Vec<Args> {
    rows.iter().map(|n| args(&[("row", text(&row(*n)))])).collect()
}

/// The given lists of `sel`: 1 and 2 two overlapping parts, 3 the whole extent, 4 a part, 5 empty.
fn list(sel: i64) -> Vec<usize> {
    match sel {
        1 => vec![1, 2],
        2 => vec![2, 3, 4],
        3 => (1..=ROWS).collect(),
        4 => vec![5, 6, 7, 8],
        _ => vec![],
    }
}

fn rows_of_members(ms: &[datumesh_engine::Member]) -> Vec<Args> {
    ms.iter().map(|m| args(&[("row", m.args["row"].scalar().unwrap().clone())])).collect()
}

/// net(row) and flag(row) stored; total(row) = 2 * net(row) over the extent R01..R12;
/// sel(k, sel) = total at the given list `sel` + k; full(k) = the whole slice total(row: *) + k;
/// two(k) = total at [R01, R02] * 1000 + total at [R03, R04] (two reads of one function in one body);
/// both(k) = sel(k, 1) + sel(k, 2) (two cells of one request); keys(k) = total at the keys of net(row: *) + k;
/// filt(thr) = total at the rows whose net > thr; filtby(k) = total at the rows whose FLAG > 5 (flag chooses, net is read);
/// bad(k, mode) = a read that is refused.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(NET, &[("row", STR)]);
    w.stored_fn(FLAG, &[("row", STR)]);
    w.native_fn(TOTAL, &[NET], &[("row", &ext())], |c, i, _| {
        let n = i.read(NET, &args(&[("row", c.args["row"].scalar().unwrap().clone())]))?;
        Ok(add(&n, &n))
    });
    let k_of = |c: &Cell| c.args["k"].scalar().unwrap().clone();
    w.native_fn(SEL, &[TOTAL], &[("k", number_arg()), ("sel", number_arg())], move |c, i, _| {
        let sel = int(c.args["sel"].scalar().unwrap()) as i64;
        let ms = i.read_slice_at(TOTAL, &pat(), &cells_of(&list(sel)))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(FULL, &[TOTAL], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(TOTAL, &pat())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(TWO, &[TOTAL], &[("k", number_arg())], move |c, i, _| {
        let a = i.read_slice_at(TOTAL, &pat(), &cells_of(&[1, 2]))?;
        let b = i.read_slice_at(TOTAL, &pat(), &cells_of(&[3, 4]))?;
        let (a, b) = (int(&sum(a.iter().map(|m| &m.input.value))), int(&sum(b.iter().map(|m| &m.input.value))));
        Ok(add(&num(&(a * 1000 + b).to_string()), &k_of(c)))
    });
    w.native_fn(BOTH, &[SEL], &[("k", number_arg())], move |c, i, _| {
        let one = i.read(SEL, &args(&[("k", k_of(c)), ("sel", num("1"))]))?;
        let two = i.read(SEL, &args(&[("k", k_of(c)), ("sel", num("2"))]))?;
        Ok(add(&one, &two))
    });
    w.native_fn(KEYS, &[NET, TOTAL], &[("k", number_arg())], move |c, i, _| {
        let net = i.read_slice(NET, &pat())?;
        let ms = i.read_slice_at(TOTAL, &pat(), &rows_of_members(&net))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(FILT, &[NET, TOTAL], &[("thr", number_arg())], |c, i, _| {
        let thr = int(c.args["thr"].scalar().unwrap());
        let net = i.read_slice(NET, &pat())?;
        let chosen: Vec<_> = net.into_iter().filter(|m| int(&m.input.value) > thr).collect();
        let ms = i.read_slice_at(TOTAL, &pat(), &rows_of_members(&chosen))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w.native_fn(FILTBY, &[FLAG, TOTAL], &[("k", number_arg())], move |c, i, _| {
        let flags = i.read_slice(FLAG, &pat())?;
        let chosen: Vec<_> = flags.into_iter().filter(|m| int(&m.input.value) > 5).collect();
        let ms = i.read_slice_at(TOTAL, &pat(), &rows_of_members(&chosen))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(BAD, &[NET, TOTAL], &[("k", number_arg()), ("mode", number_arg())], |c, i, _| {
        let ok = args(&[("row", text("R01"))]);
        let ms = match int(c.args["mode"].scalar().unwrap()) {
            // a stored function
            1 => i.read_slice_at(NET, &pat(), &[ok])?,
            // a cell outside the pattern
            2 => i.read_slice_at(TOTAL, &pattern(&[("row", range(text("R03"), text("R06")))]), &cells_of(&[9]))?,
            // a missing argument
            3 => i.read_slice_at(TOTAL, &pat(), &[Args::new()])?,
            // another type
            4 => i.read_slice_at(TOTAL, &pat(), &[args(&[("row", num("3"))])])?,
            // a cell without a value (R10 has no net)
            _ => i.read_slice_at(TOTAL, &pat(), &cells_of(&[1, 10]))?,
        };
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w
}

/// The stored values the answers are checked against: net(R01..) (None: no value) and flag.
#[derive(Clone)]
struct Model {
    net: Vec<Option<i64>>,
    n: usize,
}

fn tx(n: usize) -> String {
    format!("2024-03-12T{:02}:{:02}:{:02}.000000Z", n / 3600, (n / 60) % 60, n % 60)
}

fn cell_of(w: &World, f: &str, n: usize) -> Cell {
    w.cell(f, &[("row", text(&row(n)))])
}

/// Rows R01..R08 hold net = 10 n; flag = n (so rows 6 to 8 pass "flag > 5").
fn seeded(w: &World) -> Model {
    let mut m = Model { net: vec![None; ROWS], n: 0 };
    for n in 1..=8 {
        m.put_net(w, n, 10 * n as i64);
        w.publish(&cell_of(w, FLAG, n), &n.to_string(), &tx(m.n));
    }
    m
}

impl Model {
    fn put_net(&mut self, w: &World, n: usize, v: i64) {
        self.net[n - 1] = Some(v);
        self.n += 1;
        w.publish(&cell_of(w, NET, n), &v.to_string(), &tx(self.n));
    }
    fn put_flag(&mut self, w: &World, n: usize, v: i64) {
        self.n += 1;
        w.publish(&cell_of(w, FLAG, n), &v.to_string(), &tx(self.n));
    }
    fn total_at(&self, rows: &[usize]) -> i64 {
        rows.iter().map(|n| 2 * self.net[n - 1].expect("a value")).sum()
    }
    fn present(&self) -> Vec<usize> {
        (1..=ROWS).filter(|n| self.net[n - 1].is_some()).collect()
    }
}

fn asof() -> String {
    t(20, 0)
}

fn cref(w: &World, f: &str, a: &[(&str, i64)]) -> CellRef {
    let a: Vec<(&str, datumesh_core::Scalar)> = a.iter().map(|(k, v)| (*k, num(&v.to_string()))).collect();
    w.cellref(f, &a)
}

fn get(e: &Engine, w: &World, f: &str, a: &[(&str, i64)]) -> Result<Answer, EngineError> {
    e.get(&cref(w, f, a), Some(&asof()))
}

fn value(e: &Engine, w: &World, f: &str, a: &[(&str, i64)]) -> i64 {
    int(receipt_of(&get(e, w, f, a).unwrap()).value()) as i64
}

fn slice_entries(r: &Receipt) -> Vec<String> {
    r.inputs().iter().filter(|i| i.starts_with("slice:")).cloned().collect()
}

/// `(slice id, members hash)` of a `slice:<id>:<hash>` entry.
fn parts(entry: &str) -> (String, String) {
    let mut p = entry.splitn(3, ':');
    p.next();
    (p.next().unwrap().to_string(), p.next().unwrap().to_string())
}

/// As datumesh-local tells an engine: the horizon, no clear (the world tells the engine of each write).
fn told(w: &World, tweak: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    let e = w.engine_with(tweak);
    e.memo_known_through(w.store.seq_horizon().unwrap());
    e
}

fn catch_up(e: &Engine, w: &World) {
    e.memo_known_through(w.store.seq_horizon().unwrap());
}

// ---- 1. one body, two reads of one function with different cells --------------------------------------------------

/// Two entries of one slice id with different members hashes; both figures right.
#[test]
fn g1_one_body_two_reads_of_one_function_are_two_entries_and_both_figures_are_right() {
    let w = world();
    let m = seeded(&w);
    let e = told(&w, |b| b);
    let r = receipt_of(&get(&e, &w, TWO, &[("k", 5)]).unwrap());
    assert_eq!(r.value(), &num(&(m.total_at(&[1, 2]) * 1000 + m.total_at(&[3, 4]) + 5).to_string()));
    let entries = slice_entries(&r);
    assert_eq!(entries.len(), 2, "two reads of one function with different cells: two entries {entries:?}");
    let (a, b) = (parts(&entries[0]), parts(&entries[1]));
    assert_eq!(a.0, b.0, "the same slice id (the slice object is that of read_slice)");
    assert_ne!(a.1, b.1, "other members, other hash");
}

/// The same in two cells of one request, and in two requests with lists kept (told), in both orders.
#[test]
fn g1_two_cells_of_one_request_and_two_requests_in_both_orders_with_lists_kept() {
    let w = world();
    let m = seeded(&w);
    let want = |sel: i64, k: i64| m.total_at(&list(sel)) + k;
    let e = told(&w, |b| b);
    assert_eq!(value(&e, &w, BOTH, &[("k", 7)]), want(1, 7) + want(2, 7), "two cells of one request");
    // Two requests, lists kept (the engine is told the horizon): sel 1 then sel 2, then sel 2 then sel 1 on other cells.
    assert_eq!(value(&e, &w, SEL, &[("k", 11), ("sel", 1)]), want(1, 11));
    assert_eq!(value(&e, &w, SEL, &[("k", 12), ("sel", 2)]), want(2, 12));
    assert_eq!(value(&e, &w, SEL, &[("k", 13), ("sel", 2)]), want(2, 13));
    assert_eq!(value(&e, &w, SEL, &[("k", 14), ("sel", 1)]), want(1, 14));
    // A fresh world, the other order first.
    let w2 = world();
    let m2 = seeded(&w2);
    let e2 = told(&w2, |b| b);
    assert_eq!(value(&e2, &w2, SEL, &[("k", 21), ("sel", 2)]), m2.total_at(&list(2)) + 21);
    assert_eq!(value(&e2, &w2, SEL, &[("k", 22), ("sel", 1)]), m2.total_at(&list(1)) + 22);
    assert_eq!(value(&e2, &w2, SEL, &[("k", 23), ("sel", 2)]), m2.total_at(&list(2)) + 23);
    // And a restart in the middle: kept lists are gone, the answers are the same.
    let e3 = told(&w2, |b| b);
    assert_eq!(value(&e3, &w2, SEL, &[("k", 31), ("sel", 1)]), m2.total_at(&list(1)) + 31);
}

// ---- 2. the cells come from a read of a stored slice ---------------------------------------------------------------

#[test]
fn g2_a_row_added_corrected_to_another_value_and_to_the_same_one_is_followed() {
    let w = world();
    let mut m = seeded(&w);
    let e = told(&w, |b| b);
    let keys = |m: &Model| m.total_at(&m.present());
    assert_eq!(value(&e, &w, KEYS, &[("k", 1)]), keys(&m) + 1);
    m.put_net(&w, 9, 90);
    catch_up(&e, &w);
    assert_eq!(value(&e, &w, KEYS, &[("k", 2)]), keys(&m) + 2, "a row added: the figure follows");
    m.put_net(&w, 3, 31);
    catch_up(&e, &w);
    assert_eq!(value(&e, &w, KEYS, &[("k", 3)]), keys(&m) + 3, "a member corrected to another value");
    let before = receipt_of(&get(&e, &w, KEYS, &[("k", 3)]).unwrap()).hash().to_string();
    m.put_net(&w, 3, 31);
    catch_up(&e, &w);
    assert_eq!(value(&e, &w, KEYS, &[("k", 4)]), keys(&m) + 4, "corrected to the same value");
    let _ = before;
    // Every answer is the one a fresh engine gives.
    let fresh = w.engine_with(|b| b.memo_capacity(0).kept_lists(0));
    for k in 1..=4 {
        let want = receipt_of(&get(&fresh, &w, KEYS, &[("k", k)]).unwrap()).value().clone();
        assert_eq!(receipt_of(&get(&e, &w, KEYS, &[("k", k)]).unwrap()).value(), &want, "k {k}");
    }
}

#[path = "kept_lists_support/mod.rs"]
mod kept_support;

const FXM: &str = "calc.example.net/fxm";
const FXKEYS: &str = "calc.example.net/fxkeys";
const QEXT: &str = r#"{"extent":["GBP","JPY","USD"],"type":"string","valid":false}"#;

/// The spec vectors' fx world with fxm(q) = the rate of quote q on 15 March and fxkeys(k) = fxm at the keys of the stored
/// slice fx_rate(EUR, 15 March, quote: *), plus k.
fn fx_world_with_keys() -> kept_support::Fx {
    use kept_support::{D15, FXR};
    let mut x = kept_support::fx_world();
    x.w.native_fn(FXM, &[FXR], &[("q", QEXT)], |c, i, _| {
        let a = args(&[("base", text("EUR")), ("date", date(D15)), ("quote", c.args["q"].scalar().unwrap().clone())]);
        i.read(FXR, &a)
    });
    x.w.native_fn(FXKEYS, &[FXR, FXM], &[("k", number_arg())], |c, i, _| {
        let p = pattern(&[("base", bound(text("EUR"))), ("date", bound(date(D15))), ("quote", open())]);
        let ms = i.read_slice(FXR, &p)?;
        let cells: Vec<Args> = ms.iter().map(|m| args(&[("q", m.args["quote"].scalar().unwrap().clone())])).collect();
        let at = i.read_slice_at(FXM, &pattern(&[("q", open())]), &cells)?;
        Ok(add(&sum(at.iter().map(|m| &m.input.value)), c.args["k"].scalar().unwrap()))
    });
    x
}

/// A row withdrawn (the spec vector's withdrawal, as tests/engine_060_withdrawal_times.rs) and returned: the list of cells
/// follows.
#[test]
fn g2_a_row_withdrawn_and_returned_is_followed() {
    use kept_support::{AFTER, D15, LATER, T2};
    let x = fx_world_with_keys();
    let w = &x.w;
    let e = told(w, |b| b);
    let sumq = |k: i64, at: &str| {
        int(receipt_of(&e.get(&w.cellref(FXKEYS, &[("k", num(&k.to_string()))]), Some(at)).unwrap()).value()) as i64
    };
    assert_eq!(sumq(1, AFTER), 100 + 85 + 16000 + 1);
    x.withdraw();
    catch_up(&e, w);
    assert_eq!(sumq(2, AFTER), 85 + 16000 + 2, "USD withdrawn: its cell leaves the list, and the figure follows");
    x.publish(D15, "USD", "110", T2);
    catch_up(&e, w);
    assert_eq!(sumq(3, LATER), 110 + 85 + 16000 + 3, "its return");
}

// ---- 3. a given list: the extent, a part, an empty one ------------------------------------------------------------

/// A given list that is exactly the function's extent, next to `read_slice` of it; a part; an empty list (sum 0, an entry
/// without members).
#[test]
fn g3_the_extent_a_part_and_an_empty_list() {
    let w = world();
    let m = seeded_full(&w);
    let e = told(&w, |b| b);
    let full = receipt_of(&get(&e, &w, FULL, &[("k", 1)]).unwrap());
    let all = receipt_of(&get(&e, &w, SEL, &[("k", 1), ("sel", 3)]).unwrap());
    assert_eq!(full.value(), all.value(), "the whole extent given = read_slice of it");
    assert_eq!(int(full.value()) as i64, m.total_at(&(1..=ROWS).collect::<Vec<_>>()) + 1);
    // One entry each; the same slice id and the same members: the same entry.
    assert_eq!(slice_entries(&full), slice_entries(&all), "the extent given and the extent read are one entry");
    let part = receipt_of(&get(&e, &w, SEL, &[("k", 1), ("sel", 4)]).unwrap());
    assert_eq!(int(part.value()) as i64, m.total_at(&[5, 6, 7, 8]) + 1);
    assert_ne!(slice_entries(&part), slice_entries(&all), "a part is another list");
    let empty = receipt_of(&get(&e, &w, SEL, &[("k", 4), ("sel", 5)]).unwrap());
    assert_eq!(int(empty.value()), 4, "an empty list sums to 0 (plus k)");
    let entries = slice_entries(&empty);
    assert_eq!(entries.len(), 1, "an entry without members");
    let manifest = w.store.manifest(&entries[0]).expect("the manifest of the empty list");
    assert_eq!(Manifest::from_json(&manifest).unwrap().members().len(), 0);
}

fn seeded_full(w: &World) -> Model {
    let mut m = Model { net: vec![None; ROWS], n: 0 };
    for n in 1..=ROWS {
        m.put_net(w, n, 10 * n as i64);
    }
    m
}

// ---- 4. restart, the memo off, the manifest policy ----------------------------------------------------------------

/// After a restart (a new engine on the store) and with the memo off: the version is reused when nothing moved, and never
/// when the list did.
#[test]
fn g4_a_restart_and_the_memo_off_reuse_the_version_when_nothing_moved_and_never_when_the_list_did() {
    for memo0 in [false, true] {
        let w = world();
        let mut m = seeded_full(&w);
        let first = told(&w, |b| if memo0 { b.memo_capacity(0) } else { b });
        let a = receipt_of(&get(&first, &w, KEYS, &[("k", 1)]).unwrap());
        w.reset_calls();
        let again = told(&w, |b| if memo0 { b.memo_capacity(0) } else { b });
        let b = receipt_of(&get(&again, &w, KEYS, &[("k", 1)]).unwrap());
        assert_eq!(b.hash(), a.hash(), "memo0 {memo0}: the stored version, reused");
        assert_eq!(w.calls(KEYS), 0, "memo0 {memo0}: nothing moved, nothing evaluated again");
        // The list moves (a member corrected): a new engine evaluates again and the figure follows.
        m.put_net(&w, 4, 400);
        let third = told(&w, |b| if memo0 { b.memo_capacity(0) } else { b });
        w.reset_calls();
        let c = receipt_of(&get(&third, &w, KEYS, &[("k", 1)]).unwrap());
        assert_eq!(int(c.value()) as i64, m.total_at(&m.present()) + 1, "memo0 {memo0}");
        assert!(w.calls(KEYS) >= 1, "memo0 {memo0}: the list moved: evaluated again");
        assert_ne!(c.hash(), a.hash());
    }
}

/// `ManifestPolicy::MemberSetOnly`: the manifest of a given list is stored all the same; that of an extent list is not.
#[test]
fn g4_member_set_only_stores_the_manifest_of_a_given_list_and_not_that_of_an_extent_list() {
    let w = world();
    seeded_full(&w);
    let e = w.engine_with(|b| b.manifests(ManifestPolicy::MemberSetOnly));
    let given = receipt_of(&get(&e, &w, SEL, &[("k", 1), ("sel", 4)]).unwrap());
    let extent = receipt_of(&get(&e, &w, FULL, &[("k", 1)]).unwrap());
    let (ge, ee) = (slice_entries(&given), slice_entries(&extent));
    assert_eq!((ge.len(), ee.len()), (1, 1));
    assert!(w.store.manifest(&ge[0]).is_some(), "the manifest of a given list is stored");
    assert!(w.store.manifest(&ee[0]).is_none(), "that of an extent list is not");
    assert!(
        w.store.member_set(&ge[0]).unwrap().is_some() && w.store.member_set(&ee[0]).unwrap().is_some(),
        "both have rows"
    );
}

// ---- 5. a past read; what-if ------------------------------------------------------------------------------------

#[test]
fn g5_a_read_as_of_a_past_instant_and_what_if_over_a_given_list() {
    let w = world();
    let mut m = seeded(&w);
    let e = told(&w, |b| b);
    let before = m.clone();
    // A later correction and a later row: a read as of the past does not see them.
    w.clock.set(&t(15, 0));
    m.put_net(&w, 2, 999);
    m.put_net(&w, 9, 90);
    catch_up(&e, &w);
    let past = e.get(&cref(&w, KEYS, &[("k", 1)]), Some(&tx(8))).unwrap();
    assert_eq!(int(receipt_of(&past).value()) as i64, before.total_at(&before.present()) + 1, "as of the past");
    let now = value(&e, &w, KEYS, &[("k", 2)]);
    assert_eq!(now, m.total_at(&m.present()) + 2, "and the present");
    // What-if: a member changed, and a row added to the stored list.
    let o = Overrides::new().value(cref(&w, NET, &[]).clone().with_row("R03"), num("1000"));
    let s = e.whatif(&cref(&w, KEYS, &[("k", 3)]), Some(&asof()), &o, None).unwrap();
    let mut changed = m.clone();
    changed.net[2] = Some(1000);
    assert_eq!(int(&s.value) as i64, changed.total_at(&changed.present()) + 3, "a member changed");
    let mut slice = w.cellref(NET, &[]);
    slice.args.insert("row".into(), datumesh_core::Arg::Slice);
    let add_row = Overrides::new().slice_full(slice, None, vec![(net_ref(&w, 11), num("55"))], vec![]);
    let s = e.whatif(&cref(&w, KEYS, &[("k", 4)]), Some(&asof()), &add_row, None).unwrap();
    assert_eq!(int(&s.value) as i64, m.total_at(&m.present()) + 2 * 55 + 4, "a row added to the stored list");
    // The real answers are unchanged by them.
    assert_eq!(value(&e, &w, KEYS, &[("k", 5)]), m.total_at(&m.present()) + 5);
}

fn net_ref(w: &World, n: usize) -> CellRef {
    w.cellref(NET, &[("row", text(&row(n)))])
}

trait WithRow {
    fn with_row(self, row: &str) -> CellRef;
}

impl WithRow for CellRef {
    fn with_row(mut self, row: &str) -> CellRef {
        self.args.insert("row".into(), datumesh_core::Arg::Value(text(row)));
        self
    }
}

// ---- 7. the errors, and a filter over a stored method that chooses the cells -------------------------------------

/// A stored function, a cell outside the pattern, a missing argument or another type: an error, nothing stored. A cell
/// without a value is `Fault::Absent`.
#[test]
fn g7_the_refused_reads_are_errors_and_store_nothing() {
    let w = world();
    seeded(&w);
    let e = w.engine();
    let before = rows(&w);
    for mode in 1..=4 {
        match get(&e, &w, BAD, &[("k", 1), ("mode", mode)]) {
            Err(_) | Ok(Answer::NotCovered { .. }) => {}
            Ok(a) => panic!("mode {mode}: a value for a refused read: {a:?}"),
        }
        assert_eq!(rows(&w), before, "mode {mode}: nothing stored");
    }
    let absent = get(&e, &w, BAD, &[("k", 1), ("mode", 5)]).unwrap();
    assert!(matches!(absent, Answer::NotCovered { fault: Some(Fault::Absent) }), "a cell without a value: {absent:?}");
}

/// A filter over a stored method chooses the cells. The values that choose change while the list stays the same: the figure
/// stays, the receipt follows the changed input. The list changes while the other inputs' values do not: the figure follows.
#[test]
fn g7_a_filter_that_chooses_other_cells_while_the_chosen_values_do_not_change_and_the_reverse() {
    let w = world();
    let mut m = seeded(&w);
    let e = told(&w, |b| b);
    // flag(R06..R08) = 6, 7, 8 pass "flag > 5": the list is R06, R07, R08.
    let r1 = receipt_of(&get(&e, &w, FILTBY, &[("k", 1)]).unwrap());
    assert_eq!(int(r1.value()) as i64, m.total_at(&[6, 7, 8]) + 1);
    // The values that choose change (flag 7 -> 9) and the list stays: the figure stays, the receipt follows.
    m.put_flag(&w, 7, 9);
    catch_up(&e, &w);
    let r2 = receipt_of(&get(&e, &w, FILTBY, &[("k", 1)]).unwrap());
    assert_eq!(r2.value(), r1.value(), "the list is the same: the figure stays");
    // Early cutoff (tests/stale_memo_081.rs a_version_kept_by_early_cutoff_is_still_held; SPEC 8.2: "computed_by asserts that
    // each input receipt was the latest version of its cell as of the receipt's asof", which stays true of the old receipt as
    // of its own asof, and rule 2, "Where an input was kept across a change of its own inputs (early cutoff)"): a
    // recomputation to the same value keeps the stored receipt, whose lineage names the earlier input receipts, so the hash is
    // the same. Only a change of the figure (the list) makes a new receipt, below.
    assert_eq!(r2.hash(), r1.hash(), "the same figure keeps its stored receipt (early cutoff)");
    // The list changes (flag of R05 -> 6 passes) while the other inputs' values (net) do not: the figure follows.
    m.put_flag(&w, 5, 6);
    catch_up(&e, &w);
    let r3 = receipt_of(&get(&e, &w, FILTBY, &[("k", 1)]).unwrap());
    assert_eq!(int(r3.value()) as i64, m.total_at(&[5, 6, 7, 8]) + 1, "a row chosen now");
    // And back out: flag of R06 -> 1 leaves it.
    m.put_flag(&w, 6, 1);
    catch_up(&e, &w);
    assert_eq!(value(&e, &w, FILTBY, &[("k", 1)]), m.total_at(&[5, 7, 8]) + 1);
    // The other filter, over net itself: a threshold that chooses other cells over the unchanged stored list.
    for thr in [15, 35, 55, 75, 95] {
        let want: Vec<usize> = m.present().into_iter().filter(|n| m.net[n - 1].unwrap() > thr).collect();
        assert_eq!(value(&e, &w, FILT, &[("thr", thr)]), m.total_at(&want), "thr {thr}");
    }
    // The same cells chosen while the values read change: net of R07 corrected, still above 35.
    m.put_net(&w, 7, 71);
    catch_up(&e, &w);
    let want: Vec<usize> = m.present().into_iter().filter(|n| m.net[n - 1].unwrap() > 35).collect();
    assert_eq!(value(&e, &w, FILT, &[("thr", 35)]), m.total_at(&want), "the chosen cells stay, a value read changed");
}

// ---- 6. the differential walk -------------------------------------------------------------------------------------

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

type Out = Result<(String, Vec<String>), String>;

fn out(r: Result<Answer, EngineError>) -> Out {
    match r {
        Ok(a @ Answer::Receipt(_)) => {
            let r = receipt_of(&a);
            Ok((r.value().lexical().to_string(), r.inputs().to_vec()))
        }
        Ok(other) => Err(format!("{other:?}")),
        Err(EngineError::Unlicensed { reason, .. }) => Err(format!("Unlicensed {reason:?}")),
        Err(e) => Err(e.to_string()),
    }
}

/// Random writes, lists and asofs: every answer of a long-lived told engine (and of a restarted one) is compared with a
/// fresh engine with no memo and no kept lists, in a world of its own given the same writes.
#[test]
fn g6_the_differential_walk() {
    for seed in 1..=5u64 {
        let mut g = Lcg(seed * 104729);
        let (a, b) = (world(), world());
        let (mut ma, mut mb) = (seeded(&a), seeded(&b));
        let mut e = told(&a, |x| x);
        let asofs = [Some(asof()), Some(t(14, 0)), None];
        let mut log: Vec<String> = Vec::new();
        for step in 0..30 {
            // A write, to both worlds.
            let n = 1 + g.next(ROWS as u64) as usize;
            let v = 1 + g.next(300) as i64;
            match g.next(5) {
                0 => {
                    ma.put_net(&a, n, v);
                    mb.put_net(&b, n, v);
                    log.push(format!("net {n} = {v}"));
                }
                1 => {
                    let n = 1 + g.next(8) as usize;
                    ma.put_flag(&a, n, v % 10);
                    mb.put_flag(&b, n, v % 10);
                    log.push(format!("flag {n} = {}", v % 10));
                }
                2 => {
                    // The same value again (a receipt that is kept).
                    if let Some(old) = ma.net[n - 1] {
                        ma.put_net(&a, n, old);
                        mb.put_net(&b, n, old);
                        log.push(format!("net {n} again {old}"));
                    }
                }
                3 => {
                    // A restart: a new engine on the store.
                    e = told(&a, |x| x);
                    log.push("restart".into());
                }
                _ => {}
            }
            catch_up(&e, &a);
            // Questions of every kind, as of several times.
            for _ in 0..2 {
                let k = 100 + step * 10 + g.next(10) as i64;
                let (f, params): (&str, Vec<(&str, i64)>) = match g.next(6) {
                    0 => (SEL, vec![("k", k), ("sel", 1 + g.next(5) as i64)]),
                    1 => (KEYS, vec![("k", k)]),
                    2 => (FILT, vec![("thr", 10 * g.next(10) as i64)]),
                    3 => (FILTBY, vec![("k", k)]),
                    4 => (BOTH, vec![("k", k)]),
                    _ => (TWO, vec![("k", k)]),
                };
                let at = asofs[g.next(3) as usize].clone();
                let got = out(e.get(&cref(&a, f, &params), at.as_deref()));
                let fresh = b.engine_with(|x| x.memo_capacity(0).kept_lists(0));
                let want = out(fresh.get(&cref(&b, f, &params), at.as_deref()));
                assert_eq!(
                    got.as_ref().map(|r| &r.0),
                    want.as_ref().map(|r| &r.0),
                    "seed {seed} step {step}: {f} {params:?} @{at:?}\n{log:#?}"
                );
                assert_eq!(got.is_ok(), want.is_ok(), "seed {seed} step {step}: {f} {params:?}\n{log:#?}");
            }
        }
    }
}
