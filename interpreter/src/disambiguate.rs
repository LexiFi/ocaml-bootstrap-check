//! Which constructor or record type a name is, without types.
//!
//! OCaml's type checker knows the type expected where a constructor or a
//! record field is used, and may use it to pick a constructor or field that
//! is not the one in scope (type-directed disambiguation, warning 40: the
//! compiler's own sources rely on it). The interpreter has no types, and
//! needs none: a constructor is represented by its name (and whether it is
//! constant), whatever its type (see Runtime::constructor_name), and a
//! record by its labels (Runtime::descriptor). So which of the constructors
//! of a name is meant does not matter: the one in scope, else any declared
//! (`constructor`, `resolve_constructor`), with arguments or not as written
//! (written_arity); an exception in the exception cases of a match (the
//! parser marks them). It only gives the inline record type of a
//! constructor, and whether it is an exception (which ocamlc allocates).
//!
//! node_constructor resolves the constructor of a node of the syntax tree,
//! with a cache (the resolution is the same in the same environment): this
//! is on the hot path of the interpreter.
//!
//! Records need no lookup: a record says where its fields are (its
//! descriptor, see Interp::record_type_of). A record expression takes the
//! record type declared last with its labels (`record_type`), for the
//! mutability of its fields and their order in the declaration.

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
/// written_arity), in an exception case if `exception`: is it constant if
/// written without arguments, and not otherwise?
fn fits(x: &Constructor, arity: i64, exception: bool) -> bool {
    if exception && !x.extension {
        return false;
    }
    // (the representation depends on that only: see Runtime::constructor_name)
    arity == ARITY_UNKNOWN || (arity == 0) == (x.arity == 0)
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
        if let Some(x) = all.iter().rev().find(|x| fits(x, arity, exception)) {
            return Ok(x.clone());
        }
        c.ok_or_else(|| format!("Unbound constructor {}", show(name)))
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

// -- Record types ----------------------------------------------------------------------

impl Disambiguation {
    /// The record type of a record expression with these fields (possibly
    /// qualified: "M.f"): the last declared with these labels (see
    /// Declared::records). (Records are represented by their labels: it
    /// only gives the mutability of the fields and their order in the
    /// declaration.)
    pub fn record_type(&self, names: &[Name]) -> Rc<RecordType> {
        let mut labels: Vec<Name> = names.iter().map(|n| short_name(n).into()).collect();
        labels.sort();
        let find = || self.declared.borrow().records.get(&labels).cloned();
        let mut found = find();
        if found.is_none() && self.force_pending() {
            found = find();
        }
        match found {
            Some(r) => r,
            None => fatal(format!("no record type with the fields {}", labels.iter().map(|l| show(l)).collect::<Vec<_>>().join(", "))),
        }
    }
}
