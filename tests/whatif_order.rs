//! Engine, what-if order (tests first for a speed change; the test writer's; branch class-over; a new file, public API as it
//! stands: `Engine::whatif`, `Overrides`). Before a scenario evaluates its cell, `scope_order` (src/eval.rs) walks the receipts of
//! the cell's last computed version to evaluate the cells the change can reach, inputs first; for every receipt it lists every
//! member of every slice cited, from the store. The change: no slice of a STORED function is listed there (its members are never
//! evaluated), and any other slice entry is listed once a request. NO ANSWER MAY CHANGE.
//!
//! Each scenario is compared with a twin world in which the change was really stored (or with a hand-worked figure when it
//! cannot be: removing or replacing members), with the memo and with `memo_capacity(0)`, on a fresh engine and on one that
//! answered the cell before. After every scenario no row is added (receipts, computed versions, versions, manifests), and a real
//! `get` gives the real figure. 1 to 7 should PASS on the tree before the change; 8 (the count) should FAIL there.
//!
//!   1. a changed cell reached through a list of stored cells;   2. through a list of worked-out cells (extent) that read stored cells;
//!   3. order: the reader met before the cell it depends on, and a cell reached by two ways at different depths; and a chain
//!      deeper than the depth limit (its figure hand-worked);   4. a slice override that adds, removes, replaces the members;
//!   5. a circle: the change opens a branch that closes one, the error is the one an evaluation gives;   6. the changed cell never
//!      computed before (no version to order by);   7. several parents citing the same slice entry;   8. the count.
//!
//! NOT WRITTEN, and why: "receipts made at different instants that would form a circle in the order only, where the answer must
//! come". Receipts cite receipts by hash, so a cell-level circle across instants needs cell Y's later receipt to cite cell X's and
//! X's to cite Y's; with the current definitions that is a real circle (the answer could not come), and with a definition rebound in
//! between each receipt cites the newer one. I could not build a case with the fixtures that is a circle in the walk and not in the
//! definitions; please give the shape you have in mind.

mod common;

use std::sync::Arc;

use common::*;
use datumesh_core::{Arg, Cell, CellRef};
use datumesh_engine::{Answer, Engine, EngineError, Overrides};

const NET: &str = "rates.example.org/net";
const T: &str = "calc.example.net/t";
const LS: &str = "calc.example.net/ls";
const TS: &str = "calc.example.net/ts";
const V: &str = "calc.example.net/v";
const W_: &str = "calc.example.net/w";
const Z: &str = "calc.example.net/z";
const Z2: &str = "calc.example.net/z2";
const CH: &str = "calc.example.net/ch";
const FC: &str = "calc.example.net/fc";
const GC: &str = "calc.example.net/gc";
const PP: &str = "calc.example.net/pp";
const TOPN: &str = "calc.example.net/topn";
const ROWS: usize = 8;

fn ext(n: usize) -> String {
    let all: Vec<String> = (1..=n).map(|i| format!(r#""{i}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

fn nslice() -> datumesh_engine::SlicePattern {
    pattern(&[("n", open())])
}

/// net(n) stored; t(n) = 2 net(n) (extent 1..8); ls(k) = sum of the stored slice net(n: *) + k; ts(k) = sum of the slice t(n: *)
/// (extent) + k; v(k) = net(1) + k; w(k) = 2 v(k); z(k) = w(k) + v(k) (the dependent met first); z2(k) = v(k) + w(k);
/// ch(n) = ch(n - 1) + 1 over net(1); fc(k) = g if net(1) > 100 else 0, gc(k) = fc(k) + 1 (a circle when net(1) > 100);
/// pp(i) = sum of the stored slice net + i (i in 1..30); topn(m) = pp(1) + .. + pp(m).
fn world(rows: usize) -> World {
    let mut w = World::new();
    w.stored_fn(NET, &[("n", number_arg())]);
    w.native_fn(T, &[NET], &[("n", &ext(ROWS))], |c, i, _| {
        let n = i.read(NET, &args(&[("n", c.args["n"].scalar().unwrap().clone())]))?;
        Ok(add(&n, &n))
    });
    let k_of = |c: &Cell| c.args["k"].scalar().unwrap().clone();
    w.native_fn(LS, &[NET], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(NET, &nslice())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(TS, &[T], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(T, &nslice())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    w.native_fn(V, &[NET], &[("k", number_arg())], move |c, i, _| {
        Ok(add(&i.read(NET, &args(&[("n", num("1"))]))?, &k_of(c)))
    });
    w.native_fn(W_, &[V], &[("k", number_arg())], move |c, i, _| {
        let v = i.read(V, &args(&[("k", k_of(c))]))?;
        Ok(add(&v, &v))
    });
    w.native_fn(Z, &[W_, V], &[("k", number_arg())], move |c, i, _| {
        let a = i.read(W_, &args(&[("k", k_of(c))]))?;
        Ok(add(&a, &i.read(V, &args(&[("k", k_of(c))]))?))
    });
    w.native_fn(Z2, &[V, W_], &[("k", number_arg())], move |c, i, _| {
        let a = i.read(V, &args(&[("k", k_of(c))]))?;
        Ok(add(&a, &i.read(W_, &args(&[("k", k_of(c))]))?))
    });
    w.native_fn(CH, &[CH, NET], &[("n", number_arg())], |c, i, _| {
        let n = int(c.args["n"].scalar().unwrap());
        if n == 0 {
            return i.read(NET, &args(&[("n", num("1"))]));
        }
        Ok(add(&i.read(CH, &args(&[("n", num(&(n - 1).to_string()))]))?, &num("1")))
    });
    w.native_fn(FC, &[NET, GC], &[("k", number_arg())], move |c, i, _| {
        if int(&i.read(NET, &args(&[("n", num("1"))]))?) > 100 {
            return i.read(GC, &args(&[("k", k_of(c))]));
        }
        Ok(num("0"))
    });
    w.native_fn(GC, &[FC], &[("k", number_arg())], move |c, i, _| {
        Ok(add(&i.read(FC, &args(&[("k", k_of(c))]))?, &num("1")))
    });
    w.native_fn(PP, &[NET], &[("i", &ext(30))], |c, i, _| {
        let ms = i.read_slice(NET, &nslice())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["i"].scalar().unwrap()))
    });
    w.native_fn(TOPN, &[PP], &[("m", number_arg())], |c, i, _| {
        let m = int(c.args["m"].scalar().unwrap());
        let mut acc = num("0");
        for p in 1..=m {
            acc = add(&acc, &i.read(PP, &args(&[("i", num(&p.to_string()))]))?);
        }
        Ok(acc)
    });
    for n in 1..=rows {
        w.publish(&w.cell(NET, &[("n", num(&n.to_string()))]), &(10 * n).to_string(), &at(10, n));
    }
    w
}

fn nref(w: &World, n: usize) -> CellRef {
    w.cellref(NET, &[("n", num(&n.to_string()))])
}

fn netslice(w: &World) -> CellRef {
    let mut c = w.cellref(NET, &[]);
    c.args.insert("n".into(), Arg::Slice);
    c
}

fn publish_net(w: &World, n: usize, v: i64) {
    w.publish(&w.cell(NET, &[("n", num(&n.to_string()))]), &v.to_string(), &at(12, n));
}

/// The `i`th minute of a day of March 2024 (the rows are many).
fn at(day: u32, i: usize) -> String {
    format!("2024-03-{day:02}T{:02}:{:02}:00.000000Z", i / 60, i % 60)
}

fn asof() -> String {
    t(20, 0)
}

fn aref(w: &World, f: &str, a: &[(&str, i64)]) -> CellRef {
    let a: Vec<(&str, datumesh_core::Scalar)> = a.iter().map(|(k, v)| (*k, num(&v.to_string()))).collect();
    w.cellref(f, &a)
}

fn engine(w: &World, memo0: bool) -> Arc<Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

/// A figure, or the kind of the error (not the cell it names).
type Fig = Result<String, String>;

fn kind(e: &EngineError) -> String {
    format!("{e:?}").split(['{', '(']).next().unwrap_or("").trim().to_string()
}

fn real(e: &Engine, _w: &World, top: &CellRef) -> Fig {
    match e.get(top, Some(&asof())) {
        Ok(a @ Answer::Receipt(_)) => Ok(receipt_of(&a).value().lexical().to_string()),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(kind(&e)),
    }
}

fn scenario_figure(e: &Engine, top: &CellRef, o: &Overrides) -> Fig {
    match e.whatif(top, Some(&asof()), o, None) {
        Ok(s) => Ok(s.value.lexical().to_string()),
        Err(e) => Err(kind(&e)),
    }
}

struct Case {
    name: &'static str,
    top: (&'static str, Vec<(&'static str, i64)>),
    overrides: fn(&World) -> Overrides,
    /// Applies the change for real (the twin world), or none when the figure is hand-worked.
    twin: Option<fn(&World)>,
    /// The hand-worked figure, when there is no twin.
    want: Option<i64>,
}

fn run(c: &Case) {
    let top = |w: &World| aref(w, c.top.0, &c.top.1);
    let want: Fig = match (c.twin, c.want) {
        (Some(apply), _) => {
            let w2 = world(ROWS);
            apply(&w2);
            real(&engine(&w2, true), &w2, &top(&w2))
        }
        (None, Some(v)) => Ok(v.to_string()),
        (None, None) => panic!("{}: a twin or a hand-worked figure", c.name),
    };
    for memo0 in [false, true] {
        for warm in [false, true] {
            let w = world(ROWS);
            let e = engine(&w, memo0);
            let plain = real(&engine(&w, true), &w, &top(&w));
            if warm {
                assert_eq!(real(&e, &w, &top(&w)), plain, "{}: warm-up", c.name);
            }
            let before = rows(&w);
            let got = scenario_figure(&e, &top(&w), &(c.overrides)(&w));
            let label = format!("{}: memo0 {memo0}, {}", c.name, if warm { "answered before" } else { "fresh" });
            assert_eq!(got, want, "{label}");
            assert_eq!(rows(&w), before, "{label}: a scenario adds no row");
            assert_eq!(real(&e, &w, &top(&w)), plain, "{label}: a real get gives the real figure");
        }
    }
}

fn case(
    name: &'static str,
    f: &'static str,
    k: i64,
    overrides: fn(&World) -> Overrides,
    twin: Option<fn(&World)>,
    want: Option<i64>,
) -> Case {
    Case { name, top: (f, vec![("k", k)]), overrides, twin, want }
}

fn net3(w: &World) -> Overrides {
    Overrides::new().value(nref(w, 3), num("77"))
}

fn net1(w: &World) -> Overrides {
    Overrides::new().value(nref(w, 1), num("50"))
}

/// 1. A changed cell reached through a list of stored cells.
#[test]
fn s1_through_a_list_of_stored_cells() {
    run(&case("ls", LS, 1, net3, Some(|w| publish_net(w, 3, 77)), None));
}

/// 2. Through a list of worked-out cells (extent), which read stored cells.
#[test]
fn s2_through_a_list_of_worked_out_cells() {
    run(&case("ts", TS, 1, net3, Some(|w| publish_net(w, 3, 77)), None));
}

/// 3. Order matters: the dependent met before the cell it depends on; a cell reached by two ways at different depths.
#[test]
fn s3_the_reader_met_before_the_cell_it_depends_on() {
    run(&case("z (w then v)", Z, 1, net1, Some(|w| publish_net(w, 1, 50)), None));
    run(&case("z2 (v then w)", Z2, 1, net1, Some(|w| publish_net(w, 1, 50)), None));
}

/// 3. A chain deeper than the depth limit: its stored versions are made with the default limit; the scenario is asked of an engine
///    with a limit of 40 over a chain of 150, and answers (inputs first, the walk is not a recursion); the figure is hand-worked.
#[test]
fn s3_a_chain_deeper_than_the_depth_limit() {
    let w = world(ROWS);
    let top = aref(&w, CH, &[("n", 150)]);
    let built = engine(&w, true);
    assert_eq!(real(&built, &w, &top), Ok("160".to_string()), "net(1) = 10, plus 150");
    let before = rows(&w);
    for memo0 in [false, true] {
        let low = w.engine_with(|b| {
            let b = b.depth_limit(40);
            if memo0 {
                b.memo_capacity(0)
            } else {
                b
            }
        });
        let o = Overrides::new().value(nref(&w, 1), num("50"));
        assert_eq!(scenario_figure(&low, &top, &o), Ok("200".to_string()), "memo0 {memo0}: 50 + 150");
    }
    assert_eq!(rows(&w), before);
    assert_eq!(real(&built, &w, &top), Ok("160".to_string()));
}

/// 4. A slice override that adds a member, one that removes, one that replaces the members.
#[test]
fn s4_slice_overrides_add_remove_and_replace() {
    run(&case(
        "add a row",
        LS,
        1,
        |w| Overrides::new().slice(netslice(w), vec![(nref(w, 9), num("55"))], vec![]),
        Some(|w| {
            w.publish(&w.cell(NET, &[("n", num("9"))]), "55", &at(12, 9));
        }),
        None,
    ));
    // 10 + 20 + ... + 80 = 360, plus k = 1: 361; without NET(2) = 20: 341; replaced by 5 and 6: 12.
    run(&case(
        "remove a row",
        LS,
        1,
        |w| Overrides::new().slice(netslice(w), vec![], vec![nref(w, 2)]),
        None,
        Some(341),
    ));
    run(&case(
        "replace the members",
        LS,
        1,
        |w| Overrides::new().slice_members(netslice(w), vec![(nref(w, 1), num("5")), (nref(w, 2), num("6"))]),
        None,
        Some(12),
    ));
}

/// 5. A circle: the change opens a branch that closes one; the error is the one an evaluation gives (the same kind).
#[test]
fn s5_a_circle_opened_by_the_change() {
    let mut c =
        case("fc", FC, 1, |w| Overrides::new().value(nref(w, 1), num("200")), Some(|w| publish_net(w, 1, 200)), None);
    // A twin's figure is an error: the walk must give the same kind, never a value.
    let w2 = world(ROWS);
    publish_net(&w2, 1, 200);
    let want = real(&engine(&w2, true), &w2, &aref(&w2, FC, &[("k", 1)]));
    assert!(want.is_err(), "the real evaluation is a circle: {want:?}");
    c.want = None;
    run(&c);
}

/// 6. The changed cell never computed before (no version to order by): the twin's figure.
#[test]
fn s6_the_top_never_computed_before() {
    run(&case("ls, never computed", LS, 777, net3, Some(|w| publish_net(w, 3, 77)), None));
    let mut c = case("topn, never computed", TOPN, 3, net3, Some(|w| publish_net(w, 3, 77)), None);
    c.top = (TOPN, vec![("m", 3)]);
    run(&c);
}

/// 7. Several parents citing the same slice entry.
#[test]
fn s7_several_parents_citing_the_same_slice_entry() {
    let mut c = case("topn(5)", TOPN, 5, net3, Some(|w| publish_net(w, 3, 77)), None);
    c.top = (TOPN, vec![("m", 5)]);
    run(&c);
}

// ---- 8. the count ----------------------------------------------------------------------------------------------------

/// Statements that list the members of a stored slice from the store: `slice_member_hashes` (the statement ends
/// `... AND NOT m.withdrawn LIMIT $16`).
fn member_hash_statements(sql: &std::collections::BTreeMap<String, usize>) -> usize {
    common::wire::matching(sql, "NOT m.withdrawn LIMIT")
}

/// Statements that read a manifest whole: `SELECT bytes FROM manifests WHERE entry = $1` (the default policy's old order step).
fn manifest_statements(sql: &std::collections::BTreeMap<String, usize>) -> usize {
    common::wire::matching(sql, "FROM manifests")
}

/// What one run counts.
struct Counted {
    /// A FRESH engine on the same store (the figures stored by another engine first): member listings, manifest reads.
    fresh: (usize, usize),
    /// The engine that answered the figure before (printed, not asserted).
    same: (usize, usize),
    scenario: i64,
    plain: i64,
}

/// `parents` computed cells over one stored list of 200, one member overridden, under `policy`: the statements of the what-if, on a fresh
/// engine and on the one that answered before. Everything is printed.
fn measure(policy: datumesh_engine::ManifestPolicy, parents: i64) -> Counted {
    let w = world(200);
    let wire = common::wire::Wire::start(&w.db().config);
    let build = |w: &World, wire: &common::wire::Wire| {
        let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
        let e = Arc::new(
            Engine::builder(store, MESH)
                .signing_key(key_for(MESH))
                .clock(Arc::new(w.clock.clone()))
                .runtime(Arc::new(SharedNative(w.native.clone())))
                .manifests(policy)
                .build()
                .unwrap(),
        );
        w.engines.lock().unwrap().push(Arc::downgrade(&e));
        e
    };
    let first = build(&w, &wire);
    let top = aref(&w, TOPN, &[("m", parents)]);
    let plain: i64 = real(&first, &w, &top).unwrap().parse().unwrap();
    let o = Overrides::new().value(nref(&w, 7), num("1"));
    // The engine that answered before.
    wire.take();
    let same_s = first.whatif(&top, Some(&asof()), &o, None).unwrap();
    let sql = wire.take();
    let same = (member_hash_statements(&sql), manifest_statements(&sql));
    // A fresh engine on the same store: no cache of the first read hides the statements.
    let fresh_e = build(&w, &wire);
    wire.take();
    let s = fresh_e.whatif(&top, Some(&asof()), &o, None).unwrap();
    let sql = wire.take();
    let fresh = (member_hash_statements(&sql), manifest_statements(&sql));
    assert_eq!(int(&same_s.value), int(&s.value));
    eprintln!(
        "whatif_order: {policy:?}, {parents} parents over a stored list of 200: fresh engine {} member listings, {} manifest reads; \
         the engine that answered before {} and {}",
        fresh.0, fresh.1, same.0, same.1
    );
    Counted { fresh, same, scenario: int(&s.value) as i64, plain }
}

/// (a) The mesh's policy, `ManifestPolicy::MemberSetOnly`: the statements that list a stored slice's members must not grow with the number of
/// parents (about 30 parents against 5): before the change about one for each parent, none or one after. The engine that runs the what-if is a
/// fresh one on the same store; the other variant is printed, not asserted. The figures are checked too.
#[test]
fn s8a_member_set_only_member_listings_do_not_grow_with_the_parents() {
    let (few, many) = (
        measure(datumesh_engine::ManifestPolicy::MemberSetOnly, 5),
        measure(datumesh_engine::ManifestPolicy::MemberSetOnly, 30),
    );
    eprintln!("whatif_order (a): member listings, fresh: 5 parents {}, 30 parents {}", few.fresh.0, many.fresh.0);
    for (parents, c) in [(5i64, &few), (30, &many)] {
        assert_eq!(c.scenario, c.plain - 69 * parents, "{parents} parents");
    }
    assert!(
        many.fresh.0 <= few.fresh.0,
        "5 parents: {} member listings, 30 parents: {}: they grow with the parents",
        few.fresh.0,
        many.fresh.0
    );
}

/// (b) The default policy (`Store`): the statements that read a manifest, the same rule (30 parents cost no more than 5).
#[test]
fn s8b_the_default_policy_manifest_reads_do_not_grow_with_the_parents() {
    let (few, many) =
        (measure(datumesh_engine::ManifestPolicy::Store, 5), measure(datumesh_engine::ManifestPolicy::Store, 30));
    eprintln!("whatif_order (b): manifest reads, fresh: 5 parents {}, 30 parents {}", few.fresh.1, many.fresh.1);
    for (parents, c) in [(5i64, &few), (30, &many)] {
        assert_eq!(c.scenario, c.plain - 69 * parents, "{parents} parents");
    }
    assert!(
        many.fresh.1 <= few.fresh.1,
        "5 parents: {} manifest reads, 30 parents: {}: they grow with the parents",
        few.fresh.1,
        many.fresh.1
    );
    let _ = (few.same, many.same);
}
