//! A figure over a restricted licence that a declaration allows is answered; then the publisher's key document comes back
//! WITHOUT the declaration. The same figure asked again, and a second figure over the same input, by the same long-lived
//! engine (with a memo, told and not told) and by a fresh engine: all must refuse (`Unlicensed`, SPEC 8.5). Public API
//! only (`World`, `publish_licensed`, `declare`, `put_namespace`, engines), so the same file runs on tags v0.7.1 and
//! v0.8.1 and on the present tree. Every wrong answer is collected and listed in the one failure at the end.
//!
//! The key document comes back two ways: validated BACKDATED (the store's synthetic 2021 times of `World::declare`, long
//! before the answer's as-of) and validated AT THE CLOCK.

mod common;

use common::*;
use datumesh_engine::{Engine, EngineError};

const LEAF: &str = "rates.example.org/leaf";
const FIG: &str = "calc.example.net/fig";
const FIG2: &str = "calc.example.net/fig2";
const R1: &str = "https://rates.example.org/licences/restricted";
const FROM: &str = "2020-01-01T00:00:00.000000Z";

fn world() -> World {
    let mut w = World::new();
    w.stored_fn(LEAF, &[]);
    w.native_fn(FIG, &[LEAF], &[], |_, i, _| Ok(add(&i.read(LEAF, &args(&[]))?, &num("0"))));
    w.native_fn(FIG2, &[LEAF], &[], |_, i, _| Ok(add(&i.read(LEAF, &args(&[]))?, &num("1"))));
    w.publish_licensed(&w.cell(LEAF, &[]), "7", &t(10, 0), R1);
    w
}

fn declaring(fns: &[&str]) -> String {
    let parts: Vec<String> =
        fns.iter().map(|f| format!(r#""{f}":[{{"licence":"{R1}","valid_from":"{FROM}"}}]"#)).collect();
    format!("{{{}}}", parts.join(","))
}

/// How a long-lived engine is built: told of writes (registered) or not, with a memo.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Told,
    Untold,
}

fn long_lived(w: &World, k: Kind) -> std::sync::Arc<Engine> {
    match k {
        Kind::Told => w.engine(),
        Kind::Untold => std::sync::Arc::new(w.builder().build().unwrap()),
    }
}

fn state(e: &Engine, w: &World, f: &str) -> String {
    match e.get(&w.cellref(f, &[]), None) {
        Ok(a @ datumesh_engine::Answer::Receipt(_)) => format!("answered {}", receipt_of(&a).value().lexical()),
        Ok(other) => format!("{other:?}"),
        Err(EngineError::Unlicensed { reason, .. }) => format!("refused {reason:?}"),
        Err(e) => format!("error: {e}"),
    }
}

/// How the key document comes back without the declaration.
fn without(w: &World, how: &str) {
    match how {
        "backdated" => w.declare(CALC, &declaring(&["calc.example.net/unused"])),
        // Validated at the clock's now, later than every earlier validation of the test.
        _ => w.store.put_namespace(CALC, &key_doc(CALC, &key_for(CALC)), NOW).unwrap(),
    }
}

#[test]
fn a_figure_is_refused_again_once_its_declaration_is_gone() {
    let mut wrong = Vec::new();
    for how in ["backdated", "at the clock"] {
        for kind in [Kind::Told, Kind::Untold] {
            let w = world();
            w.declare(CALC, &declaring(&[FIG, FIG2]));
            let e = long_lived(&w, kind);
            let label = format!("{how}, {kind:?}");
            let first = state(&e, &w, FIG);
            if first != "answered 7" {
                wrong.push(format!("{label}: setup, the declared figure: {first}"));
                continue;
            }
            without(&w, how);
            for (who, engine) in [("long-lived", e.clone()), ("fresh", w.engine())] {
                for (name, f) in [("the same figure", FIG), ("a second figure", FIG2)] {
                    let got = state(&engine, &w, f);
                    if !got.starts_with("refused") {
                        wrong.push(format!("{label}: {who} engine, {name}: {got}, not a refusal"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}
