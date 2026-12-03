//! Type-directed disambiguation, without types: a port of
//! byterun/disambiguate.c (a translation of camlpyrun/disambiguate.py, see
//! its docstring for the rules).
//!
//! OCaml's type checker knows the type expected where a constructor or a
//! record field is used, and may use it to pick a constructor or field
//! that is not the one in scope. The interpreter has no types. It looks
//! up the name in scope, and when that cannot be right, chooses among all
//! the constructors or fields declared with that name so far (Declared in
//! env.rs) using what it can see: the arity it is written with, the
//! expected type when known (a Hint), the files involved, and hints from
//! files (bootstrap/hints/).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Bytes, Expr, Loc, Name, Pat, PatDesc};
use crate::env::*;
use crate::interp::{fatal, fatal_at, show};

/// The number of arguments a constructor is written with (see
/// written_arity), when unknown.
pub const ARITY_UNKNOWN: i64 = -2;

// -- Files and units ---------------------------------------------------------------

struct FileHint {
    suffix: Vec<u8>,
    unit: Vec<u8>,
    type_: Vec<u8>,
    repr: Option<(i64, i64)>,
}

#[derive(Default)]
struct State {
    /// the units a source file mentions
    file_units: HashMap<Bytes, Vec<Name>>,
    /// the source file (without extension) of each unit
    unit_files: HashMap<Vec<u8>, Bytes>,
    /// "NAME:LINE:COLUMN" -> the hints
    hints: HashMap<Vec<u8>, Vec<FileHint>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Set by the driver: the units a source file mentions.
pub fn set_file_units(file: &[u8], units: Vec<Name>) {
    STATE.with(|s| s.borrow_mut().file_units.insert(file.into(), units));
}

/// Set by the driver: the source file (without extension) of a unit.
pub fn set_unit_file(unit: &[u8], file: Bytes) {
    STATE.with(|s| s.borrow_mut().unit_files.insert(unit.to_vec(), file));
}

fn find_unit_file(unit: &[u8]) -> Option<Bytes> {
    STATE.with(|s| s.borrow().unit_files.get(unit).cloned())
}

/// The source file (without extension) of a compilation unit.
fn unit_file(unit: &[u8]) -> Option<Bytes> {
    if let Some(f) = find_unit_file(unit) {
        return Some(f);
    }
    let rest = unit.strip_prefix(b"Stdlib__")?;
    // (as Python's capitalize: the rest in lower case)
    let mut name = rest.to_ascii_lowercase();
    if let Some(c) = name.first_mut() {
        *c = c.to_ascii_uppercase();
    }
    find_unit_file(&name)
}

/// Can the file `where_` is in use the types of `origin` (a file without
/// extension): is it the file itself, or one of the units it mentions?
fn visible_origin(where_: Option<&Loc>, origin: Option<&Bytes>) -> bool {
    let (Some(w), Some(origin)) = (where_, origin) else { return false };
    if strip_extension(&w.file) == *origin {
        return true;
    }
    let units = STATE.with(|s| s.borrow().file_units.get(&w.file).cloned());
    let Some(units) = units else { return false };
    units.iter().any(|u| find_unit_file(u).as_ref() == Some(origin))
}

fn same_string(a: Option<&Bytes>, b: Option<&Bytes>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

// -- Hints ---------------------------------------------------------------------------

fn hint_key(name: &[u8], line: i64, col: i64) -> Vec<u8> {
    [name, format!(":{line}:{col}").as_bytes()].concat()
}

/// Read a file of hints: lines `FILE:LINE:COLUMN NAME UNIT.PATH [TAG/ARITY]`,
/// meaning that the constructor NAME used at FILE:LINE:COLUMN (FILE: a
/// suffix of the path) is that of the type PATH (e.g. t or M.t, possibly a
/// suffix of its path) declared in the compilation unit UNIT; `#` starts a
/// comment.
pub fn load_hints(path: &str) {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(_) => fatal(format!("cannot open {path}")),
    };
    for line in text.split(|&c| c == b'\n') {
        let line = match line.iter().position(|&c| c == b'#') {
            Some(i) => &line[..i],
            None => line,
        };
        let words: Vec<&[u8]> = line.split(|c| c.is_ascii_whitespace()).filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            continue;
        }
        if words.len() < 3 {
            fatal(format!("{path}: bad hint line: {}", show(line)));
        }
        let (where_, name, type_) = (words[0], words[1], words[2]);
        // FILE:LINE:COLUMN
        let c2 = where_.iter().rposition(|&c| c == b':').unwrap_or_else(|| fatal("bad hint location"));
        let c1 = where_[..c2].iter().rposition(|&c| c == b':').unwrap_or_else(|| fatal("bad hint location"));
        let number = |b: &[u8]| -> i64 { show(b).parse().unwrap_or(0) };
        let Some(dot) = type_.iter().position(|&c| c == b'.') else {
            fatal(format!("{path}: bad hint type {}", show(type_)))
        };
        let repr = words.get(3).map(|r| {
            let s = show(r);
            let mut parts = s.splitn(2, '/');
            let tag = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            let arity = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
            (tag, arity)
        });
        let h = FileHint {
            suffix: where_[..c1].to_vec(),
            unit: type_[..dot].to_vec(),
            type_: type_[dot + 1..].to_vec(),
            repr,
        };
        let k = hint_key(name, number(&where_[c1 + 1..c2]), number(&where_[c2 + 1..]));
        STATE.with(|s| s.borrow_mut().hints.entry(k).or_default().push(h));
    }
}

/// (tag, arity) of a constructor, as the type checker counts: an inline
/// record is one argument.
fn representation_arity(c: &Constructor) -> i64 {
    if c.record.is_some() { 1 } else { c.arity }
}

/// The constructor `name` used at `where_`, if there is a hint for it.
fn hinted_constructor(name: &[u8], where_: Option<&Loc>) -> Option<Rc<Constructor>> {
    let w = where_?;
    let s = short_name(name);
    let k = hint_key(s, w.line, w.col);
    STATE.with(|st| {
        let st = st.borrow();
        let hints = st.hints.get(&k)?;
        for h in hints {
            if !w.file.ends_with(&h.suffix) {
                continue;
            }
            // (unit_file borrows the state too)
            let origin = {
                let f = st.unit_files.get(&h.unit).cloned();
                f.or_else(|| {
                    let rest = h.unit.strip_prefix(b"Stdlib__")?;
                    let mut n = rest.to_ascii_lowercase();
                    if let Some(c) = n.first_mut() {
                        *c = c.to_ascii_uppercase();
                    }
                    st.unit_files.get(&n).cloned()
                })
            };
            let dot_type = [b".", &h.type_[..]].concat();
            let (found, distinct) = with_constructors(s, |all| {
                let mut found: Option<Rc<Constructor>> = None;
                let mut distinct = true;
                for x in all {
                    let Some(t) = &x.type_info else { continue };
                    if !same_string(x.origin.as_ref(), origin.as_ref()) {
                        continue;
                    }
                    if *t.name != *h.type_ && !t.name.ends_with(&dot_type) {
                        continue;
                    }
                    if let Some((tag, arity)) = h.repr {
                        if x.tag != tag || representation_arity(x) != arity {
                            continue;
                        }
                    }
                    if let Some(f) = &found {
                        if f.tag != x.tag || f.arity != x.arity {
                            distinct = false;
                        }
                    }
                    found = Some(x.clone());
                }
                (found, distinct)
            });
            match found {
                Some(f) if distinct => return Some(f),
                _ => fatal(format!(
                    "hint {}.{} for {}: no single candidate (in {})",
                    show(&h.unit),
                    show(&h.type_),
                    show(name),
                    origin.map_or("?".to_string(), |o| show(&o))
                )),
            }
        }
        None
    })
}

// -- Constructors ----------------------------------------------------------------------

/// Does the constructor c have the type described by the hint (not the
/// exception hint)?
fn has_type(c: &Constructor, hint: &Hint) -> bool {
    let Some(t) = &c.type_info else { return false };
    match hint {
        Hint::Names(names) => names.iter().all(|n| t.has_constructor(n)),
        Hint::Type(u) => Rc::ptr_eq(t, u),
        Hint::Exception => false,
    }
}

/// The constructor `short` would be used with: its expected type (hint)
/// and its written arity.
struct Use<'a> {
    short: &'a [u8],
    hint: Option<&'a Rc<Hint>>,
    arity: i64,
}

/// Does the hint describe a variant type with this constructor? (Not if
/// it is only the name itself, e.g. the siblings of Error in `function
/// Error e -> ... | _ -> ...`)
fn variant_fits(u: &Use) -> bool {
    let hint = u.hint.unwrap();
    if let Hint::Names(names) = &**hint {
        if names.iter().all(|n| &**n == u.short) {
            return false;
        }
    }
    with_constructors(u.short, |all| all.iter().any(|y| y.slot.is_none() && has_type(y, hint)))
}

fn fits(u: &Use, x: &Constructor, exact: bool) -> bool {
    match u.hint {
        Some(h) if matches!(**h, Hint::Exception) => {
            if x.slot.is_none() {
                return false;
            }
        }
        Some(h) => {
            if x.slot.is_none() {
                if !has_type(x, h) {
                    return false;
                }
            } else if variant_fits(u) {
                // Exceptions and other extension constructors have no
                // type_info: they fit a hint unless a variant type does
                return false;
            }
        }
        None => {}
    }
    let arity = u.arity;
    if arity == ARITY_UNKNOWN {
        return true;
    }
    if arity == 0 || x.arity == 0 {
        return arity == x.arity;
    }
    // (inexact: a constructor with one argument given a tuple)
    x.arity == arity || arity == -1 || (!exact && x.arity == 1)
}

/// The groups of candidates, in order (see the docstring of
/// disambiguate.py).
#[derive(Clone, Copy)]
enum Group {
    SameFile,
    Mentioned,
    OfUnit,
    Everywhere,
}

fn in_group(
    g: Group,
    x: &Constructor,
    c: Option<&Rc<Constructor>>,
    where_: Option<&Loc>,
    origin: Option<&Bytes>,
) -> bool {
    match g {
        Group::SameFile => matches!(c, Some(c) if c.origin.is_some() && same_string(x.origin.as_ref(), c.origin.as_ref())),
        Group::Mentioned => visible_origin(where_, x.origin.as_ref()),
        Group::OfUnit => {
            visible_origin(where_, x.origin.as_ref()) && origin.is_some() && same_string(x.origin.as_ref(), origin)
        }
        Group::Everywhere => true,
    }
}

/// A constructor `name` not in scope: the last one declared, if all those
/// of that name are the same, as far as the representation of values goes.
fn constructor_out_of_scope(name: &[u8], where_: Option<&Loc>) -> Rc<Constructor> {
    with_constructors(short_name(name), |all| {
        let Some(last) = all.last() else { fatal_at(where_, format!("Unbound constructor {}", show(name))) };
        if all.iter().any(|x| x.tag != last.tag || x.arity != last.arity) {
            fatal_at(
                where_,
                format!("ambiguous constructor {} (out of scope, {} candidates)", show(name), all.len()),
            );
        }
        last.clone()
    })
}

/// See `constructor`: `c` is the constructor in scope; `applied_in`, for
/// `M.f C`, M.
fn resolve_constructor(
    env: &Rc<Env>,
    name: &[u8],
    c: Option<Rc<Constructor>>,
    hint: Option<&Rc<Hint>>,
    arity: i64,
    where_: Option<&Loc>,
    applied_in: Option<&Name>,
) -> Rc<Constructor> {
    let u = Use { short: short_name(name), hint, arity };
    if let Some(x) = hinted_constructor(name, where_) {
        return x;
    }
    if (hint.is_some() || arity != ARITY_UNKNOWN) && !matches!(&c, Some(c) if fits(&u, c, false)) {
        // an exception hidden by a type declared after it
        if let Some(Entry::Constructor(e)) = env_find_in(env, Ns::Exception, name) {
            if !matches!(&c, Some(c) if Rc::ptr_eq(c, &e)) && fits(&u, &e, true) {
                return e;
            }
        }
        let origin = applied_in.and_then(|m| unit_file(m));
        let all = with_constructors(u.short, |all| all.to_vec());
        for g in [Group::SameFile, Group::Mentioned, Group::OfUnit, Group::Everywhere] {
            for exact in [true, false] {
                let mut last: Option<&Rc<Constructor>> = None;
                let mut distinct = true;
                for y in &all {
                    if !in_group(g, y, c.as_ref(), where_, origin.as_ref()) || !fits(&u, y, exact) {
                        continue;
                    }
                    if let Some(l) = last {
                        if l.tag != y.tag || l.arity != y.arity {
                            distinct = false;
                        }
                    }
                    last = Some(y);
                }
                if let Some(l) = last {
                    if distinct {
                        return l.clone();
                    }
                }
            }
        }
    }
    if let Some(c) = c {
        return c;
    }
    constructor_out_of_scope(name, where_)
}

/// The constructor `name` used at `where_`, as the type checker would pick
/// it. `hint`: the expected type, if known; `arity`: the number of
/// arguments it is written with (ARITY_UNKNOWN; -1 if some, but we can't
/// tell how many).
pub fn constructor(
    env: &Rc<Env>,
    name: &[u8],
    hint: Option<&Rc<Hint>>,
    arity: i64,
    where_: Option<&Loc>,
) -> Rc<Constructor> {
    let c = env_find_in(env, Ns::Constructor, name).and_then(|e| e.constructor());
    resolve_constructor(env, name, c, hint, arity, where_, None)
}

/// The number of arguments a constructor is written with: 0, n for a
/// tuple of n, 1 for another expression, or -1 if it has some but we can't
/// tell how many (a record: an inline record has one per field).
pub fn written_arity(arg: Option<&Expr>) -> i64 {
    match arg {
        None => 0,
        Some(Expr::Tuple(items)) => items.len() as i64,
        Some(Expr::Record { .. }) => -1,
        Some(_) => 1,
    }
}

/// The same for a pattern (`_`: -1).
pub fn written_pattern_arity(arg: Option<&Pat>) -> i64 {
    match arg.map(|p| &p.desc) {
        None => 0,
        Some(PatDesc::PTuple(items)) => items.len() as i64,
        Some(PatDesc::PRecord(_)) | Some(PatDesc::PAny) => -1,
        Some(_) => 1,
    }
}

// -- Constructors of the nodes of the syntax tree (cached) ------------------------------

/// What the constructor of a node was resolved to, for a hint: it is the
/// same as long as the constructor in scope and the candidates (with that
/// name) are.
struct Resolution {
    hint: Option<Rc<Hint>>,
    in_scope: Option<Rc<Constructor>>,
    candidates: usize,
    result: Rc<Constructor>,
}

/// The cache of a Construct or PConstruct node: its resolutions, and the
/// last one: it is the same in the same environment (environments do not
/// change) as long as no variant type was declared since (the
/// generation).
pub struct Resolved {
    name: Name,
    /// the key of the name, if unqualified
    key: Option<Key>,
    arity: i64,
    applied_in: Option<Name>,
    state: RefCell<ResolvedState>,
}

#[derive(Default)]
struct ResolvedState {
    resolutions: Vec<Resolution>,
    last: Option<(Rc<Env>, Option<Rc<Hint>>, i64, Rc<Constructor>)>,
}

fn same_hint(a: Option<&Rc<Hint>>, b: Option<&Rc<Hint>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

impl Resolved {
    pub fn new(name: &Name, arity: i64, applied_in: Option<&Name>) -> Resolved {
        Resolved {
            name: name.clone(),
            key: if name.contains(&b'.') { None } else { Some(key(Ns::Constructor, name)) },
            arity,
            applied_in: applied_in.cloned(),
            state: RefCell::new(ResolvedState::default()),
        }
    }

    pub fn name(&self) -> &Name {
        &self.name
    }
}

/// The constructor of a Construct or PConstruct node, as `constructor`,
/// with its cache: this is on the hot path.
pub fn node_constructor(r: &Resolved, hint: Option<&Rc<Hint>>, env: &Rc<Env>, where_: Option<&Loc>) -> Rc<Constructor> {
    let generation = generation();
    if let Some((e, h, g, result)) = &r.state.borrow().last {
        if Rc::ptr_eq(e, env) && same_hint(h.as_ref(), hint) && *g == generation {
            return result.clone();
        }
    }
    let found = match &r.key {
        Some(k) => env_find(env, k),
        None => env_find_in(env, Ns::Constructor, &r.name),
    };
    let c = found.and_then(|e| e.constructor());
    let short = short_name(&r.name);
    let candidates = with_constructors(short, |all| all.len());
    let cached = {
        let state = r.state.borrow();
        state
            .resolutions
            .iter()
            .find(|x| same_hint(x.hint.as_ref(), hint))
            .filter(|x| {
                x.candidates == candidates
                    && match (&x.in_scope, &c) {
                        (None, None) => true,
                        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                        _ => false,
                    }
            })
            .map(|x| x.result.clone())
    };
    let result = match cached {
        Some(result) => result,
        None => {
            let result = resolve_constructor(env, &r.name, c.clone(), hint, r.arity, where_, r.applied_in.as_ref());
            let mut state = r.state.borrow_mut();
            let resolution = Resolution { hint: hint.cloned(), in_scope: c, candidates, result: result.clone() };
            match state.resolutions.iter().position(|x| same_hint(x.hint.as_ref(), hint)) {
                Some(i) => state.resolutions[i] = resolution,
                None => state.resolutions.insert(0, resolution),
            }
            result
        }
    };
    r.state.borrow_mut().last = Some((env.clone(), hint.cloned(), generation, result.clone()));
    result
}

/// The hint given by a type annotation: the names of the constructors of
/// the type `path`, if it is a variant type.
pub fn annotation_hint(path: &[Name], env: &Rc<Env>) -> Option<Rc<Hint>> {
    let t = env_find_in(env, Ns::Type, &join_path_bytes(path))?.type_info()?;
    let info = resolve_type(&t);
    if info.n_constructors() > 0 { Some(constructor_names(&info)) } else { None }
}

/// The type of the i-th argument of the constructor c, if known.
pub fn argument_type(c: &Constructor, i: usize) -> Option<Rc<TypeInfo>> {
    let types = c.arg_types.as_ref()?;
    let path = types.get(i)?.as_ref()?;
    let env = c.env.as_ref()?;
    let t = env_find_in(env, Ns::Type, &join_path_bytes(path))?.type_info()?;
    Some(resolve_type(&t))
}

// -- Record fields ---------------------------------------------------------------------

/// See `field`; None where it would fail (a field out of scope, without a
/// single candidate).
fn find_field(env: &Rc<Env>, name: &[u8], size: i64) -> Option<Rc<Field>> {
    let in_scope = match env_find_in(env, Ns::Field, name) {
        Some(Entry::Field(f)) => Some(f),
        _ => None,
    };
    if let Some(f) = &in_scope {
        if size < 0 || f.record.unboxed || f.record.size() as i64 == size {
            return in_scope;
        }
    }
    with_fields(short_name(name), |all| {
        let mut last: Option<&Rc<Field>> = None;
        let mut distinct = true;
        for x in all {
            if size >= 0 && (x.record.unboxed || x.record.size() as i64 != size) {
                continue;
            }
            if let Some(l) = last {
                if l.index != x.index {
                    distinct = false;
                }
            }
            last = Some(x);
        }
        if let Some(l) = last {
            if distinct {
                return Some(l.clone());
            }
        }
        if in_scope.is_some() {
            return in_scope;
        }
        // out of scope: the last one, if all have the same index
        let last = all.last()?;
        if all.iter().any(|x| x.index != last.index) {
            return None;
        }
        Some(last.clone())
    })
}

/// The field `name`. If the record it is accessed in is known (`size`: its
/// number of fields, else -1), and the field in scope belongs to a record
/// type of another size, a field of that name in a record type of that
/// size.
pub fn field(env: &Rc<Env>, name: &[u8], size: i64) -> Rc<Field> {
    match find_field(env, name, size) {
        Some(f) => f,
        None => {
            if with_fields(short_name(name), |all| all.is_empty()) {
                fatal(format!("Unbound field {}", show(name)));
            }
            fatal(format!("ambiguous field {} (out of scope)", show(name)))
        }
    }
}

fn record_fits(r: &RecordType, names: &[Name], exact: bool, size: i64) -> bool {
    if size >= 0 && !r.unboxed && r.size() as i64 != size {
        return false;
    }
    names.iter().all(|n| r.has_field(short_name(n))) && (!exact || r.n == names.len())
}

/// The record type of a record expression (`exact`: it must have exactly
/// the fields `names`) or pattern (it must have them all, and `size`
/// fields if not -1: that of the value matched).
pub fn record_type(env: &Rc<Env>, names: &[Name], exact: bool, size: i64) -> Rc<RecordType> {
    if let Some(f) = find_field(env, &names[0], -1) {
        if record_fits(&f.record, names, exact, size) {
            return f.record.clone();
        }
    }
    let found = with_fields(short_name(&names[0]), |all| {
        all.iter().rev().find(|x| record_fits(&x.record, names, exact, size)).map(|x| x.record.clone())
    });
    match found {
        Some(r) => r,
        None => fatal(format!("no record type with fields {}...", show(&names[0]))),
    }
}
