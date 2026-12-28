//! Engine, the moved checks written together (BRIEF-moved-checks-together.md, repair C; track 1, 25 Dec; test writer's). The change:
//! a figure proved again no longer moves its check by a commit of its own; the request collects the moves and writes them at its end,
//! 256 at a time. No source exists yet; not compiled or run when written. PostgreSQL only, as every engine test (the store trait is sealed:
//! there is no wrapper store here; statements are counted on the wire (common/wire.rs), failures and delays are made by triggers on the
//! database, and the other engine of a race is another thread with its own `Engine` on the same database).
//!
//! 1. What was PROVED, never what is true at the write: (a) a version recorded between the proof and the write stays above the check;
//!    (b) two engines proving at once, then a change: the figures equal an empty store's; (c) a row whose mark was spoiled in between is
//!    not trusted again by the late move; (d) a version signed ahead moves no check.
//! 2. Nothing else changes: the figures after a change equal those of an empty store; the checks keep their lineage. (A true before and
//!    after needs a store that says `Unsupported` to `record_checked_many`; the engine's tests cannot make one: the store's own tests can.)
//! 3. Broken off before the write: the store fails at the first, and at the second of two, statements that move checks.
//! 4. Commits: 12 months x 37 accounts, one row moved to another account, a fresh engine: a handful of statements move checks.
//! 5. Members of a proved list are not opened again: the receipt reads grow with the list, not with the list times the accounts.
//!    (The engine needs a SMALL memory for receipts for this to show: there is no switch for it today, so it is asked of the list's size: see
//!    the note at the test.)
//!
//! Part 0, the kept figure over a new input, waits for the coordinator's word and is not here.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::wire::{matching, Wire};
use common::*;
use datumesh_core::CellRef;
use datumesh_engine::Engine;

const ROW: &str = "rates.example.org/row";
const F: &str = "calc.example.net/f";
/// 12 months x 25 accounts = 312 figures: one question still needs two batches of 256.
const GRID_ACCOUNTS: i64 = 25;
const ALL: &str = "calc.example.net/all";
const YEAR: &str = "calc.example.net/year";
const BAL: &str = "calc.example.net/bal";
const M: &str = "calc.example.net/member";
const ACCTOP: &str = "calc.example.net/acctop";
const ACC: &str = "calc.example.net/acc";
const ONE: &str = r#"{"type":"number","unit":"1","valid":false}"#;
/// The statement that moves a check (store 0.8.x `record_checked`); after the change the batch's statement contains it too, or a name
/// of its own: `MOVES` is what the counting looks for, one place to change.
const MOVES: &str = "UPDATE computed_checks";

fn ext(rows: usize) -> String {
    let all: Vec<String> = (1..=rows).map(|n| format!(r#""{n}""#)).collect();
    format!(r#"{{"extent":[{}],"type":"number","unit":"1","valid":false}}"#, all.join(","))
}

/// row(a) stored, a in 0..n; f(a) = 2 * row(a).
fn accounts_world(n: usize) -> World {
    let mut w = World::new();
    w.stored_fn(ROW, &[("a", ONE)]);
    w.native_fn(F, &[ROW], &[("a", ONE)], |c, i, _| {
        let v = i.read(ROW, &args(&[("a", c.args["a"].scalar().unwrap().clone())]))?;
        Ok(add(&v, &v))
    });
    // all() = the sum of f(0..n): one question that proves every figure.
    w.native_fn(ALL, &[F], &[], move |_, i, _| {
        let mut total = num("0");
        for a in 0..n {
            total = add(&total, &i.read(F, &args(&[("a", num(&a.to_string()))]))?);
        }
        Ok(total)
    });
    for a in 0..n {
        w.publish(&w.cell(ROW, &[("a", num(&a.to_string()))]), &(a + 1).to_string(), &t(10, 0));
    }
    w
}

fn acct(w: &World, a: usize) -> CellRef {
    w.cellref(F, &[("a", num(&a.to_string()))])
}

fn row_cell(w: &World, a: usize) -> datumesh_core::Cell {
    w.cell(ROW, &[("a", num(&a.to_string()))])
}

fn ask_all(w: &World, e: &Engine, n: usize) -> Vec<Vec<u8>> {
    (0..n).map(|a| bytes_of(&e.get(&acct(w, a), None).unwrap())).collect()
}

/// The reference: a world with the same publishes and nothing held, asked by an engine on an empty store.
fn reference(n: usize, publishes: &[(usize, &str, String)]) -> Vec<Vec<u8>> {
    let w = accounts_world(n);
    for (a, v, tx) in publishes {
        w.publish(&row_cell(&w, *a), v, tx);
    }
    ask_all(&w, &w.engine(), n)
}

fn sql_i64(w: &World, sql: &str, cell: &datumesh_core::Cell) -> Option<i64> {
    w.db().client().query_one(sql, &[&cell.id()]).unwrap().get(0)
}

/// (born_seq, checked_seq) of the check of the figure's latest computed version.
fn check_of(w: &World, c: &datumesh_core::Cell) -> (i64, i64) {
    let r = w
        .db()
        .client()
        .query_one(
            "SELECT born_seq, checked_seq FROM computed_checks WHERE cell_id = $1 ORDER BY tx DESC LIMIT 1",
            &[&c.id()],
        )
        .unwrap();
    (r.get(0), r.get(1))
}

fn marks_trusted(w: &World, c: &datumesh_core::Cell) -> i64 {
    sql_i64(w, "SELECT count(*) FROM computed_checks WHERE cell_id = $1 AND mark ~ '^[2-9] '", c).unwrap()
}

/// A statement-level trigger on `computed_checks` that counts the statements and, at the `nth`, either sleeps `sleep_ms` or raises.
fn trip(w: &World, nth: i32, sleep_ms: u32, raise: bool) {
    let action = if raise {
        "RAISE EXCEPTION 'the store fails'".to_string()
    } else {
        format!("PERFORM pg_sleep({})", sleep_ms as f64 / 1000.0)
    };
    let mut c = w.db().client();
    c.batch_execute(&format!(
        "CREATE TABLE trip (n int); INSERT INTO trip VALUES (0); \
         CREATE FUNCTION trip_fn() RETURNS trigger AS $$ BEGIN UPDATE trip SET n = n + 1; \
           IF (SELECT n FROM trip) = {nth} THEN {action}; END IF; RETURN NULL; END $$ LANGUAGE plpgsql; \
         CREATE TRIGGER trip BEFORE UPDATE ON computed_checks FOR EACH STATEMENT EXECUTE FUNCTION trip_fn();"
    ))
    .unwrap();
}

fn untrip(w: &World) {
    w.db()
        .client()
        .batch_execute("DROP TRIGGER trip ON computed_checks; DROP FUNCTION trip_fn(); DROP TABLE trip;")
        .unwrap();
}

const N: usize = 30;
const NEW_TX: &str = "2024-03-12T00:00:00.000000Z";

/// Holds f(0..N): asked by one engine, stored with their checks.
fn held() -> World {
    let w = accounts_world(N);
    let e = w.engine();
    ask_all(&w, &e, N);
    e.get(&w.cellref(ALL, &[]), None).unwrap();
    w
}

// ---------------------------------------------------------------------------------------------------------------------------- 1

/// 1a. A figure is proved; before the write another engine records a new version of an input: the check holds the number taken before the
/// proof, below the new version, and the next fresh engine gives the new figure.
#[test]
fn p1a_a_version_recorded_between_the_proof_and_the_write_stays_above_the_check() {
    let w = Arc::new(held());
    w.publish(&row_cell(&w, 7), "100", &t(11, 0));
    trip(&w, 1, 600, false);
    let prover = {
        let w = w.clone();
        std::thread::spawn(move || {
            let e = w.engine();
            ask_all(&w, &e, N);
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    w.publish(&row_cell(&w, 0), "500", NEW_TX);
    prover.join().unwrap();
    untrip(&w);
    let new_seq = sql_i64(&w, "SELECT max(seq) FROM versions WHERE cell_id = $1", &row_cell(&w, 0)).unwrap();
    let (born, checked) = check_of(&w, &w.cell(F, &[("a", num("0"))]));
    eprintln!("checks_moved: 1a: the new version is number {new_seq}; f(0) born {born}, checked {checked}");
    if born < new_seq {
        assert!(
            checked < new_seq,
            "f(0) was worked out before the new version: its check ({checked}) is below it ({new_seq})"
        );
    }
    let got = ask_all(&w, &w.engine(), N);
    let want = reference(N, &[(7, "100", t(11, 0)), (0, "500", NEW_TX.to_string())]);
    assert_eq!(got, want, "the next fresh engine gives the figures of an empty store, f(0) with the new input");
}

/// 1b. Two engines prove the same figures at once and write in either order; a change; a fresh engine: the FIGURES equal an empty store's.
#[test]
fn p1b_two_engines_proving_at_once_then_a_change() {
    let w = Arc::new(held());
    let mut publishes: Vec<(usize, &str, String)> = Vec::new();
    for round in 0..4usize {
        let day = 11 + round as u32;
        let (a, v) = (round * 3 + 1, ["11", "12", "13", "14"][round]);
        w.publish(&row_cell(&w, a), v, &t(day, 0));
        publishes.push((a, v, t(day, 0)));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let w = w.clone();
                std::thread::spawn(move || {
                    let e = w.engine();
                    ask_all(&w, &e, N)
                })
            })
            .collect();
        let answers: Vec<Vec<Vec<u8>>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(answers[0], answers[1], "round {round}: the two engines agree");
        // A change after both wrote, then a fresh engine.
        let (b, v2) = (round * 3 + 2, ["21", "22", "23", "24"][round]);
        w.publish(&row_cell(&w, b), v2, &t(day, 1));
        publishes.push((b, v2, t(day, 1)));
        let got = ask_all(&w, &w.engine(), N);
        assert_eq!(got, reference(N, &publishes), "round {round}: a fresh engine after a change equals an empty store");
    }
}

/// 1c. Between the proof and the write the row's mark is spoiled (as a program of the old kind does): the late move must not make it
/// trusted again.
#[test]
fn p1c_a_late_move_does_not_make_a_spoiled_row_trusted_again() {
    let w = Arc::new(held());
    w.publish(&row_cell(&w, 7), "100", &t(11, 0));
    trip(&w, 1, 600, false);
    let prover = {
        let w = w.clone();
        std::thread::spawn(move || {
            // ONE question: every row is read before the batch is written.
            w.engine().get(&w.cellref(ALL, &[]), None).unwrap();
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    // A session with the replica role: its UPDATE does not run the trigger, so it does not wait for the sleeping statement.
    w.db()
        .client()
        .batch_execute("SET session_replication_role = replica; UPDATE computed_checks SET mark = '1 0 1970-01-01T00:00:00.000000Z'")
        .unwrap();
    prover.join().unwrap();
    untrip(&w);
    for a in (0..N).filter(|a| *a != 7) {
        let c = w.cell(F, &[("a", num(&a.to_string()))]);
        let trusted = marks_trusted(&w, &c);
        eprintln!("checks_moved: 1c: f({a}): rows with a good mark: {trusted}");
        assert_eq!(trusted, 0, "f({a}): a spoiled mark made trusted again by a late move");
    }
    let got = ask_all(&w, &w.engine(), N);
    assert_eq!(got, reference(N, &[(7, "100", t(11, 0))]), "and the figures are right");
}

/// 1d. A version that is in the store but answers only later (signed ahead): no check is moved for the figure that rests on it. The other
/// figures rest on the same FUNCTION, so they are proved again and their checks may move (their own cells have nothing ahead): for them only
/// that the figure is right. And with the clock moved past the as-of it was signed for, f(5) and ALL asked by a fresh engine equal an empty
/// store's.
#[test]
fn p1d_a_version_signed_ahead_moves_no_check() {
    const AHEAD: &str = "2027-03-01T00:00:00.000000Z";
    let w = held();
    let c5 = w.cell(F, &[("a", num("5"))]);
    let before = check_of(&w, &c5);
    w.publish_late(&row_cell(&w, 5), "100", &t(12, 0), AHEAD);
    let got = ask_all(&w, &w.engine(), N);
    assert_eq!(check_of(&w, &c5), before, "f(5) rests on the cell signed ahead: its check did not move");
    assert_eq!(got, reference(N, &[]), "and the figures are as before");
    // The clock past the as-of: the version answers now.
    w.clock.set("2027-06-01T00:00:00.000000Z");
    let e = w.engine();
    let f5 = bytes_of(&e.get(&acct(&w, 5), None).unwrap());
    let all = receipt_of(&e.get(&w.cellref(ALL, &[]), None).unwrap());
    let r = accounts_world(N);
    r.publish_late(&row_cell(&r, 5), "100", &t(12, 0), AHEAD);
    r.clock.set("2027-06-01T00:00:00.000000Z");
    let re = r.engine();
    assert_eq!(f5, bytes_of(&re.get(&acct(&r, 5), None).unwrap()), "f(5) after the as-of equals an empty store's");
    // ALL: its value, tx, asof and licence, not its bytes: the other f(a) were signed before the clock moved in one world and after it in the other
    // (`issued` is in a receipt), so their hashes, and ALL's inputs, differ.
    let want = receipt_of(&re.get(&r.cellref(ALL, &[]), None).unwrap());
    assert_eq!(
        (all.value(), all.tx(), all.asof(), all.licence()),
        (want.value(), want.tx(), want.asof(), want.licence()),
        "and so does ALL, in value, tx, asof and licence"
    );
}

// ---------------------------------------------------------------------------------------------------------------------------- 2

/// 2. Nothing else changes: after a row to another account, an equal correction and a new member the figures equal an empty store's,
///    the checks keep their lineage, and a what-if or a read of the past moves nothing.
#[test]
fn p2_nothing_else_changes() {
    let w = held();
    let lineages = |w: &World| -> std::collections::BTreeMap<String, String> {
        w.db()
            .client()
            .query("SELECT cell_id || '|' || tx, fns::text || '|' || names::text || '|' || name_fns::text || '|' || hosts::text || '|' || input_licences::text FROM computed_checks", &[])
            .unwrap()
            .iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
            .collect()
    };
    let before = lineages(&w);
    // One row to another account.
    w.publish(&row_cell(&w, 2), "50", &t(11, 0));
    // An equal correction (the same value again).
    w.publish(&row_cell(&w, 3), "4", &t(11, 1));
    let got = ask_all(&w, &w.engine(), N);
    let want = reference(N, &[(2, "50", t(11, 0)), (3, "4", t(11, 1))]);
    assert_eq!(
        got,
        want.iter().enumerate().map(|(a, r)| if a == 3 { got[3].clone() } else { r.clone() }).collect::<Vec<_>>(),
        "the figures"
    );
    assert_eq!(
        receipt_of(&datumesh_engine::Answer::Receipt(got[3].clone())).value(),
        receipt_of(&datumesh_engine::Answer::Receipt(want[3].clone())).value()
    );
    // f(2) has a new version and a check of its own: one row more. The rows that were there keep their lineage, by cell and tx.
    let after = lineages(&w);
    for (key, lineage) in &before {
        assert_eq!(after.get(key), Some(lineage), "the check of {key} keeps its lineage");
    }
    // What-if writes nothing; a read of the past moves nothing.
    let rows_before = (w.db().count("receipts"), w.db().count("computed_versions"), w.db().count("computed_checks"));
    let checks_before: Vec<(i64, i64)> =
        (0..N).map(|a| check_of(&w, &w.cell(F, &[("a", num(&a.to_string()))]))).collect();
    let e = w.engine();
    let o = datumesh_engine::Overrides::new().value(w.cellref(ROW, &[("a", num("4"))]), num("9"));
    e.whatif(&acct(&w, 4), None, &o, None).unwrap();
    let past = w.engine_with(|b| b.store_past_reads(false));
    past.get(&acct(&w, 4), Some(&t(10, 5))).unwrap();
    assert_eq!(
        (w.db().count("receipts"), w.db().count("computed_versions"), w.db().count("computed_checks")),
        rows_before
    );
    let checks_after: Vec<(i64, i64)> =
        (0..N).map(|a| check_of(&w, &w.cell(F, &[("a", num(&a.to_string()))]))).collect();
    assert_eq!(checks_before, checks_after, "a what-if and a read of the past move no check");
}

// ---------------------------------------------------------------------------------------------------------------------------- 3

/// 3. Broken off before the write: the store fails at the first statement that moves checks, and once at the second of two (300 figures: two
///    batches of 256 or 300 statements one by one). The next question proves again and gives the same; no check goes backwards.
#[test]
fn p3_a_store_that_fails_while_moving_checks() {
    const BIG: usize = 300;
    for nth in [1, 2] {
        let w = accounts_world(BIG);
        ask_all(&w, &w.engine(), BIG);
        w.publish(&row_cell(&w, 0), "77", &t(11, 0));
        // By the table's key: a version that is added in between moves the place of the others.
        let snap = |w: &World| -> BTreeMap<(String, String, String), i64> {
            w.db()
                .client()
                .query("SELECT cell_id, tx, asof, checked_seq FROM computed_checks", &[])
                .unwrap()
                .iter()
                .map(|r| ((r.get(0), r.get(1), r.get(2)), r.get(3)))
                .collect()
        };
        let before = snap(&w);
        trip(&w, nth, 0, true);
        let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let e = w.engine();
            (0..BIG).map(|a| e.get(&acct(&w, a), None).map(|a| bytes_of(&a))).collect::<Vec<_>>()
        }));
        let answers = first.expect("the engine does not panic");
        let failed = answers.iter().filter(|r| r.is_err()).count();
        eprintln!("checks_moved: 3, failing at statement {nth}: {failed} of {BIG} questions failed");
        for r in answers.iter().flatten() {
            let _ = r;
        }
        untrip(&w);
        let after = snap(&w);
        for (row, b) in &before {
            let a = after.get(row).unwrap_or_else(|| panic!("the check of {row:?} is gone"));
            assert!(a >= b, "a check went backwards: {row:?}: {b} then {a}");
        }
        let got = ask_all(&w, &w.engine(), BIG);
        let want = reference(BIG, &[(0, "77", t(11, 0))]);
        assert_eq!(got, want, "the next question proves again and gives what an empty store gives (failing at {nth})");
    }
}

// ---------------------------------------------------------------------------------------------------------------------------- 4

/// 12 months x 37 accounts: row(m, a) stored; f(m, a) = 2 * row(m, a); bal(m) = the sum of f(m, 1..=37).
fn grid_world() -> World {
    let mut w = World::new();
    let decl = [("m", ONE), ("a", ONE)];
    w.stored_fn(ROW, &decl);
    w.native_fn(F, &[ROW], &decl, |c, i, _| {
        let v = i.read(ROW, &c.args)?;
        Ok(add(&v, &v))
    });
    w.native_fn(BAL, &[F], &[("m", ONE)], |c, i, _| {
        let mut total = num("0");
        for a in 1..=GRID_ACCOUNTS {
            total = add(
                &total,
                &i.read(F, &args(&[("m", c.args["m"].scalar().unwrap().clone()), ("a", num(&a.to_string()))]))?,
            );
        }
        Ok(total)
    });
    w.native_fn(YEAR, &[BAL], &[], |_, i, _| {
        let mut total = num("0");
        for m in 1..=12 {
            total = add(&total, &i.read(BAL, &args(&[("m", num(&m.to_string()))]))?);
        }
        Ok(total)
    });
    for m in 1..=12 {
        for a in 1..=GRID_ACCOUNTS {
            w.publish(
                &w.cell(ROW, &[("m", num(&m.to_string())), ("a", num(&a.to_string()))]),
                &(m * a).to_string(),
                &t(10, 0),
            );
        }
    }
    w
}

fn bal(w: &World, m: usize) -> CellRef {
    w.cellref(BAL, &[("m", num(&m.to_string()))])
}

/// A grid world with every figure held, one row moved to another account, and a fresh engine whose statements are counted.
fn grid_after_one_row() -> (World, Arc<Engine>, Wire) {
    let w = grid_world();
    let e = w.engine();
    e.get(&w.cellref(YEAR, &[]), None).unwrap();
    w.publish(&w.cell(ROW, &[("m", num("5")), ("a", num("3"))]), "9999", &t(11, 0));
    let wire = Wire::start(&w.db().config);
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let fresh = Arc::new(
        Engine::builder(store, MESH)
            .signing_key(key_for(MESH))
            .clock(Arc::new(w.clock.clone()))
            .runtime(Arc::new(SharedNative(w.native.clone())))
            .build()
            .unwrap(),
    );
    wire.take();
    (w, fresh, wire)
}

fn grid_reference() -> World {
    let reference = grid_world();
    reference.publish(&reference.cell(ROW, &[("m", num("5")), ("a", num("3"))]), "9999", &t(11, 0));
    reference
}

/// 4. Commits: one row moved to another account, a fresh engine. Checks are written together within ONE question, so: asked as 12
///    questions (the 12 balances), at most one statement that moves checks a question (12); asked as one question (the year figure over the
///    12 balances: 457 figures, 256 at a time), at most 3. Today one a figure (about 450).
#[test]
fn p4_a_row_moved_causes_a_handful_of_commits_not_one_a_figure() {
    let (w, fresh, wire) = grid_after_one_row();
    let got: Vec<Vec<u8>> = (1..=12).map(|m| bytes_of(&fresh.get(&bal(&w, m), None).unwrap())).collect();
    let moves = matching(&wire.take(), MOVES);
    eprintln!("checks_moved: 4, 12 questions: statements that move checks: {moves}");
    assert!(moves <= 12, "twelve questions: at most a statement each: {moves}");
    let reference = grid_reference();
    let want: Vec<Vec<u8>> =
        (1..=12).map(|m| bytes_of(&reference.engine().get(&bal(&reference, m), None).unwrap())).collect();
    assert_eq!(got, want, "the figures equal an empty store's");
    let (w, fresh, wire) = grid_after_one_row();
    let year = bytes_of(&fresh.get(&w.cellref(YEAR, &[]), None).unwrap());
    let moves = matching(&wire.take(), MOVES);
    eprintln!("checks_moved: 4, one question: statements that move checks: {moves}");
    assert!(moves <= 3, "one question over 457 figures, 256 at a time: at most 3 statements: {moves}");
    let reference = grid_reference();
    assert_eq!(
        year,
        bytes_of(&reference.engine().get(&reference.cellref(YEAR, &[]), None).unwrap()),
        "and the year equals an empty store's"
    );
}

// ---------------------------------------------------------------------------------------------------------------------------- 5

const LIST: usize = 60;
const ACCOUNTS: usize = 8;

/// member(n) = 2 * row(n) for n in 1..=60 (a list of worked-out cells); acc(a) = the sum of the slice member(n: *) + a; row(n) stored for
/// n in 1..=61 (61 is read by none).
fn list_world(accounts: i64) -> World {
    let mut w = World::new();
    w.stored_fn(ROW, &[("n", &ext(LIST + 1))]);
    w.native_fn(M, &[ROW], &[("n", &ext(LIST))], |c, i, _| {
        let v = i.read(ROW, &args(&[("n", c.args["n"].scalar().unwrap().clone())]))?;
        Ok(add(&v, &v))
    });
    w.native_fn(ACC, &[M], &[("a", ONE)], |c, i, _| {
        let ms = i.read_slice(M, &pattern(&[("n", open())]))?;
        Ok(add(&sum(ms.iter().map(|m| &m.input.value)), c.args["a"].scalar().unwrap()))
    });
    w.native_fn(ACCTOP, &[ACC], &[], move |_, i, _| {
        let mut total = num("0");
        for a in 1..=accounts {
            total = add(&total, &i.read(ACC, &args(&[("a", num(&a.to_string()))]))?);
        }
        Ok(total)
    });
    for n in 1..=LIST + 1 {
        w.publish(&w.cell(ROW, &[("n", num(&n.to_string()))]), &n.to_string(), &t(10, 0));
    }
    w
}

/// 5. Members of a proved list are not opened again: a change that touches no member (row 61, which none reads) puts the accounts in doubt;
///    proving them opens the list's receipts once, not once for each account. The engine's memory for receipts is a quarter of `cache_bytes`, so
///    `cache_bytes(2048)` makes it small (and `memo_capacity(0)` keeps the answers out); the reading is of `FROM receipts` statements.
#[test]
fn p5_the_members_of_a_proved_list_are_opened_once_not_once_for_each_account() {
    let two = p5_receipt_reads(2);
    let eight = p5_receipt_reads(ACCOUNTS as i64);
    eprintln!("checks_moved: 5: receipts opened with 2 accounts: {two}, with {ACCOUNTS}: {eight}");
    // With no memory at all the bound is 2 for each member (its own, and its row's) and at most 5 for each account.
    assert!(
        eight <= 2 * LIST + 5 * ACCOUNTS + 5,
        "the reads grow with the list ({LIST}), not with the list times the accounts ({}): {eight}",
        LIST * ACCOUNTS
    );
    // The growth: each further account adds at most 5, never the list's 60.
    assert!(eight <= two + 5 * (ACCOUNTS - 2), "{ACCOUNTS} accounts against 2: {eight} against {two}");
}

/// The receipts opened ("SELECT bytes FROM receipts WHERE hash": a receipt opened; other statements have a sub-select on receipts) when a fresh
/// engine asks one figure over `accounts` accounts, after a change that touches no member.
fn p5_receipt_reads(accounts: i64) -> usize {
    let w = list_world(accounts);
    let e = w.engine();
    e.get(&w.cellref(ACCTOP, &[]), None).unwrap();
    w.publish(&w.cell(ROW, &[("n", num(&(LIST + 1).to_string()))]), "999", &t(11, 0));
    let wire = Wire::start(&w.db().config);
    let store: Arc<dyn datumesh_store::Store + Send + Sync> = Arc::new(wire.store());
    let fresh = Arc::new(
        Engine::builder(store, MESH)
            .signing_key(key_for(MESH))
            .clock(Arc::new(w.clock.clone()))
            .runtime(Arc::new(SharedNative(w.native.clone())))
            .memo_capacity(0)
            .cache_bytes(2048)
            .build()
            .unwrap(),
    );
    wire.take();
    // ONE figure over the accounts: a proved list is remembered within one question, not between questions, when nothing is kept.
    fresh.get(&w.cellref(ACCTOP, &[]), None).unwrap();
    matching(&wire.take(), "SELECT bytes FROM receipts WHERE hash")
}

// ---------------------------------------------------------------------------------------------------------------------------- 3 (an error)

/// 3b. A question that ends in an error (the work limit used up) still writes the checks it had proved, as today: asked again and again with a
/// small work limit it gets to the end. ALL has 300 inputs and checking each costs one unit of work even when all are proved, so the change
/// is a row no f reads (index 300, as p5 does with row 61): ALL has to check all its inputs. `check_use` counts one unit BEFORE it knows whether
/// the input is answered, and looks at the input again afterwards: a proved f costs 2 units, one not yet proved 3. So ALL needs about 900 the first
/// time and 600 when all are proved; `work_limit(750)` stops the first try (about 250 proved and written) and lets the second end
/// (250 x 2 + 50 x 3 = 650): at least one stop, and the answer within a few tries.
#[test]
fn p3b_a_question_that_ends_in_an_error_still_writes_the_checks_it_proved() {
    const BIG: usize = 300;
    let w = accounts_world(BIG);
    w.engine().get(&w.cellref(ALL, &[]), None).unwrap();
    w.publish(&row_cell(&w, BIG), "77", &t(11, 0));
    let mut stops = 0;
    let mut answered = None;
    for tries in 1..=10 {
        let e = w.engine_with(|b| b.work_limit(750));
        match e.get(&w.cellref(ALL, &[]), None) {
            Ok(a) => {
                answered = Some((tries, bytes_of(&a)));
                break;
            }
            Err(datumesh_engine::EngineError::WorkExceeded { .. })
            | Err(datumesh_engine::EngineError::BudgetExceeded { .. }) => stops += 1,
            Err(other) => panic!("try {tries}: {other:?}"),
        }
    }
    eprintln!(
        "checks_moved: 3b: {stops} questions ended in an error before the answer: {:?}",
        answered.as_ref().map(|a| a.0)
    );
    let (tries, got) =
        answered.expect("asked again and again it gets to the end within ten tries: the checks it proved were written");
    assert!(
        stops >= 1 && tries <= 10,
        "the work limit stopped the first question at least once: {stops} stops, {tries} tries"
    );
    let reference = accounts_world(BIG);
    reference.publish(&row_cell(&reference, BIG), "77", &t(11, 0));
    assert_eq!(
        got,
        bytes_of(&reference.engine().get(&reference.cellref(ALL, &[]), None).unwrap()),
        "and the answer equals an empty store's"
    );
}

/// 1e. The store moves a check only if it still stands where the prover read it: a row another process moved in between is left as THAT
/// process wrote it.
#[test]
fn p1e_a_row_another_process_moved_in_between_is_left_as_it_wrote_it() {
    let w = Arc::new(held());
    w.publish(&row_cell(&w, 7), "100", &t(11, 0));
    trip(&w, 1, 600, false);
    let prover = {
        let w = w.clone();
        std::thread::spawn(move || {
            // ONE question: every row is read before the batch is written.
            w.engine().get(&w.cellref(ALL, &[]), None).unwrap();
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    let rec = "2030-01-01T00:00:00.000000Z";
    w.db()
        .client()
        .batch_execute(&format!(
            "SET session_replication_role = replica; UPDATE computed_checks SET checked_seq = 1000000, checked_recorded = '{rec}', mark = '3 1000000 {rec}'"
        ))
        .unwrap();
    prover.join().unwrap();
    untrip(&w);
    for a in (0..N).filter(|a| *a != 7) {
        let c = w.cell(F, &[("a", num(&a.to_string()))]);
        let row = w
            .db()
            .client()
            .query_one("SELECT checked_seq, checked_recorded, mark FROM computed_checks WHERE cell_id = $1 ORDER BY tx DESC LIMIT 1", &[&c.id()])
            .unwrap();
        let (seq, recorded, mark): (i64, String, String) = (row.get(0), row.get(1), row.get(2));
        assert_eq!(
            (seq, recorded.as_str(), mark.as_str()),
            (1_000_000, rec, format!("3 1000000 {rec}").as_str()),
            "f({a}): left as the other process wrote it"
        );
    }
}
