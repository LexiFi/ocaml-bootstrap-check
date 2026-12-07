//! Constructors and records without types.
//!
//! OCaml's type checker knows the type expected where a constructor or a
//! record field is used, and may use it to pick a constructor or field that
//! is not the one in scope (type-directed disambiguation, warning 40: the
//! compiler's own sources rely on it). The interpreter has no types, and
//! needs none: a constructor is represented by its name (and whether it is
//! constant), whatever its type (see Runtime::constructor_name), and a
//! record by its labels (Runtime::descriptor). So a constructor is not
//! looked up: its name as written (ConstructorName) is enough, and the
//! names of exceptions, which ocamlc allocates each time (see Declared).
//! (Exceptions are identified by their names: two exceptions of the same
//! name are the same, and an alias `exception E = F` is another exception,
//! E. The compiler does not mind, but on the paths of errors: see
//! ../README.md.) A record says where its fields are (its
//! descriptor, see Interp::record_type_of); a record expression takes the
//! record type declared last with its labels (`record_type`), for the
//! mutability of its fields and their order in the declaration.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ast::Name;
use crate::env::*;
use crate::interp::fatal;
use crate::lexer::show;
use crate::modules::{Module, resolve_module};
use crate::runtime::mlvalues::Value;

/// What the interpreter knows of the declarations of types (one per
/// interpreter: Interp::names): Declared, and the modules of the units
/// with only an interface not computed yet (which may declare more).
#[derive(Default)]
pub struct Disambiguation {
    pub declared: Rc<RefCell<Declared>>,
    pub pending: RefCell<Vec<Rc<Module>>>,
}

impl Disambiguation {
    /// Compute the pending modules (see `pending`), when a record type is
    /// found nowhere: whether there were some.
    fn force_pending(&self) -> bool {
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        for m in &pending {
            resolve_module(m);
        }
        !pending.is_empty()
    }
}

// -- Constructors ----------------------------------------------------------------------

/// A constructor as written in an expression or a pattern: its name
/// (without the path of its module), and once known the string of the
/// name of its values and their value if constant
/// (Interp::constructor_name).
pub struct ConstructorName {
    pub name: Name,
    pub values: Cell<Option<(Value, Value)>>,
}

impl ConstructorName {
    pub fn new(name: &[u8]) -> ConstructorName {
        ConstructorName { name: short_name(name).into(), values: Cell::new(None) }
    }
}

impl Disambiguation {
    /// Is the constructor `name` an exception (or another extension
    /// constructor)?
    pub fn is_extension(&self, name: &[u8]) -> bool {
        self.declared.borrow().extensions.contains(name)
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
            None => fatal(format!(
                "no record type with the fields {}",
                labels.iter().map(|l| show(l)).collect::<Vec<_>>().join(", ")
            )),
        }
    }
}
