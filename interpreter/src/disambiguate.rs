//! Type-directed disambiguation, without types.
//!
//! OCaml's type checker knows the type expected where a constructor or a
//! record field is used, and may use it to pick a constructor or field that
//! is not the one in scope (type-directed disambiguation, warning 40: the
//! compiler's own sources rely on it). The interpreter has no types. It
//! looks up the name in scope, and when that cannot be right, chooses among
//! all the constructors or fields declared with that name so far (Declared
//! in env.rs) using what it can see. A wrong choice gives a wrong value: the
//! bootstrap, which compares the result with OCaml's own, would show it.
//! Most constructors are represented by their names (see env.rs,
//! Constructor): a choice among constructors of the same representation
//! (same_representation), whatever their types, does not matter.
//!
//! Constructors (`constructor`, `resolve_constructor`), in order:
//!
//!   1. The constructor in scope, if it fits: it has arguments or not as
//!      written (written_arity), and the type expected, if known (`hint`):
//!        - the other constructors of a `match` or `function` (the parser
//!          records them: PConstruct's siblings), whose type must have them
//!          all; or "exception", for exception cases;
//!        - the type of a constructor argument or record field that it is
//!          in (argument_type, RecordType::field_type), or of a type
//!          annotation (annotation_hint, the parser records annotations).
//!   2. An exception hidden by a type declared after it (the Exception
//!      namespace).
//!   3. Among all the constructors of that name that fit, those whose
//!      candidates all have the same representation (same_representation), trying in
//!      turn: those of the same file as the one in scope; those of the file
//!      using it and the units it mentions (visible_origin); for `M.f C`,
//!      those of the unit M (Construct's applied_in, recorded by the
//!      parser); all. Each group is tried first with the exact number of
//!      arguments, then allowing a tuple for a constructor with one
//!      argument.
//!   4. The constructor in scope anyway; else, out of scope, the only
//!      candidate (or all with the same representation).
//!
//! node_constructor resolves the constructor of a node of the syntax tree,
//! with two caches (the resolution is the same in the same environment, or
//! for the same constructor in scope and candidates): this is on the hot
//! path of the interpreter.
//!
//! Record fields (`field`, `record_type`): the field in scope if its record
//! has the size of the block (when known); otherwise the fields of that name
//! in records of that size. The record type of a record expression or
//! pattern is that of its first field if all its fields belong to it,
//! otherwise the most recently declared type that has them all (and the
//! size of the value matched, for a pattern). compile.rs also uses the
//! record type a block was built with (Interp::record_type_of), and the
//! type of a parameter `(x : M.t)` for `x.f`.


use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Bytes, Expr, Loc, Name, Pat, PatDesc};
use crate::env::*;
use crate::interp::{fatal, fatal_at};
use crate::lexer::show;

/// The number of arguments a constructor is written with (see
/// written_arity), when unknown.
pub const ARITY_UNKNOWN: i64 = -2;

// -- Files and units ---------------------------------------------------------------

/// What the disambiguation knows (one per interpreter: Interp::names):
/// the constructors and fields declared so far, the source files and the
/// units they mention.
pub struct Disambiguation {
    pub declared: Rc<RefCell<Declared>>,
    /// the hint of a pattern among exceptions (unique: hints are compared
    /// by address)
    pub exception: Rc<Hint>,
    /// the units a source file mentions
    file_units: HashMap<Bytes, Vec<Name>>,
    /// the source file (without extension) of each unit
    unit_files: HashMap<Vec<u8>, Bytes>,
}

impl Default for Disambiguation {
    fn default() -> Disambiguation {
        Disambiguation {
            declared: Rc::default(),
            exception: Rc::new(Hint::Exception),
            file_units: HashMap::new(),
            unit_files: HashMap::new(),
        }
    }
}

/// The source file of a unit in `files`: Stdlib__List is in list.ml, unit
/// List.
fn unit_file_in(files: &HashMap<Vec<u8>, Bytes>, unit: &[u8]) -> Option<Bytes> {
    if let Some(f) = files.get(unit) {
        return Some(f.clone());
    }
    let rest = unit.strip_prefix(b"Stdlib__")?;
    // (capitalized: the first letter in upper case, the rest in lower case)
    let mut name = rest.to_ascii_lowercase();
    if let Some(c) = name.first_mut() {
        *c = c.to_ascii_uppercase();
    }
    files.get(&name).cloned()
}

fn same_string(a: Option<&Bytes>, b: Option<&Bytes>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

impl Disambiguation {
    /// Set by the driver: the units a source file mentions.
    pub fn set_file_units(&mut self, file: &[u8], units: Vec<Name>) {
        self.file_units.insert(file.into(), units);
    }

    /// Set by the driver: the source file (without extension) of a unit.
    pub fn set_unit_file(&mut self, unit: &[u8], file: Bytes) {
        self.unit_files.insert(unit.to_vec(), file);
    }

    /// The source file (without extension) of a compilation unit.
    fn unit_file(&self, unit: &[u8]) -> Option<Bytes> {
        unit_file_in(&self.unit_files, unit)
    }

    /// Can the file `where_` is in use the types of `origin` (a file without
    /// extension): is it the file itself, or one of the units it mentions?
    fn visible_origin(&self, where_: Option<&Loc>, origin: Option<&Bytes>) -> bool {
        let (Some(w), Some(origin)) = (where_, origin) else { return false };
        if strip_extension(&w.file) == *origin {
            return true;
        }
        let Some(units) = self.file_units.get(&w.file) else { return false };
        units.iter().any(|u| self.unit_files.get(&u[..]) == Some(origin))
    }
}

/// The last of the items, if they are all the same by `same` (then which
/// one the type checker picks does not matter).
fn unique<'a, T>(items: impl IntoIterator<Item = &'a T>, same: impl Fn(&T, &T) -> bool) -> Option<&'a T> {
    let mut last: Option<&T> = None;
    for x in items {
        if last.is_some_and(|l| !same(l, x)) {
            return None;
        }
        last = Some(x);
    }
    last
}

/// Do the constructors have the same representation (tag and arity; for
/// constructors by name, the tag does not matter, but an inline record must
/// have the same fields)?
pub fn same_representation(a: &Constructor, b: &Constructor) -> bool {
    if a.arity != b.arity || a.by_name != b.by_name || a.unboxed != b.unboxed {
        return false;
    }
    if !a.by_name {
        return a.tag == b.tag;
    }
    match (&a.record, &b.record) {
        (None, None) => true,
        (Some(r), Some(s)) => r.names == s.names && r.float == s.float,
        _ => false,
    }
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

/// The constructor `name` (`short`, without its path) would be used
/// with: its expected type (hint) and its written arity.
struct Use<'a> {
    name: &'a [u8],
    short: &'a [u8],
    hint: Option<&'a Rc<Hint>>,
    arity: i64,
}

impl<'a> Use<'a> {
    fn new(name: &'a [u8], hint: Option<&'a Rc<Hint>>, arity: i64) -> Use<'a> {
        Use { name, short: short_name(name), hint, arity }
    }
}

/// The groups of candidates, in order (see the module's documentation).
#[derive(Clone, Copy)]
enum Group {
    SameFile,
    Mentioned,
    OfUnit,
    Everywhere,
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

impl Disambiguation {
    /// Does the hint describe a variant type with this constructor? (Not if
    /// it is only the name itself, e.g. the siblings of Error in `function
    /// Error e -> ... | _ -> ...`)
    fn variant_fits(&self, u: &Use) -> bool {
        let hint = u.hint.unwrap();
        if let Hint::Names(names) = &**hint
            && names.iter().all(|n| &**n == u.short)
        {
            return false;
        }
        self.declared.borrow().constructors_named(u.short).iter().any(|y| y.slot.is_none() && has_type(y, hint))
    }

    fn fits(&self, u: &Use, x: &Constructor, exact: bool) -> bool {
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
                } else if self.variant_fits(u) {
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

    fn in_group(
        &self,
        g: Group,
        x: &Constructor,
        c: Option<&Rc<Constructor>>,
        where_: Option<&Loc>,
        origin: Option<&Bytes>,
    ) -> bool {
        match g {
            Group::SameFile => {
                matches!(c, Some(c) if c.origin.is_some() && same_string(x.origin.as_ref(), c.origin.as_ref()))
            }
            Group::Mentioned => self.visible_origin(where_, x.origin.as_ref()),
            Group::OfUnit => {
                self.visible_origin(where_, x.origin.as_ref())
                    && origin.is_some()
                    && same_string(x.origin.as_ref(), origin)
            }
            Group::Everywhere => true,
        }
    }

    /// A constructor `name` not in scope: the last one declared, if all those
    /// of that name are the same, as far as the representation of values goes.
    fn constructor_out_of_scope(&self, name: &[u8]) -> Result<Rc<Constructor>, String> {
        let declared = self.declared.borrow();
        let all = declared.constructors_named(short_name(name));
        let Some(last) = all.last() else { return Err(format!("Unbound constructor {}", show(name))) };
        if all.iter().any(|x| !same_representation(x, last)) {
            return Err(format!("ambiguous constructor {} (out of scope, {} candidates)", show(name), all.len()));
        }
        Ok(last.clone())
    }

    /// See `constructor`: `c` is the constructor in scope; `applied_in`, for
    /// `M.f C`, M.
    fn resolve_constructor(
        &self,
        env: &Rc<Env>,
        u: &Use,
        c: Option<Rc<Constructor>>,
        where_: Option<&Loc>,
        applied_in: Option<&Name>,
    ) -> Result<Rc<Constructor>, String> {
        let (name, hint, arity) = (u.name, u.hint, u.arity);
        if (hint.is_some() || arity != ARITY_UNKNOWN) && !matches!(&c, Some(c) if self.fits(u, c, false)) {
            // an exception hidden by a type declared after it
            if let Some(Entry::Constructor(e)) = env_find_in(env, Ns::Exception, name)
                && !matches!(&c, Some(c) if Rc::ptr_eq(c, &e))
                && self.fits(u, &e, true)
            {
                return Ok(e);
            }
            let origin = applied_in.and_then(|m| self.unit_file(m));
            let all = self.declared.borrow().constructors_named(u.short).to_vec();
            for g in [Group::SameFile, Group::Mentioned, Group::OfUnit, Group::Everywhere] {
                for exact in [true, false] {
                    let candidates = all
                        .iter()
                        .filter(|y| self.in_group(g, y, c.as_ref(), where_, origin.as_ref()) && self.fits(u, y, exact));
                    if let Some(l) = unique(candidates, |a, b| same_representation(a, b)) {
                        return Ok(l.clone());
                    }
                }
            }
        }
        if let Some(c) = c {
            return Ok(c);
        }
        self.constructor_out_of_scope(name)
    }

    /// The constructor `name` used at `where_`, as the type checker would pick
    /// it. `hint`: the expected type, if known; `arity`: the number of
    /// arguments it is written with (ARITY_UNKNOWN; -1 if some, but we can't
    /// tell how many).
    pub fn constructor(
        &self,
        env: &Rc<Env>,
        name: &[u8],
        hint: Option<&Rc<Hint>>,
        arity: i64,
        where_: Option<&Loc>,
    ) -> Rc<Constructor> {
        let c = env_find_in(env, Ns::Constructor, name).and_then(|e| e.constructor());
        self.resolve_constructor(env, &Use::new(name, hint, arity), c, where_, None)
            .unwrap_or_else(|e| fatal_at(where_, e))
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

/// The last resolution: environment, hint, arity, and the constructor.
type LastResolution = (Rc<Env>, Option<Rc<Hint>>, i64, Rc<Constructor>);

#[derive(Default)]
struct ResolvedState {
    resolutions: Vec<Resolution>,
    last: Option<LastResolution>,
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
}

/// The hint given by a type annotation: the names of the constructors of
/// the type `path`, if it is a variant type.
pub fn annotation_hint(path: &[Name], env: &Rc<Env>) -> Option<Rc<Hint>> {
    let t = env_find_path(env, Ns::Type, path)?.type_info()?;
    let info = resolve_type(&t);
    if info.n_constructors() > 0 { Some(constructor_names(&info)) } else { None }
}

/// The type of the i-th argument of the constructor c, if known.
pub fn argument_type(c: &Constructor, i: usize) -> Option<Rc<TypeInfo>> {
    let types = c.arg_types.as_ref()?;
    let path = types.get(i)?.as_ref()?;
    let env = c.env.as_ref()?;
    let t = env_find_path(env, Ns::Type, path)?.type_info()?;
    Some(resolve_type(&t))
}

impl Disambiguation {
    /// The constructor of a Construct or PConstruct node, as `constructor`,
    /// with its cache: this is on the hot path.
    pub fn node_constructor(
        &self,
        r: &Resolved,
        hint: Option<&Rc<Hint>>,
        env: &Rc<Env>,
        where_: Option<&Loc>,
    ) -> Rc<Constructor> {
        let generation = self.declared.borrow().generation;
        if let Some((e, h, g, result)) = &r.state.borrow().last
            && Rc::ptr_eq(e, env)
            && same_hint(h.as_ref(), hint)
            && *g == generation
        {
            return result.clone();
        }
        let found = match &r.key {
            Some(k) => env_find(env, k),
            None => env_find_in(env, Ns::Constructor, &r.name),
        };
        let c = found.and_then(|e| e.constructor());
        let short = short_name(&r.name);
        let candidates = self.declared.borrow().constructors_named(short).len();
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
                let result = self
                    .resolve_constructor(env, &Use::new(&r.name, hint, r.arity), c.clone(), where_, r.applied_in.as_ref())
                    .unwrap_or_else(|e| fatal_at(where_, e));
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
}

// -- Record fields ---------------------------------------------------------------------

fn record_fits(r: &RecordType, names: &[Name], exact: bool, size: i64) -> bool {
    if size >= 0 && !r.unboxed && r.size() as i64 != size {
        return false;
    }
    names.iter().all(|n| r.has_field(short_name(n))) && (!exact || r.n == names.len())
}

impl Disambiguation {
    /// See `field`; None where it would fail (a field out of scope, without a
    /// single candidate).
    fn find_field(&self, env: &Rc<Env>, name: &[u8], size: i64) -> Option<Rc<Field>> {
        let in_scope = match env_find_in(env, Ns::Field, name) {
            Some(Entry::Field(f)) => Some(f),
            _ => None,
        };
        if let Some(f) = &in_scope
            && (size < 0 || f.record.unboxed || f.record.size() as i64 == size)
        {
            return in_scope;
        }
        let declared = self.declared.borrow();
        let all = declared.fields_named(short_name(name));
        let candidates = all.iter().filter(|x| size < 0 || (!x.record.unboxed && x.record.size() as i64 == size));
        if let Some(l) = unique(candidates, |a, b| a.index == b.index) {
            return Some(l.clone());
        }
        if in_scope.is_some() {
            return in_scope;
        }
        // out of scope: the last one, if all have the same index
        unique(all, |a, b| a.index == b.index).cloned()
    }

    /// The field `name`. If the record it is accessed in is known (`size`: its
    /// number of fields, else -1), and the field in scope belongs to a record
    /// type of another size, a field of that name in a record type of that
    /// size.
    pub fn field(&self, env: &Rc<Env>, name: &[u8], size: i64) -> Rc<Field> {
        match self.find_field(env, name, size) {
            Some(f) => f,
            None => {
                if self.declared.borrow().fields_named(short_name(name)).is_empty() {
                    fatal(format!("Unbound field {}", show(name)));
                }
                fatal(format!("ambiguous field {} (out of scope)", show(name)))
            }
        }
    }

    /// The record type of a record expression (`exact`: it must have exactly
    /// the fields `names`) or pattern (it must have them all, and `size`
    /// fields if not -1: that of the value matched).
    pub fn record_type(&self, env: &Rc<Env>, names: &[Name], exact: bool, size: i64) -> Rc<RecordType> {
        if let Some(f) = self.find_field(env, &names[0], -1)
            && record_fits(&f.record, names, exact, size)
        {
            return f.record.clone();
        }
        let found = {
            let declared = self.declared.borrow();
            let all = declared.fields_named(short_name(&names[0]));
            all.iter().rev().find(|x| record_fits(&x.record, names, exact, size)).map(|x| x.record.clone())
        };
        match found {
            Some(r) => r,
            None => fatal(format!("no record type with fields {}...", show(&names[0]))),
        }
    }
}
