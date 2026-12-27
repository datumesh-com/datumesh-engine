//! A what-if says which lists it does not reach (tests first; track 1, 25 Dec; test writer's; branch one-line; provisional; not compiled or
//! run). THE FAULT: `takings(day, id)` is recorded, one cell of 100 on 11 January (r1). `all()` = the sum over `takings(day: *, id: *)`;
//! `between(from, to)` = the sum over `takings(day: [from .. to], id: *)`. A what-if adds 40 (15 February, r2) to the list `takings(day: *, id: *)`:
//! `all()` answers 140; `between(1 Jan, 31 Dec)` answers 100 and says nothing, though r2 belongs to ITS list. The values stay as they are; the
//! answer must SAY it.
//!
//! API (provisional, additive): `ScenarioAnswer.lists_missed: Vec<ListMissed>` (empty when nothing is to be said, sorted by the list's id);
//! `#[non_exhaustive] pub struct ListMissed { pub list: Slice, pub not_added: Vec<Cell>, pub not_removed: Vec<Cell> }` (each sorted by cell id).
//!
//! THE RULE, for every list of a RECORDED function that the figure read, at any depth, and that no override of the scenario names (by its slice
//! id): `not_added` is every cell the scenario gives a value (a value override, a cell in `add`, in `members`, the varied cell of a solve) that
//! belongs to the list by function, hash and arguments (ranges included, both ends) and is not among its members as of the asof; `not_removed` is
//! every cell an override took out of another list (`remove`, or a stored member `members` leaves out) and that is still a member of this one. A
//! list an override names is never listed. A figure that reads no list has an empty vector; whatif_many gives each answer its own lists only.
//! With `solve`, the lists the solve's target read count too; a list read by a member whose fault is caught counts.
//!
//! Cases: t1 the trap; t2 range edges; t3 a value override alone; t4 the same list twice; t5 two figures up; t6 a caught fault; t7 removed from one
//! list and still in the other; t8 a move seen from a third list; t9 `members`; t10 whatif_many in both orders and a shared computed cell; t11
//! solve; n1 to n5 NO warning (every list overridden, a value override of a recorded member, a cell of another function or hash, a cell outside the
//! range, no overrides at all); r a small random one against an oracle that also checks the values are unchanged by this.

mod common;

use common::*;
use datumesh_core::{Arg, Args, Cell, CellRef, Fault};
use datumesh_engine::{Engine, EngineError, EvalError, Overrides, ScenarioAnswer, Solve};

const TAKINGS: &str = "rates.example.org/takings";
const OTHERF: &str = "rates.example.org/refunds";
const KNOB: &str = "rates.example.org/knob";
const ALL: &str = "calc.example.net/all";
const BETWEEN: &str = "calc.example.net/between";
const TWICE: &str = "calc.example.net/twice";
const UP1: &str = "calc.example.net/up1";
const UP2: &str = "calc.example.net/up2";
const FLT: &str = "calc.example.net/flt";
const CATCH: &str = "calc.example.net/catch";
const BOTH: &str = "calc.example.net/both";
const SHARED: &str = "calc.example.net/shared";
const PART: &str = "calc.example.net/part";
const PARTX: &str = "calc.example.net/partx";
const LISTED: &str = "calc.example.net/listed";
const LISTED_X: &str = "calc.example.net/listed_x";
const SH_A: &str = "calc.example.net/sha";
const SH_B: &str = "calc.example.net/shb";
const TARGET: &str = "calc.example.net/target";
const DAY: &str = r#"{"type":"date","valid":false}"#;
const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;
/// The whole year as the range of the figures that read a ranged list.
const FROM: &str = "2026-01-01";
const TO: &str = "2026-12-31";

fn sum_range(
    i: &mut dyn datumesh_engine::Inputs,
    from: datumesh_core::Scalar,
    to: datumesh_core::Scalar,
) -> Result<datumesh_core::Scalar, EvalError> {
    let ms = i.read_slice(TAKINGS, &pattern(&[("day", range(from, to)), ("id", open())]))?;
    Ok(sum(ms.iter().map(|m| &m.input.value)))
}

fn sum_all(i: &mut dyn datumesh_engine::Inputs) -> Result<datumesh_core::Scalar, EvalError> {
    let ms = i.read_slice(TAKINGS, &pattern(&[("day", open()), ("id", open())]))?;
    Ok(sum(ms.iter().map(|m| &m.input.value)))
}

fn year(i: &mut dyn datumesh_engine::Inputs) -> Result<datumesh_core::Scalar, EvalError> {
    sum_range(i, date(FROM), date(TO))
}

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(TAKINGS, &[("day", DAY), ("id", ONE)]);
    // Another function with another descriptor (so another hash), same argument names.
    w.stored_fn(OTHERF, &[("day", DAY), ("id", ONE), ("note", ONE)]);
    w.stored_fn(KNOB, &[]);
    w.native_fn(ALL, &[TAKINGS], &[], |_, i, _| sum_all(i));
    w.native_fn(BETWEEN, &[TAKINGS], &[("from", DAY), ("to", DAY)], |c, i, _| {
        sum_range(i, c.args["from"].scalar().unwrap().clone(), c.args["to"].scalar().unwrap().clone())
    });
    w.native_fn(TWICE, &[TAKINGS], &[], |_, i, _| Ok(add(&year(i)?, &year(i)?)));
    w.native_fn(UP1, &[TAKINGS], &[], |_, i, _| year(i));
    w.native_fn(UP2, &[UP1], &[], |_, i, _| i.read(UP1, &args(&[])));
    w.native_fn(FLT, &[TAKINGS], &[], |_, i, _| {
        let _ = year(i)?;
        Err(EvalError::Fault(Fault::Absent))
    });
    w.native_fn(CATCH, &[FLT], &[], |_, i, _| match i.read(FLT, &args(&[])) {
        Err(EvalError::Fault(_)) => Ok(num("7")),
        other => other,
    });
    w.native_fn(BOTH, &[TAKINGS], &[], |_, i, _| Ok(add(&sum_all(i)?, &year(i)?)));
    w.native_fn(SHARED, &[TAKINGS], &[], |_, i, _| year(i));
    w.native_fn(SH_A, &[SHARED], &[], |_, i, _| i.read(SHARED, &args(&[])));
    w.native_fn(SH_B, &[SHARED], &[], |_, i, _| Ok(add(&i.read(SHARED, &args(&[]))?, &num("1"))));
    // A computed list: part(n) (n = 1 to 3) reads the recorded range list; `listed` sums the slice of the parts; partx(n) does the same but
    // part 2 has no value (a fault); `listed_x` catches Absent over the slice and answers 9.
    let ext3 = r#"{"extent":["1","2","3"],"type":"number","unit":"1","valid":false}"#;
    w.native_fn(PART, &[TAKINGS], &[("n", ext3)], |c, i, _| Ok(add(&year(i)?, c.args["n"].scalar().unwrap())));
    w.native_fn(PARTX, &[TAKINGS], &[("n", ext3)], |c, i, _| {
        let v = add(&year(i)?, c.args["n"].scalar().unwrap());
        if int(c.args["n"].scalar().unwrap()) == 2 {
            return Err(EvalError::Fault(Fault::Absent));
        }
        Ok(v)
    });
    w.native_fn(LISTED, &[PART], &[], |_, i, _| {
        let ms = i.read_slice(PART, &pattern(&[("n", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w.native_fn(LISTED_X, &[PARTX], &[], |_, i, _| match i.read_slice(PARTX, &pattern(&[("n", open())])) {
        Err(EvalError::Fault(_)) => Ok(num("9")),
        Ok(ms) => Ok(sum(ms.iter().map(|m| &m.input.value))),
        Err(e) => Err(e),
    });
    w.native_fn(TARGET, &[KNOB, TAKINGS], &[], |_, i, _| Ok(add(&i.read(KNOB, &args(&[]))?, &year(i)?)));
    w.publish(&w.cell(KNOB, &[]), "1", &t(10, 0));
    w.publish(&taking(&w, "2026-01-11", 1), "100", &t(10, 0));
    w
}

fn taking(w: &World, day: &str, id: i64) -> Cell {
    w.cell(TAKINGS, &[("day", date(day)), ("id", num(&id.to_string()))])
}

fn tref(w: &World, day: &str, id: i64) -> CellRef {
    w.cellref(TAKINGS, &[("day", date(day)), ("id", num(&id.to_string()))])
}

/// The list `takings(day: *, id: *)`, the one an override can name.
fn all_list(w: &World) -> CellRef {
    let c = w.cell(TAKINGS, &[]);
    let mut a = Args::new();
    a.insert("day".into(), Arg::Slice);
    a.insert("id".into(), Arg::Slice);
    CellRef { ns: c.ns, fn_name: c.fn_name, args: a, asof: None }
}

fn r2(w: &World) -> (CellRef, datumesh_core::Scalar) {
    (tref(w, "2026-02-15", 2), num("40"))
}

fn asof() -> String {
    t(20, 0)
}

fn ask(e: &Engine, w: &World, f: &str, a: &[(&str, datumesh_core::Scalar)], o: &Overrides) -> ScenarioAnswer {
    e.whatif(&w.cellref(f, a), Some(&asof()), o, None).unwrap_or_else(|err: EngineError| panic!("{f}: {err:?}"))
}

fn between(from: &str, to: &str) -> Vec<(&'static str, datumesh_core::Scalar)> {
    vec![("from", date(from)), ("to", date(to))]
}

fn told(a: &ScenarioAnswer) -> Vec<(Vec<Cell>, Vec<Cell>)> {
    a.lists_missed.iter().map(|n| (n.not_added.clone(), n.not_removed.clone())).collect()
}

fn val(a: &ScenarioAnswer) -> String {
    a.value.lexical().to_string()
}

// ------------------------------------------------------------------------------------------------------------------------ the cases

/// t1. The trap: 140 with nothing to say for `all()`; 100 for `between(1 Jan, 31 Dec)` with exactly that range list and r2.
#[test]
fn t1_the_trap() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().slice(all_list(&w), vec![r2(&w)], vec![]);
    let a = ask(&e, &w, ALL, &[], &o);
    assert_eq!(val(&a), "140");
    assert!(a.lists_missed.is_empty(), "the list the override names is never listed: {:?}", a.lists_missed);
    let b = ask(&e, &w, BETWEEN, &between(FROM, TO), &o);
    assert_eq!(val(&b), "100", "the value stays as it was");
    assert_eq!(told(&b), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])], "the range list and r2");
}

/// t2. Range edges: both ends are inside; outside is silent.
#[test]
fn t2_range_edges() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    for (from, to, inside) in [
        ("2026-02-15", "2026-02-15", true),
        ("2026-01-01", "2026-02-15", true),
        ("2026-02-15", "2026-12-31", true),
        ("2026-02-16", "2026-12-31", false),
        ("2026-01-01", "2026-02-14", false),
    ] {
        let a = ask(&e, &w, BETWEEN, &between(from, to), &o);
        assert_eq!(a.lists_missed.is_empty(), !inside, "[{from} .. {to}]: {:?}", a.lists_missed);
    }
}

/// t3. A value override alone: r2 has no recorded value, so it is no member of either list: both sums are told.
#[test]
fn t3_a_value_override_alone_tells_both_sums() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    for (f, a) in [(ALL, vec![]), (BETWEEN, between(FROM, TO))] {
        let ans = ask(&e, &w, f, &a, &o);
        assert_eq!(val(&ans), "100", "{f}: the value is unchanged");
        assert_eq!(told(&ans), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])], "{f}");
    }
}

/// t4. The same list read twice in one figure appears once; t5. two figures up: told on the figure that asked.
#[test]
fn t4_t5_a_list_read_twice_appears_once_and_two_figures_up_are_told() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    assert_eq!(ask(&e, &w, TWICE, &[], &o).lists_missed.len(), 1, "read twice, told once");
    let up = ask(&e, &w, UP2, &[], &o);
    assert_eq!(told(&up), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])], "two figures up");
}

/// t6. A fault caught: the fallback rests on the list.
#[test]
fn t6_a_caught_fault_still_counts() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    let a = ask(&e, &w, CATCH, &[], &o);
    assert_eq!(val(&a), "7");
    assert_eq!(told(&a), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])]);
}

/// t7. Removed from one list (the override names it) and still in the other (the range list): `not_removed`.
#[test]
fn t7_removed_from_one_list_and_still_in_the_other() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().slice(all_list(&w), vec![], vec![tref(&w, "2026-01-11", 1)]);
    let a = ask(&e, &w, BOTH, &[], &o);
    assert_eq!(
        told(&a),
        vec![(vec![], vec![taking(&w, "2026-01-11", 1)])],
        "r1 left `all` and is still in the range list"
    );
}

/// t8. A move of a row (remove + add) seen from a third list: not added there, not removed there.
#[test]
fn t8_a_move_seen_from_a_third_list() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().slice(
        all_list(&w),
        vec![(tref(&w, "2026-03-01", 3), num("100"))],
        vec![tref(&w, "2026-01-11", 1)],
    );
    let a = ask(&e, &w, BOTH, &[], &o);
    assert_eq!(told(&a), vec![(vec![taking(&w, "2026-03-01", 3)], vec![taking(&w, "2026-01-11", 1)])]);
}

/// t9. `members`: the stored member the override leaves out is `not_removed` elsewhere; the cell it gives is `not_added` elsewhere.
#[test]
fn t9_members() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().slice_members(all_list(&w), vec![r2(&w)]);
    let a = ask(&e, &w, BOTH, &[], &o);
    assert_eq!(told(&a), vec![(vec![taking(&w, "2026-02-15", 2)], vec![taking(&w, "2026-01-11", 1)])]);
}

/// t10. whatif_many: each answer has its own lists only, in both orders, also when a computed cell is shared.
#[test]
fn t10_whatif_many_gives_each_answer_its_own_lists() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    let (a, b) = (w.cellref(ALL, &[]), w.cellref(BETWEEN, &between(FROM, TO)));
    for cells in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
        let answers = e.whatif_many(&cells, Some(&asof()), &o).unwrap();
        for (c, ans) in cells.iter().zip(answers) {
            let ans = ans.unwrap();
            // `all` reads the list `all`, which is no override's name here either: both are told, each its own.
            assert_eq!(told(&ans), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])], "{}", c.fn_name);
        }
    }
    // A figure that reads no list has an empty vector, whichever it is asked after.
    let (k, z) = (w.cellref(KNOB, &[]), w.cellref(BETWEEN, &between(FROM, TO)));
    let answers = e.whatif_many(&[z, k], Some(&asof()), &o).unwrap();
    assert!(answers[1].as_ref().unwrap().lists_missed.is_empty(), "a figure that reads no list says nothing");
    // Two figures over one shared computed cell that read the list: both are told.
    let (sa, sb) = (w.cellref(SH_A, &[]), w.cellref(SH_B, &[]));
    for cells in [vec![sa.clone(), sb.clone()], vec![sb, sa]] {
        for ans in e.whatif_many(&cells, Some(&asof()), &o).unwrap() {
            assert_eq!(told(&ans.unwrap()), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])]);
        }
    }
}

/// t11. With `solve` the lists the solve's target read count too.
#[test]
fn t11_solve_counts_the_targets_lists() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    let solve = Solve::new(w.cellref(KNOB, &[]), w.cellref(TARGET, &[]), num("150"), num("0"), num("200"));
    let a = e.whatif(&w.cellref(TARGET, &[]), Some(&asof()), &o, Some(&solve)).unwrap();
    assert_eq!(told(&a), vec![(vec![taking(&w, "2026-02-15", 2)], vec![])], "the target's list");
}

// ------------------------------------------------------------------------------------------------------------------------ no warning

#[test]
fn n_nothing_to_say() {
    let w = world();
    let e = w.engine();
    // n1: every list overridden (the figure reads only the one that is named).
    let o = Overrides::new().slice(all_list(&w), vec![r2(&w)], vec![]);
    assert!(ask(&e, &w, ALL, &[], &o).lists_missed.is_empty());
    // n2: a value override of a recorded member is applied and says nothing.
    let o = Overrides::new().value(tref(&w, "2026-01-11", 1), num("5"));
    let a = ask(&e, &w, BETWEEN, &between(FROM, TO), &o);
    assert_eq!(val(&a), "5");
    assert!(a.lists_missed.is_empty(), "{:?}", a.lists_missed);
    // n3: a cell of another function (or of a function with another hash) is no member of the list.
    let other = w.cellref(OTHERF, &[("day", date("2026-02-15")), ("id", num("2")), ("note", num("1"))]);
    let o = Overrides::new().value(other, num("40"));
    assert!(ask(&e, &w, BETWEEN, &between(FROM, TO), &o).lists_missed.is_empty());
    // n4: a cell outside the range.
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    assert!(ask(&e, &w, BETWEEN, &between("2026-03-01", TO), &o).lists_missed.is_empty());
    // n5: no overrides at all.
    assert!(ask(&e, &w, BETWEEN, &between(FROM, TO), &Overrides::new()).lists_missed.is_empty());
}

// ------------------------------------------------------------------------------------------------------------------------ random

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Random value overrides and ranges against an oracle that computes the rule from the world: the cells given a value that lie in the range
/// and are not recorded are `not_added`; a recorded one is applied; the value is the sum of the recorded cells in the range with the applied
/// overrides (what a what-if gives without this change). Seed RN_SEED.
#[test]
fn r_random_overrides_against_the_rule() {
    let seed: u64 = std::env::var("RN_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
    eprintln!("whatif_lists_missed: random: seed {seed}");
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let w = world();
    let days = ["2026-01-11", "2026-02-15", "2026-03-01", "2026-06-30", "2026-12-31", "2025-12-31"];
    // Recorded: (2026-01-11, 1) = 100 (the world's), and two more.
    w.publish(&taking(&w, "2026-03-01", 3), "10", &t(10, 2));
    w.publish(&taking(&w, "2026-06-30", 4), "20", &t(10, 3));
    let recorded: Vec<(&str, i64, i64)> = vec![("2026-01-11", 1, 100), ("2026-03-01", 3, 10), ("2026-06-30", 4, 20)];
    let e = w.engine();
    for round in 0..40 {
        let (lo, hi) = (r.below(days.len()), r.below(days.len()));
        let (from, to) = if days[lo] <= days[hi] { (days[lo], days[hi]) } else { (days[hi], days[lo]) };
        let mut o = Overrides::new();
        let mut given: Vec<(&str, i64, i64)> = Vec::new();
        for _ in 0..r.below(4) {
            let (d, id, v) = (days[r.below(days.len())], 1 + r.below(4) as i64, 1 + r.below(50) as i64);
            if given.iter().any(|g| g.0 == d && g.1 == id) {
                continue;
            }
            given.push((d, id, v));
            o = o.value(tref(&w, d, id), num(&v.to_string()));
        }
        let a = ask(&e, &w, BETWEEN, &between(from, to), &o);
        let applied = |d: &str, id: i64, v: i64| given.iter().find(|g| g.0 == d && g.1 == id).map_or(v, |g| g.2);
        let want: i64 = recorded.iter().filter(|c| c.0 >= from && c.0 <= to).map(|c| applied(c.0, c.1, c.2)).sum();
        assert_eq!(
            val(&a),
            want.to_string(),
            "round {round}: the value is what it was before this change [{from} .. {to}]"
        );
        let mut not_added: Vec<Cell> = given
            .iter()
            .filter(|g| g.0 >= from && g.0 <= to && !recorded.iter().any(|c| c.0 == g.0 && c.1 == g.1))
            .map(|g| taking(&w, g.0, g.1))
            .collect();
        not_added.sort_by_key(|c| c.id());
        let got: Vec<Cell> = a.lists_missed.iter().flat_map(|n| n.not_added.clone()).collect();
        assert_eq!(got, not_added, "round {round}: [{from} .. {to}] with {given:?}");
        assert!(a.lists_missed.iter().all(|n| n.not_removed.is_empty()), "round {round}");
    }
}

/// t12. A computed list (a slice of computed figures) whose members read the recorded list: told once on the figure above; and the same when a
/// member has no value and the figure catches Absent (the fallback rests on the members asked before it).
#[test]
fn t12_a_computed_list_whose_members_read_the_recorded_list() {
    let w = world();
    let e = w.engine();
    let o = Overrides::new().value(r2(&w).0, r2(&w).1);
    let a = ask(&e, &w, LISTED, &[], &o);
    assert_eq!(val(&a), "306", "three parts of 100 and 1 + 2 + 3: the value is what it was");
    assert_eq!(
        told(&a),
        vec![(vec![taking(&w, "2026-02-15", 2)], vec![])],
        "told once, though three members read the list"
    );
    let x = ask(&e, &w, LISTED_X, &[], &o);
    assert_eq!(val(&x), "9", "the fallback");
    assert_eq!(
        told(&x),
        vec![(vec![taking(&w, "2026-02-15", 2)], vec![])],
        "the fallback rests on the members asked before the fault"
    );
}
