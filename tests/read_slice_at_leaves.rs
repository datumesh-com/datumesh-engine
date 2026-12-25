//! Engine, `Inputs::read_slice_at`: a row leaves the given list and its own total now fails (class layer; tests first, the
//! test writer's; does not compile until the method exists; PostgreSQL only). The balance (the sum of total over the keys of
//! a stored slice) is asked once, so that it is stored and memoised. Then the row leaves the list (the spec-vector withdrawal
//! of USD's rate, which lists the rows) and total(USD) is made to fail. The balance must be the right figure over the rows
//! left, never an error. Four ways to fail:
//!   a. a fault other than absent (total divides by a stored value that is now 0);
//!   b. an engine error: a stored input of the row under a licence total may not read (`Unlicensed`);
//!   c. total with no value (its input withdrawn); it needs the withdrawable cell, so the row leaves by a flag instead;
//!   d. total so costly that it alone runs out of fuel (the engine has a work limit; the balance without it does not).
//! Each on two paths: from memory (the same engine, told) and from the store (a new engine on the same store); also with a
//! body where one given list chooses another. The reverse: the same failures of a row that is still IN the list: a and c: the
//! balance is the fault Absent; b and d: the same error a slice by extent gives (compared by its kind, not the cell it names).
//! Also: the balance's receipt hash is unchanged when nothing moved, after a restart, and when a member was corrected to the
//! same value.
//!
//! Cannot be built with the fixtures, said plainly: a withdrawal of any cell but the spec vector's USD rate (the core cannot sign
//! withdrawals), so "net of R withdrawn" is that cell: the rows are the quotes GBP, JPY, USD, and the list is the stored slice
//! of fx_rate(EUR, 15 March, quote: *). A stored value "of another type than its function's" is refused when stored, so b uses
//! the licence only.

mod common;

use common::*;
use datumesh_core::{Args, Fault};
use datumesh_engine::{Answer, Engine, EngineError, ManifestPolicy, Overrides};

#[path = "kept_lists_support/mod.rs"]
mod kept_support;
use kept_support::{AFTER, D15, FXR};

const VALF: &str = "rates.example.org/valf";
const DIVF: &str = "rates.example.org/divf";
const FLAGF: &str = "rates.example.org/flagf";
const TOTAL: &str = "calc.example.net/total";
const TOTALC: &str = "calc.example.net/totalc";
const FLAGC: &str = "calc.example.net/flagc";
const BAL: &str = "calc.example.net/bal";
const BAL2: &str = "calc.example.net/bal2";
const BALC: &str = "calc.example.net/balc";
const FULL: &str = "calc.example.net/fullb";
const FULLC: &str = "calc.example.net/fullc";
const STR: &str = r#"{"type":"string","valid":false}"#;
const QEXT: &str = r#"{"extent":["GBP","JPY","USD"],"type":"string","valid":false}"#;
const R1: &str = "https://rates.example.org/licences/restricted";
const WORK: u64 = 100_000;

fn qs() -> datumesh_engine::SlicePattern {
    pattern(&[("q", open())])
}

fn qcells(ms: &[datumesh_engine::Member], key: &str) -> Vec<Args> {
    ms.iter().map(|m| args(&[("q", m.args[key].scalar().unwrap().clone())])).collect()
}

fn fx_listing() -> datumesh_engine::SlicePattern {
    pattern(&[("base", bound(text("EUR"))), ("date", bound(date(D15))), ("quote", open())])
}

/// valf(q), divf(q), flagf(q) stored (q: GBP, JPY, USD); the vector's fx_rate lists the rows; total(q) = 2 * valf(q) / divf(q)
/// (a fault when divf is 0; 1,000,000 units of work when valf is 999); totalc(q) = 2 * fx_rate(q); flagc(q) = flagf(q);
/// bal(k) = total at the keys of the fx_rate slice + k; bal2(k) = total at the keys of the fx_rate slice that flagc (read
/// at those keys) says are above 0, + k; balc(k) = totalc at the keys of flagf that are above 0, + k; fullb(k) and fullc(k)
/// are the same sums by extent.
fn world() -> kept_support::Fx {
    let mut x = kept_support::fx_world();
    for f in [VALF, DIVF, FLAGF] {
        x.w.stored_fn(f, &[("q", STR)]);
    }
    let rate = |q: datumesh_core::Scalar| args(&[("base", text("EUR")), ("date", date(D15)), ("quote", q)]);
    x.w.native_fn(TOTAL, &[VALF, DIVF], &[("q", QEXT)], |c, i, b| {
        let q = c.args["q"].scalar().unwrap().clone();
        let d = int(&i.read(DIVF, &args(&[("q", q.clone())]))?);
        if d == 0 {
            return Err(datumesh_engine::EvalError::Fault(Fault::DivZero));
        }
        let v = int(&i.read(VALF, &args(&[("q", q)]))?);
        if v == 999 {
            b.charge(1_000_000)?;
        }
        Ok(num(&(2 * v / d).to_string()))
    });
    x.w.native_fn(TOTALC, &[FXR], &[("q", QEXT)], move |c, i, _| {
        let r = i.read(FXR, &rate(c.args["q"].scalar().unwrap().clone()))?;
        Ok(add(&r, &r))
    });
    x.w.native_fn(FLAGC, &[FLAGF], &[("q", QEXT)], |c, i, _| {
        i.read(FLAGF, &args(&[("q", c.args["q"].scalar().unwrap().clone())]))
    });
    let k_of = |c: &datumesh_core::Cell| c.args["k"].scalar().unwrap().clone();
    x.w.native_fn(BAL, &[FXR, TOTAL], &[("k", number_arg())], move |c, i, _| {
        let keys = i.read_slice(FXR, &fx_listing())?;
        let ms = i.read_slice_at(TOTAL, &qs(), &qcells(&keys, "quote"))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    x.w.native_fn(BAL2, &[FXR, FLAGC, TOTAL], &[("k", number_arg())], move |c, i, _| {
        let keys = i.read_slice(FXR, &fx_listing())?;
        let flags = i.read_slice_at(FLAGC, &qs(), &qcells(&keys, "quote"))?;
        let chosen: Vec<_> = flags.into_iter().filter(|m| int(&m.input.value) > 0).collect();
        let ms = i.read_slice_at(TOTAL, &qs(), &qcells(&chosen, "q"))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    x.w.native_fn(BALC, &[FLAGF, TOTALC], &[("k", number_arg())], move |c, i, _| {
        let flags = i.read_slice(FLAGF, &qs())?;
        let chosen: Vec<_> = flags.into_iter().filter(|m| int(&m.input.value) > 0).collect();
        let ms = i.read_slice_at(TOTALC, &qs(), &qcells(&chosen, "q"))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    x.w.native_fn(FULL, &[TOTAL], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(TOTAL, &qs())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    x.w.native_fn(FULLC, &[TOTALC], &[("k", number_arg())], move |c, i, _| {
        let ms = i.read_slice(TOTALC, &qs())?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), &k_of(c)))
    });
    let (vals, tx) = ([("GBP", 10), ("JPY", 20), ("USD", 30)], "2024-03-16T10:00:00.000000Z");
    for (q, v) in vals {
        for (f, value) in [(VALF, v), (DIVF, 1), (FLAGF, 1)] {
            sput(&x, f, q, &value.to_string(), tx, "CC-BY-4.0");
        }
    }
    x
}

fn tx(n: u32) -> String {
    format!("2024-03-17T00:00:{n:02}.000000Z")
}

/// A stored version of `f(q)` signed with the vector's key (the key document of rates.example.org in this world is the
/// vector's, not the fixtures' own), stored and told to the world's engines.
fn sput(x: &kept_support::Fx, f: &str, q: &str, v: &str, tx: &str, licence: &str) {
    let cell = x.w.cell(f, &[("q", text(q))]);
    let r = datumesh_core::ReceiptBuilder::new()
        .cell(cell.clone())
        .value(num(v))
        .valid(Args::new())
        .asof(tx)
        .tx(tx)
        .issued(tx)
        .publisher(x.base.publisher())
        .signer_host(x.base.signer_host())
        .licence(licence)
        .summary(format!("A value of {f}."))
        .sign(&x.key)
        .unwrap();
    let h = x.w.store.put_receipt(&receipt_json(&r)).unwrap();
    x.w.store.put_version(&cell.id(), tx, &h).unwrap();
    x.w.notify(&cell.id());
}

fn put(x: &kept_support::Fx, f: &str, q: &str, v: i64, n: u32) {
    sput(x, f, q, &v.to_string(), &tx(n), "CC-BY-4.0");
}

fn engine(w: &World) -> std::sync::Arc<Engine> {
    let e = w.engine_with(|b| b.work_limit(WORK));
    e.memo_known_through(w.store.seq_horizon().unwrap());
    e
}

fn catch_up(e: &Engine, w: &World) {
    e.memo_known_through(w.store.seq_horizon().unwrap());
}

fn ask(e: &Engine, w: &World, f: &str, k: i64) -> Result<Answer, EngineError> {
    e.get(&w.cellref(f, &[("k", num(&k.to_string()))]), Some(AFTER))
}

fn value(e: &Engine, w: &World, f: &str, k: i64) -> i64 {
    int(receipt_of(&ask(e, w, f, k).unwrap()).value()) as i64
}

/// What an answer is, without the cell it names.
fn kind(r: Result<Answer, EngineError>) -> String {
    match r {
        Ok(a @ Answer::Receipt(_)) => format!("value {}", receipt_of(&a).value().lexical()),
        Ok(other) => format!("{other:?}"),
        Err(EngineError::Unlicensed { reason, .. }) => format!("Unlicensed {reason:?}"),
        Err(e) => format!("{e:?}").split(['{', '(']).next().unwrap_or("").trim().to_string(),
    }
}

#[derive(Clone, Copy, Debug)]
enum Fail {
    DivZero,
    Unlicensed,
    Costly,
}

fn make_fail(x: &kept_support::Fx, fail: Fail) {
    match fail {
        Fail::DivZero => put(x, DIVF, "USD", 0, 1),
        Fail::Unlicensed => {
            sput(x, DIVF, "USD", "1", &tx(1), R1);
        }
        Fail::Costly => put(x, VALF, "USD", 999, 1),
    }
}

const BODIES: [&str; 2] = [BAL, BAL2];
const FAILS: [Fail; 3] = [Fail::DivZero, Fail::Unlicensed, Fail::Costly];

/// Forward, a, b, d: the row (USD) leaves the list (its listing cell is withdrawn) and its own total fails: the balance is
/// the right figure over the rows left (GBP 20 + JPY 40 + k), never an error; from memory (the same engine) and from the store
/// (a new engine).
#[test]
fn a_row_that_leaves_the_list_and_whose_total_fails_does_not_fail_the_balance() {
    for body in BODIES {
        for fail in FAILS {
            let x = world();
            let w = &x.w;
            let e = engine(w);
            assert_eq!(value(&e, w, body, 1), 20 + 40 + 60 + 1, "{body} {fail:?}: the first balance, all three rows");
            x.withdraw();
            make_fail(&x, fail);
            catch_up(&e, w);
            assert_eq!(value(&e, w, body, 1), 20 + 40 + 1, "{body} {fail:?}: the same cell again, from memory");
            assert_eq!(value(&e, w, body, 2), 20 + 40 + 2, "{body} {fail:?}: a new cell, from memory");
            let fresh = engine(w);
            assert_eq!(value(&fresh, w, body, 1), 20 + 40 + 1, "{body} {fail:?}: from the store, a new engine");
            assert_eq!(value(&fresh, w, body, 3), 20 + 40 + 3, "{body} {fail:?}: a new cell, a new engine");
        }
    }
}

/// Forward c: total has no value (the cell it reads is withdrawn), and the row leaves the list by its flag.
#[test]
fn a_row_whose_total_has_no_value_and_who_left_by_its_flag_does_not_fail_the_balance() {
    let x = world();
    let w = &x.w;
    let e = engine(w);
    let rates = 2 * (85 + 16000 + 100);
    assert_eq!(value(&e, w, BALC, 1), rates + 1);
    x.withdraw();
    put(&x, FLAGF, "USD", 0, 1);
    catch_up(&e, w);
    assert_eq!(value(&e, w, BALC, 1), 2 * (85 + 16000) + 1, "from memory");
    let fresh = engine(w);
    assert_eq!(value(&fresh, w, BALC, 2), 2 * (85 + 16000) + 2, "from the store");
}

/// The reverse: the same failures of a row that is still IN the list. a and c: the balance is the fault Absent; b and d: the
/// same error a slice by extent gives.
#[test]
fn a_row_that_stays_in_the_list_and_fails_fails_the_balance_as_a_slice_by_extent_does() {
    for body in BODIES {
        for fail in FAILS {
            let x = world();
            let w = &x.w;
            let e = engine(w);
            assert_eq!(value(&e, w, body, 1), 20 + 40 + 60 + 1);
            make_fail(&x, fail);
            catch_up(&e, w);
            let by_extent = kind(ask(&engine(w), w, FULL, 1));
            for (path, engine) in [("memory", e.clone()), ("store", self::engine(w))] {
                let got = kind(ask(&engine, w, body, 2));
                match fail {
                    Fail::DivZero => assert_eq!(
                        got,
                        format!("{:?}", Answer::NotCovered { fault: Some(Fault::Absent) }),
                        "{body} {fail:?} {path}"
                    ),
                    _ => assert_eq!(got, by_extent, "{body} {fail:?} {path}: the error a slice by extent gives"),
                }
            }
        }
    }
}

/// The reverse, c: total has no value (its input withdrawn) and the row still in the list by its flag: Absent.
#[test]
fn a_row_with_no_total_that_stays_in_the_list_makes_the_balance_absent() {
    let x = world();
    let w = &x.w;
    let e = engine(w);
    assert_eq!(value(&e, w, BALC, 1), 2 * (85 + 16000 + 100) + 1);
    x.withdraw();
    catch_up(&e, w);
    for engine in [e.clone(), engine(w)] {
        let got = ask(&engine, w, BALC, 2).unwrap();
        assert!(matches!(got, Answer::NotCovered { fault: Some(Fault::Absent) }), "{got:?}");
    }
}

/// The balance's receipt hash is unchanged when nothing moved, after a restart, and when a member was corrected to the same
/// value.
#[test]
fn the_balances_receipt_hash_is_unchanged_when_nothing_moved_after_a_restart_and_after_a_correction_to_the_same_value()
{
    let x = world();
    let w = &x.w;
    let e = engine(w);
    let h = receipt_of(&ask(&e, w, BAL, 1).unwrap()).hash().to_string();
    assert_eq!(receipt_of(&ask(&e, w, BAL, 1).unwrap()).hash(), h, "nothing moved");
    assert_eq!(receipt_of(&ask(&engine(w), w, BAL, 1).unwrap()).hash(), h, "after a restart");
    put(&x, VALF, "GBP", 10, 1); // the same value again, a later version
    catch_up(&e, w);
    assert_eq!(
        receipt_of(&ask(&e, w, BAL, 1).unwrap()).hash(),
        h,
        "a member corrected to the same value, the same engine"
    );
    assert_eq!(receipt_of(&ask(&engine(w), w, BAL, 1).unwrap()).hash(), h, "and a new engine");
    // The control: a member corrected to another value moves it.
    put(&x, VALF, "GBP", 11, 2);
    catch_up(&e, w);
    assert_ne!(receipt_of(&ask(&e, w, BAL, 1).unwrap()).hash(), h);
}

fn engine_with_policy(w: &World, policy: ManifestPolicy) -> std::sync::Arc<Engine> {
    let e = w.engine_with(|b| b.work_limit(WORK).manifests(policy));
    e.memo_known_through(w.store.seq_horizon().unwrap());
    e
}

/// The balance reads total at a list that is exactly its extent (the keys of the stored slice, all three rows); stored; then a
/// new engine on the same store; USD leaves the list and its own total now ends in an engine error (b, Unlicensed; d, too
/// costly): the balance is the figure over GBP and JPY, not that error; also as a plain what-if after the restart (the row is
/// looked up separately there); with `ManifestPolicy::Store` and `MemberSetOnly`.
#[test]
fn a_list_equal_to_the_extent_whose_row_leaves_and_ends_in_an_engine_error_is_not_an_error() {
    for policy in [ManifestPolicy::Store, ManifestPolicy::MemberSetOnly] {
        for fail in [Fail::Unlicensed, Fail::Costly] {
            let x = world();
            let w = &x.w;
            let e = engine_with_policy(w, policy);
            assert_eq!(value(&e, w, BAL, 1), 20 + 40 + 60 + 1, "{policy:?} {fail:?}: the list is the extent");
            x.withdraw();
            make_fail(&x, fail);
            let fresh = engine_with_policy(w, policy);
            assert_eq!(value(&fresh, w, BAL, 1), 20 + 40 + 1, "{policy:?} {fail:?}: a new engine on the store");
            let again = engine_with_policy(w, policy);
            let over = Overrides::new().value(w.cellref(VALF, &[("q", text("GBP"))]), num("50"));
            let s = again
                .whatif(&w.cellref(BAL, &[("k", num("2"))]), Some(AFTER), &over, None)
                .unwrap_or_else(|e| panic!("{policy:?} {fail:?}: a what-if after the restart is not an error: {e:?}"));
            assert_eq!(int(&s.value) as i64, 100 + 40 + 2, "{policy:?} {fail:?}: the what-if figure");
        }
    }
}

/// The member-set row of a slice read at given cells has `seen_seq` 1; one read by its extent keeps 0. Two different member
/// sets: the extent read first (all three rows: 0), then USD leaves and the given list {GBP, JPY} is read (1). (The row is
/// written once per entry: the same member set read by its extent first would stay 0, a known remainder, not tested.)
#[test]
fn a_given_list_has_seen_seq_1_and_an_extent_list_keeps_0() {
    for policy in [ManifestPolicy::Store, ManifestPolicy::MemberSetOnly] {
        let x = world();
        let w = &x.w;
        let e = engine_with_policy(w, policy);
        let total_fn = w.cell(TOTAL, &[("q", text("GBP"))]).fn_hash;
        let row_of_total = |r: &datumesh_core::Receipt| {
            let found: Vec<_> = r
                .inputs()
                .iter()
                .filter(|i| i.starts_with("slice:"))
                .filter_map(|i| w.store.member_set(i).unwrap())
                .filter(|row| row.fn_hash == total_fn)
                .collect();
            assert_eq!(found.len(), 1, "{policy:?}: one member-set row of total in {:?}", r.inputs());
            found.into_iter().next().unwrap()
        };
        let by_extent = receipt_of(&ask(&e, w, FULL, 1).unwrap());
        let y = row_of_total(&by_extent);
        assert_eq!((y.members, y.seen_seq), (3, 0), "{policy:?}: read by its extent keeps 0");
        x.withdraw();
        catch_up(&e, w);
        let given = receipt_of(&ask(&e, w, BAL, 1).unwrap());
        let g = row_of_total(&given);
        assert_eq!(g.members, 2, "{policy:?}: the other member set");
        assert_eq!(g.seen_seq, 1, "{policy:?}: read at given cells: 1");
        assert_ne!(g.entry, y.entry);
    }
}
