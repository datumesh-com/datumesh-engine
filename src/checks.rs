//! The checks beside a figure (SPEC 16.10): [`Engine::checks`]. Provisional.
//!
//! First the functions: which of them, reached from the figure's, have a check in some class. Where none has, no cell is
//! looked at. Else the figure's way is walked ([`Req::way`]) as far as there may be a check below, each cell once, and the
//! checks its class names for it are noted. Then each check is worked out as a question of its own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use datumesh_core::{lexical, Cell, CheckStatus, Checks, ClassDescriptor, Error as CoreError, ErrorCode, Scalar, Type};

use crate::check::{check_args, check_no_slice};
use crate::engine::{Answer, Engine, STORED};
use crate::error::{EngineError, StoreError};
use crate::eval::{Done, Passed, Req, MIN_INSTANT};
use crate::runtime::Budget;
use crate::whatif::ScenarioAnswer;

/// The figure whose checks are asked ([`Engine::checks`]). Provisional.
#[non_exhaustive]
#[derive(Clone, Copy, Debug)]
pub enum Figure<'a> {
    /// A cell, its function pinned by its hash; so also a calculation whose function the store holds.
    Cell(&'a Cell),
    /// The figure of a scenario of the same engine: its checks are worked out with the overrides in place.
    Scenario(&'a ScenarioAnswer),
    /// A calculation that the caller evaluated itself: the cells it read, those without a value included, each with its
    /// instant when that is earlier than the calculation's. It has no check of its own, and that it has a value is the
    /// caller's to know.
    Reads(&'a [(Cell, Option<String>)]),
}

impl<'a> From<&'a Cell> for Figure<'a> {
    fn from(cell: &'a Cell) -> Figure<'a> {
        Figure::Cell(cell)
    }
}

impl<'a> From<&'a [(Cell, Option<String>)]> for Figure<'a> {
    fn from(reads: &'a [(Cell, Option<String>)]) -> Figure<'a> {
        Figure::Reads(reads)
    }
}

impl<'a> From<&'a ScenarioAnswer> for Figure<'a> {
    fn from(answer: &'a ScenarioAnswer) -> Figure<'a> {
        Figure::Scenario(answer)
    }
}

/// Another mesh, for its cells on a figure's way whose checks this one does not know (SPEC 16.10). Provisional.
pub trait Elsewhere {
    /// Whether the checks of the cells of the function `fn_name` with the hash `fn_hash`, read as of `at`, are another
    /// mesh's to say: by what its class meant at that instant, whatever it means now. Its cells of that instant are then
    /// asked for with [`checks`](Elsewhere::checks), and nothing below them is looked at. When in doubt, yes.
    ///
    /// Asked once for each function and instant: as of the figure's own instant whether or not the figure passes it, and as
    /// of an earlier one (`asof(c, T)`) when it does. While no evaluation waits.
    fn says(&self, fn_name: &str, fn_hash: &str, at: &str) -> bool;

    /// Whether the cells of the function `fn_name` are another mesh's, which may be asked for them whatever its class says.
    /// What lies below such a cell is that mesh's to say (SPEC 16.10): where a check is or may be below, the cell itself is
    /// asked for, once, and nothing below it is looked at. So a figure over another mesh's year asks one question, not one
    /// for each day, and what that mesh did not look at is not lost. Asked once for each function that has such a one below
    /// it, while no evaluation waits.
    fn theirs(&self, fn_name: &str) -> bool;

    /// What that mesh says of `cell` as of `asof`, less what this reader may not be told; `None` when it is not known: the
    /// cell's function then counts as one `not_checked`. Asked at most once for each cell, while no evaluation waits.
    fn checks(&self, cell: &Cell, asof: &str) -> Option<Checks>;
}

/// How the checks of a figure are asked ([`Engine::checks_for`]). Provisional.
#[derive(Clone, Copy)]
pub struct ChecksRequest<'a> {
    reader: &'a dyn Fn(&Cell) -> bool,
    limit: u64,
    asof: Option<&'a str>,
    arrival: Option<&'a str>,
    elsewhere: Option<&'a dyn Elsewhere>,
}

impl<'a> ChecksRequest<'a> {
    /// `reader` says whether this reader may receive a check's cell: if not, it counts as `not_checked` and is neither
    /// worked out nor named. `limit` is how many cells of the way are looked at, at most. Provisional.
    pub fn new(reader: &'a dyn Fn(&Cell) -> bool, limit: u64) -> ChecksRequest<'a> {
        ChecksRequest { reader, limit, asof: None, arrival: None, elsewhere: None }
    }

    /// As of a named time, as [`Engine::get_cell`] with it. Without this or an arrival: as of now. Provisional.
    pub fn asof(self, asof: &'a str) -> ChecksRequest<'a> {
        ChecksRequest { asof: Some(asof), ..self }
    }

    /// A current question that arrived at `arrival`, as [`Engine::get_cell_current`]. Provisional.
    pub fn arrival(self, arrival: &'a str) -> ChecksRequest<'a> {
        ChecksRequest { arrival: Some(arrival), ..self }
    }

    /// With who is asked for other meshes' cells. Without it, what this engine's store says of the classes is taken as
    /// all there is to know. Provisional.
    pub fn elsewhere(self, elsewhere: &'a dyn Elsewhere) -> ChecksRequest<'a> {
        ChecksRequest { elsewhere: Some(elsewhere), ..self }
    }
}

/// A check a class names for a method: its function, and the arguments it takes.
struct CheckFn {
    name: String,
    hash: String,
    args: Vec<String>,
}

/// A method of a class as bound at an instant: its function hash, and its checks.
struct Method {
    hash: String,
    checks: Vec<CheckFn>,
}

/// What every class name meant up to the figure's instant.
struct Classes<'e> {
    eng: &'e Engine,
    /// By name, in order, each with its bindings: since when, and the class hash (none: closed).
    bound: BTreeMap<String, Vec<(String, Option<String>)>>,
    /// By function name and instant.
    methods: HashMap<(String, String), Option<Arc<Method>>>,
}

impl<'e> Classes<'e> {
    /// One statement.
    fn load(eng: &'e Engine, asof: &str) -> Result<Classes<'e>, EngineError> {
        let all = eng.store.class_bindings_from(MIN_INSTANT).map_err(|e| StoreError::new("class_bindings_from", e))?;
        let mut bound: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
        for (name, since, hash) in all {
            if since.as_str() <= asof {
                bound.entry(name).or_default().push((since, hash));
            }
        }
        Ok(Classes { eng, bound, methods: HashMap::new() })
    }

    /// The functions (`<class>/<method>`) for which a class had a check at some time up to the instant.
    fn checked(&self) -> Result<HashSet<String>, EngineError> {
        let mut out = HashSet::new();
        for (name, bindings) in &self.bound {
            let hashes: HashSet<&String> = bindings.iter().filter_map(|(_, h)| h.as_ref()).collect();
            for hash in hashes {
                let Some(class) = self.eng.class_of(hash)? else { continue };
                out.extend(class.checked_by.keys().map(|m| format!("{name}/{m}")));
            }
        }
        Ok(out)
    }

    /// The class hash `name` means as of `at`.
    fn meant(&self, name: &str, at: &str) -> Option<&String> {
        let bindings = self.bound.get(name)?;
        bindings.iter().rev().find(|(since, _)| since.as_str() <= at)?.1.as_ref()
    }

    /// The method the function name `fn_name` is of, in its class as bound at `at`; none when there is no such.
    fn method(&mut self, fn_name: &str, at: &str) -> Result<Option<Arc<Method>>, EngineError> {
        let key = (fn_name.to_string(), at.to_string());
        if let Some(known) = self.methods.get(&key) {
            return Ok(known.clone());
        }
        let method = self.find_method(fn_name, at)?.map(Arc::new);
        self.methods.insert(key, method.clone());
        Ok(method)
    }

    fn find_method(&self, fn_name: &str, at: &str) -> Result<Option<Method>, EngineError> {
        let Some((name, m)) = fn_name.rsplit_once('/') else { return Ok(None) };
        let Some(class) = self.meant(name, at).map(|h| self.eng.class_of(h)).transpose()?.flatten() else {
            return Ok(None);
        };
        let Some(hash) = class.methods.get(m) else { return Ok(None) };
        let mut checks = Vec::new();
        for c in class.checked_by.get(m).into_iter().flatten() {
            let Some(h) = class.methods.get(c) else { continue };
            let definer = self.definer(&class, c, at)?;
            let args = self.eng.descriptor_of(h)?.map(|d| d.signature.args.keys().cloned().collect());
            checks.push(CheckFn {
                name: format!("{}/{c}", definer.as_deref().unwrap_or(name)),
                hash: h.clone(),
                args: args.unwrap_or_default(),
            });
        }
        Ok(Some(Method { hash: hash.clone(), checks }))
    }

    /// The class whose method `m` of `class` is, when it is inherited (16.3): the topmost ancestor that has it with the
    /// same function, by the first name bound to it at `at`. None when `class` writes it itself, and when that ancestor or
    /// its name is not known: the check is then asked of the class itself, where its name means nothing.
    fn definer(&self, class: &Arc<ClassDescriptor>, m: &str, at: &str) -> Result<Option<String>, EngineError> {
        let hash = class.methods.get(m);
        let mut above = class.clone();
        let mut defining = None;
        while let Some(parent) = above.parent.clone() {
            let Some(p) = self.eng.class_of(&parent)? else { return Ok(None) };
            if p.methods.get(m) != hash {
                break;
            }
            defining = Some(parent);
            above = p;
        }
        let Some(defining) = defining else { return Ok(None) };
        Ok(self.bound.keys().find(|n| self.meant(n, at) == Some(&defining)).cloned())
    }

    /// The method the cell is of, as of `at`, when its class holds the cell's function for it.
    fn of(&mut self, cell: &Cell, at: &str) -> Result<Option<Arc<Method>>, EngineError> {
        Ok(self.method(&cell.function_name(), at)?.filter(|m| m.hash == cell.fn_hash))
    }
}

/// The functions a figure can reach, as far as they matter to its checks.
#[derive(Default)]
struct Functions {
    /// Those with a check at some time, or whose checks are or may be another mesh's to say, by name.
    here: HashSet<String>,
    /// Those that read such a one, at any depth.
    below: Arc<HashSet<String>>,
    /// Another mesh's functions below which a check is as of the figure's instant: their cells are asked for there.
    theirs: HashSet<String>,
    /// And those below which one may have been at another instant.
    theirs_then: HashSet<String>,
    /// Whether another mesh says it, by name, hash and instant.
    elsewhere: HashMap<(String, String, String), bool>,
}

impl Functions {
    /// Whether a cell of the function `name` matters: a check may be on it, or below it.
    fn matter(&self, name: &str) -> bool {
        self.here.contains(name) || self.below.contains(name)
    }

    fn elsewhere(&mut self, name: &str, hash: &str, at: &str, ask: &ChecksRequest<'_>) -> bool {
        let Some(other) = ask.elsewhere else { return false };
        let key = (name.to_string(), hash.to_string(), at.to_string());
        *self.elsewhere.entry(key).or_insert_with(|| other.says(name, hash, at))
    }

    /// Whether another mesh says it of a cell as of `at`, or of what is below it; `now`: that is the figure's instant. None
    /// when it was not asked yet.
    fn said_elsewhere(&self, name: &str, hash: &str, at: &str, now: bool, ask: &ChecksRequest<'_>) -> Option<bool> {
        let theirs = if now { &self.theirs } else { &self.theirs_then };
        if theirs.contains(name) {
            return Some(true);
        }
        match ask.elsewhere {
            None => Some(false),
            Some(_) => self.elsewhere.get(&(name.to_string(), hash.to_string(), at.to_string())).copied(),
        }
    }
}

/// A cell of the way.
struct Node {
    id: String,
    cell: Cell,
    at: String,
    /// Whether its checks count: not while it is only read by the override that corrects it.
    counts: bool,
    /// Whether it was looked at, and is not another mesh's to speak of.
    here: bool,
}

/// How far a walk has come.
#[derive(Default)]
struct Walking {
    /// The figure's instant.
    asof: String,
    /// The place of each cell in `nodes`, by id and instant.
    places: HashMap<(String, String), usize>,
    nodes: Vec<Node>,
    todo: Vec<usize>,
    /// Those of which it was not asked yet whether they are another mesh's: the walk goes on from them.
    waiting: Vec<usize>,
    left: u64,
}

/// What a walk found.
#[derive(Default)]
struct Walked {
    /// The check cells and the instant each is asked as of, by call.
    checks: BTreeMap<String, (Cell, String)>,
    /// The cells of other meshes.
    there: Vec<(Cell, String)>,
    unfinished: bool,
}

/// Whether the error is the store's: then nothing can be said.
fn of_store(e: &EngineError) -> bool {
    matches!(e, EngineError::Store(_) | EngineError::InputUnavailable { .. })
}

/// The names that read one of `names`, at any depth; `readers`: for each name those that read it.
fn above<'n>(readers: &'n HashMap<String, Vec<String>>, names: impl Iterator<Item = &'n String>) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut rise: Vec<&String> = names.collect();
    while let Some(name) = rise.pop() {
        for reader in readers.get(name).into_iter().flatten() {
            if out.insert(reader.clone()) {
                rise.push(reader);
            }
        }
    }
    out
}

/// The canonical call of a check's cell (SPEC 16.7), with its instant when that is not the figure's.
fn call_of(cell: &Cell, at: &str, asof: &str) -> String {
    let literal = |v: &Scalar| match v.ty() {
        Type::String | Type::Blob => format!("\"{}\"", v.lexical().replace('"', "\"\"")),
        _ => v.lexical().to_string(),
    };
    let args: Vec<String> =
        cell.args.iter().map(|(k, a)| format!("{k}: {}", a.scalar().map_or("*".into(), literal))).collect();
    let instant = if at == asof { String::new() } else { format!("?asof={at}") };
    format!("{}({}){instant}", cell.function_name(), args.join(", "))
}

impl Engine {
    /// What the checks on the way of `figure` say (SPEC 16.10): a cell (`&Cell`), the figure of a scenario
    /// (`&ScenarioAnswer`) or what a calculation read ([`Figure::Reads`]), as of `asof` (else now; a scenario has its own).
    /// The way is that of the evaluation as of that instant: the figure's own cell and every cell its evaluation reads, at
    /// any depth.
    ///
    /// `reader` says whether this reader may receive a check's cell, and `limit` is how many cells are looked at, at most:
    /// see [`ChecksRequest::new`]. When the limit is reached, or a cell cannot be looked below (its evaluation fails or is
    /// too much work), [`Checks::unfinished`] says so.
    ///
    /// **Nothing of the figure changes because its checks were asked.** The figure is answered first, as
    /// [`get_cell`](Engine::get_cell) answers it; the walk then stores nothing, signs for nobody and is charged to nobody.
    /// Each check is a question of its own with its own fuel, and its answer is kept as any is; all of them together
    /// have the work limit of one question ([`EngineBuilder::work_limit`](crate::EngineBuilder::work_limit)), past which a
    /// check counts as `not_checked`. So does one that has no value, stops or fails.
    ///
    /// Errors: a figure without a value has no checks ([`EngineError::NotCovered`], [`EngineError::Stopped`]); otherwise
    /// those of the question itself, and the store's. Provisional.
    pub fn checks<'a>(
        &self,
        figure: impl Into<Figure<'a>>,
        asof: Option<&str>,
        reader: &dyn Fn(&Cell) -> bool,
        limit: u64,
    ) -> Result<Checks, EngineError> {
        let ask = ChecksRequest::new(reader, limit);
        self.checks_for(figure, &asof.map_or(ask, |a| ask.asof(a)))
    }

    /// [`checks`](Engine::checks), with all that can be said of the question: the arrival of a current one, and who is
    /// asked for other meshes' cells. Provisional.
    pub fn checks_for<'a>(
        &self,
        figure: impl Into<Figure<'a>>,
        ask: &ChecksRequest<'_>,
    ) -> Result<Checks, EngineError> {
        for instant in [ask.asof, ask.arrival].into_iter().flatten() {
            lexical::check_instant(instant, "$.asof").map_err(EngineError::Invalid)?;
        }
        let now = self.clock.now();
        let a = ask.arrival.or(ask.asof).unwrap_or(&now).to_string();
        let current = ask.arrival.is_some() || ask.asof.is_none();
        let roots: Vec<(Cell, String)> = match figure.into() {
            Figure::Cell(cell) => {
                check_no_slice(&cell.args)?;
                self.barrier()?;
                match self.answer(cell, &a, &now, current)? {
                    Answer::Receipt(_) => {}
                    Answer::NotCovered { fault } => return Err(EngineError::NotCovered { fault }),
                    Answer::Withdrawn { .. } => return Err(EngineError::NotCovered { fault: None }),
                    Answer::Stopped(s) => return Err(EngineError::Stopped(Box::new(s))),
                }
                vec![(cell.clone(), a.clone())]
            }
            Figure::Reads(cells) => {
                for (cell, at) in cells {
                    check_no_slice(&cell.args)?;
                    if let Some(at) = at {
                        lexical::check_instant(at, "$.asof").map_err(EngineError::Invalid)?;
                    }
                }
                self.barrier()?;
                cells.iter().map(|(cell, at)| (cell.clone(), at.clone().unwrap_or_else(|| a.clone()))).collect()
            }
            Figure::Scenario(s) => {
                if ask.asof.or(ask.arrival).is_some_and(|a| a != s.asof) {
                    let e =
                        CoreError::new(ErrorCode::Schema, "$.asof", "a scenario's checks are as of its own instant");
                    return Err(EngineError::Invalid(e));
                }
                let Some(found) = s.evaluated.0.as_deref() else {
                    return Err(EngineError::NotCovered { fault: None });
                };
                let mut req = Req::resume(self, &s.asof, found);
                let roots = [(s.cell.clone(), s.asof.clone())];
                return self.checks_in(&mut req, &roots, &s.asof, ask, false).map(|(checks, _)| checks);
            }
        };
        let start = self.memo.begin();
        let mut req = Req::new(self, &a, &now).with_current(current);
        let said = self.checks_in(&mut req, &roots, &a, ask, true);
        match &said {
            Ok((_, true)) if !req.stores_nothing() => {
                self.memo.end(start, &req.learned);
                req.keep_lists();
            }
            _ => self.memo.abort(start),
        }
        said.map(|(checks, _)| checks)
    }

    /// The checks of a figure as of `asof` whose way begins at the cells `roots`, each as of its instant, in the request
    /// `req`; and whether all it made is stored. `alone`: evaluations run one at a time, as [`answer`](Engine::answer)
    /// runs them (a scenario's do not wait).
    fn checks_in(
        &self,
        req: &mut Req<'_>,
        roots: &[(Cell, String)],
        asof: &str,
        ask: &ChecksRequest<'_>,
        alone: bool,
    ) -> Result<(Checks, bool), EngineError> {
        let mut classes = Classes::load(self, asof)?;
        let checked = classes.checked()?;
        if checked.is_empty() && ask.elsewhere.is_none() {
            return Ok((Checks::default(), true));
        }
        let mut functions = self.functions_below(roots, asof, checked, ask)?;
        if !roots.iter().any(|(root, _)| functions.matter(&root.function_name())) {
            return Ok((Checks::default(), true));
        }
        let lock = || alone.then(|| self.evaluator.lock().unwrap_or_else(|p| p.into_inner()));
        let mut walked = Walked::default();
        let mut way = Walking { asof: asof.to_string(), left: ask.limit, ..Walking::default() };
        for (root, at) in roots {
            let place = (root.id(), at.clone());
            if way.places.contains_key(&place) {
                continue;
            }
            way.places.insert(place.clone(), way.nodes.len());
            way.nodes.push(Node { id: place.0, cell: root.clone(), at: place.1, counts: true, here: false });
        }
        way.todo = (0..way.nodes.len()).rev().collect();
        req.begin_walk(functions.below.clone(), Budget::with_work(u64::MAX, self.work_limit));
        let ended = loop {
            let gone = {
                let _single = lock();
                self.walk(req, &mut way, &mut walked, ask, &mut classes, &functions)
            };
            if gone.is_err() || way.waiting.is_empty() {
                break gone;
            }
            // Read as of an instant not asked about yet: asked while no evaluation waits.
            way.todo = std::mem::take(&mut way.waiting);
            for n in &way.todo {
                let node = &way.nodes[*n];
                functions.elsewhere(&node.cell.function_name(), &node.cell.fn_hash, &node.at, ask);
            }
        };
        req.end_walk();
        ended?;
        self.checks_of(&way.nodes, asof, &mut classes, &mut walked)?;
        let mut out = Checks::default();
        out.unfinished = walked.unfinished;
        // What the caller is asked, it may ask others or this engine: no evaluation waits for it.
        let mut unknown = HashSet::new();
        for (cell, at) in &walked.there {
            match ask.elsewhere.and_then(|e| e.checks(cell, at)) {
                Some(said) => out.add(said),
                None => {
                    if unknown.insert((cell.function_name(), cell.fn_hash.clone())) {
                        out.not_checked += 1;
                    }
                }
            }
        }
        let (allowed, withheld): (Vec<_>, Vec<_>) = walked.checks.into_iter().partition(|(_, (c, _))| (ask.reader)(c));
        out.not_checked += withheld.len() as u64;
        if allowed.is_empty() {
            return Ok((out, true));
        }
        let _single = lock();
        let (words, stored) = self.words(req, &allowed)?;
        for ((call, _), word) in allowed.into_iter().zip(words) {
            let mut one = Checks::default();
            match word {
                CheckStatus::Agreed => one.agreed = 1,
                CheckStatus::Explained => one.explained = 1,
                CheckStatus::NotAgreed => {
                    one.not_agreed = 1;
                    one.first_not_agreed.push(call);
                }
                _ => one.not_checked = 1,
            }
            out.add(one);
        }
        Ok((out, stored))
    }

    /// The functions that a figure whose way begins at `roots` can reach as of `asof`, by what their descriptors and bodies
    /// name: any function a name was ever bound to by then, since a cell may be read as of an earlier instant. `checked`
    /// are those with a check.
    ///
    /// Of other meshes' functions it is asked whether they say it as of `asof`, and nothing below those is looked for. But
    /// where a body may read as of an earlier instant, which one is not known before it runs, and another mesh's class may
    /// have had its check then: every function of another host then counts as one that may, and is looked below too, and the
    /// walk asks about the instants it meets.
    fn functions_below(
        &self,
        roots: &[(Cell, String)],
        asof: &str,
        checked: HashSet<String>,
        ask: &ChecksRequest<'_>,
    ) -> Result<Functions, EngineError> {
        let mut out = Functions { here: checked, ..Functions::default() };
        let mut readers = HashMap::new();
        let mut then = HashSet::new();
        let earlier = self.readers_of(roots, asof, Some(ask), &mut out, &mut readers, &mut then)?;
        let now = above(&readers, out.here.iter());
        // Those that read one that may read as of an earlier instant, and such ones themselves: what they reach is not known.
        then.extend(above(&readers, then.iter()));
        if earlier && ask.elsewhere.is_some() {
            readers.clear();
            self.readers_of(roots, asof, None, &mut out, &mut readers, &mut HashSet::new())?;
            let here = |name: &str| name.split('/').next() == Some(self.host.as_str());
            let names = roots.iter().map(|(root, _)| root.function_name()).chain(readers.keys().cloned());
            out.here.extend(names.filter(|n| !here(n)));
        }
        let below = above(&readers, out.here.iter());
        if let Some(other) = ask.elsewhere {
            out.theirs_then = below.iter().filter(|name| other.theirs(name)).cloned().collect();
            let known = |name: &&String| now.contains(*name) || then.contains(*name);
            out.theirs = out.theirs_then.iter().filter(known).cloned().collect();
        }
        out.below = Arc::new(below);
        Ok(out)
    }

    /// Puts in `readers`, for each function name that can be reached from `roots` as of `asof`, the names that read it; and
    /// gives whether a cell may be read as of an earlier instant, and in `then` the names whose body may read one so. With
    /// `ask`, a function of which another mesh says it as of `asof` is noted in `out`, and what it reads is left out.
    fn readers_of(
        &self,
        roots: &[(Cell, String)],
        asof: &str,
        ask: Option<&ChecksRequest<'_>>,
        out: &mut Functions,
        readers: &mut HashMap<String, Vec<String>>,
        then: &mut HashSet<String>,
    ) -> Result<bool, EngineError> {
        let mut earlier = roots.iter().any(|(_, at)| at != asof);
        let mut looked: HashSet<(String, String)> = HashSet::new();
        let mut todo: Vec<(String, String)> =
            roots.iter().map(|(root, _)| (root.function_name(), root.fn_hash.clone())).collect();
        // Each name whose functions were asked for: a root's is known by its hash, and is asked for where it is read.
        let mut names: HashSet<String> = HashSet::new();
        while let Some((name, hash)) = todo.pop() {
            if !looked.insert((name.clone(), hash.clone())) {
                continue;
            }
            if ask.is_some_and(|ask| out.elsewhere(&name, &hash, asof, ask)) {
                out.here.insert(name);
                continue;
            }
            let Some(desc) = self.descriptor_of(&hash)?.filter(|d| d.lang != STORED) else { continue };
            // A formula reads so by `asof(c, T)` (SPEC 15.7); how another language does is not known here.
            if desc.lang != "formula" || desc.body.to_ascii_lowercase().contains("asof") {
                earlier = true;
                then.insert(name.clone());
            }
            for input in &desc.inputs {
                readers.entry(input.clone()).or_default().push(name.clone());
                if names.insert(input.clone()) {
                    let bound = self.store.bound_functions(input, asof);
                    let bound = bound.map_err(|e| StoreError::new("bound_functions", e))?;
                    todo.extend(bound.into_iter().map(|h| (input.clone(), h)));
                }
            }
            // A pinned function (`super`) that was never bound to the name it is read by: which input it is of is not said.
            for pin in &self.stopping(&hash, &desc).pinned {
                let known = |input: &String| {
                    let pair = (input.clone(), pin.clone());
                    looked.contains(&pair) || todo.contains(&pair)
                };
                if !desc.inputs.iter().any(known) {
                    todo.extend(desc.inputs.iter().map(|input| (input.clone(), pin.clone())));
                }
            }
        }
        Ok(earlier)
    }

    /// Walks the way on until nothing is left to look at but the cells of which it must be asked first whether they are
    /// another mesh's ([`Walking::waiting`]).
    fn walk(
        &self,
        req: &mut Req<'_>,
        way: &mut Walking,
        out: &mut Walked,
        ask: &ChecksRequest<'_>,
        classes: &mut Classes<'_>,
        functions: &Functions,
    ) -> Result<(), EngineError> {
        while let Some(n) = way.todo.pop() {
            if way.left == 0 {
                out.unfinished = true;
                way.waiting.clear();
                break;
            }
            let (id, cell, at) = (way.nodes[n].id.clone(), way.nodes[n].cell.clone(), way.nodes[n].at.clone());
            let name = cell.function_name();
            let Some(there) = functions.said_elsewhere(&name, &cell.fn_hash, &at, at == way.asof, ask) else {
                way.waiting.push(n);
                continue;
            };
            way.left -= 1;
            if there {
                out.there.push((cell, at));
                continue;
            }
            way.nodes[n].here = true;
            if !functions.below.contains(&name) {
                continue;
            }
            let read = match self.read_by(req, &id, &cell, &at, classes, functions) {
                Ok(read) => read,
                Err(e) if of_store(&e) => return Err(e),
                // The figure has its value; what is below this cell cannot be looked at now.
                Err(_) => {
                    out.unfinished = true;
                    continue;
                }
            };
            for node in read {
                let place = (node.id.clone(), node.at.clone());
                if let Some(&known) = way.places.get(&place) {
                    way.nodes[known].counts |= node.counts;
                } else if (way.todo.len() + way.waiting.len()) as u64 >= way.left {
                    // It would never be its turn.
                    out.unfinished = true;
                } else {
                    way.places.insert(place, way.nodes.len());
                    way.todo.push(way.nodes.len());
                    way.nodes.push(node);
                }
            }
        }
        Ok(())
    }

    /// The check cells of `nodes`, the cells of a figure's way as of `asof`, put in `out`.
    fn checks_of(
        &self,
        nodes: &[Node],
        asof: &str,
        classes: &mut Classes<'_>,
        out: &mut Walked,
    ) -> Result<(), EngineError> {
        for node in nodes.iter().filter(|n| n.here && n.counts) {
            let Some(method) = classes.of(&node.cell, &node.at)? else { continue };
            for check in &method.checks {
                let (ns, fn_name) = check.name.rsplit_once('/').unwrap_or(("", &check.name));
                let given = |n: &String| node.cell.args.get(n).map(|a| (n.clone(), a.clone()));
                let cell = Cell {
                    ns: ns.to_string(),
                    fn_name: fn_name.to_string(),
                    fn_hash: check.hash.clone(),
                    args: check.args.iter().filter_map(given).collect(),
                };
                out.checks.insert(call_of(&cell, &node.at, asof), (cell, node.at.clone()));
            }
        }
        Ok(())
    }

    /// The cells that the evaluation of `cell` (its id `id`) reads as of `at`, those that matter ([`Functions::matter`]).
    fn read_by(
        &self,
        req: &mut Req<'_>,
        id: &str,
        cell: &Cell,
        at: &str,
        classes: &mut Classes<'_>,
        functions: &Functions,
    ) -> Result<Vec<Node>, EngineError> {
        let Some(desc) = self.descriptor_of(&cell.fn_hash)?.filter(|d| d.lang != STORED) else {
            return Ok(Vec::new());
        };
        let (mut passed, told) = req.way(cell, id, &desc, at, false)?;
        // An override answers for the parent's cell that it corrects: read by `super`, with its own arguments (16.10).
        let overrides = classes.of(cell, at)?.is_some();
        let same = |c: &Cell| overrides && c.fn_name == cell.fn_name && c.args == cell.args;
        if !told {
            // Whether such a cell was read by `super`, by its name or in both ways, its inputs do not say. The body does.
            let mut doubt = false;
            for p in &passed {
                if let Passed::Cell { cell: c, at: None, .. } = p {
                    doubt |= same(c) && classes.of(c, at)?.is_some_and(|m| !m.checks.is_empty());
                }
            }
            if doubt {
                passed = req.way(cell, id, &desc, at, true)?.0;
            }
        }
        let mut out = Vec::new();
        for p in passed {
            match p {
                Passed::Cell { id, cell: c, at: earlier, pinned } if functions.matter(&c.function_name()) => {
                    let counts = !(pinned && same(&c));
                    out.push(Node { id, cell: c, at: earlier.unwrap_or_else(|| at.to_string()), counts, here: false });
                }
                Passed::Slice(s) if functions.matter(&s.fn_name) => {
                    let cells = req.listed_cells(&s, at)?;
                    let node = |(id, cell)| Node { id, cell, at: at.to_string(), counts: true, here: false };
                    out.extend(cells.into_iter().map(node));
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// What each of the checks says, in the order given, each worked out with fuel of its own; and whether what was made for
    /// them is stored.
    fn words(
        &self,
        req: &mut Req<'_>,
        checks: &[(String, (Cell, String))],
    ) -> Result<(Vec<CheckStatus>, bool), EngineError> {
        let mut left = self.work_limit;
        let mut said = Vec::with_capacity(checks.len());
        for (_, (cell, at)) in checks {
            let budget = Budget::with_work(self.fuel, left);
            req.set_budget(budget.share());
            said.push(self.word(req, cell, at)?);
            left = budget.work_left();
        }
        let unwritten = match req.flush() {
            Ok(()) => HashSet::new(),
            // A check that needs a receipt has none now (SPEC 9.9): it could not be asked.
            Err(EngineError::NamespaceSuspended { .. }) => req.unwritten(),
            Err(e) => return Err(e),
        };
        let word = |(word, hash): (CheckStatus, String)| match unwritten.contains(&hash) {
            true => CheckStatus::NotChecked,
            false => word,
        };
        Ok((said.into_iter().map(word).collect(), unwritten.is_empty()))
    }

    /// What the check `cell` says as of `at`, with its receipt's hash: anything but one of the three words is `not_checked`.
    fn word(&self, req: &mut Req<'_>, cell: &Cell, at: &str) -> Result<(CheckStatus, String), EngineError> {
        let nothing = Ok((CheckStatus::NotChecked, String::new()));
        let asked = (|| {
            if !req.means(&cell.function_name(), at, &cell.fn_hash)? {
                return Ok(None);
            }
            let Some(desc) = self.descriptor_of(&cell.fn_hash)? else { return Ok(None) };
            check_args(cell, &desc).map_err(EngineError::Invalid)?;
            req.ask(cell, &desc, at).map(Some)
        })();
        match asked {
            Ok(Some(Done::Value(a))) => match &a.value {
                Scalar::String(s) => Ok(match CheckStatus::from_name(s) {
                    Some(w @ (CheckStatus::Agreed | CheckStatus::Explained | CheckStatus::NotAgreed)) => {
                        (w, a.hash.clone())
                    }
                    _ => (CheckStatus::NotChecked, a.hash.clone()),
                }),
                _ => nothing,
            },
            Ok(_) => nothing,
            Err(e) if of_store(&e) => Err(e),
            Err(_) => nothing,
        }
    }
}
