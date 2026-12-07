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
//!
//! Constructors (`constructor`, `resolve_constructor`), in order:
//!
//!   1. A hint (bootstrap/hints/, see load_hints) for that use, if any:
//!      where nothing else can tell. It always wins.
//!   2. The constructor in scope, if it fits: it has arguments or not as
//!      written (written_arity), and the type expected, if known (`hint`):
//!        - the other constructors of a `match` or `function` (the parser
//!          records them: PConstruct's siblings), whose type must have them
//!          all; or "exception", for exception cases;
//!        - the type of a constructor argument or record field that it is
//!          in (argument_type, RecordType::field_type), or of a type
//!          annotation (annotation_hint, the parser records annotations).
//!   3. An exception hidden by a type declared after it (the Exception
//!      namespace).
//!   4. Among all the constructors of that name that fit, those whose
//!      candidates all have the same representation (tag, arity), trying in
//!      turn: those of the same file as the one in scope; those of the file
//!      using it and the units it mentions (visible_origin); for `M.f C`,
//!      those of the unit M (Construct's applied_in, recorded by the
//!      parser); all. Each group is tried first with the exact number of
//!      arguments, then allowing a tuple for a constructor with one
//!      argument.
//!   5. The constructor in scope anyway; else, out of scope, the only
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
//!
//! For development, the oracle: the real type checker's choices, to find
//! the hints that are needed. tools/oracle_constructors.ml prints them for
//! the .cmt files of the reference build; with that output in FILE,
//! OCAML_ORACLE=FILE makes the interpreter check each of its resolutions against
//! it (and use the oracle's), and write the hints that would fix the
//! differences to OCAML_ORACLE_LOG (default: oracle.log).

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

struct FileHint {
    suffix: Vec<u8>,
    unit: Vec<u8>,
    type_: Vec<u8>,
    repr: Option<(i64, i64)>,
}

/// What the disambiguation knows (one per interpreter: Interp::names):
/// the constructors and fields declared so far, the source files and the
/// units they mention, and the hints.
pub struct Disambiguation {
    pub declared: Rc<RefCell<Declared>>,
    /// the hint of a pattern among exceptions (unique: hints are compared
    /// by address)
    pub exception: Rc<Hint>,
    /// the units a source file mentions
    file_units: HashMap<Bytes, Vec<Name>>,
    /// the source file (without extension) of each unit
    unit_files: HashMap<Vec<u8>, Bytes>,
    /// "NAME:LINE:COLUMN" -> the hints
    hints: HashMap<Vec<u8>, Vec<FileHint>>,
    /// the same, from the oracle (see the module's documentation), and
    /// the file where to write the hints it finds
    oracle: HashMap<Vec<u8>, Vec<FileHint>>,
    oracle_log: Option<String>,
}

/// Hints, or the oracle's.
#[derive(Clone, Copy)]
enum Table {
    Hints,
    Oracle,
}

impl Default for Disambiguation {
    fn default() -> Disambiguation {
        Disambiguation {
            declared: Rc::default(),
            exception: Rc::new(Hint::Exception),
            file_units: HashMap::new(),
            unit_files: HashMap::new(),
            hints: HashMap::new(),
            oracle: HashMap::new(),
            oracle_log: None,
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

// -- Hints ---------------------------------------------------------------------------

fn hint_key(name: &[u8], line: i64, col: i64) -> Vec<u8> {
    [name, format!(":{line}:{col}").as_bytes()].concat()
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

/// (tag, arity) of a constructor, as the type checker counts: an inline
/// record is one argument.
fn representation_arity(c: &Constructor) -> i64 {
    if c.record.is_some() { 1 } else { c.arity }
}

impl Disambiguation {
    /// Read a file of hints: lines `FILE:LINE:COLUMN NAME UNIT.PATH [TAG/ARITY]`,
    /// meaning that the constructor NAME used at FILE:LINE:COLUMN (FILE: a
    /// suffix of the path) is that of the type PATH (e.g. t or M.t, possibly a
    /// suffix of its path) declared in the compilation unit UNIT; `#` starts a
    /// comment. (For the oracle, lines also have TAG/ARITY, the
    /// representation of the constructor.)
    pub fn load_hints(&mut self, path: &str) {
        self.load_table(path, Table::Hints);
    }

    /// Use the oracle in `path` (see the module's documentation), writing
    /// the hints it finds to `log`.
    pub fn set_oracle(&mut self, path: &str, log: &str) {
        self.load_table(path, Table::Oracle);
        self.oracle_log = Some(log.to_string());
    }

    pub fn oracle_active(&self) -> bool {
        self.oracle_log.is_some()
    }

    fn load_table(&mut self, path: &str, table: Table) {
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
            let t = match table {
                Table::Hints => &mut self.hints,
                Table::Oracle => &mut self.oracle,
            };
            t.entry(k).or_default().push(h);
        }
    }

    /// The constructor `name` used at `where_`, if `table` has a hint for it,
    /// and the hint line (as the oracle's log has it); an error if the hint
    /// does not designate a single constructor.
    fn hinted_constructor(
        &self,
        table: Table,
        name: &[u8],
        where_: Option<&Loc>,
    ) -> Result<Option<(Rc<Constructor>, String)>, String> {
        let Some(w) = where_ else { return Ok(None) };
        let s = short_name(name);
        let k = hint_key(s, w.line, w.col);
        let hints = match table {
            Table::Hints => self.hints.get(&k),
            Table::Oracle => self.oracle.get(&k),
        };
        let Some(hints) = hints else { return Ok(None) };
        for h in hints {
            if !w.file.ends_with(&h.suffix) {
                continue;
            }
            let origin = unit_file_in(&self.unit_files, &h.unit);
            let dot_type = [b".", &h.type_[..]].concat();
            let found = {
                let declared = self.declared.borrow();
                let all = declared.constructors_named(s);
                let candidates = all.iter().filter(|x| {
                    let Some(t) = &x.type_info else { return false };
                    same_string(x.origin.as_ref(), origin.as_ref())
                        && (*t.name == *h.type_ || t.name.ends_with(&dot_type))
                        && h.repr.is_none_or(|(tag, arity)| x.tag == tag && representation_arity(x) == arity)
                });
                unique(candidates, |a, b| same_representation(a, b)).cloned()
            };
            return match found {
                Some(f) => {
                    let type_name = f.type_info.as_ref().map_or(String::new(), |t| show(&t.name));
                    let line =
                        format!("{}:{}:{} {} {}.{}", show(&h.suffix), w.line, w.col, show(s), show(&h.unit), type_name);
                    Ok(Some((f, line)))
                }
                _ => Err(format!(
                    "hint {}.{} for {}: no single candidate (in {})",
                    show(&h.unit),
                    show(&h.type_),
                    show(name),
                    origin.map_or("?".to_string(), |o| show(&o))
                )),
            };
        }
        Ok(None)
    }

    fn oracle_log(&self, line: &str) {
        use std::io::Write;
        let Some(path) = &self.oracle_log else { return };
        let written =
            std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| writeln!(f, "{line}"));
        if written.is_err() {
            fatal(format!("cannot write {path}"));
        }
    }

    /// The constructor the oracle gives for `name` at `where_`, if any; logs
    /// the hint that would fix the resolution `result` (None if it failed)
    /// if it has another representation.
    fn check_with_oracle(
        &self,
        name: &[u8],
        where_: Option<&Loc>,
        result: Result<Rc<Constructor>, String>,
    ) -> Rc<Constructor> {
        let x = match self.hinted_constructor(Table::Oracle, name, where_) {
            Ok(x) => x,
            Err(e) => {
                if let Some(w) = where_ {
                    self.oracle_log(&format!("# {}:{}:{}: {e}", show(&w.file), w.line, w.col));
                }
                None
            }
        };
        let Some((x, line)) = x else {
            return match result {
                Ok(r) => r,
                Err(_) => fatal_at(where_, format!("constructor {}: not found, and not in the oracle", show(name))),
            };
        };
        let same = matches!(&result, Ok(r) if same_representation(r, &x) && r.slot == x.slot);
        if !same {
            self.oracle_log(&line);
        }
        x
    }

    /// The result of resolve_constructor: with the oracle, checked against
    /// it; otherwise, an error is fatal.
    fn resolved(&self, name: &[u8], where_: Option<&Loc>, result: Result<Rc<Constructor>, String>) -> Rc<Constructor> {
        if self.oracle_active() {
            return self.check_with_oracle(name, where_, result);
        }
        result.unwrap_or_else(|e| fatal_at(where_, e))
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
        if let Some((x, _)) = self.hinted_constructor(Table::Hints, name, where_)? {
            return Ok(x);
        }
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
        self.resolved(name, where_, self.resolve_constructor(env, &Use::new(name, hint, arity), c, where_, None))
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
                let result = self.resolved(
                    &r.name,
                    where_,
                    self.resolve_constructor(
                        env,
                        &Use::new(&r.name, hint, r.arity),
                        c.clone(),
                        where_,
                        r.applied_in.as_ref(),
                    ),
                );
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
