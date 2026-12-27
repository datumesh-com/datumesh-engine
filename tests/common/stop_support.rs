//! Support of the tests of the word that stops (provisional; SPEC 15.12): a runtime that says which of its functions
//! can stop, engines built on it, functions bound at a time of the test's choosing, and the evaluation log.
//!
//! Included by the test files that need it with `#[path = "common/stop_support.rs"] mod stop_support;` (the shared
//! `common/mod.rs` is a released file and is not changed). The functions are native: a descriptor's body is a word the
//! runtime reads, `#stop` in it meaning that the function has a `stop` of its own, and `pin=<hash>` that it reads that
//! function by its pin.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};

use datumesh_core::{Args, Cell, FunctionDescriptor, Scalar};
use datumesh_engine::native_test::{NativeTest, LANG};
use datumesh_engine::{Answer, Budget, Engine, EngineBuilder, EvalError, Inputs, Runtime, Stopping};

use crate::common::*;

/// The test runtime: the world's native functions, and the word of each body.
pub struct StopRt(pub Arc<RwLock<NativeTest>>);

impl Runtime for StopRt {
    fn lang(&self) -> &str {
        LANG
    }
    fn evaluate(
        &self,
        d: &FunctionDescriptor,
        c: &Cell,
        i: &mut dyn Inputs,
        b: &mut Budget,
    ) -> Result<Scalar, EvalError> {
        let rt = self.0.read().unwrap().clone();
        rt.evaluate(d, c, i, b)
    }
    fn asof_dependent(&self, d: &FunctionDescriptor) -> bool {
        self.0.read().unwrap().asof_dependent(d)
    }
    fn stopping(&self, d: &FunctionDescriptor) -> Stopping {
        let pinned = d.body.split_whitespace().filter_map(|w| w.strip_prefix("pin=")).map(String::from).collect();
        Stopping::new(d.body.contains("#stop"), pinned)
    }
}

/// An engine of the world on the test runtime, told of every version `publish` adds.
pub fn engine(w: &World) -> Arc<Engine> {
    engine_with(w, |b| b)
}

pub fn engine_with(w: &World, f: impl FnOnce(EngineBuilder) -> EngineBuilder) -> Arc<Engine> {
    let b = Engine::builder(w.store.clone(), MESH)
        .signing_key(key_for(MESH))
        .clock(Arc::new(w.clock.clone()))
        .runtime(Arc::new(StopRt(w.native.clone())));
    let e = Arc::new(f(b).build().unwrap());
    w.engines.lock().unwrap().push(Arc::downgrade(&e));
    e
}

/// A native function of `name` bound from `at`, its calls counted under `name`. Returns its hash.
pub fn define(
    w: &World,
    name: &str,
    body: &str,
    inputs: &[&str],
    arg_decls: &[(&str, &str)],
    at: &str,
    f: impl Fn(&Cell, &mut dyn Inputs, &mut Budget) -> Result<Scalar, EvalError> + Send + Sync + 'static,
) -> String {
    let h = define_unbound(w, name, body, inputs, arg_decls, f);
    w.store.bind_name(name, &h, at).unwrap();
    h
}

/// The same, bound to no name (it is reached by its pin); its calls are counted under `key`.
pub fn define_unbound(
    w: &World,
    key: &str,
    body: &str,
    inputs: &[&str],
    arg_decls: &[(&str, &str)],
    f: impl Fn(&Cell, &mut dyn Inputs, &mut Budget) -> Result<Scalar, EvalError> + Send + Sync + 'static,
) -> String {
    let d = descriptor("native_test", body, inputs, arg_decls);
    let h = w.store.put_descriptor(&d).unwrap();
    let counter = w.calls.lock().unwrap().entry(key.to_string()).or_default().clone();
    w.native.write().unwrap().register(h.clone(), move |c, i, b| {
        counter.fetch_add(1, Ordering::SeqCst);
        f(c, i, b)
    });
    h
}

/// What the functions of a test did: one entry for each evaluation of a member, `<function>:<key>`.
#[derive(Clone, Default)]
pub struct Log(pub Arc<Mutex<Vec<String>>>);

impl Log {
    pub fn push(&self, entry: String) {
        self.0.lock().unwrap().push(entry);
    }
    /// The distinct entries so far.
    pub fn seen(&self) -> BTreeSet<String> {
        self.0.lock().unwrap().iter().cloned().collect()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// The entries `<function>:<k>` for these keys.
pub fn keys_of(function: &str, ks: &[i128]) -> BTreeSet<String> {
    ks.iter().map(|k| format!("{function}:{k}")).collect()
}

/// The cell and the text of an engine stop (panics on any other answer).
pub fn stopped_of(a: &Answer) -> (Cell, String) {
    match a {
        Answer::Stopped(s) => (s.cell.clone(), s.text.clone()),
        other => panic!("expected a stop, got {other:?}"),
    }
}

/// `k` as the argument of a cell.
pub fn ka(k: i128) -> Args {
    args(&[("k", num(&k.to_string()))])
}
