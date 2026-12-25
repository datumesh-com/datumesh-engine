//! Guard: a total is never below what was stored before the question was asked, while one thread stores members and two
//! read, and a stale total does not stay once the writer stops. Written from tests/stale_total_071.rs of
//! the production tag (which found low reads in 0.7.1 and 0.8.1: nothing was asserted there). Modes: told with a memo,
//! told with no memo, another writer (not told) with no memo. Five rounds each, about 10 seconds.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use common::*;

const TEMP: &str = "rates.example.org/temp";
const TOTAL: &str = "calc.example.net/total";
const STR: &str = r#"{"type":"string","valid":false}"#;
const MEMBERS: usize = 40;

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(TEMP, &[("region", STR), ("station", STR)]);
    w.native_fn(TOTAL, &[TEMP], &[("region", STR)], |c, i, _| {
        let region = c.args["region"].scalar().unwrap().clone();
        let ms = i.read_slice(TEMP, &pattern(&[("region", bound(region)), ("station", open())]))?;
        Ok(sum(ms.iter().map(|m| &m.input.value)))
    });
    w
}

fn tx_of(i: usize) -> String {
    format!("2024-03-10T{:02}:{:02}:00.000000Z", i / 60, i % 60)
}

/// (reads, low reads, worst shortfall, stays)
fn round(told: bool, memo0: bool) -> (usize, usize, i128, bool) {
    let w = Arc::new(world());
    let e = if told {
        w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
    } else {
        let b = w.builder();
        Arc::new((if memo0 { b.memo_capacity(0) } else { b }).build().unwrap())
    };
    let done = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicBool::new(false));
    let asof = t(20, 0);
    let cell = w.cellref(TOTAL, &[("region", text("north"))]);
    let mut readers = Vec::new();
    for _ in 0..2 {
        let (e, done, finished, asof, cell) = (e.clone(), done.clone(), finished.clone(), asof.clone(), cell.clone());
        readers.push(std::thread::spawn(move || {
            let (mut reads, mut low, mut worst) = (0usize, 0usize, 0i128);
            loop {
                let stop = finished.load(Ordering::SeqCst);
                let before = done.load(Ordering::SeqCst) as i128;
                let v = int(receipt_of(&e.get(&cell, Some(&asof)).unwrap()).value());
                reads += 1;
                if v < before {
                    low += 1;
                    worst = worst.max(before - v);
                }
                if stop {
                    break;
                }
            }
            (reads, low, worst)
        }));
    }
    let writer = {
        let (w, done, finished) = (w.clone(), done.clone(), finished.clone());
        std::thread::spawn(move || {
            for i in 0..MEMBERS {
                let c = w.cell(TEMP, &[("region", text("north")), ("station", text(&format!("s{i:03}")))]);
                w.publish(&c, "1", &tx_of(i));
                done.fetch_add(1, Ordering::SeqCst);
                std::thread::yield_now();
            }
            finished.store(true, Ordering::SeqCst);
        })
    };
    writer.join().unwrap();
    let (mut reads, mut low, mut worst) = (0, 0, 0);
    for h in readers {
        let (r, l, wst) = h.join().unwrap();
        reads += r;
        low += l;
        worst = worst.max(wst);
    }
    let stays = (0..10).any(|_| int(receipt_of(&e.get(&cell, Some(&asof)).unwrap()).value()) != MEMBERS as i128);
    (reads, low, worst, stays)
}

const ROUNDS: usize = 5;

#[test]
fn a_total_is_never_below_what_was_stored_before_the_question_and_never_stays_stale() {
    let modes = [("told, memo", true, false), ("told, no memo", true, true), ("another writer, no memo", false, true)];
    for (name, told, memo0) in modes {
        let (mut reads, mut low, mut worst, mut stays) = (0, 0, 0, 0);
        for _ in 0..ROUNDS {
            let (r, l, w, s) = round(told, memo0);
            reads += r;
            low += l;
            worst = worst.max(w);
            stays += s as usize;
        }
        assert_eq!(low, 0, "{name}: {low} of {reads} reads below what was stored before the question (worst {worst})");
        assert_eq!(stays, 0, "{name}: the stale total stayed after the writer stopped in {stays} of {ROUNDS} rounds");
    }
}
