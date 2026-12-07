//! Environments, and the declarations of types they hold.
//!
//! An environment maps names to what they denote, in several namespaces:
//! values (OCaml values), constructors, record fields, types, modules and
//! module types (see modules.rs). It is a chain of frames, one per item of a
//! structure (or `let open`, `let module`...), looked up innermost first,
//! the compilation units last (see driver.rs). The namespace is the first
//! byte of a key (`Ns`), the name follows.
//!
//! What a type declaration brings into scope is described here: the type
//! itself (TypeInfo, for `#t` patterns), and its record type if it is a
//! record type (or has inline records), which is recorded by labels
//! (Declared). The interpreter has no type checker, and needs none:
//! constructors and records are represented by name (see
//! Runtime::constructor_name, Runtime::descriptor), and a record expression
//! takes the record type of its labels.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Bytes, ConstructorDecl, FieldDecl, ModType, Name, Path, SigItem, TypeDecl};
use crate::interp::{Interp, fatal};
use crate::lexer::show;
use crate::modules::{Module, resolve_module};
use crate::runtime::hash::hash_variant;
use crate::runtime::mlvalues::Value;

// -- Keys and tables ---------------------------------------------------------------

/// Namespaces. Exceptions are also bound in their own namespace, where
/// types declared after them (with a constructor of the same name) do not
/// hide them: for interfaces (see modules.rs, coerce).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Ns {
    Value = 0,
    Module = 1,
    ModType = 2,
    Type = 3,
}

/// A key: the namespace, then the name.
pub type Key = Rc<[u8]>;

pub fn key(ns: Ns, name: &[u8]) -> Key {
    let mut k = Vec::with_capacity(name.len() + 1);
    k.push(ns as u8);
    k.extend_from_slice(name);
    k.into()
}

pub fn key_ns(k: &[u8]) -> Ns {
    const ALL: [Ns; 4] = [Ns::Value, Ns::Module, Ns::ModType, Ns::Type];
    ALL[k[0] as usize]
}

pub fn key_name(k: &[u8]) -> &[u8] {
    &k[1..]
}

/// What a name denotes. `Null` is what signatures have for most of their
/// components (see modules.rs), and a type or module type without
/// definition.
#[derive(Clone)]
pub enum Entry {
    Null,
    Value(Value),
    Type(Rc<TypeInfo>),
    /// a module, a signature
    Module(Rc<Module>),
}

impl Entry {
    pub fn module(&self) -> Option<Rc<Module>> {
        match self {
            Entry::Module(m) => Some(m.clone()),
            _ => None,
        }
    }

    pub fn type_info(&self) -> Option<Rc<TypeInfo>> {
        match self {
            Entry::Type(t) => Some(t.clone()),
            _ => None,
        }
    }
}

/// A table that remembers the order in which keys were added. Small tables
/// (most: an item of a structure binds one name) are searched in order.
#[derive(Default, Clone)]
pub struct Table {
    entries: Vec<(Key, Entry)>,
    index: Option<HashMap<Key, usize>>,
}

const INDEXED: usize = 8;

impl Table {
    pub fn new() -> Table {
        Table::default()
    }

    fn position(&self, k: &[u8]) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(k).copied(),
            None => self.entries.iter().position(|(x, _)| &**x == k),
        }
    }

    pub fn get(&self, k: &[u8]) -> Option<&Entry> {
        self.position(k).map(|i| &self.entries[i].1)
    }

    pub fn has(&self, k: &[u8]) -> bool {
        self.position(k).is_some()
    }

    pub fn set(&mut self, k: Key, v: Entry) {
        if let Some(i) = self.position(&k) {
            self.entries[i].1 = v;
            return;
        }
        self.entries.push((k.clone(), v));
        match &mut self.index {
            Some(index) => {
                index.insert(k, self.entries.len() - 1);
            }
            None if self.entries.len() > INDEXED => {
                self.index = Some(self.entries.iter().enumerate().map(|(i, (k, _))| (k.clone(), i)).collect());
            }
            None => {}
        }
    }

    /// All the entries of `from` (replacing those of the same key).
    pub fn update(&mut self, from: &Table) {
        for (k, v) in &from.entries {
            self.set(k.clone(), v.clone());
        }
    }

    pub fn entries(&self) -> &[(Key, Entry)] {
        &self.entries
    }
}

/// The components of a module or a signature, the entries of a frame of an
/// environment: shared, and filled later for recursive modules.
pub type Vars = Rc<RefCell<Table>>;

pub fn new_vars(t: Table) -> Vars {
    Rc::new(RefCell::new(t))
}

// -- Environments --------------------------------------------------------------------

/// An environment: a frame of entries (`vars`) and its parent. The frame
/// of an item of a structure, once evaluated, has a `cache` of what is
/// found beyond it (see modules.rs, eval_items): the frames it chains to
/// do not change any more. `id`: its number, once stored in a frame (see
/// Interp::env_value), else 0.
pub struct Env {
    pub vars: Vars,
    pub parent: Option<Rc<Env>>,
    pub cache: RefCell<Option<HashMap<Key, Entry>>>,
    pub id: Cell<usize>,
}

pub fn new_env(vars: Vars, parent: Option<Rc<Env>>) -> Rc<Env> {
    Rc::new(Env { vars, parent, cache: RefCell::new(None), id: Cell::new(0) })
}

/// An environment of one entry.
pub fn env1(k: Key, v: Entry, parent: &Rc<Env>) -> Rc<Env> {
    let mut t = Table::new();
    t.set(k, v);
    new_env(new_vars(t), Some(parent.clone()))
}

/// The entry `key` (with its namespace).
pub fn env_find(env: &Rc<Env>, k: &[u8]) -> Option<Entry> {
    let mut env = env;
    loop {
        if let Some(e) = env.vars.borrow().get(k) {
            return Some(e.clone());
        }
        if env.cache.borrow().is_some() {
            if let Some(e) = env.cache.borrow().as_ref().unwrap().get(k) {
                return Some(e.clone());
            }
            let e = env_find(env.parent.as_ref()?, k)?;
            env.cache.borrow_mut().as_mut().unwrap().insert(k.into(), e.clone());
            return Some(e);
        }
        env = env.parent.as_ref()?;
    }
}

/// Look up `name` (possibly qualified: "M.N.x") in a namespace: None if it
/// (or a module of the path) is unbound.
/// The entry `ns M.N.x`, given as "M.N.x".
pub fn env_find_in(env: &Rc<Env>, ns: Ns, name: &[u8]) -> Option<Entry> {
    let path: Vec<&[u8]> = name.split(|&c| c == b'.').collect();
    env_find_path(env, ns, &path)
}

/// The entry `ns M.N.x`, given as the names M, N, x: the module M.N, then
/// its component x.
pub fn env_find_path<N: AsRef<[u8]>>(env: &Rc<Env>, ns: Ns, path: &[N]) -> Option<Entry> {
    match path {
        [] => None,
        [name] => env_find(env, &key(ns, name.as_ref())),
        [modules @ .., name] => find_component(&*find_module_path(env, modules)?, ns, name.as_ref()),
    }
}

/// The same, or a fatal error.
pub fn env_lookup_path<N: AsRef<[u8]>>(env: &Rc<Env>, ns: Ns, path: &[N]) -> Entry {
    match env_find_path(env, ns, path) {
        Some(e) => e,
        None => fatal(format!("Unbound {}{}", ns_name(ns), join_path(path))),
    }
}

/// The namespace, as messages say it.
pub fn ns_name(ns: Ns) -> &'static str {
    match ns {
        Ns::Value => "",
        Ns::Module => "module ",
        Ns::ModType => "modtype ",
        Ns::Type => "type ",
    }
}

/// The module `M.N...` given as a sequence of names: None if unbound.
pub fn find_module_path<N: AsRef<[u8]>>(env: &Rc<Env>, names: &[N]) -> Option<Rc<Module>> {
    let m = env_find(env, &key(Ns::Module, names[0].as_ref()))?.module()?;
    let mut m = resolve_module(&m);
    for n in &names[1..] {
        let sub = find_component(&m, Ns::Module, n.as_ref())?.module()?;
        m = resolve_module(&sub);
    }
    Some(m)
}

/// The same, or a fatal error.
pub fn module_path<N: AsRef<[u8]>>(env: &Rc<Env>, names: &[N]) -> Rc<Module> {
    match find_module_path(env, names) {
        Some(m) => m,
        None => fatal(format!("Unbound module {}", join_path(names))),
    }
}

/// The component `ns name` of a module: None if it has none.
pub fn find_component(m: &Module, ns: Ns, name: &[u8]) -> Option<Entry> {
    let vars = m.vars()?; // (a functor)

    vars.borrow().get(&key(ns, name)).cloned()
}

pub fn lookup_component(m: &Module, ns: Ns, name: &[u8]) -> Entry {
    match find_component(m, ns, name) {
        Some(e) => e,
        None => fatal(format!("Unbound {}{} in module", ns_name(ns), show(name))),
    }
}

/// `module M = N.P`: as in OCaml with -no-alias-deps (as the standard
/// library is compiled), the path is only looked up when M is used (e.g.
/// stdlib.ml has aliases to all the units of the standard library, most of
/// which are usually not linked).
pub fn module_alias(names: Path, env: &Rc<Env>) -> Rc<Module> {
    let env = env.clone();
    Module::lazy(Box::new(move || module_path(&env, &names)))
}

/// The name after the last dot: "M.N.x" -> "x".
pub fn short_name(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&c| c == b'.') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

/// A path without the extension of its file name.
pub fn strip_extension(path: &[u8]) -> Bytes {
    let base = path.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    let mut b = base;
    while b < path.len() && path[b] == b'.' {
        b += 1; // (".foo" has no extension)
    }
    match path[b..].iter().rposition(|&c| c == b'.') {
        Some(i) => path[..b + i].into(),
        None => path.into(),
    }
}

/// Names joined with dots.
pub fn join_path<N: AsRef<[u8]>>(names: &[N]) -> String {
    let parts: Vec<String> = names.iter().map(|n| show(n.as_ref())).collect();
    parts.join(".")
}

// -- Declarations: types, constructors, records ------------------------------------------

/// A record type: its fields in order. Records are represented by name
/// (see Runtime::descriptor): blocks of the fields in the order of their
/// labels (`names`), then the descriptor of the labels. So the records of
/// all the types with the same labels have the same representation, and a
/// record says where its fields are (Interp::record_type_of). An inline
/// record is a record of its own, the argument of its constructor (see
/// Constructor). Unlike OCaml, a record whose fields are all floats is not
/// a float array, and a record with a single field declared [@@unboxed] is
/// a block too.
pub struct RecordType {
    pub n: usize,
    /// the labels, sorted
    pub names: Vec<Name>,
    pub mutable: Vec<bool>,
    /// for each field (in the order of `names`), its rank in the type
    /// declaration: ocamlc evaluates the fields of a record expression in
    /// the reverse order of the declaration
    pub rank: Vec<usize>,
    pub positions: HashMap<Name, usize>,
    /// its descriptor, once made (Interp::descriptor)
    pub descriptor: Cell<Option<Value>>,
}

impl RecordType {
    /// The number of fields of the blocks (with the descriptor).
    pub fn size(&self) -> usize {
        self.n + 1
    }

    /// The record type of the labels `names` (sorted), as found in a
    /// descriptor, when no declared type has them (no field types).
    pub fn of_labels(names: Vec<Name>) -> RecordType {
        let positions = names.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect();
        RecordType {
            n: names.len(),
            mutable: vec![true; names.len()],
            rank: (0..names.len()).collect(),
            names,
            positions,
            descriptor: Cell::new(None),
        }
    }

    /// The index of the field `name` (possibly qualified: "M.f") in the
    /// block.
    pub fn position(&self, name: &[u8]) -> Option<usize> {
        self.positions.get(name).or_else(|| self.positions.get(short_name(name))).copied()
    }

    pub fn index(&self, name: &[u8]) -> usize {
        match self.position(name) {
            Some(i) => i,
            None => fatal(format!("no field {} in this record", show(short_name(name)))),
        }
    }

    /// Does it have a field `name` (unqualified)?
    pub fn has_field(&self, name: &[u8]) -> bool {
        self.positions.contains_key(name)
    }
}

/// What we know of a type t, for `#t` patterns: the polymorphic variant
/// tags it has directly, and the types it includes or is an abbreviation of
/// (paths looked up in `env`); whether it is a variant or record type
/// (`defined`).
pub struct TypeInfo {
    pub name: Bytes,
    pub defined: bool,
    pub tags: Vec<Name>,
    pub includes: Vec<Path>,
    pub env: Rc<Env>,
}

/// The type itself, or the one it abbreviates.
pub fn resolve_type(t: &Rc<TypeInfo>) -> Rc<TypeInfo> {
    let mut seen: Vec<*const TypeInfo> = Vec::new();
    let mut t = t.clone();
    while !t.defined && t.includes.len() == 1 && t.tags.is_empty() && !seen.contains(&Rc::as_ptr(&t)) {
        seen.push(Rc::as_ptr(&t));
        match env_find_path(&t.env, Ns::Type, &t.includes[0]).and_then(|e| e.type_info()) {
            Some(u) => t = u,
            None => return t,
        }
    }
    t
}

/// (`seen`: the types being looked at, which include t.)
fn has_tag(t: &Rc<TypeInfo>, tag: Value, seen: &mut Vec<*const TypeInfo>) -> bool {
    if t.tags.iter().any(|n| Value::of_int(hash_variant(n)) == tag) {
        return true;
    }
    seen.push(Rc::as_ptr(t));
    for p in &t.includes {
        let u = env_lookup_path(&t.env, Ns::Type, p).type_info();
        if let Some(u) = u
            && !seen.contains(&Rc::as_ptr(&u))
            && has_tag(&u, tag, seen)
        {
            return true;
        }
    }
    seen.pop();
    false
}

/// Is the polymorphic variant tag (its hash) one of the type's?
pub fn type_has_tag(t: &Rc<TypeInfo>, tag: Value) -> bool {
    has_tag(t, tag, &mut Vec::new())
}

/// The record types declared so far.
#[derive(Default)]
pub struct Declared {
    /// the record types (the last declared) by labels (sorted)
    pub records: HashMap<Vec<Name>, Rc<RecordType>>,
}

impl Declared {
    /// The record type of a record expression with these fields (possibly
    /// qualified: "M.f"): the last declared with these labels. (Records are
    /// represented by their labels: it only gives the mutability of the
    /// fields and their order in the declaration.)
    pub fn record_type(&self, names: &[Name]) -> Rc<RecordType> {
        let mut labels: Vec<Name> = names.iter().map(|n| short_name(n).into()).collect();
        labels.sort();
        match self.records.get(&labels) {
            Some(r) => r.clone(),
            None => fatal(format!(
                "no record type with the fields {}",
                labels.iter().map(|l| show(l)).collect::<Vec<_>>().join(", ")
            )),
        }
    }
}

/// The record types of the declarations of a signature (and of its
/// modules): those of a unit with only an interface, whose module is
/// computed when first used (driver.rs), are known before.
pub fn declare_signature_records(declared: &RefCell<Declared>, items: &[SigItem]) {
    for item in items {
        match item {
            SigItem::SigType(decls) => {
                for decl in decls {
                    for c in decl.constructors.iter().flatten() {
                        inline_record(declared, c);
                    }
                    if let Some(fs) = &decl.fields {
                        new_record_type(declared, fs);
                    }
                }
            }
            SigItem::SigException(c) => {
                inline_record(declared, c);
            }
            SigItem::SigTypeExtension(cs) => {
                for c in cs {
                    inline_record(declared, c);
                }
            }
            SigItem::SigModule { mtype: ModType::MTSig(items), .. } => declare_signature_records(declared, items),
            _ => {}
        }
    }
}

/// A record type, its fields sorted by label (see RecordType), registered
/// in `declared` (by labels).
fn new_record_type(declared: &RefCell<Declared>, decls: &[FieldDecl]) -> Rc<RecordType> {
    let mut sorted: Vec<(usize, &FieldDecl)> = decls.iter().enumerate().collect();
    sorted.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    let mut r = RecordType::of_labels(sorted.iter().map(|(_, f)| f.name.clone()).collect());
    r.mutable = sorted.iter().map(|(_, f)| f.mutable).collect();
    r.rank = sorted.iter().map(|&(i, _)| i).collect();
    let r = Rc::new(r);
    declared.borrow_mut().records.insert(r.names.clone(), r.clone());
    r
}

/// The record type of the inline record argument of the constructor
/// declaration `decl`, if it has one.
fn inline_record(declared: &RefCell<Declared>, decl: &ConstructorDecl) -> Option<Rc<RecordType>> {
    Some(new_record_type(declared, decl.record()?))
}

/// Bring the constructors and fields of type declarations in scope; return
/// the new environment. `path`: that of the structure declaring them (e.g.
/// "Clflags.Compiler_pass"), if known.
pub fn declare_types(declared: &RefCell<Declared>, decls: &[TypeDecl], env: &Rc<Env>, path: Option<&[u8]>) -> Rc<Env> {
    // (the path of the types in their unit, e.g. "Compiler_pass.t")
    let mut prefix = Vec::new();
    if let Some(p) = path
        && let Some(dot) = p.iter().position(|&c| c == b'.')
    {
        prefix.extend_from_slice(&p[dot + 1..]);
        prefix.push(b'.');
    }
    // (types can be recursive: paths are looked up in the new env)
    let new = new_env(new_vars(Table::new()), Some(env.clone()));
    for decl in decls {
        let mut name = prefix.clone();
        name.extend_from_slice(&decl.name);
        let (tags, includes) = match &decl.variant {
            Some((tags, includes)) => (tags.clone(), includes.clone()),
            None => (Vec::new(), Vec::new()),
        };
        let info = Rc::new(TypeInfo {
            name: name.into(),
            defined: decl.constructors.is_some() || decl.fields.is_some(),
            tags,
            includes,
            env: new.clone(),
        });
        new.vars.borrow_mut().set(key(Ns::Type, &decl.name), Entry::Type(info.clone()));
        for c in decl.constructors.iter().flatten() {
            inline_record(declared, c);
        }
        if let Some(fs) = &decl.fields {
            new_record_type(declared, fs);
        }
    }
    new
}

impl Interp {
    /// Exceptions and `type t += ...` (constructors by name, as those of
    /// variant types: see Runtime::constructor_name): the record types of
    /// their inline records.
    pub fn declare_extension_constructors(&mut self, decls: &[ConstructorDecl]) {
        for decl in decls {
            inline_record(&self.declared, decl);
        }
    }

    /// The initial environment of a program linked with the real standard
    /// library: the compilation units (`units`: modules by key).
    pub fn predefined_env(&self, units: &Vars) -> Rc<Env> {
        new_env(units.clone(), None)
    }
}
