//! Environments, and the declarations of types they hold.
//!
//! An environment maps names to what they denote, in several namespaces:
//! values (OCaml values), constructors, record fields, types, modules and
//! module types (see modules.rs). It is a chain of frames, one per item of a
//! structure (or `let open`, `let module`...), looked up innermost first,
//! the compilation units last (see driver.rs). The namespace is the first
//! byte of a key (`Ns`), the name follows.
//!
//! What a type declaration brings into scope is described here: its
//! constructors (Constructor: tag, arity, inline record...), its fields
//! (Field, of a RecordType) and the type itself (TypeInfo). All of them are
//! also recorded in registries, by name (Declared): the interpreter has no
//! type checker, and when the name in scope is not the right one,
//! disambiguate.rs looks for the right one there.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Bytes, ConstructorDecl, FieldDecl, Name, Path, TypeDecl};
use crate::interp::{Interp, PREDEFINED, fatal};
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
    Constructor = 1,
    Field = 2,
    Module = 3,
    ModType = 4,
    Type = 5,
    Exception = 6,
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
    const ALL: [Ns; 7] = [Ns::Value, Ns::Constructor, Ns::Field, Ns::Module, Ns::ModType, Ns::Type, Ns::Exception];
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
    Constructor(Rc<Constructor>),
    Field(Rc<Field>),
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

    pub fn constructor(&self) -> Option<Rc<Constructor>> {
        match self {
            Entry::Constructor(c) => Some(c.clone()),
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
        Ns::Constructor => "constructor ",
        Ns::Field => "field ",
        Ns::Module => "module ",
        Ns::ModType => "modtype ",
        Ns::Type => "type ",
        Ns::Exception => "exception ",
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

/// A constructor of a variant type. A constant constructor (arity 0) is
/// the int `tag`; the others a block with that tag and one field per
/// argument. Constant and non-constant constructors of a type are numbered
/// separately, in the order of the type definition.
///
/// For a constructor with an inline record argument (`C of { ... }`),
/// `record` is its record type.
///
/// Constructors are represented by their names (`by_name`, see
/// tag::BY_NAME), not by tags: a constant one is [name] (one such block per
/// name, Interp::by_name), the others [name; arg], with one argument
/// whatever the arity: the argument, the tuple of the arguments, or the
/// inline record (a record of its own). So a constructor needs no type to
/// be built or matched: two constructors of the same name have the same
/// values whatever their types, if both are constant or neither is. This
/// holds for exceptions and the other constructors of extensible types
/// (`extension`) too: two exceptions of the same name are the same, which
/// the compiler does not mind. [@@unboxed] does not matter.
///
/// Positional constructors, as in OCaml: those of the predefined types, and
/// of the types of the standard library whose values the runtime reads or
/// makes (positional_type). A constant one is the int `tag`, the others a
/// block with that tag and one field per argument (or the fields of the
/// inline record, then its descriptor); constant and non-constant
/// constructors of a type are numbered separately, in the order of the
/// type definition. The only constructor (with a single argument) of a type
/// declared [@@unboxed] is its argument (`unboxed`).
pub struct Constructor {
    pub name: Name,
    pub tag: i64,
    pub arity: i64,
    pub record: Option<Rc<RecordType>>,
    pub unboxed: bool,
    pub by_name: bool,
    /// an exception or other extension constructor (by name too: two
    /// exceptions of the same name are the same, which the compiler does
    /// not mind)
    pub extension: bool,
    /// (by_name) its name, and its value if constant (see Interp::by_name)
    pub by_name_values: Cell<Option<(Value, Value)>>,
}

impl Constructor {
    /// A positional constructor, without record.
    pub fn new(name: &[u8], tag: i64, arity: i64) -> Constructor {
        Constructor {
            name: name.into(),
            tag,
            arity,
            record: None,
            unboxed: false,
            by_name: false,
            extension: false,
            by_name_values: Cell::new(None),
        }
    }
}

/// For `type t = M.t = A | B`: whether the constructors of M.t are
/// positional (those of the predefined types are), if known.
fn manifest_positional(env: &Rc<Env>, path: &Path) -> Option<bool> {
    if let [name] = &path[..]
        && [&b"list"[..], b"option", b"bool", b"unit"].contains(&&name[..])
        && env_find_path(env, Ns::Type, path).is_none()
    {
        return Some(true);
    }
    let Some(Entry::Type(t)) = env_find_path(env, Ns::Type, path) else { return None };
    let t = resolve_type(&t);
    let first = t.constructors.borrow().first().cloned()?;
    Some(!first.by_name && !first.unboxed)
}

/// The types of the standard library (by file and name) whose values the
/// runtime reads or makes: their constructors are positional, as in OCaml
/// (see Constructor).
fn positional_type(file: &[u8], name: &[u8]) -> bool {
    let base = match file.iter().rposition(|&c| c == b'/') {
        Some(i) => &file[i + 1..],
        None => file,
    };
    const TYPES: &[(&str, &str)] = &[
        ("stdlib.ml", "open_flag"),
        ("stdlib.ml", "fpclass"),
        ("float.ml", "fpclass"),
        ("in_channel.ml", "open_flag"),
        ("out_channel.ml", "open_flag"),
        ("sys.ml", "signal_behavior"),
        ("sys.ml", "backend_type"),
        ("sys.ml.in", "signal_behavior"),
        ("sys.ml.in", "backend_type"),
        ("parsing.ml", "parser_input"),
        ("parsing.ml", "parser_output"),
        ("marshal.ml", "extern_flags"),
        ("compression.ml", "extern_flags"),
        ("bigarray.ml", "kind"),
        ("bigarray.ml", "layout"),
        ("printexc.ml", "backtrace_slot"),
    ];
    TYPES.iter().any(|(f, t)| f.as_bytes() == base && t.as_bytes() == name)
}

/// Bind the exception constructor c (as an exception and a constructor).
pub fn bind_exception(vars: &mut Table, name: &[u8], c: Rc<Constructor>) {
    vars.set(key(Ns::Constructor, name), Entry::Constructor(c.clone()));
    vars.set(key(Ns::Exception, name), Entry::Constructor(c));
}

/// A record type: its fields in order. Records are represented by name
/// (see Runtime::descriptor): blocks of the fields in the order of their
/// labels (`names`), then the descriptor of the labels. So the records of
/// all the types with the same labels have the same representation, and a
/// record says where its fields are (Interp::record_type_of). An inline
/// record is a record of its own, the argument of its constructor (see
/// Constructor), but for positional constructors, whose block is the
/// record (with their tag). Unlike OCaml, a record whose fields are all
/// floats is not a float array, and a record with a single field declared
/// [@@unboxed] is a block too.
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

/// A record field: its record type and position.
pub struct Field {
    pub record: Rc<RecordType>,
    pub index: usize,
}

/// What we know of a type t: its constructors, if it is a variant type (to
/// disambiguate constructor names); for `#t` patterns, the polymorphic
/// variant tags it has directly, and the types it includes or is an
/// abbreviation of (paths looked up in `env`).
pub struct TypeInfo {
    pub name: Bytes,
    pub constructors: RefCell<Vec<Rc<Constructor>>>,
    pub tags: Vec<Name>,
    pub includes: Vec<Path>,
    pub env: Rc<Env>,
}

impl TypeInfo {
    pub fn n_constructors(&self) -> usize {
        self.constructors.borrow().len()
    }
}

/// The type itself, or the one it abbreviates.
pub fn resolve_type(t: &Rc<TypeInfo>) -> Rc<TypeInfo> {
    let mut seen: Vec<*const TypeInfo> = Vec::new();
    let mut t = t.clone();
    while t.n_constructors() == 0 && t.includes.len() == 1 && t.tags.is_empty() && !seen.contains(&Rc::as_ptr(&t)) {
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

/// All the constructors and fields declared so far, by name (see
/// disambiguate.rs), and the number of constructors added: a resolution
/// made before is the same as long as it has not changed (see
/// disambiguate.rs, node_constructor).
#[derive(Default)]
pub struct Declared {
    pub constructors: HashMap<Name, Vec<Rc<Constructor>>>,
    pub fields: HashMap<Name, Vec<Rc<Field>>>,
    /// the record types (the last declared) by labels (sorted)
    pub records: HashMap<Vec<Name>, Rc<RecordType>>,
    pub generation: i64,
}

impl Declared {
    /// The constructors named `name`.
    pub fn constructors_named(&self, name: &[u8]) -> &[Rc<Constructor>] {
        self.constructors.get(name).map_or(&[], |v| &v[..])
    }

    pub fn fields_named(&self, name: &[u8]) -> &[Rc<Field>] {
        self.fields.get(name).map_or(&[], |v| &v[..])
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
/// declaration `decl`, if it has one. Its fields are added to `vars`. (In
/// OCaml, the fields of an inline record are not in scope; resolving `r.x` then needs type information.)
fn inline_record(declared: &RefCell<Declared>, decl: &ConstructorDecl, vars: &mut Table) -> Option<Rc<RecordType>> {
    let fields = decl.record()?;
    let r = new_record_type(declared, fields);
    for name in &r.names {
        let f = Field { record: r.clone(), index: r.index(name) };
        vars.set(key(Ns::Field, name), Entry::Field(Rc::new(f)));
    }
    Some(r)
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
            constructors: RefCell::new(Vec::new()),
            tags,
            includes,
            env: new.clone(),
        });
        new.vars.borrow_mut().set(key(Ns::Type, &decl.name), Entry::Type(info.clone()));
        if let Some(cs) = &decl.constructors {
            let positional = match &decl.variant {
                // type t = M.t = A | B: as M.t
                Some((tags, paths)) if tags.is_empty() && paths.len() == 1 => {
                    manifest_positional(env, &paths[0]).unwrap_or_else(|| positional_type(&decl.file, &decl.name))
                }
                _ => positional_type(&decl.file, &decl.name),
            };
            let (mut constant_tag, mut block_tag) = (0, 0);
            for c in cs {
                let tag = if c.arity() == 0 {
                    constant_tag += 1;
                    constant_tag - 1
                } else {
                    block_tag += 1;
                    block_tag - 1
                };
                // ([@@unboxed] does not matter to constructors by name)
                let by_name = !positional;
                let unboxed = !by_name && decl.unboxed && cs.len() == 1 && c.arity() == 1;
                let record = inline_record(declared, c, &mut new.vars.borrow_mut());
                let x = Rc::new(Constructor { record, unboxed, by_name, ..Constructor::new(&c.name, tag, c.arity()) });
                {
                    let mut constructors = info.constructors.borrow_mut();
                    match constructors.iter().position(|y| y.name == x.name) {
                        Some(i) => constructors[i] = x.clone(),
                        None => constructors.push(x.clone()),
                    }
                }
                new.vars.borrow_mut().set(key(Ns::Constructor, &x.name), Entry::Constructor(x.clone()));
                let mut declared = declared.borrow_mut();
                declared.constructors.entry(x.name.clone()).or_default().push(x.clone());
                declared.generation += 1;
            }
        }
        if let Some(fs) = &decl.fields {
            let r = new_record_type(declared, fs);
            for name in &r.names {
                let f = Rc::new(Field { record: r.clone(), index: r.index(name) });
                new.vars.borrow_mut().set(key(Ns::Field, name), Entry::Field(f.clone()));
                declared.borrow_mut().fields.entry(name.clone()).or_default().push(f);
            }
        }
    }
    new
}

impl Interp {
    /// Exceptions and `type t += ...`: constructors by name, like those of
    /// variant types (see Constructor).
    pub fn declare_extension_constructors(&mut self, decls: &[ConstructorDecl], env: &Rc<Env>) -> Rc<Env> {
        let mut vars = Table::new();
        for decl in decls {
            let record = inline_record(&self.names.declared.clone(), decl, &mut vars);
            let c = Constructor { record, by_name: true, extension: true, ..Constructor::new(&decl.name, 0, decl.arity()) };
            bind_exception(&mut vars, &decl.name, Rc::new(c));
        }
        new_env(new_vars(vars), Some(env.clone()))
    }

    /// The initial environment of a program linked with the real standard
    /// library: the predefined constructors (Predef in the compiler), then
    /// the compilation units (`units`: modules by key).
    pub fn predefined_env(&self, units: &Vars) -> Rc<Env> {
        let predef: [(&[u8], i64, i64); 7] = [
            (b"false", 0, 0),
            (b"true", 1, 0),
            (b"()", 0, 0),
            (b"[]", 0, 0),
            (b"::", 0, 2),
            (b"None", 0, 0),
            (b"Some", 0, 1),
        ];
        let mut vars = Table::new();
        for (name, tag, arity) in predef {
            vars.set(key(Ns::Constructor, name), Entry::Constructor(Rc::new(Constructor::new(name, tag, arity))));
        }
        for (e, (name, arity)) in PREDEFINED.iter().enumerate() {
            let _ = e;
            let c = Constructor { by_name: true, extension: true, ..Constructor::new(name.as_bytes(), 0, *arity) };
            vars.set(key(Ns::Constructor, name.as_bytes()), Entry::Constructor(Rc::new(c)));
        }
        new_env(new_vars(vars), Some(new_env(units.clone(), None)))
    }
}
