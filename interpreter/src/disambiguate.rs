//! Which constructor or record field a name is, without types.
//!
//! OCaml's type checker knows the type expected where a constructor or a
//! record field is used, and may use it to pick a constructor or field that
//! is not the one in scope (type-directed disambiguation, warning 40: the
//! compiler's own sources rely on it). The interpreter has no types, and
//! needs none: constructors and records are represented by name (see
//! env.rs, Constructor and RecordType), so that which of the constructors
//! of a name is meant does not matter, as long as it has the same
//! representation (same_representation: by name, and constant or not). A
//! wrong choice would give a wrong value: the bootstrap, which compares
//! the result with OCaml's own, would show it.
//!
//! Constructors (`constructor`, `resolve_constructor`), in order:
//!
//!   1. The constructor in scope, if it fits: it has arguments or not as
//!      written (written_arity), and it is an exception in exception cases
//!      (the parser marks them).
//!   2. An exception hidden by a type declared after it (the Exception
//!      namespace).
//!   3. Among all the constructors of that name that fit, any, if they have
//!      the same representation.
//!   4. The constructor in scope anyway.
//!
//! node_constructor resolves the constructor of a node of the syntax tree,
//! with a cache (the resolution is the same in the same environment): this
//! is on the hot path of the interpreter.
//!
//! Record fields: a record says where its fields are (its descriptor, see
//! Interp::record_type_of). For a block without one, or to build a record
//! (`field`, `record_type`): the field in scope if its record has the size
//! of the block (when known); otherwise the fields of that name in records
//! of that size. The record type of a record expression or pattern is that
//! of its first field if all its fields belong to it, otherwise the most
//! recently declared type that has them all (and the size of the value
//! matched, for a pattern).

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::{Expr, Loc, Name, Pat, PatDesc};
use crate::env::*;
use crate::modules::{Module, resolve_module};
use crate::interp::{fatal, fatal_at};
use crate::lexer::show;

/// The number of arguments a constructor is written with (see
/// written_arity), when unknown.
pub const ARITY_UNKNOWN: i64 = -2;

/// What the disambiguation knows (one per interpreter: Interp::names):
/// the constructors and fields declared so far, and the modules of the
/// units with only an interface not computed yet (which may declare more).
#[derive(Default)]
pub struct Disambiguation {
    pub declared: Rc<RefCell<Declared>>,
    pub pending: RefCell<Vec<Rc<Module>>>,
}

impl Disambiguation {
    /// Compute the pending modules (see `pending`), when a name is found
    /// nowhere: whether there were some.
    fn force_pending(&self) -> bool {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        for m in &pending {
            resolve_module(m);
        }
        !pending.is_empty()
    }
}

/// The last of the items, if they are all the same by `same` (then which
/// one is meant does not matter).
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

/// Do the constructors have the same representation? Constructors by name
/// do if both are constant or neither is (their value is [name] or [name;
/// arg], see env.rs, Constructor); others if they have the same tag and
/// arity.
pub fn same_representation(a: &Constructor, b: &Constructor) -> bool {
    if a.by_name || b.by_name {
        return a.by_name && b.by_name && (a.arity == 0) == (b.arity == 0);
    }
    a.arity == b.arity && a.unboxed == b.unboxed && a.tag == b.tag
}

// -- Constructors ----------------------------------------------------------------------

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

/// Can the constructor x be used with `arity` arguments (as written; see
/// written_arity), in an exception case if `exception`?
fn fits(x: &Constructor, arity: i64, exception: bool) -> bool {
    if exception && !x.extension {
        return false;
    }
    if arity == ARITY_UNKNOWN {
        return true;
    }
    if arity == 0 || x.arity == 0 {
        return arity == x.arity;
    }
    // (a constructor with one argument may be given a tuple)
    x.arity == arity || arity == -1 || x.arity == 1
}

impl Disambiguation {
    /// The constructor `name` used with `arity` arguments (as written), in an
    /// exception case if `exception`; `c` is the constructor in scope.
    fn resolve_constructor(
        &self,
        env: &Rc<Env>,
        name: &[u8],
        arity: i64,
        exception: bool,
        c: Option<Rc<Constructor>>,
    ) -> Result<Rc<Constructor>, String> {
        if let Some(c) = &c
            && fits(c, arity, exception)
        {
            return Ok(c.clone());
        }
        // an exception hidden by a type declared after it
        if let Some(Entry::Constructor(e)) = env_find_in(env, Ns::Exception, name)
            && fits(&e, arity, exception)
        {
            return Ok(e);
        }
        let declared = self.declared.borrow();
        let all = declared.constructors_named(short_name(name));
        if let Some(x) = unique(all.iter().filter(|x| fits(x, arity, exception)), |a, b| same_representation(a, b)) {
            return Ok(x.clone());
        }
        if let Some(c) = c {
            return Ok(c);
        }
        match all.last() {
            None => Err(format!("Unbound constructor {}", show(name))),
            Some(_) => Err(format!("ambiguous constructor {} (out of scope, {} candidates)", show(name), all.len())),
        }
    }

    /// The constructor `name` used with `arity` arguments (as written, or
    /// ARITY_UNKNOWN).
    pub fn constructor(&self, env: &Rc<Env>, name: &[u8], arity: i64, where_: Option<&Loc>) -> Rc<Constructor> {
        let c = env_find_in(env, Ns::Constructor, name).and_then(|e| e.constructor());
        let mut result = self.resolve_constructor(env, name, arity, false, c.clone());
        if result.is_err() && self.force_pending() {
            result = self.resolve_constructor(env, name, arity, false, c);
        }
        result.unwrap_or_else(|e| fatal_at(where_, e))
    }
}

// -- Constructors of the nodes of the syntax tree (cached) ------------------------------

/// The constructor of a Construct or PConstruct node, and its cache: the
/// last resolution, which is the same in the same environment (environments
/// do not change) as long as no variant type was declared since (the
/// generation).
pub struct Resolved {
    name: Name,
    /// the key of the name, if unqualified
    key: Option<Key>,
    arity: i64,
    /// in an exception case
    exception: bool,
    last: RefCell<Option<LastResolution>>,
}

/// The environment, generation and result of the last resolution.
type LastResolution = (Rc<Env>, i64, Rc<Constructor>);

impl Resolved {
    pub fn new(name: &Name, arity: i64, exception: bool) -> Resolved {
        Resolved {
            name: name.clone(),
            key: if name.contains(&b'.') { None } else { Some(key(Ns::Constructor, name)) },
            arity,
            exception,
            last: RefCell::new(None),
        }
    }
}

impl Disambiguation {
    /// The constructor of a Construct or PConstruct node, with its cache:
    /// this is on the hot path.
    pub fn node_constructor(&self, r: &Resolved, env: &Rc<Env>, where_: Option<&Loc>) -> Rc<Constructor> {
        let generation = self.declared.borrow().generation;
        if let Some((e, g, result)) = &*r.last.borrow()
            && Rc::ptr_eq(e, env)
            && *g == generation
        {
            return result.clone();
        }
        let found = match &r.key {
            Some(k) => env_find(env, k),
            None => env_find_in(env, Ns::Constructor, &r.name),
        };
        let c = found.and_then(|e| e.constructor());
        let mut result = self.resolve_constructor(env, &r.name, r.arity, r.exception, c.clone());
        if result.is_err() && self.force_pending() {
            result = self.resolve_constructor(env, &r.name, r.arity, r.exception, c);
        }
        let result = result.unwrap_or_else(|e| fatal_at(where_, e));
        *r.last.borrow_mut() = Some((env.clone(), generation, result.clone()));
        result
    }
}

// -- Record fields ---------------------------------------------------------------------

fn record_fits(r: &RecordType, names: &[Name], exact: bool, size: i64) -> bool {
    if size >= 0 && r.size() as i64 != size {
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
            && (size < 0 || f.record.size() as i64 == size)
        {
            return in_scope;
        }
        let declared = self.declared.borrow();
        let all = declared.fields_named(short_name(name));
        let candidates = all.iter().filter(|x| size < 0 || x.record.size() as i64 == size);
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
        let mut found = self.find_field(env, name, size);
        if found.is_none() && self.force_pending() {
            found = self.find_field(env, name, size);
        }
        match found {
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
        let find = || {
            let declared = self.declared.borrow();
            let all = declared.fields_named(short_name(&names[0]));
            all.iter().rev().find(|x| record_fits(&x.record, names, exact, size)).map(|x| x.record.clone())
        };
        let mut found = find();
        if found.is_none() && self.force_pending() {
            found = find();
        }
        match found {
            Some(r) => r,
            None => fatal(format!("no record type with fields {}...", show(&names[0]))),
        }
    }
}
