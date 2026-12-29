//! Slices (SPEC 4.4, 15.13): slice objects from a function and a pattern, back from a
//! manifest's slice object, the cells of a computed function's extent, and the type order.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use datumesh_core::json::Value;
use datumesh_core::{Arg, Args, Cell, Error, ErrorCode, FunctionDescriptor, Scalar, Slice, Type};
use datumesh_store::KeySet;

use crate::runtime::{Pattern, SlicePattern};

/// The most cells a slice over a computed function may enumerate (SPEC 15.12, 15.13).
pub(crate) const MAX_CELLS: u128 = 1_048_576;

/// What a slice is over.
#[derive(Clone, Debug)]
pub(crate) enum Spec {
    /// The cells of a function matching a pattern.
    Cells { pattern: SlicePattern },
    /// The versions of one stored cell with `tx` in `[from, to]` (the slice object has the
    /// cell and `from`; `to` is an asof candidate).
    Versions { to: String },
    /// The cells of a stored function matching a pattern whose value is the one the slice object has.
    Valued { pattern: SlicePattern },
}

/// Two lexical values of `ty` in the type's order (SPEC 15.13): numbers and integers
/// numerically, dates and instants chronologically (their canonical text order), years and
/// months by their text (fixed width), strings by code point (UTF-8 byte order), `false`
/// before `true`.
pub(crate) fn cmp_lexical(ty: Type, a: &str, b: &str) -> Ordering {
    match ty {
        Type::Number | Type::Integer => cmp_numbers(a, b),
        Type::Boolean => (a == "true").cmp(&(b == "true")),
        _ => a.cmp(b),
    }
}

/// Two canonical decimal numbers (SPEC 3.1), numerically.
fn cmp_numbers(a: &str, b: &str) -> Ordering {
    let (an, a) = a.strip_prefix('-').map_or((false, a), |x| (true, x));
    let (bn, b) = b.strip_prefix('-').map_or((false, b), |x| (true, x));
    let magnitude = || {
        let (ai, af) = a.split_once('.').unwrap_or((a, ""));
        let (bi, bf) = b.split_once('.').unwrap_or((b, ""));
        ai.len().cmp(&bi.len()).then_with(|| ai.cmp(bi)).then_with(|| af.cmp(bf))
    };
    match (an, bn) {
        (false, false) => magnitude(),
        (true, true) => magnitude().reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

fn invalid(code: ErrorCode, path: String, detail: impl Into<String>) -> Error {
    Error::new(code, path, detail)
}

/// Checks `pattern` against the function's signature (every declared argument, of its type;
/// ranges over `number`, `date`, `instant` or `string`; at least one open or ranged) and makes
/// the slice object of `fn_name` (`<ns>/<fn>`) over `fn_hash`.
pub(crate) fn cells_slice(
    fn_name: &str,
    fn_hash: &str,
    desc: &FunctionDescriptor,
    pattern: &SlicePattern,
) -> Result<Slice, Error> {
    let decl = &desc.signature.args;
    for k in pattern.keys() {
        if !decl.contains_key(k) {
            return Err(invalid(
                ErrorCode::ArgUnknown,
                format!("$.args.{k}"),
                "the function declares no such argument",
            ));
        }
    }
    for k in decl.keys() {
        if !pattern.contains_key(k) {
            return Err(invalid(
                ErrorCode::ArgMissing,
                format!("$.args.{k}"),
                "a declared argument is not in the pattern",
            ));
        }
    }
    let mut args = Vec::new();
    let mut open = false;
    for (k, p) in pattern {
        let ty = decl[k].ty;
        let path = format!("$.args.{k}");
        let v = match p {
            Pattern::Value(s) => {
                if s.ty() != ty {
                    return Err(invalid(ErrorCode::ArgType, path, "type differs from the declaration"));
                }
                s.to_value()
            }
            Pattern::Open => {
                open = true;
                Value::String("*".into())
            }
            Pattern::Range { lo, hi } => {
                open = true;
                if lo.ty() != ty || hi.ty() != ty {
                    return Err(invalid(ErrorCode::ArgType, path, "a range's ends are of the argument's type"));
                }
                if matches!(ty, Type::Boolean | Type::Blob) {
                    return Err(invalid(
                        ErrorCode::CanonType,
                        path,
                        format!("a {} argument has no range", ty.as_str()),
                    ));
                }
                Value::Object(vec![
                    ("hi".into(), Value::String(hi.lexical().into())),
                    ("lo".into(), Value::String(lo.lexical().into())),
                    ("type".into(), Value::String(ty.as_str().into())),
                ])
            }
        };
        args.push((k.clone(), v));
    }
    if !open {
        return Err(invalid(
            ErrorCode::Slice,
            "$.args".into(),
            "a slice has an open or ranged argument: read the cell",
        ));
    }
    let (ns, f) = fn_name.rsplit_once('/').unwrap_or(("", fn_name));
    Slice::from_value(&Value::Object(vec![
        ("args".into(), Value::Object(args)),
        ("fn".into(), Value::String(f.into())),
        ("fn_hash".into(), Value::String(fn_hash.into())),
        ("ns".into(), Value::String(ns.into())),
    ]))
}

/// Whether the arguments `args` of a cell are those of `pattern`: a bound one equal, a ranged one within, any value for an open one.
pub(crate) fn holds(pattern: &SlicePattern, args: &Args) -> bool {
    pattern.iter().all(|(k, p)| match (args.get(k).and_then(Arg::scalar), p) {
        (Some(v), Pattern::Value(bound)) => v == bound,
        (Some(_), Pattern::Open) => true,
        (Some(v), Pattern::Range { lo, hi }) => {
            v.ty() == lo.ty()
                && cmp_lexical(v.ty(), lo.lexical(), v.lexical()) != Ordering::Greater
                && cmp_lexical(v.ty(), v.lexical(), hi.lexical()) != Ordering::Greater
        }
        (None, _) => false,
    })
}

/// Two cells of the slice `pattern` in key order (SPEC 15.13), as the store gives a stored function's: by the open and
/// ranged arguments in ascending name order, each by its type's name and then in that type's order.
pub(crate) fn cmp_keys(pattern: &SlicePattern, a: &Args, b: &Args) -> Ordering {
    pattern
        .iter()
        .filter(|(_, p)| !matches!(p, Pattern::Value(_)))
        .filter_map(|(k, _)| a.get(k).and_then(Arg::scalar).zip(b.get(k).and_then(Arg::scalar)))
        .map(|(x, y)| {
            let types = x.ty().as_str().cmp(y.ty().as_str());
            types.then_with(|| cmp_lexical(x.ty(), x.lexical(), y.lexical()))
        })
        .find(|o| o.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// The version slice of `cell` over `[from, to]`.
pub(crate) fn versions_slice(cell: &Cell, from: &str, to: &str) -> Result<Slice, Error> {
    Slice::from_value(&Value::Object(vec![
        ("cell".into(), cell.to_value()),
        ("from".into(), Value::String(from.into())),
        ("to".into(), Value::String(to.into())),
    ]))
}

/// The cell whose versions the slice object is over; none for any other.
pub(crate) fn versions_cell(slice: &Slice) -> Option<Cell> {
    if !slice.is_version_slice() {
        return None;
    }
    Cell::from_value(slice.to_value().get("cell")?).ok()
}

/// What a slice object (a manifest's) is over: back from its JSON form.
pub(crate) fn spec_of(slice: &Slice) -> Option<Spec> {
    let v = slice.to_value();
    let Value::Object(m) = &v else { return None };
    let get = |k: &str| m.iter().find(|(n, _)| n == k).map(|(_, x)| x);
    if slice.is_version_slice() {
        Cell::from_value(get("cell")?).ok()?;
        return Some(Spec::Versions { to: get("to")?.as_str()?.to_string() });
    }
    if let Some((cells, _)) = slice.value_part() {
        let Some(Spec::Cells { pattern }) = spec_of(cells) else { return None };
        return Some(Spec::Valued { pattern });
    }
    let Value::Object(args) = get("args")? else { return None };
    let mut pattern = BTreeMap::new();
    for (k, a) in args {
        let p = match a {
            Value::String(s) if s == "*" => Pattern::Open,
            Value::Object(r) if r.len() == 3 && r.iter().any(|(n, _)| n == "lo") => {
                let field = |n: &str| r.iter().find(|(x, _)| x == n).and_then(|(_, v)| v.as_str());
                let ty = Type::from_name(field("type")?)?;
                Pattern::Range {
                    lo: Scalar::from_lexical(ty, field("lo")?).ok()?,
                    hi: Scalar::from_lexical(ty, field("hi")?).ok()?,
                }
            }
            other => Pattern::Value(Scalar::from_json(&other.to_jcs()).ok()?),
        };
        pattern.insert(k.clone(), p);
    }
    Some(Spec::Cells { pattern })
}

/// The cells of a computed function's slice (SPEC 15.13), in key order: for each open or
/// ranged argument (ascending name order), the values of its `extent` within the pattern;
/// without an extent, a range over a `date` (every day) or a `number` (every integer) is
/// enumerated, anything else is refused (`E_SLICE`: SPEC's define-time `E_FORMULA_UNBOUNDED`).
pub(crate) fn extent_cells(
    fn_name: &str,
    fn_hash: &str,
    desc: &FunctionDescriptor,
    pattern: &SlicePattern,
) -> Result<Vec<Cell>, Error> {
    let mut lists: Vec<(String, Vec<Scalar>)> = Vec::new();
    for (k, p) in pattern {
        let ty = desc.signature.args.get(k).map(|d| d.ty).unwrap_or(Type::String);
        let path = format!("$.args.{k}");
        let values = match p {
            Pattern::Value(v) => vec![v.clone()],
            Pattern::Open | Pattern::Range { .. } => {
                let within = |v: &str| match p {
                    Pattern::Range { lo, hi } => {
                        cmp_lexical(ty, lo.lexical(), v) != Ordering::Greater
                            && cmp_lexical(ty, v, hi.lexical()) != Ordering::Greater
                    }
                    _ => true,
                };
                match (desc.extents.get(k), p) {
                    (Some(datumesh_core::Extent::Values(vs)), _) => vs
                        .iter()
                        .filter(|v| within(v))
                        .map(|v| Scalar::from_lexical(ty, v))
                        .collect::<Result<Vec<_>, _>>()?,
                    (Some(datumesh_core::Extent::Range { lo, hi }), _) => {
                        let (lo, hi) = match p {
                            Pattern::Range { lo: plo, hi: phi } => {
                                (max_lex(ty, lo, plo.lexical()).to_string(), min_lex(ty, hi, phi.lexical()).to_string())
                            }
                            _ => (lo.clone(), hi.clone()),
                        };
                        enumerate(ty, &lo, &hi, &path)?
                    }
                    (None, Pattern::Range { lo, hi }) => enumerate(ty, lo.lexical(), hi.lexical(), &path)?,
                    (None, _) => {
                        return Err(invalid(
                            ErrorCode::Slice,
                            path,
                            "an open argument of a computed function without an extent (E_FORMULA_UNBOUNDED)",
                        ))
                    }
                    (Some(_), _) => {
                        return Err(invalid(ErrorCode::Slice, path, "an extent this engine does not know"));
                    }
                }
            }
        };
        lists.push((k.clone(), values));
    }
    let total = lists.iter().fold(1u128, |n, (_, v)| n.saturating_mul(v.len() as u128));
    if total > MAX_CELLS {
        return Err(invalid(ErrorCode::CanonLimit, "$.args".into(), "a slice of more than 1,048,576 cells"));
    }
    let mut out: Vec<Args> = vec![Args::new()];
    for (name, values) in &lists {
        let mut next = Vec::with_capacity(out.len() * values.len());
        for a in &out {
            for v in values {
                let mut b = a.clone();
                b.insert(name.clone(), Arg::Value(v.clone()));
                next.push(b);
            }
        }
        out = next;
    }
    let (ns, f) = fn_name.rsplit_once('/').unwrap_or(("", fn_name));
    Ok(out.into_iter().map(|args| Cell { ns: ns.into(), fn_name: f.into(), fn_hash: fn_hash.into(), args }).collect())
}

/// The cells a runtime gives for a slice of a computed function, in place of its extent (SPEC 15.13, "A slice at the keys
/// of a list"): in key order, each once. Or, for a stored function, the keys at which its cells are read: which cells stand
/// there only the store knows.
#[derive(Debug)]
pub(crate) struct Given {
    /// None for a stored function.
    pub(crate) cells: Vec<Cell>,
    /// Of a stored function, and only then.
    pub(crate) keys: Option<Arc<KeySet>>,
    /// The key the read is kept and found by. The slice object does not say which cells were given, so its id alone
    /// would find the members of one list for another's: the id, and a hash of the cells' open arguments.
    pub(crate) key: String,
}

impl Given {
    /// Checks each of `cells` against the signature and `pattern`, and puts them in key order.
    pub(crate) fn new(
        slice: &Slice,
        desc: &FunctionDescriptor,
        pattern: &SlicePattern,
        cells: &[Args],
    ) -> Result<Given, Error> {
        if cells.len() as u128 > MAX_CELLS {
            return Err(invalid(ErrorCode::CanonLimit, "$.args".into(), "a slice of more than 1,048,576 cells"));
        }
        let outside =
            |k: &str| invalid(ErrorCode::Slice, format!("$.args.{k}"), "a given cell is not one of the slice");
        let mut list: Vec<&Args> = Vec::with_capacity(cells.len());
        for args in cells {
            if let Some(k) = args.keys().find(|k| !pattern.contains_key(*k)) {
                return Err(outside(k));
            }
            for (k, p) in pattern {
                let v = args.get(k).and_then(Arg::scalar).ok_or_else(|| outside(k))?;
                let ty = desc.signature.args.get(k).map(|d| d.ty).ok_or_else(|| outside(k))?;
                let within = v.ty() == ty
                    && match p {
                        Pattern::Value(x) => x == v,
                        Pattern::Open => true,
                        Pattern::Range { lo, hi } => {
                            cmp_lexical(ty, lo.lexical(), v.lexical()) != Ordering::Greater
                                && cmp_lexical(ty, v.lexical(), hi.lexical()) != Ordering::Greater
                        }
                    };
                if !within {
                    return Err(outside(k));
                }
            }
            list.push(args);
        }
        let order = |a: &&Args, b: &&Args| {
            let pairs = a.values().filter_map(Arg::scalar).zip(b.values().filter_map(Arg::scalar));
            pairs
                .map(|(x, y)| cmp_lexical(x.ty(), x.lexical(), y.lexical()))
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal)
        };
        if !list.windows(2).all(|w| order(&w[0], &w[1]).is_lt()) {
            list.sort_by(order);
            list.dedup();
        }
        let function = slice.function_name();
        let (ns, f) = function.rsplit_once('/').unwrap_or(("", &function));
        let cell = |args: &Args| Cell {
            ns: ns.into(),
            fn_name: f.into(),
            fn_hash: slice.fn_hash().into(),
            args: args.clone(),
        };
        let mut open = String::new();
        for args in &list {
            for (k, _) in pattern.iter().filter(|(_, p)| !matches!(p, Pattern::Value(_))) {
                let v = args.get(k).and_then(Arg::scalar).map(Scalar::lexical).unwrap_or_default();
                // Each with its length before it: no two lists give one text.
                open.push_str(&v.len().to_string());
                open.push(':');
                open.push_str(v);
            }
        }
        let key = format!("{}@{}", slice.id(), datumesh_core::sha256_hex(open.as_bytes()));
        Ok(Given { cells: list.into_iter().map(cell).collect(), keys: None, key })
    }

    /// The keys `keys` of the slice of cells `slice` of a stored function: of open or ranged arguments of `pattern`, each value
    /// of its argument's type and within its range.
    pub(crate) fn at_keys(
        slice: &Slice,
        desc: &FunctionDescriptor,
        pattern: &SlicePattern,
        keys: KeySet,
    ) -> Result<Given, Error> {
        if keys.len() as u128 > MAX_CELLS {
            return Err(invalid(ErrorCode::CanonLimit, "$.args".into(), "a slice at more than 1,048,576 keys"));
        }
        let outside = |k: &str| invalid(ErrorCode::Slice, format!("$.args.{k}"), "a key is not one of the slice's");
        let mut text = String::new();
        let mut put = |t: &str| {
            // Each with its length before it: no two sets of keys give one text.
            text.push_str(&t.len().to_string());
            text.push(':');
            text.push_str(t);
        };
        for (i, n) in keys.names().iter().enumerate() {
            let ty = desc.signature.args.get(n).map(|d| d.ty).ok_or_else(|| outside(n))?;
            let p = pattern.get(n).filter(|p| !matches!(p, Pattern::Value(_))).ok_or_else(|| outside(n))?;
            let within = |v: &Scalar| {
                v.ty() == ty
                    && match p {
                        Pattern::Range { lo, hi } => {
                            cmp_lexical(ty, lo.lexical(), v.lexical()) != Ordering::Greater
                                && cmp_lexical(ty, v.lexical(), hi.lexical()) != Ordering::Greater
                        }
                        _ => true,
                    }
            };
            if !keys.keys().all(|k| k.get(i).is_some_and(within)) {
                return Err(outside(n));
            }
            put(n);
        }
        put("");
        // The types are the arguments', so the texts alone tell the keys apart.
        keys.keys().flatten().for_each(|v| put(v.lexical()));
        let key = format!("{}@keys:{}", slice.id(), datumesh_core::sha256_hex(text.as_bytes()));
        Ok(Given { cells: Vec::new(), keys: Some(Arc::new(keys)), key })
    }
}

fn max_lex<'a>(ty: Type, a: &'a str, b: &'a str) -> &'a str {
    if cmp_lexical(ty, a, b) == Ordering::Less {
        b
    } else {
        a
    }
}

fn min_lex<'a>(ty: Type, a: &'a str, b: &'a str) -> &'a str {
    if cmp_lexical(ty, a, b) == Ordering::Greater {
        b
    } else {
        a
    }
}

/// Every day (a `date`), integer (an `integer` or a `number`), year (a `year`) or month (a
/// `month`) in `[lo, hi]`, ends rounded inward (a number's; years and months are whole).
fn enumerate(ty: Type, lo: &str, hi: &str, path: &str) -> Result<Vec<Scalar>, Error> {
    let unbounded =
        || invalid(ErrorCode::Slice, path.to_string(), "a range that cannot be enumerated (E_FORMULA_UNBOUNDED)");
    let too_many = || invalid(ErrorCode::CanonLimit, path.to_string(), "a slice of more than 1,048,576 cells");
    let (a, b) = match ty {
        Type::Number | Type::Integer => (ceil(lo).ok_or_else(unbounded)?, floor(hi).ok_or_else(unbounded)?),
        Type::Date => (day_number(lo).ok_or_else(unbounded)?, day_number(hi).ok_or_else(unbounded)?),
        Type::Year => (year_number(lo).ok_or_else(unbounded)?, year_number(hi).ok_or_else(unbounded)?),
        Type::Month => (month_number(lo).ok_or_else(unbounded)?, month_number(hi).ok_or_else(unbounded)?),
        _ => return Err(unbounded()),
    };
    if a > b {
        return Ok(Vec::new());
    }
    if (b - a) as u128 >= MAX_CELLS {
        return Err(too_many());
    }
    (a..=b)
        .map(|n| match ty {
            Type::Number | Type::Integer => Scalar::from_lexical(ty, &n.to_string()),
            Type::Year => Scalar::from_lexical(Type::Year, &format!("{n:04}")),
            Type::Month => {
                Scalar::from_lexical(Type::Month, &format!("{:04}-{:02}", n.div_euclid(12), n.rem_euclid(12) + 1))
            }
            _ => Scalar::from_lexical(Type::Date, &date_of(n)),
        })
        .collect()
}

/// A `YYYY` year as its number (its year index: the number of years since year 0).
fn year_number(s: &str) -> Option<i128> {
    if s.len() != 4 {
        return None;
    }
    s.parse().ok()
}

/// A `YYYY-MM` month as its index: twelve times the year, plus the month less one.
fn month_number(s: &str) -> Option<i128> {
    let (y, m) = s.split_once('-')?;
    Some(year_number(y)? * 12 + m.parse::<i128>().ok()? - 1)
}

/// The integer part of a canonical decimal, and whether it had a fraction.
fn split_int(s: &str) -> Option<(i128, bool)> {
    let (i, f) = s.split_once('.').unwrap_or((s, ""));
    if i.trim_start_matches('-').len() > 36 {
        return None;
    }
    Some((i.parse().ok()?, !f.is_empty()))
}

fn ceil(s: &str) -> Option<i128> {
    let (i, frac) = split_int(s)?;
    Some(if frac && !s.starts_with('-') { i + 1 } else { i })
}

fn floor(s: &str) -> Option<i128> {
    let (i, frac) = split_int(s)?;
    Some(if frac && s.starts_with('-') { i - 1 } else { i })
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date (Howard Hinnant's algorithm).
fn day_number(s: &str) -> Option<i128> {
    let y: i128 = s.get(0..4)?.parse().ok()?;
    let m: i128 = s.get(5..7)?.parse().ok()?;
    let d: i128 = s.get(8..10)?.parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn date_of(n: i128) -> String {
    let (y, m, d) = crate::clock::civil_from_days(n as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_and_days() {
        assert_eq!(cmp_numbers("9", "10"), Ordering::Less);
        assert_eq!(cmp_numbers("-1.5", "-1"), Ordering::Less);
        assert_eq!(cmp_numbers("0.45", "0.5"), Ordering::Less);
        assert_eq!((ceil("1.5"), floor("1.5"), ceil("-1.5"), floor("-1.5")), (Some(2), Some(1), Some(-1), Some(-2)));
        for s in ["1970-01-01", "2000-02-29", "2024-12-31", "0001-01-01", "9999-12-31"] {
            assert_eq!(date_of(day_number(s).unwrap()), s);
        }
        assert_eq!(day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(), 2);
    }
}
