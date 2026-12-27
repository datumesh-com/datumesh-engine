//! What the memory kept between requests takes: an estimate of the heap each shared thing holds, and a ledger that
//! counts each once however many answers hold it.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use datumesh_core::{Arg, Args, Cell, Scalar};

use crate::error::Stopped;
use crate::eval::{Ans, FaultAns, Lin, Names, SliceRead, Use};

/// What the allocator adds to a block, about.
const BLOCK: usize = 16;

/// The heap of a string of `len` bytes.
pub(crate) fn text(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        len + BLOCK
    }
}

fn scalar(s: &Scalar) -> usize {
    text(s.lexical().len())
}

/// The heap of a map: a B-tree's node has room for 11 entries, and is at least about half full.
fn map(len: usize, entry: usize) -> usize {
    if len == 0 {
        0
    } else {
        (len / 7 + 1) * (11 * entry + 16 + BLOCK)
    }
}

pub(crate) fn args(a: &Args) -> usize {
    map(a.len(), std::mem::size_of::<(String, Arg)>())
        + a.iter()
            .map(|(k, v)| {
                text(k.len())
                    + match v {
                        Arg::Value(s) => scalar(s),
                        Arg::Slice => 0,
                    }
            })
            .sum::<usize>()
}

fn cell(c: &Cell) -> usize {
    text(c.ns.len()) + text(c.fn_name.len()) + text(c.fn_hash.len()) + args(&c.args)
}

fn names(n: &Names) -> usize {
    map(n.len(), std::mem::size_of::<((String, Option<String>), String)>())
        + n.iter()
            .map(|((k, t), v)| text(k.len()) + t.as_ref().map_or(0, |t| text(t.len())) + text(v.len()))
            .sum::<usize>()
}

/// A lineage's functions and hosts.
fn lineage(lin: Option<&Lin>) -> usize {
    lin.map_or(0, |l| {
        [&l.fns, &l.hosts]
            .iter()
            .map(|s| map(s.len(), std::mem::size_of::<String>()) + s.iter().map(|x| text(x.len())).sum::<usize>())
            .sum()
    })
}

/// The inputs an answer lists, the lists it read left out (counted as their own).
fn inputs(list: &[Use]) -> usize {
    std::mem::size_of_val(list)
        + list
            .iter()
            .map(|u| match u {
                Use::Cell { id, cell: c, hash, value, at } => {
                    text(id.len())
                        + cell(c)
                        + text(hash.len())
                        + scalar(value)
                        + at.as_ref().map_or(0, |t| text(t.len()))
                }
                Use::Slice(_) => 0,
            })
            .sum::<usize>()
}

/// A thing kept between requests that several others may hold.
#[derive(Clone)]
pub(crate) enum Obj {
    Ans(Arc<Ans>),
    Fault(Arc<FaultAns>),
    List(Arc<SliceRead>),
    Names(Arc<Names>),
}

impl Obj {
    fn ptr(&self) -> usize {
        match self {
            Obj::Ans(a) => Arc::as_ptr(a) as usize,
            Obj::Fault(a) => Arc::as_ptr(a) as usize,
            Obj::List(a) => Arc::as_ptr(a) as usize,
            Obj::Names(a) => Arc::as_ptr(a) as usize,
        }
    }

    /// Its own bytes, without what [`parts`](Obj::parts) gives.
    fn bytes(&self) -> usize {
        BLOCK
            + 16
            + match self {
                Obj::Ans(a) => {
                    std::mem::size_of::<Ans>()
                        + a.bytes.len()
                        + [&a.id, &a.hash, &a.tx, &a.asof, &a.licence, &a.lo]
                            .iter()
                            .map(|s| text(s.len()))
                            .sum::<usize>()
                        + a.hi.as_ref().map_or(0, |h| text(h.len()))
                        + scalar(&a.value)
                        + cell(&a.cell)
                        + inputs(&a.inputs)
                        + lineage(a.lin.as_ref())
                        + a.caught.iter().map(|c| text(c.len()) + std::mem::size_of::<String>()).sum::<usize>()
                }
                Obj::Fault(f) => {
                    std::mem::size_of::<FaultAns>()
                        + [&f.id, &f.known, &f.lo].iter().map(|s| text(s.len())).sum::<usize>()
                        + f.hi.as_ref().map_or(0, |h| text(h.len()))
                        + inputs(&f.inputs)
                        + f.faulted.iter().map(|c| text(c.len()) + std::mem::size_of::<String>()).sum::<usize>()
                        + lineage(f.lin.as_ref())
                        // Shared by the cells above the one that stopped, and counted for each.
                        + f.stop.as_ref().map_or(0, |s| {
                            BLOCK + 16 + std::mem::size_of::<Stopped>() + cell(&s.cell) + text(s.text.len())
                        })
                }
                Obj::List(l) => l.own_bytes(),
                Obj::Names(n) => std::mem::size_of::<Names>() + names(n),
            }
    }

    /// The shared things it holds.
    fn parts(&self, out: &mut Vec<Obj>) {
        let lists = |inputs: &[Use], out: &mut Vec<Obj>| {
            out.extend(inputs.iter().filter_map(|u| match u {
                Use::Slice(s) => Some(Obj::List(s.clone())),
                Use::Cell { .. } => None,
            }));
        };
        match self {
            Obj::Ans(a) => {
                out.push(Obj::Names(a.names.clone()));
                lists(&a.inputs, out);
            }
            Obj::Fault(f) => {
                out.push(Obj::Names(f.names.clone()));
                lists(&f.inputs, out);
            }
            Obj::List(l) => out.extend(l.member_ans.iter().cloned().map(Obj::Ans)),
            Obj::Names(_) => {}
        }
    }
}

/// The things held, each counted once with how often it is held.
#[derive(Default)]
pub(crate) struct Ledger {
    /// By address: a thing in the ledger is held, so its address is its own.
    held: HashMap<usize, (usize, usize)>,
    bytes: usize,
    /// The lists over computed functions among them, by entry, so that a second reading of the same members is not
    /// a second copy.
    computed: HashMap<String, Weak<SliceRead>>,
}

/// What a line of the ledger takes itself.
const LINE: usize = 48;

impl Ledger {
    pub(crate) fn hold(&mut self, first: Obj) {
        let mut work = vec![first];
        while let Some(o) = work.pop() {
            if let Some((n, _)) = self.held.get_mut(&o.ptr()) {
                *n += 1;
                continue;
            }
            let bytes = o.bytes() + LINE;
            self.bytes += bytes;
            self.held.insert(o.ptr(), (1, bytes));
            if let Obj::List(l) = &o {
                if l.computed {
                    self.computed.insert(l.entry.clone(), Arc::downgrade(l));
                }
            }
            o.parts(&mut work);
        }
    }

    pub(crate) fn release(&mut self, first: Obj) {
        let mut work = vec![first];
        while let Some(o) = work.pop() {
            let Some((n, bytes)) = self.held.get_mut(&o.ptr()) else { continue };
            *n -= 1;
            if *n > 0 {
                continue;
            }
            self.bytes -= *bytes;
            self.held.remove(&o.ptr());
            if let Obj::List(l) = &o {
                if self.computed.get(&l.entry).is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(l))) {
                    self.computed.remove(&l.entry);
                }
            }
            o.parts(&mut work);
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// The list over a computed function held with this entry.
    pub(crate) fn computed(&self, entry: &str) -> Option<Arc<SliceRead>> {
        self.computed.get(entry)?.upgrade()
    }
}
