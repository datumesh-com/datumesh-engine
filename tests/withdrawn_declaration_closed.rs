//! A declaration CLOSED with `valid_to` (SPEC 9.2: an entry is never removed, it is closed; 8.5, 10.3). What was issued while it was
//! open stays entitled; nothing new may be issued after it (a standing-go test; provisional; not compiled or run when written: the
//! outcome is not known; the implementer expects all right on engine-all). Public API that v0.7.1 and v0.8.1 also have (`World`,
//! `publish_licensed`, `declare`, engines, core's `check_entitlement`; if the form of `check_entitlement` differs between the tags,
//! drop (f) there). The world of withdrawn_declaration_deep.rs: a leaf under R1, A over it, B over A, C over B, all declared for R1;
//! the key document is first recorded WITH `valid_to` = T (T later than the clock then), the clock is moved past T afterwards. An entry
//! is open while valid_from <= issued < valid_to. Each case on a fresh, a long-lived (told) and a `memo_capacity(0)` engine; every wrong
//! answer is collected and listed at the end; what each case gives is printed (`--nocapture`).
//!
//! (a) A, B and C made before T still answer after T with the SAME receipts; also just before T and at T exactly; (b) after T the leaf gets
//! a new version with ANOTHER value: A must be made again, so A, B and C are refused, never the old value (the variant with the SAME
//! value is printed, not asserted); (c) a cell never made before of the same declared function (A2, declared alike) asked after T: refused,
//! by the running engine also when it judged the same function just before T (measure: a new engine on an empty store); (d) T passes
//! while a request runs: answered (the receipt's `issued` is before T), and the next NEW cell is refused; asked again after T (memo), then
//! by a fresh engine (store): answered; (e) closed at T, a second entry from T2 > T: between T and T2 a new figure is refused, after T2 it
//! is made with `issued` at or after T2, the refusal not remembered; the old figures answer all the time; (f) every receipt answered is
//! entitled by core's `check_entitlement` (its input licences, the key document as it stands). Refused means `EngineError::Unlicensed`;
//! the reason is printed, not pinned.

mod common;

use common::*;
use datumesh_core::{check_entitlement, KeyDocument, Receipt};
use datumesh_engine::{Answer, Clock, Engine, EngineError};

const LEAF: &str = "rates.example.org/leaf";
const A: &str = "calc.example.net/fa";
const A2: &str = "calc.example.net/fa2";
const AM: &str = "calc.example.net/fam";
const B: &str = "calc.example.net/fb";
const C: &str = "calc.example.net/fc";
const R1: &str = "https://rates.example.org/licences/restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";
/// The close (later than the clock when the figures are made), the instant just before it, the second entry's start, and clocks.
const T: &str = "2026-01-01T00:10:00.000000Z";
const JUST_BEFORE_T: &str = "2026-01-01T00:09:59.999999Z";
const T2: &str = "2026-01-01T00:30:00.000000Z";
const C0: &str = "2026-01-01T00:00:00.000000Z";
const AFTER_T: &str = "2026-01-01T00:20:00.000000Z";
const AFTER_T2: &str = "2026-01-01T00:40:00.000000Z";

/// leaf = 7 under R1; fa = leaf; fb = fa + 1; fc = fb + 1; fa2 = leaf + 100 (declared alike); fam = leaf, moving the clock past T when it
/// runs.
fn world() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    w.native_fn(A, &[LEAF], &[], |_, i, _| i.read(LEAF, &args(&[])));
    w.native_fn(A2, &[LEAF], &[], |_, i, _| Ok(add(&i.read(LEAF, &args(&[]))?, &num("100"))));
    w.native_fn(B, &[A], &[], |_, i, _| Ok(add(&i.read(A, &args(&[]))?, &num("1"))));
    w.native_fn(C, &[B], &[], |_, i, _| Ok(add(&i.read(B, &args(&[]))?, &num("1"))));
    let clock = w.clock.clone();
    w.native_fn(AM, &[LEAF], &[], move |_, i, _| {
        let v = i.read(LEAF, &args(&[]))?;
        clock.set(AFTER_T);
        Ok(v)
    });
    w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(10, 0), R1);
    w.clock.set(C0);
    w
}

/// The declarations member: each function with the entries `(valid_from, valid_to)` for R1.
fn declaring(fns: &[&str], entries: &[(&str, Option<&str>)]) -> String {
    let parts: Vec<String> = fns
        .iter()
        .map(|f| {
            let es: Vec<String> = entries
                .iter()
                .map(|(from, to)| match to {
                    Some(to) => format!(r#"{{"licence":"{R1}","valid_from":"{from}","valid_to":"{to}"}}"#),
                    None => format!(r#"{{"licence":"{R1}","valid_from":"{from}"}}"#),
                })
                .collect();
            format!(r#""{f}":[{}]"#, es.join(","))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// One minute on from the world's clock (the instants of these tests are all in 2026-01-01T00:00 to 00:59).
fn tick(w: &World) -> String {
    let now = w.clock.now();
    let minute: u32 = now[14..16].parse().unwrap();
    format!("{}{:02}{}", &now[..14], minute + 1, &now[16..])
}

/// A key document recorded AFTER the figures are held, as mesh and local record one: at their clock's now (`World::declare` records in
/// 2021, always before the checks, so it would never be seen as recorded since a check). The clock moves a minute on, the document is
/// recorded at that instant, and the clock moves on again before the reads.
fn record(w: &World, host: &str, declarations: &str) {
    let at = tick(w);
    w.clock.set(&at);
    w.store.put_namespace(host, &key_doc_with(host, &key_for(host), declarations), &at).unwrap();
    w.clock.set(&tick(w));
}

const FNS: [&str; 5] = [A, A2, AM, B, C];

#[derive(Clone, Copy, Debug)]
enum Kind {
    Fresh,
    LongLived,
    LongLivedMemo0,
}

const KINDS: [Kind; 3] = [Kind::Fresh, Kind::LongLived, Kind::LongLivedMemo0];

fn engine(w: &World, memo0: bool) -> std::sync::Arc<Engine> {
    w.engine_with(|b| if memo0 { b.memo_capacity(0) } else { b })
}

/// Which engine reads now: the long-lived one given, or a new one.
fn reader(w: &World, kind: Kind, long: &std::sync::Arc<Engine>) -> std::sync::Arc<Engine> {
    match kind {
        Kind::Fresh => engine(w, false),
        _ => long.clone(),
    }
}

/// An answer: its state text and, when answered, its receipt.
struct Got {
    text: String,
    receipt: Option<Receipt>,
}

fn get(e: &Engine, w: &World, f: &str) -> Got {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(a @ Answer::Receipt(_)) => {
            let r = receipt_of(&a);
            Got { text: format!("answered {} ({})", r.value().lexical(), &r.hash()[..8]), receipt: Some(r) }
        }
        Ok(other) => Got { text: format!("{other:?}"), receipt: None },
        Err(EngineError::Unlicensed { reason, .. }) => Got { text: format!("refused {reason:?}"), receipt: None },
        Err(e) => Got { text: format!("error: {e}"), receipt: None },
    }
}

fn refused(g: &Got) -> bool {
    g.text.starts_with("refused")
}

/// (f) The receipt is entitled by core's `check_entitlement`, with its input receipts' licences and the key document as it stands.
fn entitled(w: &World, r: &Receipt, label: &str, wrong: &mut Vec<String>) {
    let host = r.cell().ns.split('/').next().unwrap().to_string();
    let doc = w.store.namespace(&host).unwrap().unwrap();
    let k = KeyDocument::from_json(&host, &doc.keydoc).unwrap();
    let mut licences = Vec::new();
    for h in r.inputs() {
        licences.push(Receipt::from_json(&w.stored_bytes(h)).unwrap().licence().to_string());
    }
    match check_entitlement(r, licences, &k) {
        Ok(ent) if ent.entitled => {}
        other => wrong.push(format!("{label}: not entitled by check_entitlement: {other:?}")),
    }
}

/// The world with the document recorded closed at T, and A, B, C made at C0 by the long-lived engine; the hashes of the three.
fn made(memo0: bool, wrong: &mut Vec<String>, label: &str) -> (World, std::sync::Arc<Engine>, [String; 3]) {
    let w = world();
    w.declare(CALC, &declaring(&FNS, &[(FROM, Some(T))]));
    let e = engine(&w, memo0);
    let mut hashes = Vec::new();
    for f in [A, B, C] {
        let g = get(&e, &w, f);
        match &g.receipt {
            Some(r) => {
                entitled(&w, r, &format!("{label}: {f} made"), wrong);
                hashes.push(r.hash().to_string());
            }
            None => {
                wrong.push(format!("{label}: setup: {f} not answered before T: {}", g.text));
                hashes.push(String::new());
            }
        }
    }
    (w, e, [hashes[0].clone(), hashes[1].clone(), hashes[2].clone()])
}

/// (a) A, B and C made before T answer after T with the same receipts; also just before T and at T itself.
#[test]
fn a_figures_made_while_open_keep_answering_with_the_same_receipts() {
    let mut wrong = Vec::new();
    for kind in KINDS {
        let (w, long, want) = made(matches!(kind, Kind::LongLivedMemo0), &mut wrong, &format!("a, {kind:?}"));
        for at in [JUST_BEFORE_T, T, AFTER_T] {
            w.clock.set(at);
            let e = reader(&w, kind, &long);
            for (i, f) in [A, B, C].iter().enumerate() {
                let g = get(&e, &w, f);
                eprintln!("closed (a): {kind:?} at {at}: {f}: {}", g.text);
                match &g.receipt {
                    Some(r) if r.hash() == want[i] => entitled(&w, r, &format!("a, {kind:?}, {at}, {f}"), &mut wrong),
                    other => wrong.push(format!(
                        "a, {kind:?}, at {at}: {f}: {} (want the receipt {}): {}",
                        g.text,
                        &want[i][..8.min(want[i].len())],
                        other.is_some()
                    )),
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// (b) After T the leaf gets a new version with ANOTHER value: A, B and C are refused, never the old value. The SAME value: printed.
#[test]
fn b_a_new_version_of_the_leaf_after_the_close_makes_all_three_refused() {
    let mut wrong = Vec::new();
    for kind in KINDS {
        let (w, long, _) = made(matches!(kind, Kind::LongLivedMemo0), &mut wrong, &format!("b, {kind:?}"));
        w.clock.set(AFTER_T);
        w.publish_licensed(&w.cell(LEAF, &[]), "8", &t(11, 0), R1);
        let e = reader(&w, kind, &long);
        for f in [A, B, C] {
            let g = get(&e, &w, f);
            eprintln!("closed (b): {kind:?}: {f}: {}", g.text);
            if !refused(&g) {
                wrong.push(format!("b, {kind:?}: {f}: {}, not a refusal (never the old value 7)", g.text));
            }
        }
        // The variant, printed and not asserted: a new version with the SAME value (the engine may keep the old figure).
        let (w, long, _) = made(matches!(kind, Kind::LongLivedMemo0), &mut wrong, &format!("b same, {kind:?}"));
        w.clock.set(AFTER_T);
        w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(11, 0), R1);
        let e = reader(&w, kind, &long);
        for f in [A, B, C] {
            eprintln!("closed (b, the same value; not asserted): {kind:?}: {f}: {}", get(&e, &w, f).text);
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The measure of (c) and (e): what a new engine on an EMPTY store answers for `f` in a world with this document and this clock.
fn reference(document: &str, clock: &str, f: &str) -> String {
    let w = world();
    w.declare(CALC, document);
    w.clock.set(clock);
    get(&engine(&w, false), &w, f).text.split(" (").next().unwrap().to_string()
}

fn without_hash(text: &str) -> String {
    text.split(" (").next().unwrap().to_string()
}

/// (c) A cell never made before of the same declared function, asked after T: refused, by the running engine also when it judged the
/// same function under the same licence just before T. Measure: a new engine on an empty store.
#[test]
fn c_a_new_cell_after_the_close_is_refused_by_a_running_engine_too() {
    let mut wrong = Vec::new();
    let document = declaring(&FNS, &[(FROM, Some(T))]);
    let want = reference(&document, AFTER_T, A2);
    eprintln!("closed (c): a new engine on an empty store, A2 after T: {want}");
    if !want.starts_with("refused") {
        wrong.push(format!("c: the empty store itself gives {want} for A2 after T"));
    }
    for kind in KINDS {
        let (w, long, _) = made(matches!(kind, Kind::LongLivedMemo0), &mut wrong, &format!("c, {kind:?}"));
        // The running engine judges the same function under the same licence just before T.
        w.clock.set(JUST_BEFORE_T);
        let e = reader(&w, kind, &long);
        eprintln!("closed (c): {kind:?}: A just before T: {}", get(&e, &w, A).text);
        w.clock.set(AFTER_T);
        let g = get(&e, &w, A2);
        eprintln!("closed (c): {kind:?}: A2 after T: {}", g.text);
        if without_hash(&g.text) != want {
            wrong.push(format!("c, {kind:?}: A2 after T gives {}, the empty store gives {want}", g.text));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// (d) T passes while a request runs (`fam` moves the clock past T in the middle): answered, `issued` is before T; the next NEW cell is
/// refused; asked again after T (memo), then by a fresh engine (store): answered.
#[test]
fn d_the_close_passing_while_a_request_runs() {
    let mut wrong = Vec::new();
    for kind in [Kind::LongLived, Kind::LongLivedMemo0] {
        let w = world();
        w.declare(CALC, &declaring(&FNS, &[(FROM, Some(T))]));
        let e = engine(&w, matches!(kind, Kind::LongLivedMemo0));
        let g = get(&e, &w, AM);
        eprintln!("closed (d): {kind:?}: fam, T passing in the middle: {}", g.text);
        match &g.receipt {
            Some(r) => {
                if r.issued() >= T {
                    wrong.push(format!("d, {kind:?}: the receipt's issued {} is not before T", r.issued()));
                }
                entitled(&w, r, &format!("d, {kind:?}, fam"), &mut wrong);
            }
            None => wrong.push(format!("d, {kind:?}: fam, started before T, gives {}", g.text)),
        }
        let new = get(&e, &w, A2);
        eprintln!("closed (d): {kind:?}: the next NEW cell, A2: {}", new.text);
        if !refused(&new) {
            wrong.push(format!("d, {kind:?}: the next new cell gives {}, not a refusal", new.text));
        }
        let again = get(&e, &w, AM);
        if again.receipt.is_none() {
            wrong.push(format!("d, {kind:?}: fam asked again after T gives {}", again.text));
        }
        let fresh = get(&engine(&w, false), &w, AM);
        eprintln!("closed (d): {kind:?}: fam by a fresh engine: {}", fresh.text);
        if fresh.receipt.is_none() {
            wrong.push(format!("d, {kind:?}: fam by a fresh engine gives {}", fresh.text));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// (e) Closed at T, then a second entry opened from T2 > T (both entries stay in the document): between T and T2 a new figure is refused;
/// after T2 it is made, with `issued` at or after T2; the refusal is not remembered; the old figures answer all the time.
#[test]
fn e_closed_and_opened_again() {
    let mut wrong = Vec::new();
    for kind in KINDS {
        let (w, long, want) = made(matches!(kind, Kind::LongLivedMemo0), &mut wrong, &format!("e, {kind:?}"));
        // The document with both entries, recorded while the clock is still before T.
        record(&w, CALC, &declaring(&FNS, &[(FROM, Some(T)), (T2, None)]));
        w.clock.set(AFTER_T);
        let e = reader(&w, kind, &long);
        let g = get(&e, &w, A2);
        eprintln!("closed (e): {kind:?}: A2 between T and T2: {}", g.text);
        if !refused(&g) {
            wrong.push(format!("e, {kind:?}: A2 between T and T2 gives {}, not a refusal", g.text));
        }
        for (i, f) in [A, B, C].iter().enumerate() {
            let old = get(&e, &w, f);
            if old.receipt.as_ref().map(|r| r.hash().to_string()) != Some(want[i].clone()) {
                wrong.push(format!("e, {kind:?}: {f} between T and T2: {}", old.text));
            }
        }
        w.clock.set(AFTER_T2);
        let e = reader(&w, kind, &long);
        let g = get(&e, &w, A2);
        eprintln!("closed (e): {kind:?}: A2 after T2: {}", g.text);
        match &g.receipt {
            Some(r) => {
                if r.issued() < T2 {
                    wrong.push(format!("e, {kind:?}: A2 made after T2 has issued {} before T2", r.issued()));
                }
                entitled(&w, r, &format!("e, {kind:?}, A2"), &mut wrong);
            }
            None => wrong.push(format!(
                "e, {kind:?}: A2 after T2 gives {}: the refusal is remembered or the entry is not open",
                g.text
            )),
        }
        for (i, f) in [A, B, C].iter().enumerate() {
            let old = get(&e, &w, f);
            if old.receipt.as_ref().map(|r| r.hash().to_string()) != Some(want[i].clone()) {
                wrong.push(format!("e, {kind:?}: {f} after T2: {}", old.text));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
