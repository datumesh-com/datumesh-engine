//! Engine speed repair, memory bound (track 1, 25 Dec; planner's requirement after experiments'
//! QUESTION-for-build-8: one long `datumesh mcp` process grew to 5.6 GB over about 2,900 questions).
//! What the engine keeps (answers and lists) has a limit, by its own estimate, and the process's real memory shows it.
//!
//! API ASSUMED (provisional names; two additions):
//!
//! ```text
//! EngineBuilder::cache_bytes(self, bytes: usize) -> Self
//!     // at most `bytes` of answers and kept lists, by the engine's own estimate, together with the existing
//!     // entry count (memo_capacity); usize::MAX means no byte bound. Planner's default: 256 MB.
//! MemoStats::bytes: usize
//!     // the estimate, as `Engine::memo_stats()` reports it; never above the bound after a request returns.
//! ```
//!
//! Not compiled yet: it needs both names. The comparison engine is built with `cache_bytes(usize::MAX)`.
//! Written by the test writer; the scenarios of tests/kept_lists_support are reused (`world`, `totalk`).

mod common;
#[path = "kept_lists_support/mod.rs"]
mod support;

use std::sync::Arc;

use common::*;
use datumesh_engine::{Engine, EngineBuilder};
use support::*;

const PART: &str = "calc.example.net/part";
const GRP: &str = "calc.example.net/grp";
/// The large list of the ignored forms; the ordinary tests use SMALL.
const MEMBERS: usize = 2000;
const SMALL: usize = 300;
const EXT: &str = r#"{"extent":["1","2","3","4","5","6","7","8","9","10","11","12","13","14","15","16","17","18","19","20"],"type":"number","unit":"1","valid":false}"#;

/// The list `north` of MEMBERS stored members; part(g, n) = g * n over n in 1..=20; grp(g) = the sum of the slice
/// part(g, *) (a computed slice of its own for each g); totalk(north, k) = the list's sum + k.
fn world_of(members: usize) -> World {
    let mut w = world();
    w.native_fn(PART, &[], &[("g", number_arg()), ("n", EXT)], |c, _, _| {
        Ok(num(&(int(c.args["g"].scalar().unwrap()) * int(c.args["n"].scalar().unwrap())).to_string()))
    });
    w.native_fn(GRP, &[PART], &[("g", number_arg())], |c, i, _| {
        let g = c.args["g"].scalar().unwrap().clone();
        let ms = i.read_slice(PART, &pattern(&[("g", bound(g)), ("n", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    for i in 0..members {
        w.publish(&temp(&w, "north", &format!("s{i:05}")), &(i % 97).to_string(), &t(10, (i % 20) as u32));
    }
    w
}

fn grp(w: &World, g: i32) -> datumesh_core::CellRef {
    w.cellref(GRP, &[("g", num(&g.to_string()))])
}

fn bounded(bytes: usize) -> impl FnOnce(EngineBuilder) -> EngineBuilder {
    move |b| b.cache_bytes(bytes)
}

/// The cells of one question number: a list reader and a computed-slice reader, alternately.
fn question(w: &World, i: i32) -> datumesh_core::CellRef {
    if i % 2 == 0 {
        totalk(w, "north", i)
    } else {
        grp(w, i)
    }
}

fn value_and_hash(e: &Engine, c: &datumesh_core::CellRef) -> (String, String) {
    let r = receipt_of(&e.get(c, Some(&t20())).unwrap());
    (r.value().lexical().to_string(), r.hash().to_string())
}

/// Many different computed cells over the same list, each also over a computed slice of its own, under a bound: the
/// reported bytes never pass the bound after a request; the answers (value and receipt hash) are those of an engine
/// with no bound; and the test does press on the bound (the unbounded engine's estimate passes it many times over).
///
/// The bound is measured, not guessed: an unbounded engine in a world of its own answers the first two questions (one
/// list reader, one computed-slice reader), and `factor` times what it then holds is the bound, so that one or two
/// lists and some answers fit.
fn bound_holds(members: usize, factor: usize, questions: i32, presses: usize) {
    let probe = world_of(members);
    let ep = engine(&probe, true, false, bounded(usize::MAX));
    for i in 1..=2 {
        let _ = value_and_hash(&ep, &question(&probe, i));
    }
    let bound = factor * ep.memo_stats().bytes;
    assert!(bound > 0, "the estimate counts something after two questions");
    let (a, b) = (world_of(members), world_of(members));
    let (ea, eb) = (engine(&a, true, false, bounded(bound)), engine(&b, true, false, bounded(usize::MAX)));
    let mut peak = 0;
    for i in 1..=questions {
        let got = value_and_hash(&ea, &question(&a, i));
        peak = peak.max(ea.memo_stats().bytes);
        assert!(ea.memo_stats().bytes <= bound, "question {i}: {} bytes over the bound {bound}", ea.memo_stats().bytes);
        assert_eq!(got, value_and_hash(&eb, &question(&b, i)), "question {i}");
    }
    assert!(peak > 0, "something was kept under the bound {bound}: peak {peak}");
    let held = eb.memo_stats().bytes;
    assert!(held > presses * bound, "the unbounded engine holds {held}, not over {presses} times the bound {bound}");
    // Asked again, after the bound dropped answers: still the same.
    for i in (1..=questions).step_by(37) {
        assert_eq!(value_and_hash(&ea, &question(&a, i)), value_and_hash(&eb, &question(&b, i)), "again, question {i}");
    }
}

/// The ordinary form: 300 cells over a list of 300 members, a bound of twice what two questions hold, which the
/// unbounded engine passes at least 4 times over by the end.
#[test]
fn the_reported_bytes_never_pass_the_bound_and_the_answers_do_not_change() {
    bound_holds(SMALL, 2, 300, 4);
}

/// The large form: 3,000 cells over a 2,000-member list under twice what two questions hold. Slow (every question reads the list again).
#[test]
#[ignore = "3,000 cells over 2,000 members: many minutes; run on request"]
fn the_reported_bytes_never_pass_the_bound_large() {
    bound_holds(MEMBERS, 2, 3000, 4);
}

/// A list too large to keep under the bound (300 members against 64 KB, once the list's estimate is over it) is still read and answered, right, and
/// nothing over the bound is held after the request.
#[test]
fn a_cell_too_large_to_keep_is_still_answered() {
    const TINY: usize = 64 * 1024;
    let (a, b) = (world_of(SMALL), world_of(SMALL));
    let (ea, eb) = (engine(&a, true, false, bounded(TINY)), engine(&b, true, false, bounded(usize::MAX)));
    for i in [2, 4, 6, 1, 3, 2] {
        assert_eq!(value_and_hash(&ea, &question(&a, i)), value_and_hash(&eb, &question(&b, i)), "question {i}");
        assert!(ea.memo_stats().bytes <= TINY, "{} over {TINY}", ea.memo_stats().bytes);
    }
    // And the list, bigger than the whole bound, in a bound of 0 bytes: nothing kept, answers right.
    let c = world_of(SMALL);
    let ec = engine(&c, true, false, bounded(0));
    assert_eq!(value_and_hash(&ec, &question(&c, 2)), value_and_hash(&eb, &question(&b, 2)));
    assert_eq!(ec.memo_stats().bytes, 0);
}

// ---- the process's own memory ---------------------------------------------------------------------------------------

fn rss_anon_kb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("RssAnon:")).expect("RssAnon in /proc/self/status");
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// The child: `KM_N` questions; RssAnon read at question 100, 300, 600, 900, 1,200 (and `KM_FROM`, `KM_N`).
fn child() {
    let n: i32 = std::env::var("KM_N").unwrap().parse().unwrap();
    let from: i32 = std::env::var("KM_FROM").unwrap().parse().unwrap();
    let w = world_of(SMALL);
    let e: Arc<Engine> = engine(&w, true, false, bounded(16 << 20));
    let marks = [100, 300, 600, 900, 1200, from, n];
    let mut readings = Vec::new();
    for i in 1..=n {
        let _ = value_and_hash(&e, &question(&w, i));
        if marks.contains(&i) {
            readings.push(format!("{i}:{}", rss_anon_kb()));
        }
    }
    println!("KM_RSSANON_KB={},{}", readings.join(" "), e.memo_stats().bytes);
}

/// Runs `questions` in a child process (this binary again; no other test shares its memory) and returns the readings
/// (question, RssAnon kB) and the engine's own estimate at the end.
fn measure(name: &str, questions: i32, from: i32) -> (Vec<(i32, u64)>, usize) {
    if std::env::var_os("KM_CHILD").is_some() {
        child();
        return (Vec::new(), 0);
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1", "--include-ignored"])
        .env("KM_CHILD", "1")
        .env("KM_N", questions.to_string())
        .env("KM_FROM", from.to_string())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the child\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    // The harness prints "test <name> ... " with no line end, so the child's text can follow it on the same line.
    let line = stdout.lines().find_map(|l| l.split_once("KM_RSSANON_KB=").map(|p| p.1));
    let line = line.expect("the child's measurement");
    let (readings, bytes) = line.rsplit_once(',').unwrap();
    let mut r: Vec<(i32, u64)> = readings
        .split_whitespace()
        .map(|p| {
            let (q, kb) = p.split_once(':').unwrap();
            (q.parse().unwrap(), kb.parse().unwrap())
        })
        .collect();
    r.sort();
    r.dedup();
    (r, bytes.trim().parse().unwrap())
}

/// Why the margin: under `cache_bytes(16 MB)` what the engine keeps is at most 16 MB by its estimate, so from question
/// `from` on (kept data may still fill up) the process's anonymous memory can grow by about that much plus allocator
/// slack and transient request memory, not more. The margin is 4 times the bound (64 MB), 8 times more than any
/// noise seen in these tests' processes; a leak of the size experiments saw (about 1.9 MB a question) or even 26 kB
/// a question over 2,500 questions passes it. The absolute limit (512 MB) is the planner's 1 GB with the test
/// world's own share (PostgreSQL client, a 2,000-member list) taken off.
const MARGIN_KB: u64 = 64 * 1024;
const ABSOLUTE_KB: u64 = 512 * 1024;

fn check(name: &str, questions: i32, from: i32) {
    let (readings, bytes) = measure(name, questions, from);
    if std::env::var_os("KM_CHILD").is_some() {
        return;
    }
    // RssAnon also holds the store client's buffers and the allocator's own growth and fragmentation, which settle
    // in the first few hundred questions: the growth is taken from question `from`, and every reading is shown.
    let shown = format!("readings (question, RssAnon kB): {readings:?}; the engine's own estimate at the end: {bytes}");
    let at = |q: i32| {
        readings.iter().find(|r| r.0 == q).map(|r| r.1).unwrap_or_else(|| panic!("no reading at {q}: {shown}"))
    };
    let (a, b) = (at(from), at(questions));
    assert!(b < a + MARGIN_KB, "RssAnon grew from {a} kB (question {from}) to {b} kB (question {questions}): {shown}");
    assert!(b < ABSOLUTE_KB, "RssAnon {b} kB after {questions} questions: over {ABSOLUTE_KB} kB: {shown}");
}

/// In the ordinary suite: 1,200 questions, the growth from question 300.
#[test]
fn memory_stays_flat_over_1200_questions() {
    check("memory_stays_flat_over_1200_questions", 1200, 300);
}

/// The planner's measure: the growth from question 500 to question 3,000. Slow (3,000 requests with writes).
#[test]
#[ignore = "3,000 questions: run on request"]
fn memory_stays_flat_between_question_500_and_3000() {
    check("memory_stays_flat_between_question_500_and_3000", 3000, 500);
}
