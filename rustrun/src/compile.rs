//! Expressions and patterns compiled to trees of code: a port of
//! byterun/compile.c (a translation of camlpyrun/compiler.py, whose
//! docstring explains the scheme). In short:
//!
//! `compile(expr, sc, tail)` turns an expression into a `Code`, which
//! computes the value of the expression in a frame (`run`). The syntax
//! tree is examined once, not each time the expression is evaluated.
//! Patterns are compiled the same way (`compile_pattern`) into matchers.
//!
//! Variables. Each call of a function has a frame: slots of `stack`, from
//! the frame's base, slot 0 the closure being run, the others the values
//! of the variables bound in the function (parameters, `let`, `match`,
//! `for`...): each binding of a variable in the source has its own slot,
//! known when compiling (Scope, FrameScope). Closures are flat: they copy,
//! when they are made, the values of the variables of enclosing functions
//! that the function uses (and the functions inside it), and the code
//! reads them from the fields of the closure (Getter). As variables are
//! immutable, the copy is the variable; a closure made in a loop has the
//! values of its iteration. `let rec` fills the closures again once all
//! the values of the group are made (run_let_rec).
//!
//! What is not a local variable (the components of structures,
//! constructors, types, modules) is looked up in an environment, which is
//! also in a slot (as its number, see Interp::env_value): the frame of an
//! expression at the level of a structure holds the environment of the
//! structure, and `let open`, `let module` and `let exception` put an
//! extended environment in a new slot. In `let open M in e`, a local
//! variable of e bound outside the `open` may be hidden by a component of
//! M: this is checked when the variable is used. Module expressions (`let
//! module M = struct ... end`, first-class modules) see the local
//! variables in an environment made of their values (`module_env`).
//!
//! Tail calls: an application in tail position (`tail`: the body of a
//! function, and the branches, bodies and second parts of what is in tail
//! position) does not call the function: it returns the value `tail_call`,
//! with the function, its closure and its arguments in `tail`, and
//! whatever runs the body of a function (`run_fn`) loops until it gets a
//! value, with a new frame each time.
//!
//! Exceptions are Rust errors (Fail): OCaml's are Fail::Raise, the
//! runtime's are turned into OCaml's predefined exceptions where they are
//! caught (Interp::exception_value).
//!
//! Evaluation order follows ocamlc: the arguments of an application, and
//! the components of tuples and constructors, right to left (then the
//! function, for applications); `let ... and ...` left to right; the
//! components of a tuple that is matched (without exception cases) left to
//! right.
//!
//! The syntax tree lives as long as the program (it is leaked, see
//! driver.rs): code refers to its nodes, and the caches of nodes (whether
//! an expression is a constant, which constructor a name resolves to) are
//! in tables keyed by their address.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ast::*;
use crate::disambiguate::*;
use crate::env::*;
use crate::fail::{Fail, Res};
use crate::hash::hash_variant;
use crate::interp::*;
use crate::modules::Module;
use crate::translprim::Special;
use crate::value::{Value, tag};

pub use crate::disambiguate::Resolved;

const NONE: Value = Value::of_int(0);

fn addr<T: ?Sized>(x: &T) -> usize {
    x as *const T as *const u8 as usize
}

// -- Constants ---------------------------------------------------------------------

/// Whether an expression is a constant, once evaluated (see is_static).
#[derive(Clone, Copy)]
pub enum SharedState {
    Unknown,
    Not,
    Value(Value),
}

pub struct Shared(Cell<SharedState>);

impl Shared {
    fn get(&self) -> SharedState {
        self.0.get()
    }

    fn is(&self, v: Value) -> bool {
        matches!(self.0.get(), SharedState::Value(x) if x == v)
    }

    /// Remember whether the expression is a constant, once evaluated.
    fn set(&self, is_constant: bool, v: Value) {
        self.0.set(if is_constant { SharedState::Value(v) } else { SharedState::Not });
    }

    fn unknown(&self) -> bool {
        matches!(self.0.get(), SharedState::Unknown)
    }
}

/// How to tell whether the value of an expression is a constant (see
/// is_static).
pub enum Static {
    Const,
    Construct { no_arg: bool, shared: Rc<Shared> },
    Variant { no_arg: bool, shared: Option<Rc<Shared>> },
    Shared(Rc<Shared>),
    Never,
}

// -- Frames and scopes (when compiling) ----------------------------------------------------

/// The frame of a function (or of an expression at the level of a
/// structure), when compiling: the number of its slots (slot 0: the
/// closure), and the variables of enclosing frames that the function uses:
/// the values its closures capture, by frame and slot, in the order of the
/// fields of the closure. `closed` once the code that makes its closures is
/// compiled: no variable can be captured after that.
pub struct FrameScope {
    size: Cell<usize>,
    captured: RefCell<Vec<(Rc<FrameScope>, usize)>>,
    closed: Cell<bool>,
}

fn new_frame() -> Rc<FrameScope> {
    Rc::new(FrameScope { size: Cell::new(1), captured: RefCell::new(Vec::new()), closed: Cell::new(false) })
}

fn alloc_slot(frame: &FrameScope) -> usize {
    let s = frame.size.get();
    frame.size.set(s + 1);
    s
}

/// What is in scope at a point of the source, when compiling: a chain of
/// variables (Var: `name` is in `slot` of `frame`) and of environments
/// (Open or Env: the environment is in `slot` of `frame`; Open for `let
/// open`, whose module may hide the variables before it), innermost
/// first. `frame` is the frame of the code being compiled; `env_frame` and
/// `env_slot` where the current environment is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Var,
    Open,
    Env,
}

pub struct Scope {
    frame: Rc<FrameScope>,
    kind: ScopeKind,
    name: Option<Name>,
    slot: usize,
    env_frame: Rc<FrameScope>,
    env_slot: usize,
    next: Option<Rc<Scope>>,
    /// Var: the path of its type, if annotated
    annot: Option<Path>,
}

fn bind(sc: &Rc<Scope>, name: &Name, slot: usize, annot: Option<Path>) -> Rc<Scope> {
    Rc::new(Scope {
        frame: sc.frame.clone(),
        kind: ScopeKind::Var,
        name: Some(name.clone()),
        slot,
        env_frame: sc.env_frame.clone(),
        env_slot: sc.env_slot,
        next: Some(sc.clone()),
        annot,
    })
}

/// The environment is now in `slot` of the current frame.
fn with_env(sc: &Rc<Scope>, slot: usize, opened: bool) -> Rc<Scope> {
    Rc::new(Scope {
        frame: sc.frame.clone(),
        kind: if opened { ScopeKind::Open } else { ScopeKind::Env },
        name: None,
        slot,
        env_frame: sc.frame.clone(),
        env_slot: slot,
        next: Some(sc.clone()),
        annot: None,
    })
}

/// The scope of the body of a function, which runs in a new frame, inside
/// the current one.
fn new_frame_scope(sc: &Rc<Scope>) -> Rc<Scope> {
    Rc::new(Scope {
        frame: new_frame(),
        kind: ScopeKind::Env,
        name: None,
        slot: 0,
        env_frame: sc.env_frame.clone(),
        env_slot: sc.env_slot,
        next: Some(sc.clone()),
        annot: None,
    })
}

/// The scope of an expression at the level of a structure: a frame whose
/// slot 1 is the environment.
fn toplevel_scope() -> Rc<Scope> {
    let frame = new_frame();
    let slot = alloc_slot(&frame);
    Rc::new(Scope {
        frame: frame.clone(),
        kind: ScopeKind::Env,
        name: None,
        slot,
        env_frame: frame,
        env_slot: slot,
        next: None,
        annot: None,
    })
}

/// Where the value of a variable (or an environment) is, from code running
/// in a frame: in slot `index` of the frame, or, if `captured`, the value
/// number `index` captured by its closure.
#[derive(Clone, Copy)]
pub struct Getter {
    captured: bool,
    index: usize,
}

/// The number of the value of slot `slot` of the frame `target` among those
/// captured by the closures of `frame` (a function inside target): added
/// if it is new.
fn capture(frame: &FrameScope, target: &Rc<FrameScope>, slot: usize) -> usize {
    let mut captured = frame.captured.borrow_mut();
    if let Some(i) = captured.iter().position(|(t, s)| Rc::ptr_eq(t, target) && *s == slot) {
        return i;
    }
    if frame.closed.get() {
        fatal("internal error: a variable captured after the closures that capture it were compiled");
    }
    captured.push((target.clone(), slot));
    captured.len() - 1
}

fn getter(frame: &Rc<FrameScope>, target: &Rc<FrameScope>, slot: usize) -> Getter {
    if Rc::ptr_eq(frame, target) {
        Getter { captured: false, index: slot }
    } else {
        Getter { captured: true, index: capture(frame, target, slot) }
    }
}

fn env_getter(sc: &Scope) -> Getter {
    getter(&sc.frame, &sc.env_frame, sc.env_slot)
}

/// The variable `name`, if it is a local variable: the scope that binds
/// it, and the Open scopes between, that may hide it.
fn resolve(sc: &Rc<Scope>, name: &[u8]) -> Option<(Rc<Scope>, Vec<Rc<Scope>>)> {
    let mut opens = Vec::new();
    let mut s = Some(sc);
    while let Some(x) = s {
        match x.kind {
            ScopeKind::Var if x.name.as_deref() == Some(name) => return Some((x.clone(), opens)),
            ScopeKind::Open => opens.push(x.clone()),
            _ => {}
        }
        s = x.next.as_ref();
    }
    None
}

/// The getters of the Open scopes `opens`, from the current frame.
fn hiding_getters(sc: &Scope, opens: &[Rc<Scope>]) -> Vec<Getter> {
    opens.iter().map(|o| getter(&sc.frame, &o.frame, o.slot)).collect()
}

/// The environment in which a module expression is evaluated: the current
/// one, and, if the module expression can use them, the local variables
/// in scope (made into an environment of their values).
struct LocalEntry {
    key: Key,
    get: Getter,
    hiding: Vec<Getter>,
}

pub struct ModuleEnv {
    env: Getter,
    entries: Vec<LocalEntry>,
}

/// Can a module expression use local variables?
fn needs_locals(m: &ModExpr) -> bool {
    match m {
        ModExpr::MPath(_) => false,
        ModExpr::MApply { func, arg } => needs_locals(func) || arg.as_deref().is_some_and(needs_locals),
        ModExpr::MConstraint { mexpr, .. } => needs_locals(mexpr),
        _ => true,
    }
}

fn module_env(sc: &Rc<Scope>, mexpr: &ModExpr) -> ModuleEnv {
    let env = env_getter(sc);
    if !needs_locals(mexpr) {
        return ModuleEnv { env, entries: Vec::new() };
    }
    let mut entries = Vec::new();
    let mut opens: Vec<Rc<Scope>> = Vec::new();
    let mut seen: Vec<Name> = Vec::new();
    let mut s = Some(sc);
    while let Some(x) = s {
        match x.kind {
            ScopeKind::Var => {
                let name = x.name.clone().unwrap();
                if !seen.contains(&name) {
                    seen.push(name.clone());
                    entries.push(LocalEntry {
                        key: key(Ns::Value, &name),
                        get: getter(&sc.frame, &x.frame, x.slot),
                        hiding: hiding_getters(sc, &opens),
                    });
                }
            }
            ScopeKind::Open => opens.push(x.clone()),
            ScopeKind::Env => {}
        }
        s = x.next.as_ref();
    }
    ModuleEnv { env, entries }
}

/// The location of a pattern.
fn pattern_loc(p: &Pat) -> Option<&Loc> {
    p.loc.as_ref()
}

// -- Compiled code ----------------------------------------------------------------------------

/// A function, compiled: its parameters, whether some are labelled, the
/// code of its body (in tail position), the size of its frames, and how
/// to bind its parameters: if they are all variables without default
/// value (`simple`), to slots 1, 2...; else with `binders`. Its closures
/// capture `captured.len()` values (see FrameScope): `captured`, from the
/// frame where they are made.
///
/// `plain_arity`: its number of parameters if none is labelled. The common
/// case, a closure not partially applied, without labels, given exactly
/// its arguments, is then `plain_arity == Some(n)` (see the fast paths of
/// call, apply and apply_values).
pub struct FunCode {
    pub params: Vec<&'static Param>,
    pub labelled: bool,
    pub plain_arity: Option<usize>,
    pub body: Code,
    pub size: usize,
    pub simple: bool,
    binders: Vec<Binder>,
    captured: Vec<Getter>,
}

/// How to bind a parameter that is not a simple variable: the code of its
/// default value, its matcher, its pattern, where the environment is, and
/// its post (see bind_pattern).
struct Binder {
    default: Option<Code>,
    matcher: Matcher,
    pat: &'static Pat,
    env: Getter,
    post: Option<Post>,
}

/// What to do after a pattern that binds modules (`(module M)`) matched:
/// put them in a new environment, in slot `env_slot`.
pub struct Post {
    env_slot: usize,
    keys: Vec<Key>,
    slots: Vec<usize>,
}

pub enum Code {
    Const(Value),
    VarLocal(Getter),
    VarGlobal(Box<VarCode>),
    VarPath(Box<VarCode>),
    VarHidden(Box<VarCode>),
    Apply(Box<ApplyCode>),
    Special(Box<ApplyCode>),
    Labelled(Box<ApplyCode>),
    Fun(usize, Rc<FunCode>),
    Construct(Box<ConstructCode>),
    Deferred(Box<DeferredCode>),
    Tuple(Box<TupleCode>),
    Record(Box<RecordCode>),
    RecordWithBase(Box<RecordCode>),
    Variant(Box<VariantCode>),
    Field(Box<FieldCode>),
    SetField(Box<SetFieldCode>),
    Array(Vec<Code>),
    Object(Vec<Code>),
    ExtensionConstructor(Name, Getter),
    AtomicLoc(Box<(Name, Getter, Code)>),
    If(Box<(Code, Code, Option<Code>)>),
    Sequence(Box<(Code, Code)>),
    While(Box<(Code, Code)>),
    For(Box<ForCode>),
    Assert(Box<Code>, Option<Loc>),
    LazyVar(Box<Code>),
    Lazy(usize, Rc<FunCode>),
    LetRec(Box<LetRecCode>),
    LetVar(usize, Box<Code>),
    LetPatterns(Box<LetPatternsCode>),
    Let(Box<(Code, Code)>),
    Match(Box<MatchCode>),
    MatchTuple(Box<MatchCode>),
    MatchExn(Box<MatchCode>),
    Try(Box<(Code, Cases)>),
    LetModule(Box<ModuleCode>),
    Pack(Box<ModuleCode>),
    LetOpen(Box<ModuleCode>),
    LetException(Box<ModuleCode>),
}

/// A variable that is not local, or may be hidden: for what is looked up
/// in an environment, the last environment (by number) and value
/// (environments do not change once made, and code usually runs in the
/// same environment, e.g. that of the structure where a function is
/// defined).
pub struct VarCode {
    name: Name,
    key: Key,
    path: Option<Path>,
    loc: Option<Loc>,
    env: Getter,
    last: Cell<Option<(Value, Value)>>,
    /// a local variable, and the opened modules that may hide it
    local: Getter,
    hiding: Vec<Getter>,
}

pub struct ApplyCode {
    func: Code,
    args: Vec<Code>,
    /// the arguments
    exprs: &'static [Expr],
    labels: Option<&'static [Name]>,
    is_var: bool,
    tail: bool,
    /// e1 && e2 and the like (see run_special): e2 in tail position, if
    /// this is
    a1_tail: Option<Code>,
    revapply: Special,
}

/// For a record expression or a constructor with an inline record: the
/// code of the fields (and whether they take the type of the field, see
/// hinted), and of the base.
pub struct FieldInit {
    name: Name,
    code: Code,
    typed: bool,
    is_static: Static,
}

/// For a record type, the fields in the order of evaluation: their indices
/// in the block, and in `fields`.
struct RecordOrder {
    record: Rc<RecordType>,
    indices: Vec<usize>,
    which: Vec<usize>,
}

pub struct RecordBuilder {
    fields: Vec<FieldInit>,
    base: Option<Code>,
    orders: RefCell<Vec<Rc<RecordOrder>>>,
}

pub struct RecordCode {
    build: RecordBuilder,
    names: Vec<Name>,
    env: Getter,
    shared: Rc<Shared>,
}

pub struct TupleCode {
    codes: Vec<Code>,
    statics: Vec<Static>,
    shared: Rc<Shared>,
}

/// The argument of a constructor, compiled once (the code of a tuple or
/// record is made from the code of its components).
pub enum ConstructArg {
    Record(Box<RecordCode>),
    Tuple(Box<TupleCode>, Vec<bool>),
    Other(Code, bool, Static),
}

/// A constructor (applied or not). It takes the type of the expected
/// value, if known from the context: see hinted.
pub struct ConstructCode {
    resolved: Rc<Resolved>,
    where_: Option<Loc>,
    annot: Option<Path>,
    env: Getter,
    shared: Rc<Shared>,
    arg: Option<ConstructArg>,
    /// for an unboxed constructor in tail position: its argument, in tail
    /// position
    tail_arg: Option<Code>,
}

/// The code of e, compiled when first used (for code that is seldom
/// needed: compiling it each time would make compilation exponential in
/// the nesting of constructors). As compilation allocates slots in the
/// frame, which must be done before the frame is created, this is only for
/// code that binds no variable.
pub struct DeferredCode {
    e: &'static Expr,
    sc: Rc<Scope>,
    tail: bool,
    compiled: RefCell<Option<Rc<Code>>>,
}

pub struct VariantCode {
    hash: Value,
    arg: Code,
    arg_static: Static,
    shared: Rc<Shared>,
}

/// `x.f` where x is a parameter `(x : M.t)`: f is a field of M.t (as the
/// type checker would pick, e.g. for a record read from a .cmi, which does
/// not remember its type): `annot`, and the position of the field in the
/// environment last looked up.
pub struct FieldCode {
    record: Code,
    name: Name,
    short: Name,
    where_: Option<Loc>,
    env: Getter,
    annot: Option<Path>,
    annotated: Cell<Option<(Value, Option<usize>)>>,
}

pub struct SetFieldCode {
    record: Code,
    value: Code,
    name: Name,
    env: Getter,
}

pub struct ForCode {
    start: Code,
    stop: Code,
    upward: bool,
    body: Code,
    slot: Option<usize>,
}

/// `let rec`: the right-hand sides see the variables. For values other than
/// functions (e.g. `let rec l = 1 :: l`), as in OCaml, a dummy block is
/// bound first, then updated in place with the contents of the actual
/// value. The closures of the functions are made next (they capture the
/// dummies), then capture their values again, now that the closures of
/// the others exist; and again at the end if a value was not a block
/// (which cannot be updated in place, e.g. an integer).
pub struct LetRecCode {
    functions: Vec<(usize, usize, Rc<FunCode>)>,
    others: Vec<(usize, Code)>,
}

/// The size of the dummy blocks of `let rec`: the value must not be larger
/// (it is checked).
const DUMMY_SIZE: usize = 256;

/// Other bindings: each value is matched with its pattern.
pub struct PatternBinding {
    value: Code,
    matcher: Matcher,
    post: Option<Post>,
    failure_loc: Option<Loc>,
}

pub struct LetPatternsCode {
    env: Getter,
    bindings: Vec<PatternBinding>,
}

/// The cases of a match: `select_case` evaluates the first case whose
/// pattern matches (and whose guard is true).
pub struct CompiledCase {
    matcher: Matcher,
    post: Option<Post>,
    guard: Option<Code>,
    body: Code,
}

pub struct Cases {
    env: Getter,
    cases: Vec<CompiledCase>,
}

pub struct MatchCode {
    scrutinee: Option<Code>,
    /// match (e1, ..., en)
    items: Vec<Code>,
    cases: Cases,
    exn_cases: Option<Cases>,
    loc: Option<Loc>,
}

pub struct ModuleCode {
    mexpr: Option<&'static ModExpr>,
    key: Option<Key>,
    menv: Option<ModuleEnv>,
    env: Getter,
    slot: usize,
    decl: Option<&'static ConstructorDecl>,
    body: Option<Code>,
}

/// Expressions and `let` items of structures, compiled once (by node): the
/// code, the size of its frame, and for a `let`, where its variables are;
/// and the slots of the environments of the modules it binds (see
/// bind_pattern).
pub struct Compiled {
    code: Code,
    size: usize,
    names: Vec<(Name, usize)>,
    env_slots: Vec<usize>,
}

// -- Patterns -----------------------------------------------------------------------------------

/// A pattern is compiled to a matcher: what `matches` does with the value,
/// the frame where it binds its variables (in slots allocated when
/// compiling), the environment (where constructors and fields are looked
/// up) and the type of the value if known (see match_construct).
pub enum Matcher {
    Any,
    Var(usize),
    Construct(Box<ConstructMatcher>),
    Const(Constant),
    Tuple(Vec<Matcher>),
    Array(Vec<Matcher>),
    Record(Box<RecordPattern>),
    Alias(Box<Matcher>, usize),
    Or(Box<Matcher>, Box<Matcher>),
    Range(i64, i64),
    Variant(Value, Option<Box<Matcher>>),
    Lazy(Box<Matcher>),
    LocalOpen(&'static ModExpr, Box<Matcher>),
    Type(Vec<u8>),
}

/// The fields of a record pattern, with their matchers (and whether they
/// take the type of the field).
pub struct FieldMatcher {
    name: Name,
    matcher: Matcher,
    typed: bool,
}

pub struct ConstructMatcher {
    resolved: Rc<Resolved>,
    loc: Option<Loc>,
    where_: Option<Loc>,
    annot: Option<Path>,
    siblings: Option<Rc<Hint>>,
    has_arg: bool,
    /// the argument
    whole: Option<Matcher>,
    whole_typed: bool,
    /// the argument, if a record
    record: Option<Vec<FieldMatcher>>,
    /// the argument, if a tuple
    items: Option<Vec<(Matcher, bool)>>,
    arg_is_any: bool,
}

pub struct RecordPattern {
    fields: Vec<FieldMatcher>,
    names: Vec<Name>,
}

/// When compiling a pattern: the frame and the slots of its variables (the
/// two sides of an or-pattern bind the same ones), and the modules it binds
/// (keys and slots).
struct PatternScope {
    frame: Rc<FrameScope>,
    slots: Vec<(Name, usize)>,
    module_keys: Vec<Key>,
    module_slots: Vec<usize>,
}

impl PatternScope {
    fn slot(&mut self, name: &Name) -> usize {
        if let Some((_, s)) = self.slots.iter().find(|(n, _)| n == name) {
            return *s;
        }
        let s = alloc_slot(&self.frame);
        self.slots.push((name.clone(), s));
        s
    }
}

/// (the sub-patterns that use the declared type of the argument: see the
/// matchers of constructors and records)
fn typed_pattern(p: &Pat) -> bool {
    matches!(p.desc, PatDesc::PConstruct { .. } | PatDesc::PRecord(_))
}

fn is_special_name(name: &[u8]) -> bool {
    matches!(name, b"&&" | b"||" | b"&" | b"or" | b"|>" | b"@@")
}

fn leak<T>(x: T) -> &'static T {
    Box::leak(Box::new(x))
}

// -- Compiling ------------------------------------------------------------------------------

impl Interp {
    fn shared_of<T>(&mut self, node: &T) -> Rc<Shared> {
        self.shared.entry(addr(node)).or_insert_with(|| Rc::new(Shared(Cell::new(SharedState::Unknown)))).clone()
    }

    fn resolved_of<T>(&mut self, node: &T, name: &Name, arity: i64, applied_in: Option<&Name>) -> Rc<Resolved> {
        self.resolutions.entry(addr(node)).or_insert_with(|| Rc::new(Resolved::new(name, arity, applied_in))).clone()
    }

    /// How to tell whether the value of e is a constant.
    fn static_of(&mut self, e: &Expr) -> Static {
        match e {
            Expr::Const(_) => Static::Const,
            Expr::Construct { arg, .. } => Static::Construct { no_arg: arg.is_none(), shared: self.shared_of(e) },
            Expr::Variant { arg, .. } => {
                let shared = if arg.is_some() { Some(self.shared_of(e)) } else { None };
                Static::Variant { no_arg: arg.is_none(), shared }
            }
            Expr::Tuple(_) | Expr::Record { .. } => Static::Shared(self.shared_of(e)),
            _ => Static::Never,
        }
    }

    /// The OCaml value of a constant of the syntax tree, made once (it is
    /// physically the same each time, as in OCaml).
    fn constant_value(&mut self, e: &Expr, k: &Constant) -> Value {
        if let Some(&v) = self.constants.get(&addr(e)) {
            return v;
        }
        let v = match k {
            Constant::Int(i) => Value::of_int(*i),
            Constant::Float(f) => self.rt.box_double(*f),
            Constant::String(s) => self.string(s),
            Constant::Int32(i) => self.rt.heap.copy_int32(*i as i32),
            Constant::Int64(i) => self.rt.heap.copy_int64(*i),
            Constant::Nativeint(i) => self.rt.heap.copy_nativeint(*i),
        };
        self.constants.insert(addr(e), v);
        v
    }

    /// Does a piece of syntax bind variables (let, match, fun...), or
    /// allocate slots of the frame? (A first-class module is assumed to.)
    fn binds_variables(&mut self, e: &Expr) -> bool {
        if let Some(&b) = self.binds_memo.get(&addr(e)) {
            return b;
        }
        let b = match e {
            Expr::Let { .. }
            | Expr::Match { .. }
            | Expr::Try { .. }
            | Expr::For { .. }
            | Expr::While { .. }
            | Expr::Fun { .. }
            | Expr::Lazy(_)
            | Expr::LetModule { .. }
            | Expr::LetOpen { .. }
            | Expr::LetException { .. }
            | Expr::Pack(_) => true,
            Expr::Const(_) | Expr::Var { .. } | Expr::ExtensionConstructor(_) => false,
            Expr::Construct { arg, .. } | Expr::Variant { arg, .. } => match arg {
                Some(a) => self.binds_variables(a),
                None => false,
            },
            Expr::Tuple(items) | Expr::Array(items) | Expr::Object(items) => items.iter().any(|x| self.binds_variables(x)),
            Expr::Record { fields, base } => {
                fields.iter().any(|(_, x)| self.binds_variables(x)) || base.as_deref().is_some_and(|b| self.binds_variables(b))
            }
            Expr::Field { expr, .. } | Expr::AtomicLoc { expr, .. } => self.binds_variables(expr),
            Expr::SetField { expr, value, .. } => self.binds_variables(expr) || self.binds_variables(value),
            Expr::Assert { cond, .. } => self.binds_variables(cond),
            Expr::Apply { func, args, .. } => self.binds_variables(func) || args.iter().any(|x| self.binds_variables(x)),
            Expr::If { cond, then_, else_ } => {
                self.binds_variables(cond)
                    || self.binds_variables(then_)
                    || else_.as_deref().is_some_and(|x| self.binds_variables(x))
            }
            Expr::Sequence(a, b) => self.binds_variables(a) || self.binds_variables(b),
        };
        self.binds_memo.insert(addr(e), b);
        b
    }

    pub fn compile(&mut self, e: &'static Expr, sc: &Rc<Scope>, tail: bool) -> Code {
        match e {
            Expr::Var { name, path, loc } => self.compile_var(name, path, loc, sc),
            Expr::Apply { func, args, labels } => self.compile_apply(func, args, labels.as_deref(), sc, tail),
            Expr::Const(k) => Code::Const(self.constant_value(e, k)),
            Expr::Construct { .. } => self.compile_construct(e, sc, tail),
            Expr::Field { expr, name, where_ } => self.compile_field(expr, name, where_, sc),
            Expr::Let { rec_, bindings, body, loc } => {
                let (bind, inner) = self.compile_bindings(*rec_, bindings, sc, Some(loc.as_ref()));
                let body = self.compile(body, &inner, tail);
                Code::Let(Box::new((bind, body)))
            }
            Expr::Match { scrutinee, cases, loc, exn_cases } => {
                let compiled = self.compile_cases(cases, sc, tail);
                let mut m =
                    MatchCode { scrutinee: None, items: Vec::new(), cases: compiled, exn_cases: None, loc: loc.clone() };
                if let Some(exn_cases) = exn_cases {
                    m.scrutinee = Some(self.compile(scrutinee, sc, false));
                    m.exn_cases = Some(self.compile_cases(exn_cases, sc, tail));
                    Code::MatchExn(Box::new(m))
                } else if let Expr::Tuple(items) = &**scrutinee {
                    m.items = items.iter().map(|x| self.compile(x, sc, false)).collect();
                    Code::MatchTuple(Box::new(m))
                } else {
                    m.scrutinee = Some(self.compile(scrutinee, sc, false));
                    Code::Match(Box::new(m))
                }
            }
            Expr::If { cond, then_, else_ } => {
                let c = self.compile(cond, sc, false);
                let t = self.compile(then_, sc, tail);
                let f = else_.as_ref().map(|x| self.compile(x, sc, tail));
                Code::If(Box::new((c, t, f)))
            }
            Expr::Sequence(a, b) => {
                let a = self.compile(a, sc, false);
                let b = self.compile(b, sc, tail);
                Code::Sequence(Box::new((a, b)))
            }
            Expr::Tuple(items) => {
                let codes = items.iter().map(|x| self.compile(x, sc, false)).collect();
                Code::Tuple(Box::new(self.tuple_code(e, items, codes)))
            }
            Expr::Fun { params, body } => {
                let (id, fc) = self.new_funcode(params.iter().collect(), body, sc);
                Code::Fun(id, fc)
            }
            Expr::Record { .. } => {
                let b = self.record_builder(e, sc);
                self.record_code(e, sc, b)
            }
            Expr::Variant { tag, arg } => {
                let hash = Value::of_int(hash_variant(tag));
                match arg {
                    None => Code::Const(hash),
                    Some(a) => {
                        let arg = self.compile(a, sc, false);
                        let arg_static = self.static_of(a);
                        let shared = self.shared_of(e);
                        Code::Variant(Box::new(VariantCode { hash, arg, arg_static, shared }))
                    }
                }
            }
            Expr::SetField { expr, name, value } => {
                let record = self.compile(expr, sc, false);
                let value = self.compile(value, sc, false);
                Code::SetField(Box::new(SetFieldCode { record, value, name: name.clone(), env: env_getter(sc) }))
            }
            Expr::Object(vals) => Code::Object(vals.iter().map(|x| self.compile(x, sc, false)).collect()),
            Expr::ExtensionConstructor(name) => Code::ExtensionConstructor(name.clone(), env_getter(sc)),
            Expr::AtomicLoc { expr, field } => {
                let env = env_getter(sc);
                let code = self.compile(expr, sc, false);
                Code::AtomicLoc(Box::new((field.clone(), env, code)))
            }
            Expr::Array(items) => Code::Array(items.iter().map(|x| self.compile(x, sc, false)).collect()),
            Expr::While { cond, body } => {
                let cond = self.compile(cond, sc, false);
                let body = self.compile(body, sc, false);
                Code::While(Box::new((cond, body)))
            }
            Expr::For { var, start, stop, upward, body } => {
                let start = self.compile(start, sc, false);
                let stop = self.compile(stop, sc, false);
                let (slot, inner) = match var {
                    Some(v) => {
                        let slot = alloc_slot(&sc.frame);
                        (Some(slot), bind(sc, v, slot, None))
                    }
                    None => (None, sc.clone()),
                };
                let body = self.compile(body, &inner, false);
                Code::For(Box::new(ForCode { start, stop, upward: *upward, body, slot }))
            }
            Expr::Assert { cond, keyword_loc } => Code::Assert(Box::new(self.compile(cond, sc, false)), keyword_loc.clone()),
            Expr::Lazy(x) => self.compile_lazy(x, sc),
            Expr::Try { body, cases } => {
                let body = self.compile(body, sc, false);
                let cases = self.compile_cases(cases, sc, tail);
                Code::Try(Box::new((body, cases)))
            }
            Expr::LetModule { name, mexpr, body } => {
                let menv = module_env(sc, mexpr);
                let env = env_getter(sc);
                let slot = alloc_slot(&sc.frame);
                let body = self.compile(body, &with_env(sc, slot, false), tail);
                Code::LetModule(Box::new(ModuleCode {
                    mexpr: Some(mexpr),
                    key: Some(key(Ns::Module, name)),
                    menv: Some(menv),
                    env,
                    slot,
                    decl: None,
                    body: Some(body),
                }))
            }
            Expr::Pack(mexpr) => {
                let menv = module_env(sc, mexpr);
                Code::Pack(Box::new(ModuleCode {
                    mexpr: Some(mexpr),
                    key: None,
                    menv: Some(menv),
                    env: env_getter(sc),
                    slot: 0,
                    decl: None,
                    body: None,
                }))
            }
            Expr::LetOpen { mexpr, body } => {
                let menv = module_env(sc, mexpr);
                let env = env_getter(sc);
                let slot = alloc_slot(&sc.frame);
                let body = self.compile(body, &with_env(sc, slot, true), tail);
                Code::LetOpen(Box::new(ModuleCode {
                    mexpr: Some(mexpr),
                    key: None,
                    menv: Some(menv),
                    env,
                    slot,
                    decl: None,
                    body: Some(body),
                }))
            }
            Expr::LetException { decl, body } => {
                let env = env_getter(sc);
                let slot = alloc_slot(&sc.frame);
                let body = self.compile(body, &with_env(sc, slot, false), tail);
                Code::LetException(Box::new(ModuleCode {
                    mexpr: None,
                    key: None,
                    menv: None,
                    env,
                    slot,
                    decl: Some(decl),
                    body: Some(body),
                }))
            }
        }
    }

    fn new_funcode(&mut self, params: Vec<&'static Param>, body: &'static Expr, sc: &Rc<Scope>) -> (usize, Rc<FunCode>) {
        let labelled = params.iter().any(|p| !p.label.is_empty());
        let simple = params.iter().all(|p| matches!(p.pat.desc, PatDesc::PVar { .. }) && p.default.is_none());
        let outer = sc.frame.clone();
        let mut sc = new_frame_scope(sc);
        let frame = sc.frame.clone();
        let mut binders = Vec::new();
        if simple {
            for p in &params {
                let PatDesc::PVar { name, annot } = &p.pat.desc else { unreachable!() };
                sc = bind(&sc, name, alloc_slot(&frame), annot.clone());
            }
        } else {
            for p in &params {
                let default = p.default.as_ref().map(|d| self.compile(d, &sc, false));
                let env = env_getter(&sc);
                let (inner, matcher, post) = self.bind_pattern(&p.pat, &sc);
                sc = inner;
                binders.push(Binder { default, matcher, pat: &p.pat, env, post });
            }
        }
        let body = self.compile(body, &sc, true);
        // what its closures capture, and where they find it in the frame
        // where they are made (which may then capture it in turn)
        frame.closed.set(true);
        let targets: Vec<(Rc<FrameScope>, usize)> = frame.captured.borrow().clone();
        let captured = targets.iter().map(|(t, s)| getter(&outer, t, *s)).collect();
        let fc = Rc::new(FunCode {
            plain_arity: if labelled { None } else { Some(params.len()) },
            params,
            labelled,
            body,
            size: frame.size.get(),
            simple,
            binders,
            captured,
        });
        let id = self.add_function(Function::Code(fc.clone()));
        (id, fc)
    }

    /// The function `fun ~l0:x0 ... -> p x0 ...` of an external with
    /// labels (see modules.rs, make_external): `p` is the primitive.
    pub fn external_function(&mut self, p: Value, params: &[(Name, bool)]) -> Value {
        let mut fparams = Vec::new();
        let mut args = Vec::new();
        for (i, (label, optional)) in params.iter().enumerate() {
            let name: Name = format!("x{i}").as_bytes().into();
            let pat = Pat { desc: PatDesc::PVar { name, annot: None }, loc: None };
            fparams.push(leak(Param { label: label.clone(), optional: *optional, pat, default: None }));
            args.push(Code::VarLocal(Getter { captured: false, index: i + 1 }));
        }
        let body = Code::Apply(Box::new(ApplyCode {
            func: Code::Const(p),
            args,
            exprs: &[],
            labels: None,
            is_var: false,
            tail: true,
            a1_tail: None,
            revapply: Special::Ordinary,
        }));
        let n = fparams.len();
        let fc = Rc::new(FunCode {
            params: fparams,
            labelled: true,
            plain_arity: None,
            body,
            size: n + 1,
            simple: true,
            binders: Vec::new(),
            captured: Vec::new(),
        });
        let id = self.add_function(Function::Code(fc));
        self.make_function(id, 0)
    }

    fn compile_var(&mut self, name: &Name, path: &Option<Path>, loc: &Option<Loc>, sc: &Rc<Scope>) -> Code {
        let mut c = VarCode {
            name: name.clone(),
            key: key(Ns::Value, name),
            path: path.clone(),
            loc: loc.clone(),
            env: env_getter(sc),
            last: Cell::new(None),
            local: Getter { captured: false, index: 0 },
            hiding: Vec::new(),
        };
        if path.is_some() {
            return Code::VarPath(Box::new(c));
        }
        let Some((binding, opens)) = resolve(sc, name) else { return Code::VarGlobal(Box::new(c)) };
        let local = getter(&sc.frame, &binding.frame, binding.slot);
        if opens.is_empty() {
            return Code::VarLocal(local);
        }
        c.local = local;
        c.hiding = hiding_getters(sc, &opens);
        Code::VarHidden(Box::new(c))
    }

    fn compile_apply(
        &mut self,
        func: &'static Expr,
        args: &'static [Expr],
        labels: Option<&'static [Name]>,
        sc: &Rc<Scope>,
        tail: bool,
    ) -> Code {
        let fcode = self.compile(func, sc, false);
        let codes: Vec<Code> = args.iter().map(|x| self.compile(x, sc, false)).collect();
        let is_var = matches!(func, Expr::Var { .. });
        let mut c = ApplyCode {
            func: fcode,
            args: codes,
            exprs: args,
            labels: None,
            is_var,
            tail,
            a1_tail: None,
            revapply: Special::Ordinary,
        };
        if labels.is_some() {
            c.labels = labels;
            return Code::Labelled(Box::new(c));
        }
        if let Expr::Var { name, .. } = func {
            if args.len() == 2 && is_special_name(name) {
                // (compiled again in tail position only if needed: compiling
                // it twice at every level of e1 && e2 && ... would be
                // exponential)
                if tail {
                    c.a1_tail = Some(self.compile(&args[1], sc, true));
                }
                c.revapply = match &**name {
                    b"|>" => Special::RevApply,
                    b"@@" => Special::Apply,
                    _ => Special::Ordinary,
                };
                return Code::Special(Box::new(c));
            }
        }
        Code::Apply(Box::new(c))
    }

    fn tuple_code(&mut self, e: &Expr, items: &[Expr], codes: Vec<Code>) -> TupleCode {
        let statics = items.iter().map(|x| self.static_of(x)).collect();
        TupleCode { codes, statics, shared: self.shared_of(e) }
    }

    /// For an expression whose expected type may be known (an argument of
    /// a constructor, a field of a record): its code, and whether it takes
    /// that type (typed). A constructor there has that type (type-directed
    /// disambiguation).
    fn hinted(&mut self, e: &'static Expr, sc: &Rc<Scope>) -> (Code, bool) {
        let typed = matches!(e, Expr::Construct { annot: None, .. });
        (self.compile(e, sc, false), typed)
    }

    fn record_builder(&mut self, e: &'static Expr, sc: &Rc<Scope>) -> RecordBuilder {
        let Expr::Record { fields, base } = e else { unreachable!() };
        let mut inits = Vec::new();
        for (name, x) in fields {
            let (code, typed) = self.hinted(x, sc);
            let is_static = self.static_of(x);
            inits.push(FieldInit { name: name.clone(), code, typed, is_static });
        }
        let base = base.as_ref().map(|b| self.compile(b, sc, false));
        RecordBuilder { fields: inits, base, orders: RefCell::new(Vec::new()) }
    }

    fn record_code(&mut self, e: &'static Expr, sc: &Rc<Scope>, build: RecordBuilder) -> Code {
        let r = self.record_code_with(e, sc, build);
        if r.build.base.is_none() { Code::Record(Box::new(r)) } else { Code::RecordWithBase(Box::new(r)) }
    }

    fn record_code_with(&mut self, e: &'static Expr, sc: &Rc<Scope>, build: RecordBuilder) -> RecordCode {
        let Expr::Record { fields, .. } = e else { unreachable!() };
        RecordCode {
            build,
            names: fields.iter().map(|(n, _)| n.clone()).collect(),
            env: env_getter(sc),
            shared: self.shared_of(e),
        }
    }

    fn compile_construct(&mut self, e: &'static Expr, sc: &Rc<Scope>, tail: bool) -> Code {
        let Expr::Construct { name, arg, where_, annot, applied_in } = e else { unreachable!() };
        let resolved = self.resolved_of(e, name, written_arity(arg.as_deref()), applied_in.as_ref());
        let shared = self.shared_of(e);
        let mut c = ConstructCode {
            resolved,
            where_: where_.clone(),
            annot: annot.clone(),
            env: env_getter(sc),
            shared,
            arg: None,
            tail_arg: None,
        };
        if let Some(a) = arg {
            c.arg = Some(match &**a {
                Expr::Record { .. } => {
                    let b = self.record_builder(a, sc);
                    ConstructArg::Record(Box::new(self.record_code_with(a, sc, b)))
                }
                Expr::Tuple(items) => {
                    let mut codes = Vec::new();
                    let mut typed = Vec::new();
                    for x in items {
                        let (code, t) = self.hinted(x, sc);
                        codes.push(code);
                        typed.push(t);
                    }
                    ConstructArg::Tuple(Box::new(self.tuple_code(a, items, codes)), typed)
                }
                _ => {
                    let (code, typed) = self.hinted(a, sc);
                    let s = self.static_of(a);
                    ConstructArg::Other(code, typed, s)
                }
            });
            // for an unboxed constructor (rare): its argument is in tail
            // position
            if tail {
                c.tail_arg = Some(self.deferred(a, sc, tail));
            }
        }
        Code::Construct(Box::new(c))
    }

    fn deferred(&mut self, e: &'static Expr, sc: &Rc<Scope>, tail: bool) -> Code {
        if self.binds_variables(e) {
            return self.compile(e, sc, tail);
        }
        Code::Deferred(Box::new(DeferredCode { e, sc: sc.clone(), tail, compiled: RefCell::new(None) }))
    }

    fn compile_field(&mut self, expr: &'static Expr, name: &Name, where_: &Option<Loc>, sc: &Rc<Scope>) -> Code {
        let record = self.compile(expr, sc, false);
        let mut annot = None;
        if let Expr::Var { name: x, path: None, .. } = expr {
            if !name.contains(&b'.') {
                if let Some((binding, opens)) = resolve(sc, x) {
                    if opens.is_empty() {
                        annot = binding.annot.clone();
                    }
                }
            }
        }
        Code::Field(Box::new(FieldCode {
            record,
            name: name.clone(),
            short: short_name(name).into(),
            where_: where_.clone(),
            env: env_getter(sc),
            annot,
            annotated: Cell::new(None),
        }))
    }

    /// `lazy e`. As in the compiler (Translcore, Typeopt.classify_lazy_argument),
    /// no thunk is created when `e` needs no computation: constants and
    /// functions are their own lazy value, and identifiers too, unless their
    /// value is a float or a lazy value (then they are wrapped in a Forward
    /// block). The compiler decides this last case from the type of the
    /// identifier, we do from its value.
    fn compile_lazy(&mut self, x: &'static Expr, sc: &Rc<Scope>) -> Code {
        match x {
            Expr::Const(k) => {
                let v = self.constant_value(x, k);
                Code::Const(if self.is_float(v) { self.make_block(tag::FORWARD, &[v]) } else { v })
            }
            Expr::Fun { .. } | Expr::Construct { arg: None, .. } => self.compile(x, sc, false),
            Expr::Var { .. } => Code::LazyVar(Box::new(self.compile(x, sc, false))),
            _ => {
                // fun () -> e
                let unit = Pat {
                    desc: PatDesc::PConstruct {
                        name: b"()".as_slice().into(),
                        arg: None,
                        siblings: Siblings::None,
                        annot: None,
                        where_: None,
                    },
                    loc: None,
                };
                let param = leak(Param { label: b"".as_slice().into(), optional: false, pat: unit, default: None });
                let (id, fc) = self.new_funcode(vec![param], x, sc);
                Code::Lazy(id, fc)
            }
        }
    }

    /// The bindings of a `let`: the code that binds the variables, and the
    /// scope where they are bound. If a pattern does not match,
    /// Match_failure is raised with the location `loc` of the `let ... in`
    /// expression if it has a single binding, and the location of the
    /// pattern otherwise (as ocamlc does).
    fn compile_bindings(
        &mut self,
        rec_: bool,
        bindings: &'static [Binding],
        sc: &Rc<Scope>,
        loc: Option<Option<&Loc>>,
    ) -> (Code, Rc<Scope>) {
        let frame = sc.frame.clone();
        if rec_ {
            let mut sc = sc.clone();
            let mut slots = Vec::new();
            for b in bindings {
                let PatDesc::PVar { name, .. } = &b.pat.desc else { fatal("unsupported `let rec` pattern") };
                let slot = alloc_slot(&frame);
                slots.push(slot);
                sc = bind(&sc, name, slot, None);
            }
            let mut functions = Vec::new();
            for (b, &slot) in bindings.iter().zip(&slots) {
                if let Expr::Fun { params, body } = &b.expr {
                    let (id, fc) = self.new_funcode(params.iter().collect(), body, &sc);
                    functions.push((slot, id, fc));
                }
            }
            let mut others = Vec::new();
            for (b, &slot) in bindings.iter().zip(&slots) {
                if !matches!(b.expr, Expr::Fun { .. }) {
                    others.push((slot, self.compile(&b.expr, &sc, false)));
                }
            }
            return (Code::LetRec(Box::new(LetRecCode { functions, others })), sc);
        }
        let mut values: Vec<Code> = bindings.iter().map(|b| self.compile(&b.expr, sc, false)).collect();
        if bindings.len() == 1 {
            if let PatDesc::PVar { name, .. } = &bindings[0].pat.desc {
                let slot = alloc_slot(&frame);
                let inner = bind(sc, name, slot, None);
                return (Code::LetVar(slot, Box::new(values.pop().unwrap())), inner);
            }
        }
        let env = env_getter(sc);
        let n = bindings.len();
        let mut s = sc.clone();
        let mut pbs = Vec::new();
        for (b, value) in bindings.iter().zip(values) {
            let (inner, matcher, post) = self.bind_pattern(&b.pat, &s);
            s = inner;
            let failure_loc = match loc {
                Some(l) if n == 1 => l.cloned(),
                _ => pattern_loc(&b.pat).cloned(),
            };
            pbs.push(PatternBinding { value, matcher, post, failure_loc });
        }
        (Code::LetPatterns(Box::new(LetPatternsCode { env, bindings: pbs })), s)
    }

    fn compile_cases(&mut self, cases: &'static [Case], sc: &Rc<Scope>, tail: bool) -> Cases {
        let env = env_getter(sc);
        let mut compiled = Vec::new();
        for c in cases {
            let (inner, matcher, post) = self.bind_pattern(&c.pat, sc);
            let guard = c.guard.as_ref().map(|g| self.compile(g, &inner, false));
            let body = self.compile(&c.body, &inner, tail);
            compiled.push(CompiledCase { matcher, post, guard, body });
        }
        Cases { env, cases: compiled }
    }

    // -- Patterns ------------------------------------------------------------------------------

    /// Compile a pattern that binds variables in the current frame: returns
    /// the scope where they are bound, its matcher, and, if it binds
    /// modules (`(module M)`), the post that puts them in a new
    /// environment, after the match.
    fn bind_pattern(&mut self, pat: &'static Pat, sc: &Rc<Scope>) -> (Rc<Scope>, Matcher, Option<Post>) {
        let mut ps =
            PatternScope { frame: sc.frame.clone(), slots: Vec::new(), module_keys: Vec::new(), module_slots: Vec::new() };
        let matcher = self.compile_pattern(pat, &mut ps);
        let mut sc = sc.clone();
        for (name, slot) in &ps.slots {
            sc = bind(&sc, name, *slot, None);
        }
        if ps.module_keys.is_empty() {
            return (sc, matcher, None);
        }
        let env_slot = alloc_slot(&sc.frame);
        let post = Post { env_slot, keys: ps.module_keys, slots: ps.module_slots };
        (with_env(&sc, env_slot, false), matcher, Some(post))
    }

    fn record_matchers(&mut self, fields: &'static [(Name, Pat)], ps: &mut PatternScope) -> Vec<FieldMatcher> {
        fields
            .iter()
            .map(|(name, p)| FieldMatcher {
                name: name.clone(),
                matcher: self.compile_pattern(p, ps),
                typed: matches!(p.desc, PatDesc::PConstruct { .. }),
            })
            .collect()
    }

    fn compile_pattern(&mut self, pat: &'static Pat, ps: &mut PatternScope) -> Matcher {
        match &pat.desc {
            PatDesc::PVar { name, .. } => Matcher::Var(ps.slot(name)),
            PatDesc::PAny => Matcher::Any,
            PatDesc::PConstruct { name, arg, siblings, annot, where_ } => {
                let resolved =
                    self.resolved_of(pat, name, written_pattern_arity(arg.as_deref()), None);
                let siblings = match siblings {
                    Siblings::Exception => Some(exception_hint()),
                    Siblings::Names(names) => Some(Rc::new(Hint::Names(names.clone()))),
                    Siblings::None => None,
                };
                let mut m = ConstructMatcher {
                    resolved,
                    loc: pat.loc.clone(),
                    where_: where_.clone(),
                    annot: annot.clone(),
                    siblings,
                    has_arg: arg.is_some(),
                    whole: None,
                    whole_typed: false,
                    record: None,
                    items: None,
                    arg_is_any: false,
                };
                if let Some(a) = arg {
                    m.whole = Some(self.compile_pattern(a, ps));
                    m.whole_typed = typed_pattern(a);
                    match &a.desc {
                        PatDesc::PRecord(fields) => m.record = Some(self.record_matchers(fields, ps)),
                        PatDesc::PTuple(items) => {
                            m.items = Some(items.iter().map(|p| (self.compile_pattern(p, ps), typed_pattern(p))).collect())
                        }
                        PatDesc::PAny => m.arg_is_any = true,
                        _ => {}
                    }
                }
                Matcher::Construct(Box::new(m))
            }
            PatDesc::PConst(k) => Matcher::Const(k.clone()),
            PatDesc::PTuple(items) => Matcher::Tuple(items.iter().map(|p| self.compile_pattern(p, ps)).collect()),
            PatDesc::PRecord(fields) => {
                let names = fields.iter().map(|(n, _)| n.clone()).collect();
                let fields = self.record_matchers(fields, ps);
                Matcher::Record(Box::new(RecordPattern { fields, names }))
            }
            PatDesc::PAlias { pat, name } => {
                let inner = self.compile_pattern(pat, ps);
                Matcher::Alias(Box::new(inner), ps.slot(name))
            }
            PatDesc::POr(l, r) => {
                let l = self.compile_pattern(l, ps);
                let r = self.compile_pattern(r, ps);
                Matcher::Or(Box::new(l), Box::new(r))
            }
            PatDesc::PRange { low, high } => Matcher::Range(*low, *high),
            PatDesc::PVariant { tag, arg } => {
                let hash = Value::of_int(hash_variant(tag));
                Matcher::Variant(hash, arg.as_ref().map(|a| Box::new(self.compile_pattern(a, ps))))
            }
            PatDesc::PArray(items) => Matcher::Array(items.iter().map(|p| self.compile_pattern(p, ps)).collect()),
            PatDesc::PLazy(p) => Matcher::Lazy(Box::new(self.compile_pattern(p, ps))),
            PatDesc::PLocalOpen { mexpr, pat } => Matcher::LocalOpen(mexpr, Box::new(self.compile_pattern(pat, ps))),
            PatDesc::PType(path) => Matcher::Type(join_path_bytes(path)),
            PatDesc::PUnpack(None) => Matcher::Any,
            PatDesc::PUnpack(Some(name)) => {
                let slot = alloc_slot(&ps.frame);
                ps.module_keys.push(key(Ns::Module, name));
                ps.module_slots.push(slot);
                Matcher::Var(slot)
            }
            PatDesc::PException(_) => fatal("cannot match pattern PException"),
        }
    }
}

// -- Running ----------------------------------------------------------------------------------

/// Labels: the result of `assign` for a parameter without an argument, or
/// an optional parameter that gets None.
const NOT_ASSIGNED: i64 = -1;
const ELIMINATED: i64 = -2;

/// The name of an argument's label: "l" for "~l" or "?l", "" for "".
fn label_name(label: &[u8]) -> &[u8] {
    if label.is_empty() { label } else { &label[1..] }
}

/// Labelled and optional arguments are matched with parameters at run
/// time, following what the type checker does at compile time
/// (collect_apply_args in typing/typecore.ml), with the parameters of the
/// closure being applied standing for the type of the function:
///
/// - each parameter, in order, takes the first argument with its label
///   (the first unlabelled argument for an unlabelled parameter); `~l:e`
///   given for an optional parameter `?l` is passed as `Some e`;
/// - an optional parameter without an argument is "eliminated" (gets None)
///   if an unlabelled argument remains to be matched at that point;
/// - other parameters without an argument stay missing: the result is a
///   partial application;
/// - arguments not matched by any parameter are for the result of the
///   function;
/// - as an exception, if all arguments are unlabelled and there are at
///   least as many of them as (non-optional) parameters, at least one of
///   which is labelled, labels are ignored: arguments are matched in
///   order, and optional parameters are eliminated.
///
/// Match the arguments (given by their labels) with the parameters of a
/// closure (those still missing, if `filled`): the index of the argument
/// of each parameter (or NOT_ASSIGNED or ELIMINATED).
fn assign(fc: &FunCode, filled: Option<&[Value]>, missing: Value, labels: &[Name]) -> Vec<i64> {
    let n = labels.len();
    let np = fc.params.len();
    let mut remaining: Vec<usize> = (0..n).collect();
    let all_unlabelled = labels.iter().all(|l| l.is_empty());
    let has_arg = |i: usize| filled.is_some_and(|f| f[i] != missing);
    let (mut labelled_required, mut required) = (false, 0);
    let mut assignment = vec![NOT_ASSIGNED; np];
    for i in 0..np {
        if has_arg(i) {
            continue;
        }
        let p = fc.params[i];
        if !p.optional {
            required += 1;
            if !p.label.is_empty() {
                labelled_required = true;
            }
        }
    }
    let ignore_labels = all_unlabelled && labelled_required && n >= required;
    for i in 0..np {
        if has_arg(i) {
            continue;
        }
        if remaining.is_empty() {
            break;
        }
        let p = fc.params[i];
        if ignore_labels {
            if p.optional {
                assignment[i] = ELIMINATED;
            } else {
                assignment[i] = remaining.remove(0) as i64;
            }
            continue;
        }
        if let Some(k) = remaining.iter().position(|&j| label_name(&labels[j]) == &*p.label) {
            assignment[i] = remaining.remove(k) as i64;
        } else if p.optional && remaining.iter().any(|&j| labels[j].is_empty()) {
            assignment[i] = ELIMINATED;
        }
    }
    assignment
}

/// The result of giving arguments to a closure (saturate): it has all its
/// arguments, and `code` is to run (for `closure`) with the values of its
/// parameters `args`, then applied to the `rest` of the arguments, if
/// any; or it does not, and the result is the closure partially applied.
enum Sat {
    Partial(Value),
    Full { code: Rc<FunCode>, closure: Value, args: Vec<Value>, rest: Vec<Value>, rest_labels: Option<Vec<Name>> },
}

impl Interp {
    // -- Frames --

    #[inline]
    fn get(&self, f: usize, g: Getter) -> Value {
        if g.captured {
            self.rt.heap.field(self.stack[f], CLOSURE_FIELDS + g.index)
        } else {
            self.stack[f + g.index]
        }
    }

    fn get_env(&self, f: usize, g: Getter) -> Rc<Env> {
        self.value_env(self.get(f, g)).clone()
    }

    fn set_slot(&mut self, f: usize, slot: usize, v: Value) {
        self.stack[f + slot] = v;
    }

    /// Is `name` a component of the module opened by one of the `hiding`
    /// environments?
    fn hidden(&self, f: usize, hiding: &[Getter], k: &[u8]) -> Option<Entry> {
        hiding.iter().find_map(|&g| self.value_env(self.get(f, g)).vars.borrow().get(k).cloned())
    }

    fn make_module_env(&mut self, me: &ModuleEnv, f: usize) -> Rc<Env> {
        let env = self.get_env(f, me.env);
        if me.entries.is_empty() {
            return env;
        }
        let mut vars = Table::new();
        for e in me.entries.iter().rev() {
            if self.hidden(f, &e.hiding, &e.key).is_none() {
                vars.set(e.key.clone(), Entry::Value(self.get(f, e.get)));
            }
        }
        new_env(new_vars(vars), Some(env))
    }

    fn run_post(&mut self, post: &Post, f: usize, env: &Rc<Env>) {
        let mut vars = Table::new();
        for (k, &slot) in post.keys.iter().zip(&post.slots) {
            let m = self.value_module(self.stack[f + slot]);
            vars.set(k.clone(), Entry::Module(m));
        }
        let e = new_env(new_vars(vars), Some(env.clone()));
        let v = self.env_value(&e);
        self.set_slot(f, post.env_slot, v);
    }

    // -- Functions --

    /// (a closure, partially applied or not)
    fn is_code(&self, g: Value) -> bool {
        self.is_function(g) && !matches!(self.functions[self.closure_function(g)], Function::Prim(_))
    }

    fn is_partial(&self, g: Value) -> bool {
        self.is_function(g) && self.closure_function(g) == PARTIAL
    }

    fn prim_of(&self, g: Value) -> Option<Rc<PrimDesc>> {
        if !self.is_function(g) {
            return None;
        }
        match &self.functions[self.closure_function(g)] {
            Function::Prim(p) => Some(p.clone()),
            _ => None,
        }
    }

    /// The closure, its code, and what it has of its arguments.
    fn closure_of(&self, g: Value) -> Value {
        if self.is_partial(g) { self.field(g, CLOSURE_FIELDS) } else { g }
    }

    fn closure_code(&self, g: Value) -> Rc<FunCode> {
        match &self.functions[self.closure_function(self.closure_of(g))] {
            Function::Code(fc) => fc.clone(),
            _ => unreachable!(),
        }
    }

    fn closure_filled(&self, g: Value) -> Option<Vec<Value>> {
        if !self.is_partial(g) {
            return None;
        }
        let b = self.field(g, CLOSURE_FIELDS + 1);
        Some((0..self.block_size(b)).map(|i| self.field(b, i)).collect())
    }

    fn closure_pending(&self, g: Value) -> Option<usize> {
        if !self.is_partial(g) {
            return None;
        }
        let p = self.field(g, CLOSURE_FIELDS + 2).int();
        if p < 0 { None } else { Some(p as usize) }
    }

    fn partial(&mut self, closure: Value, filled: &[Value], pending: Option<usize>) -> Value {
        let filled = self.rt.block(0, filled);
        let p = self.make_function(PARTIAL, 3);
        self.rt.heap.set_field(p, CLOSURE_FIELDS, closure);
        self.rt.heap.set_field(p, CLOSURE_FIELDS + 1, filled);
        self.rt.heap.set_field(p, CLOSURE_FIELDS + 2, Value::of_int(pending.map_or(-1, |p| p as i64)));
        p
    }

    /// A closure of `fc`, capturing values from the frame f where it is
    /// made (see FrameScope).
    fn closure(&mut self, id: usize, fc: &FunCode, f: usize) -> Value {
        let c = self.make_function(id, fc.captured.len());
        self.capture_values(c, fc, f);
        c
    }

    fn capture_values(&mut self, c: Value, fc: &FunCode, f: usize) {
        for (i, &g) in fc.captured.iter().enumerate() {
            let v = self.get(f, g);
            self.rt.heap.set_field(c, CLOSURE_FIELDS + i, v);
        }
    }

    /// Make the frame (fc.size slots, from `base`) in which to evaluate the
    /// body of the function `fc` for its closure `closure`, with its
    /// parameters bound to `args`. Default values of optional parameters are
    /// computed here, in order, in the scope of the previous parameters.
    fn bind_params(&mut self, fc: &FunCode, closure: Value, args: &[Value], base: usize) -> Res<()> {
        self.stack.resize(base + fc.size, Value::UNIT);
        self.stack[base] = closure;
        let n = fc.params.len();
        if fc.simple {
            self.stack[base + 1..base + 1 + n].copy_from_slice(&args[..n]);
            return Ok(());
        }
        for (i, b) in fc.binders.iter().enumerate() {
            let mut v = args[i];
            if let Some(d) = &b.default {
                v = if v == NONE { self.run(d, base)? } else { self.field(v, 0) };
            }
            let env = self.get_env(base, b.env);
            if !self.matches(&b.matcher, v, base, &env, None)? {
                return Err(self.location_exn(Predefined::MatchFailure, pattern_loc(b.pat)));
            }
            if let Some(p) = &b.post {
                self.run_post(p, base, &env);
            }
        }
        Ok(())
    }

    /// Where the stack ends, with a margin: beyond, OCaml's Stack_overflow
    /// is raised. `size`: that of the stack, from here.
    pub fn set_stack_limit(&mut self, size: usize) {
        let here = 0u8;
        let addr = &here as *const u8 as usize;
        self.stack_limit = addr - size + STACK_MARGIN;
    }

    /// Call the function `fc` (of the closure `closure`) with the values of
    /// its parameters, then the tail calls it ends with: each in a frame
    /// here.
    pub fn run_fn(&mut self, fc: Rc<FunCode>, closure: Value, args: &[Value]) -> Res<Value> {
        let here = 0u8;
        if (&here as *const u8 as usize) < self.stack_limit {
            return Err(Fail::StackOverflow);
        }
        let base = self.stack.len();
        let r = self.run_frames(fc, closure, args, base);
        self.stack.truncate(base);
        r
    }

    fn run_frames(&mut self, mut fc: Rc<FunCode>, mut closure: Value, args: &[Value], base: usize) -> Res<Value> {
        self.bind_params(&fc, closure, args, base)?;
        loop {
            let v = self.run(&fc.body, base)?;
            if v != self.tail_call {
                return Ok(v);
            }
            fc = self.tail.code.take().unwrap();
            closure = self.tail.closure;
            let args = std::mem::take(&mut self.tail.args);
            self.stack.truncate(base);
            let r = self.bind_params(&fc, closure, &args, base);
            self.tail.args = args;
            r?;
        }
    }

    /// A tail call: the function, its closure, and its arguments, copied
    /// (the frame of the caller goes away).
    fn tail_call(&mut self, fc: Rc<FunCode>, closure: Value, args: &[Value]) -> Res<Value> {
        self.tail.code = Some(fc);
        self.tail.closure = closure;
        self.tail.args.clear();
        self.tail.args.extend_from_slice(args);
        Ok(self.tail_call)
    }

    /// `Some v`, for an argument `~l:e` (of value v) given for an optional
    /// parameter `?l`: the type checker wraps it in `Some`, which is a
    /// constant if e is (see is_static), the same value each time.
    fn some(&mut self, e: Option<&'static Expr>, v: Value) -> Value {
        let Some(e) = e else { return self.make_block(0, &[v]) };
        let s = self.static_of(e);
        if !self.is_static(&s, v) {
            return self.make_block(0, &[v]);
        }
        if let Some(&c) = self.some_constants.get(&addr(e)) {
            return c;
        }
        let c = self.make_block(0, &[v]);
        self.some_constants.insert(addr(e), c);
        c
    }

    /// Give arguments to the closure `g`. `assignment` is the result of
    /// `assign` for these arguments if already known; `exprs`, the
    /// expressions of the arguments, if known (see some).
    fn saturate(
        &mut self,
        g: Value,
        values: &[Value],
        labels: Option<&[Name]>,
        assignment: Option<Vec<i64>>,
        exprs: Option<&'static [Expr]>,
    ) -> Res<Sat> {
        let fc = self.closure_code(g);
        let np = fc.params.len();
        let n = values.len();
        let old = self.closure_filled(g);
        let pending = self.closure_pending(g);
        let closure = self.closure_of(g);
        if old.is_none() && labels.is_none() && !fc.labelled {
            // Fast path: no labels
            if n < np {
                let mut filled = values.to_vec();
                filled.resize(np, self.missing);
                return Ok(Sat::Partial(self.partial(closure, &filled, None)));
            }
            return Ok(Sat::Full {
                code: fc,
                closure,
                args: values[..np].to_vec(),
                rest: values[np..].to_vec(),
                rest_labels: None,
            });
        }
        let unlabelled: Vec<Name>;
        let labels = match labels {
            Some(l) => l,
            None => {
                unlabelled = vec![Name::from(&b""[..]); n];
                &unlabelled
            }
        };
        let assignment = match assignment {
            Some(a) => a,
            None => assign(&fc, old.as_deref(), self.missing, labels),
        };
        let mut filled = old.unwrap_or_else(|| vec![self.missing; np]);
        let mut used = vec![false; n];
        for i in 0..np {
            let j = assignment[i];
            if j == NOT_ASSIGNED {
                continue;
            }
            if j == ELIMINATED {
                filled[i] = NONE;
                continue;
            }
            let j = j as usize;
            used[j] = true;
            filled[i] = if fc.params[i].optional && labels[j].first() == Some(&b'~') {
                self.some(exprs.map(|e| &e[j]), values[j])
            } else {
                values[j]
            };
        }
        // the rest: the pending arguments, then those left over
        let mut rest_labels = Vec::new();
        let mut rest = Vec::new();
        if let Some(p) = pending {
            rest_labels.extend(self.pendings[p].labels.iter().cloned());
            rest.extend_from_slice(&self.pendings[p].values);
        }
        for j in 0..n {
            if !used[j] {
                rest_labels.push(labels[j].clone());
                rest.push(values[j]);
            }
        }
        if filled.contains(&self.missing) {
            self.pendings.push(Pending { labels: rest_labels, values: rest });
            let id = self.pendings.len() - 1;
            return Ok(Sat::Partial(self.partial(closure, &filled, Some(id))));
        }
        let all_unlabelled = rest_labels.iter().all(|l| l.is_empty());
        Ok(Sat::Full {
            code: fc,
            closure,
            args: filled,
            rest,
            rest_labels: if all_unlabelled { None } else { Some(rest_labels) },
        })
    }

    /// Apply the function value `g` to the values of the arguments of an
    /// application (see saturate for `assignment` and `exprs`). All calls
    /// but the last are made here; the last one is a tail call if `tail`.
    fn call(
        &mut self,
        g: Value,
        values: &[Value],
        labels: Option<&[Name]>,
        assignment: Option<Vec<i64>>,
        exprs: Option<&'static [Expr]>,
        tail: bool,
    ) -> Res<Value> {
        let mut g = g;
        let mut values = values.to_vec();
        let mut labels: Option<Vec<Name>> = labels.map(|l| l.to_vec());
        let mut assignment = assignment;
        let mut exprs = exprs;
        while self.is_code(g) {
            let fc = self.closure_code(g);
            if labels.is_none() && !self.is_partial(g) && fc.plain_arity == Some(values.len()) {
                // Fast path: exactly its arguments, no labels
                return if tail { self.tail_call(fc, g, &values) } else { self.run_fn(fc, g, &values) };
            }
            let sat = self.saturate(g, &values, labels.as_deref(), assignment.take(), exprs.take())?;
            let Sat::Full { code, closure, args, rest, rest_labels } = sat else {
                let Sat::Partial(p) = sat else { unreachable!() };
                return Ok(p);
            };
            if rest.is_empty() {
                return if tail { self.tail_call(code, closure, &args) } else { self.run_fn(code, closure, &args) };
            }
            g = self.run_fn(code, closure, &args)?;
            values = rest;
            labels = rest_labels;
        }
        self.apply(g, &values, labels.as_deref())
    }

    /// Apply the function value `g` to `values` (with their labels, if
    /// any).
    pub fn apply(&mut self, g: Value, values: &[Value], labels: Option<&[Name]>) -> Res<Value> {
        let mut g = g;
        let mut values = values.to_vec();
        let mut labels: Option<Vec<Name>> = labels.map(|l| l.to_vec());
        loop {
            let result;
            if self.is_code(g) {
                let fc = self.closure_code(g);
                if labels.is_none() && !self.is_partial(g) && fc.plain_arity == Some(values.len()) {
                    return self.run_fn(fc, g, &values);
                }
                match self.saturate(g, &values, labels.as_deref(), None, None)? {
                    Sat::Partial(p) => return Ok(p),
                    Sat::Full { code, closure, args, rest, rest_labels } => {
                        result = self.run_fn(code, closure, &args)?;
                        values = rest;
                        labels = rest_labels;
                    }
                }
            } else if let Some(p) = self.prim_of(g) {
                if labels.is_some() {
                    fatal(format!("labelled arguments for primitive {}", show(&p.name)));
                }
                let k = self.field(g, CLOSURE_FIELDS + 1).int() as usize;
                if k > 0 {
                    // the arguments it has, then these
                    let b = self.field(g, CLOSURE_FIELDS);
                    let mut all: Vec<Value> = (0..k).map(|i| self.field(b, i)).collect();
                    all.extend_from_slice(&values);
                    values = all;
                }
                if values.len() < p.arity {
                    let id = self.closure_function(g);
                    let f = self.make_function(id, 2);
                    let args = self.rt.block(0, &values);
                    self.rt.heap.set_field(f, CLOSURE_FIELDS, args);
                    self.rt.heap.set_field(f, CLOSURE_FIELDS + 1, Value::of_int(values.len() as i64));
                    return Ok(f);
                }
                result = self.call_prim(&p, &values[..p.arity])?;
                values.drain(..p.arity);
            } else {
                fatal("applying a non-function value");
            }
            if values.is_empty() {
                return Ok(result);
            }
            g = result;
        }
    }

    /// An application, once the function and its arguments are evaluated
    /// (without labels).
    fn apply_values(&mut self, g: Value, values: &[Value], tail: bool) -> Res<Value> {
        if self.is_function(g) {
            match &self.functions[self.closure_function(g)] {
                Function::Prim(p) if p.arity == values.len() && self.field(g, CLOSURE_FIELDS + 1) == Value::of_int(0) => {
                    let p = p.clone();
                    return self.call_prim(&p, values);
                }
                Function::Code(fc) if fc.plain_arity == Some(values.len()) => {
                    let fc = fc.clone();
                    return if tail { self.tail_call(fc, g, values) } else { self.run_fn(fc, g, values) };
                }
                _ => {}
            }
        }
        self.call(g, values, None, None, None, tail)
    }

    // -- Code --

    pub fn run(&mut self, c: &Code, f: usize) -> Res<Value> {
        match c {
            Code::Const(v) => Ok(*v),
            Code::VarLocal(g) => Ok(self.get(f, *g)),
            Code::VarGlobal(v) => self.run_var_global(v, f),
            Code::VarPath(v) => self.run_var_path(v, f),
            Code::VarHidden(v) => self.run_var_hidden(v, f),
            Code::Apply(a) => self.run_apply(a, f),
            Code::Special(a) => self.run_special(a, f),
            Code::Labelled(a) => self.run_labelled(a, f),
            Code::Fun(id, fc) => Ok(self.closure(*id, fc, f)),
            Code::Construct(c) => self.run_construct(c, f, None),
            Code::Deferred(d) => self.run_deferred(d, f, None),
            Code::Tuple(t) => self.run_tuple(t, f),
            Code::Record(r) => self.run_record(r, f),
            Code::RecordWithBase(r) => self.run_record_with_base(r, f),
            Code::Variant(v) => self.run_variant(v, f),
            Code::Field(x) => self.run_field(x, f),
            Code::SetField(x) => self.run_set_field(x, f),
            Code::Array(items) => self.run_array(items, f),
            Code::Object(items) => self.run_object(items, f),
            Code::ExtensionConstructor(name, env) => {
                let env = self.get_env(f, *env);
                match constructor(&env, name, None, ARITY_UNKNOWN, None).slot {
                    Some(s) => Ok(s),
                    None => fatal(format!("{} is not an extension constructor", show(name))),
                }
            }
            Code::AtomicLoc(x) => {
                let (name, env, code) = &**x;
                let r = self.run(code, f)?;
                let env = self.get_env(f, *env);
                let i = field(&env, name, -1).index;
                Ok(self.make_block(0, &[r, Value::of_int(i as i64)]))
            }
            Code::If(x) => {
                let (cond, then_, else_) = &**x;
                if self.run(cond, f)? != Value::FALSE {
                    self.run(then_, f)
                } else {
                    match else_ {
                        Some(e) => self.run(e, f),
                        None => Ok(Value::UNIT),
                    }
                }
            }
            Code::Sequence(x) => {
                self.run(&x.0, f)?;
                self.run(&x.1, f)
            }
            Code::While(x) => {
                while self.run(&x.0, f)? != Value::FALSE {
                    self.run(&x.1, f)?;
                }
                Ok(Value::UNIT)
            }
            Code::For(x) => self.run_for(x, f),
            Code::Assert(cond, loc) => {
                // (`assert false` always raises, even with -noassert)
                if self.run(cond, f)? == Value::FALSE {
                    return Err(self.location_exn(Predefined::AssertFailure, loc.as_ref()));
                }
                Ok(Value::UNIT)
            }
            Code::LazyVar(x) => {
                let v = self.run(x, f)?;
                if self.is_float(v)
                    || (v.is_block() && matches!(self.tag(v), tag::LAZY | tag::FORWARD | tag::FORCING))
                {
                    return Ok(self.make_block(tag::FORWARD, &[v]));
                }
                Ok(v)
            }
            Code::Lazy(id, fc) => {
                let thunk = self.closure(*id, fc, f);
                Ok(self.make_block(tag::LAZY, &[thunk]))
            }
            Code::LetRec(x) => self.run_let_rec(x, f),
            Code::LetVar(slot, x) => {
                let v = self.run(x, f)?;
                self.set_slot(f, *slot, v);
                Ok(Value::UNIT)
            }
            Code::LetPatterns(x) => self.run_let_patterns(x, f),
            Code::Let(x) => {
                self.run(&x.0, f)?;
                self.run(&x.1, f)
            }
            Code::Match(m) => {
                let v = self.run(m.scrutinee.as_ref().unwrap(), f)?;
                self.select_or_fail(m, v, f)
            }
            Code::MatchTuple(m) => self.run_match_tuple(m, f),
            Code::MatchExn(m) => self.run_match_exn(m, f),
            Code::Try(x) => self.run_try(&x.0, &x.1, f),
            Code::LetModule(m) => self.run_let_module(m, f),
            Code::Pack(m) => {
                let env = self.make_module_env(m.menv.as_ref().unwrap(), f);
                let module = self.eval_module_expr(m.mexpr.unwrap(), &env, None)?;
                Ok(self.module_value(&module))
            }
            Code::LetOpen(m) => self.run_let_open(m, f),
            Code::LetException(m) => {
                let env = self.get_env(f, m.env);
                let e = self.declare_extension_constructors(std::slice::from_ref(m.decl.unwrap()), &env, None);
                let v = self.env_value(&e);
                self.set_slot(f, m.slot, v);
                self.run(m.body.as_ref().unwrap(), f)
            }
        }
    }

    fn run_typed(&mut self, c: &Code, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        match c {
            Code::Construct(c) => self.run_construct(c, f, t),
            Code::Deferred(d) => self.run_deferred(d, f, t),
            _ => self.run(c, f),
        }
    }

    // -- Variables and constants --

    /// The value of __LOC__ and the like at location `loc` (as computed by
    /// Translprim.lambda_of_loc): a constant, the same value each time.
    fn compute_location_value(&mut self, kind: &[u8], loc: Option<&Loc>) -> Value {
        let (file, line, col, end_col) = match loc {
            Some(l) => (l.file.to_vec(), l.line, l.col, l.end_col),
            None => (Vec::new(), 0, 0, 0),
        };
        match kind {
            b"FILE" => self.string(&file),
            b"LINE" => Value::of_int(line),
            b"LOC" => {
                let s = format!("File \"{}\", line {line}, characters {col}-{end_col}", show(&file));
                self.string(s.as_bytes())
            }
            b"POS" => {
                let f = self.string(&file);
                self.make_block(0, &[f, Value::of_int(line), Value::of_int(col), Value::of_int(end_col)])
            }
            b"MODULE" => {
                let base = file.rsplit(|&c| c == b'/').next().unwrap_or(&[]);
                let mut name = base.split(|&c| c == b'.').next().unwrap_or(&[]).to_vec();
                if let Some(c) = name.first_mut() {
                    *c = c.to_ascii_uppercase();
                }
                self.string(&name)
            }
            _ => fatal(format!("unsupported primitive %loc_{}", show(kind))),
        }
    }

    fn location_value(&mut self, kind: &[u8], loc: Option<&Loc>) -> Value {
        let k = match loc {
            Some(l) => format!("{} {}:{}:{}:{}", show(kind), show(&l.file), l.line, l.col, l.end_col),
            None => format!("{} ", show(kind)),
        };
        if let Some(&v) = self.location_values.get(k.as_bytes()) {
            return v;
        }
        let v = self.compute_location_value(kind, loc);
        self.location_values.insert(k.into_bytes(), v);
        v
    }

    /// The value v of a variable used at `loc`; for __LOC__ and the like,
    /// its value there: it depends on where it is used.
    fn located(&mut self, v: Value, loc: Option<&Loc>) -> Value {
        match self.loc_prim_kind(v) {
            Some(kind) => self.location_value(&kind, loc),
            None => v,
        }
    }

    /// The value v of a variable at a use: for an external without
    /// parameters, the value of its primitive now.
    fn used(&mut self, v: Value) -> Res<Value> {
        let Some(prim) = self.prim_at_use_function(v) else { return Ok(v) };
        let p = self.prim_of(prim).unwrap();
        self.call_prim(&p, &[Value::UNIT])
    }

    fn entry_value(e: Entry, name: &[u8]) -> Value {
        match e {
            Entry::Value(v) => v,
            _ => fatal(format!("{} is not a value", show(name))),
        }
    }

    fn run_var_global(&mut self, c: &VarCode, f: usize) -> Res<Value> {
        let env_v = self.get(f, c.env);
        if let Some((e, v)) = c.last.get() {
            if e == env_v {
                return self.used(v);
            }
        }
        let env = self.value_env(env_v).clone();
        let Some(entry) = env_find(&env, &c.key) else {
            fatal_at(c.loc.as_ref(), format!("Unbound value {}", show(&c.name)))
        };
        let v = Self::entry_value(entry, &c.name);
        let v = self.located(v, c.loc.as_ref());
        c.last.set(Some((env_v, v)));
        self.used(v)
    }

    fn run_var_path(&mut self, c: &VarCode, f: usize) -> Res<Value> {
        let env_v = self.get(f, c.env);
        if let Some((e, v)) = c.last.get() {
            if e == env_v {
                return self.used(v);
            }
        }
        let env = self.value_env(env_v).clone();
        let m = module_path(&env, c.path.as_ref().unwrap());
        let v = Self::entry_value(lookup_component(&m, Ns::Value, &c.name), &c.name);
        let v = self.located(v, c.loc.as_ref());
        c.last.set(Some((env_v, v)));
        self.used(v)
    }

    fn run_var_hidden(&mut self, c: &VarCode, f: usize) -> Res<Value> {
        if let Some(e) = self.hidden(f, &c.hiding, &c.key) {
            let v = Self::entry_value(e, &c.name);
            let v = self.located(v, c.loc.as_ref());
            return self.used(v);
        }
        Ok(self.get(f, c.local))
    }

    // -- Applications --

    /// f e1 ... en, without labels: the arguments right to left, then the
    /// function.
    #[inline(never)]
    fn run_apply(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let n = c.args.len();
        if n <= 4 {
            let mut values = [Value::UNIT; 4];
            for i in (0..n).rev() {
                values[i] = self.run(&c.args[i], f)?;
            }
            let g = self.run(&c.func, f)?;
            return self.apply_values(g, &values[..n], c.tail);
        }
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = self.run(&c.args[i], f)?;
        }
        let g = self.run(&c.func, f)?;
        self.apply_values(g, &values, c.tail)
    }

    /// e1 && e2 and e1 || e2 (if && and || are the primitives): the second
    /// operand is in tail position, and only evaluated if needed. x |> f
    /// and f @@ x: ocamlc compiles them as f x, x first.
    #[inline(never)]
    fn run_special(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let g = self.run(&c.func, f)?;
        if let Some(p) = self.prim_of(g) {
            if self.field(g, CLOSURE_FIELDS + 1) == Value::of_int(0) {
                if p.special == Special::SeqAnd || p.special == Special::SeqOr {
                    let is_and = p.special == Special::SeqAnd;
                    if (self.run(&c.args[0], f)? != Value::FALSE) != is_and {
                        return Ok(Value::of_bool(!is_and));
                    }
                    return self.run(c.a1_tail.as_ref().unwrap_or(&c.args[1]), f);
                }
                if c.revapply != Special::Ordinary && p.special == c.revapply {
                    let (x, h) = if p.special == Special::RevApply {
                        let x = self.run(&c.args[0], f)?;
                        (x, self.run(&c.args[1], f)?)
                    } else {
                        let x = self.run(&c.args[1], f)?;
                        (x, self.run(&c.args[0], f)?)
                    };
                    return self.apply_values(h, &[x], c.tail);
                }
            }
        }
        // Not one of those primitives: an ordinary application (the
        // arguments right to left; the function, a variable, was looked up
        // first, which has no effect)
        let v1 = self.run(&c.args[1], f)?;
        let v0 = self.run(&c.args[0], f)?;
        self.apply_values(g, &[v0, v1], c.tail)
    }

    /// An application with labels. As in ocamlc, arguments are evaluated
    /// right to left in the order of the parameters they are matched with
    /// (whatever their order in the source), after the arguments that are
    /// for the result of the function. To know that order, the function is
    /// evaluated first, if this has no side effect (it is a variable);
    /// otherwise, the arguments are evaluated right to left in the order of
    /// the source, then the function.
    #[inline(never)]
    fn run_labelled(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let n = c.args.len();
        let labels = c.labels.unwrap();
        let mut values = vec![Value::UNIT; n];
        let g;
        if c.is_var {
            g = self.run(&c.func, f)?;
            if self.is_code(g) {
                let fc = self.closure_code(g);
                let filled = self.closure_filled(g);
                let assignment = assign(&fc, filled.as_deref(), self.missing, labels);
                let mut used = vec![false; n];
                for &j in &assignment {
                    if j >= 0 {
                        used[j as usize] = true;
                    }
                }
                // the arguments left over, right to left, then those of the
                // parameters, from the last one
                for j in (0..n).rev() {
                    if !used[j] {
                        values[j] = self.run(&c.args[j], f)?;
                    }
                }
                for i in (0..fc.params.len()).rev() {
                    let j = assignment[i];
                    if j >= 0 {
                        values[j as usize] = self.run(&c.args[j as usize], f)?;
                    }
                }
                return self.call(g, &values, Some(labels), Some(assignment), Some(c.exprs), c.tail);
            }
            for j in (0..n).rev() {
                values[j] = self.run(&c.args[j], f)?;
            }
        } else {
            for j in (0..n).rev() {
                values[j] = self.run(&c.args[j], f)?;
            }
            g = self.run(&c.func, f)?;
        }
        self.call(g, &values, Some(labels), None, Some(c.exprs), c.tail)
    }

    // -- Constructors, tuples, records --

    /// Is the expression, whose value is v, a constant? As ocamlc compiles
    /// them (Translcore), constructors (but extension constructors),
    /// tuples, polymorphic variants and immutable records whose arguments
    /// are constants are constants: the same block each time they are
    /// evaluated (this matters for Marshal, which shares physically equal
    /// values).
    fn is_static(&self, s: &Static, v: Value) -> bool {
        match s {
            Static::Const => true,
            Static::Construct { no_arg, shared } => (*no_arg && v.is_int()) || shared.is(v),
            Static::Variant { no_arg, shared } => (*no_arg && v.is_int()) || shared.as_ref().is_some_and(|s| s.is(v)),
            Static::Shared(shared) => shared.is(v),
            Static::Never => false,
        }
    }

    /// Is the record built by `b` (without base), whose value is `v`, of
    /// type `record`, a constant (see is_static)?
    fn static_record(&mut self, b: &RecordBuilder, record: &RecordType, v: Value) -> bool {
        if b.base.is_some() || record.unboxed || record.offset != 0 || record.mutable.iter().any(|&m| m) {
            return false;
        }
        for fi in &b.fields {
            let x = self.get_field(v, record.index(&fi.name));
            if !self.is_static(&fi.is_static, x) {
                return false;
            }
        }
        true
    }

    fn field_value(&mut self, fi: &FieldInit, f: usize, record: &RecordType) -> Res<Value> {
        if fi.typed {
            let t = record.field_type(&fi.name);
            return self.run_typed(&fi.code, f, t.as_ref());
        }
        self.run(&fi.code, f)
    }

    /// As in ocamlc, the base is evaluated first (unless given: `base`),
    /// then the fields in reverse order of the type definition (whatever
    /// their order in the source).
    fn build_record(
        &mut self,
        b: &RecordBuilder,
        f: usize,
        record: &Rc<RecordType>,
        t: u8,
        base: Option<Value>,
    ) -> Res<Value> {
        let base = match (&b.base, base) {
            (Some(code), None) => Some(self.run(code, f)?),
            (_, base) => base,
        };
        if record.unboxed {
            // a single field: the record is its value
            return self.field_value(&b.fields[0], f, record);
        }
        let existing = b.orders.borrow().iter().find(|o| Rc::ptr_eq(&o.record, record)).cloned();
        let order = match existing {
            Some(o) => o,
            None => {
                let mut indices: Vec<usize> = b.fields.iter().map(|fi| record.index(&fi.name)).collect();
                let mut which: Vec<usize> = (0..b.fields.len()).collect();
                // by decreasing index (insertion sort)
                for i in 1..indices.len() {
                    let mut j = i;
                    while j > 0 && indices[j] > indices[j - 1] {
                        indices.swap(j, j - 1);
                        which.swap(j, j - 1);
                        j -= 1;
                    }
                }
                let o = Rc::new(RecordOrder { record: record.clone(), indices, which });
                b.orders.borrow_mut().insert(0, o.clone());
                o
            }
        };
        let size = match (&b.base, base) {
            (Some(_), Some(base)) => self.block_size(base),
            _ => {
                if b.fields.len() != record.n {
                    fatal("some record fields are undefined");
                }
                record.size()
            }
        };
        let mut values = vec![Value::UNIT; size];
        if let (Some(_), Some(base)) = (&b.base, base) {
            for (i, v) in values.iter_mut().enumerate() {
                *v = self.get_field(base, i);
            }
        }
        for k in 0..b.fields.len() {
            values[order.indices[k]] = self.field_value(&b.fields[order.which[k]], f, record)?;
        }
        let t = if record.float && t == 0 { tag::DOUBLE_ARRAY } else { t };
        let block = self.make_block(t, &values);
        self.set_record_type(block, record);
        Ok(block)
    }

    /// The tuple of a TupleCode.
    fn run_tuple(&mut self, c: &TupleCode, f: usize) -> Res<Value> {
        self.run_tuple_typed(c, None, f, None)
    }

    /// (with `typed` and the constructor: the components that take the
    /// types of its arguments)
    fn run_tuple_typed(&mut self, c: &TupleCode, typed: Option<&[bool]>, f: usize, x: Option<&Constructor>) -> Res<Value> {
        if let SharedState::Value(v) = c.shared.get() {
            return Ok(v);
        }
        let n = c.codes.len();
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = match (typed, x) {
                (Some(t), Some(x)) if t[i] => {
                    let at = argument_type(x, i);
                    self.run_typed(&c.codes[i], f, at.as_ref())?
                }
                _ => self.run(&c.codes[i], f)?,
            };
        }
        let block = self.make_block(0, &values);
        if c.shared.unknown() {
            let is_constant = (0..n).all(|i| self.is_static(&c.statics[i], values[i]));
            c.shared.set(is_constant, block);
        }
        Ok(block)
    }

    /// For a constructor with an argument: builds its value, once the
    /// constructor is resolved. (c is not unboxed without a record: see
    /// run_construct)
    fn build_construct(&mut self, cc: &ConstructCode, x: &Constructor, f: usize) -> Res<Value> {
        if x.arity == 0 {
            fatal_at(
                cc.where_.as_ref(),
                format!("constructor {} applied to an argument (wrong constructor of that name?)", show(&x.name)),
            );
        }
        let arg = cc.arg.as_ref().unwrap();
        if let Some(record) = &x.record {
            let ConstructArg::Record(r) = arg else { fatal(format!("constructor {} expects a record", show(&x.name))) };
            let block = self.build_record(&r.build, f, record, x.tag as u8, None)?;
            if let Some(slot) = x.slot {
                self.rt.heap.set_field(block, 0, slot);
            }
            return Ok(block);
        }
        let offset = if x.slot.is_some() { 1 } else { 0 };
        let mut args = vec![Value::UNIT; offset + x.arity as usize];
        if x.arity == 1 {
            args[offset] = self.run_whole(arg, f, Some(x))?;
        } else {
            let ConstructArg::Tuple(t, typed) = arg else {
                fatal(format!("constructor {} expects {} arguments", show(&x.name), x.arity))
            };
            if t.codes.len() != x.arity as usize {
                fatal(format!("constructor {} expects {} arguments", show(&x.name), x.arity));
            }
            for i in (0..x.arity as usize).rev() {
                args[offset + i] = if typed[i] {
                    let at = argument_type(x, i);
                    self.run_typed(&t.codes[i], f, at.as_ref())?
                } else {
                    self.run(&t.codes[i], f)?
                };
            }
        }
        if let Some(slot) = x.slot {
            args[0] = slot;
            return Ok(self.make_block(0, &args));
        }
        Ok(self.make_block(x.tag as u8, &args))
    }

    /// The value of the argument of a constructor of arity 1 (taking the
    /// type of the argument if `x` is given).
    fn run_whole(&mut self, arg: &ConstructArg, f: usize, x: Option<&Constructor>) -> Res<Value> {
        match arg {
            ConstructArg::Record(r) => self.run_record_code(r, f),
            ConstructArg::Tuple(t, _) => self.run_tuple(t, f),
            ConstructArg::Other(code, typed, _) => match x {
                Some(x) if *typed => {
                    let at = argument_type(x, 0);
                    self.run_typed(code, f, at.as_ref())
                }
                _ => self.run(code, f),
            },
        }
    }

    /// A constructor without argument.
    fn construct_constant(&mut self, x: &Constructor, cc: &ConstructCode) -> Value {
        if x.arity != 0 {
            fatal_at(
                cc.where_.as_ref(),
                format!("constructor {} used without its argument (wrong constructor of that name?)", show(&x.name)),
            );
        }
        let v = x.slot.unwrap_or(Value::of_int(x.tag));
        if cc.shared.unknown() {
            cc.shared.set(x.slot.is_none(), v);
        }
        v
    }

    fn run_construct(&mut self, cc: &ConstructCode, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        let env = self.get_env(f, cc.env);
        let mut hint = t.map(type_hint);
        if let Some(annot) = &cc.annot {
            hint = annotation_hint(annot, &env);
        }
        let x = node_constructor(&cc.resolved, hint.as_ref(), &env, cc.where_.as_ref());
        let Some(arg) = &cc.arg else { return Ok(self.construct_constant(&x, cc)) };
        if x.unboxed && x.record.is_none() {
            // the value is the argument
            return match &cc.tail_arg {
                Some(code) => self.run(code, f),
                None => self.run_whole(arg, f, None),
            };
        }
        if let SharedState::Value(v) = cc.shared.get() {
            return Ok(v);
        }
        let v = self.build_construct(cc, &x, f)?;
        if cc.shared.unknown() {
            let mut is_constant = x.slot.is_none() && !x.unboxed;
            if is_constant {
                is_constant = match (arg, &x.record) {
                    (ConstructArg::Record(r), Some(record)) => self.static_record(&r.build, record, v),
                    _ if x.arity == 1 => {
                        let a = self.field(v, 0);
                        match arg {
                            ConstructArg::Other(_, _, s) => self.is_static(s, a),
                            ConstructArg::Tuple(t, _) => t.shared.is(a),
                            ConstructArg::Record(r) => r.shared.is(a),
                        }
                    }
                    (ConstructArg::Tuple(t, _), _) => (0..x.arity as usize).all(|i| {
                        let a = self.field(v, i);
                        self.is_static(&t.statics[i], a)
                    }),
                    _ => false,
                };
            }
            cc.shared.set(is_constant, v);
        }
        Ok(v)
    }

    fn run_deferred(&mut self, d: &DeferredCode, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        let existing = d.compiled.borrow().clone();
        let code = match existing {
            Some(c) => c,
            None => {
                let c = Rc::new(self.compile(d.e, &d.sc, d.tail));
                *d.compiled.borrow_mut() = Some(c.clone());
                c
            }
        };
        self.run_typed(&code, f, t)
    }

    fn run_record_code(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        if r.build.base.is_some() { self.run_record_with_base(r, f) } else { self.run_record(r, f) }
    }

    fn run_record(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        if let SharedState::Value(v) = r.shared.get() {
            return Ok(v);
        }
        let env = self.get_env(f, r.env);
        let record = record_type(&env, &r.names, true, -1);
        let v = self.build_record(&r.build, f, &record, 0, None)?;
        if r.shared.unknown() {
            let s = self.static_record(&r.build, &record, v);
            r.shared.set(s, v);
        }
        Ok(v)
    }

    /// { base with ... }: the base is evaluated first; its record type is
    /// that of the result
    fn run_record_with_base(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        let b = self.run(r.build.base.as_ref().unwrap(), f)?;
        let env = self.get_env(f, r.env);
        let is_block = self.is_block(b);
        let mut record = if is_block { self.record_type_of(b) } else { None };
        if let Some(rt) = &record {
            if !r.names.iter().all(|n| rt.has_field(short_name(n))) {
                record = None;
            }
        }
        let record = match record {
            Some(rt) => rt,
            None => record_type(&env, &r.names, false, if is_block { self.block_size(b) as i64 } else { -1 }),
        };
        self.build_record(&r.build, f, &record, 0, Some(b))
    }

    fn run_variant(&mut self, c: &VariantCode, f: usize) -> Res<Value> {
        if let SharedState::Value(v) = c.shared.get() {
            return Ok(v);
        }
        let a = self.run(&c.arg, f)?;
        let block = self.make_block(0, &[c.hash, a]);
        if c.shared.unknown() {
            let s = self.is_static(&c.arg_static, a);
            c.shared.set(s, block);
        }
        Ok(block)
    }

    fn annotated_position(&self, c: &FieldCode, env_v: Value) -> Option<usize> {
        if let Some((e, p)) = c.annotated.get() {
            if e == env_v {
                return p;
            }
        }
        let env = self.value_env(env_v);
        let mut position = None;
        if let Some(Entry::Type(t)) = env_find_in(env, Ns::Type, &join_path_bytes(c.annot.as_ref().unwrap())) {
            let info = resolve_type(&t);
            if let Some(r) = info.record.get() {
                position = r.positions.get(&c.short).copied();
            }
        }
        c.annotated.set(Some((env_v, position)));
        position
    }

    fn run_field(&mut self, c: &FieldCode, f: usize) -> Res<Value> {
        let r = self.run(&c.record, f)?;
        let size = if self.is_block(r) { self.block_size(r) as i64 } else { -1 };
        if size >= 0 {
            if let Some(rt) = self.record_type_of(r) {
                if let Some(&p) = rt.positions.get(&c.short) {
                    return Ok(self.get_field(r, p));
                }
            }
            if c.annot.is_some() {
                let env_v = self.get(f, c.env);
                if let Some(p) = self.annotated_position(c, env_v) {
                    if (p as i64) < size {
                        return Ok(self.get_field(r, p));
                    }
                }
            }
        }
        let env = self.get_env(f, c.env);
        let fld = field(&env, &c.name, size);
        if fld.record.unboxed {
            return Ok(r);
        }
        if fld.index as i64 >= size {
            fatal_at(
                c.where_.as_ref(),
                format!("field {}: no record type with this field has {size} fields", show(&c.name)),
            );
        }
        Ok(self.get_field(r, fld.index))
    }

    fn run_set_field(&mut self, c: &SetFieldCode, f: usize) -> Res<Value> {
        let v = self.run(&c.value, f)?;
        let r = self.run(&c.record, f)?;
        let position = self.record_type_of(r).and_then(|rt| rt.positions.get(short_name(&c.name)).copied());
        let i = match position {
            Some(p) => p,
            None => {
                let env = self.get_env(f, c.env);
                field(&env, &c.name, self.block_size(r) as i64).index
            }
        };
        self.set_field(r, i, v);
        Ok(Value::UNIT)
    }

    fn run_array(&mut self, items: &[Code], f: usize) -> Res<Value> {
        let n = items.len();
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = self.run(&items[i], f)?;
        }
        Ok(self.make_array(&values))
    }

    /// As built by CamlinternalOO: [methods; id; variables...] (there are
    /// no methods)
    fn run_object(&mut self, items: &[Code], f: usize) -> Res<Value> {
        let mut values = vec![Value::UNIT; items.len() + 2];
        for (i, c) in items.iter().enumerate() {
            values[i + 2] = self.run(c, f)?;
        }
        values[0] = Value::of_int(0);
        values[1] = Value::of_int(self.rt.heap.fresh_oo_id());
        Ok(self.make_block(tag::OBJECT, &values))
    }

    // -- Control --

    fn run_for(&mut self, c: &ForCode, f: usize) -> Res<Value> {
        // the bounds are evaluated left to right (as in ocamlc)
        let start = self.run(&c.start, f)?.int();
        let stop = self.run(&c.stop, f)?.int();
        let mut i = start;
        while if c.upward { i <= stop } else { i >= stop } {
            if let Some(slot) = c.slot {
                self.set_slot(f, slot, Value::of_int(i));
            }
            self.run(&c.body, f)?;
            if c.upward {
                i += 1;
            } else {
                i -= 1;
            }
        }
        Ok(Value::UNIT)
    }

    // -- Let, match, try --

    fn run_let_rec(&mut self, c: &LetRecCode, f: usize) -> Res<Value> {
        for (slot, _) in &c.others {
            let d = self.rt.heap.alloc(DUMMY_SIZE, 0);
            self.set_slot(f, *slot, d);
        }
        for (slot, id, fc) in &c.functions {
            let v = self.closure(*id, fc, f);
            self.set_slot(f, *slot, v);
        }
        for (slot, _, fc) in &c.functions {
            let v = self.stack[f + slot];
            self.capture_values(v, fc, f);
        }
        let mut replaced = false;
        for (slot, code) in &c.others {
            let dummy = self.stack[f + slot];
            let v = self.run(code, f)?;
            if v.is_block() {
                let size = self.block_size(v);
                if size > DUMMY_SIZE {
                    fatal("let rec: a value too large");
                }
                for k in 0..size {
                    let w = self.rt.heap.raw_field(v, k);
                    self.rt.heap.set_raw_field(dummy, k, w);
                }
                let t = self.tag(v);
                self.rt.heap.set_header(dummy, size, t);
            } else {
                self.set_slot(f, *slot, v);
                replaced = true;
            }
        }
        if replaced {
            for (slot, _, fc) in &c.functions {
                let v = self.stack[f + slot];
                self.capture_values(v, fc, f);
            }
        }
        Ok(Value::UNIT)
    }

    /// (the values don't see the variables: they are compiled in the scope
    /// before them)
    fn run_let_patterns(&mut self, c: &LetPatternsCode, f: usize) -> Res<Value> {
        let env = self.get_env(f, c.env);
        for b in &c.bindings {
            let v = self.run(&b.value, f)?;
            if !self.matches(&b.matcher, v, f, &env, None)? {
                return Err(self.location_exn(Predefined::MatchFailure, b.failure_loc.as_ref()));
            }
            if let Some(p) = &b.post {
                self.run_post(p, f, &env);
            }
        }
        Ok(Value::UNIT)
    }

    fn select_case(&mut self, cs: &Cases, v: Value, f: usize) -> Res<Option<Value>> {
        let env = self.get_env(f, cs.env);
        for cc in &cs.cases {
            if self.matches(&cc.matcher, v, f, &env, None)? {
                if let Some(p) = &cc.post {
                    self.run_post(p, f, &env);
                }
                let guard = match &cc.guard {
                    Some(g) => self.run(g, f)? != Value::FALSE,
                    None => true,
                };
                if guard {
                    return Ok(Some(self.run(&cc.body, f)?));
                }
            }
        }
        Ok(None)
    }

    fn select_or_fail(&mut self, m: &MatchCode, v: Value, f: usize) -> Res<Value> {
        match self.select_case(&m.cases, v, f)? {
            Some(r) => Ok(r),
            None => Err(self.location_exn(Predefined::MatchFailure, m.loc.as_ref())),
        }
    }

    /// match (e1, ..., en) with ...: ocamlc evaluates the components left
    /// to right (Matching.for_multiple_match; with exception cases, right
    /// to left, as tuples)
    fn run_match_tuple(&mut self, m: &MatchCode, f: usize) -> Res<Value> {
        let mut values = Vec::with_capacity(m.items.len());
        for c in &m.items {
            values.push(self.run(c, f)?);
        }
        let v = self.make_block(0, &values);
        self.select_or_fail(m, v, f)
    }

    /// match ... with exception p -> ...: only exceptions raised by the
    /// scrutinee are caught.
    fn run_match_exn(&mut self, m: &MatchCode, f: usize) -> Res<Value> {
        let v = match self.run(m.scrutinee.as_ref().unwrap(), f) {
            Ok(v) => v,
            Err(e) => {
                let exn = self.exception_value(e)?;
                return match self.select_case(m.exn_cases.as_ref().unwrap(), exn, f)? {
                    Some(r) => Ok(r),
                    None => Err(Fail::Raise(exn)),
                };
            }
        };
        self.select_or_fail(m, v, f)
    }

    fn run_try(&mut self, body: &Code, cases: &Cases, f: usize) -> Res<Value> {
        match self.run(body, f) {
            Ok(v) => Ok(v),
            Err(e) => {
                let exn = self.exception_value(e)?;
                match self.select_case(cases, exn, f)? {
                    Some(r) => Ok(r),
                    None => Err(Fail::Raise(exn)),
                }
            }
        }
    }

    // -- Modules in expressions --

    /// Exceptions in a `let module` are not qualified by a path.
    fn run_let_module(&mut self, m: &ModuleCode, f: usize) -> Res<Value> {
        let menv = self.make_module_env(m.menv.as_ref().unwrap(), f);
        let module = self.eval_module_expr(m.mexpr.unwrap(), &menv, None)?;
        let env = self.get_env(f, m.env);
        let e = env1(m.key.clone().unwrap(), Entry::Module(module), &env);
        let v = self.env_value(&e);
        self.set_slot(f, m.slot, v);
        self.run(m.body.as_ref().unwrap(), f)
    }

    fn run_let_open(&mut self, m: &ModuleCode, f: usize) -> Res<Value> {
        let menv = self.make_module_env(m.menv.as_ref().unwrap(), f);
        let module = self.eval_module_expr(m.mexpr.unwrap(), &menv, None)?;
        let Some(vars) = module.vars().cloned() else { fatal("open of a functor") };
        let env = self.get_env(f, m.env);
        let e = new_env(vars, Some(env));
        let v = self.env_value(&e);
        self.set_slot(f, m.slot, v);
        self.run(m.body.as_ref().unwrap(), f)
    }

    // -- Entry points --

    /// (the frame of an expression at the level of a structure: slot 1 is
    /// the environment)
    fn toplevel_frame(&mut self, size: usize, env: &Rc<Env>) -> usize {
        let base = self.stack.len();
        self.stack.resize(base + size, Value::UNIT);
        let v = self.env_value(env);
        self.stack[base + 1] = v;
        base
    }

    /// The value of the expression `expr` (at the level of a structure) in
    /// the environment `env`.
    pub fn eval_expr(&mut self, expr: &'static Expr, env: &Rc<Env>) -> Res<Value> {
        let c = match self.compiled_exprs.get(&addr(expr)) {
            Some(c) => c.clone(),
            None => {
                let sc = toplevel_scope();
                let code = self.compile(expr, &sc, false);
                let c = Rc::new(Compiled { code, size: sc.frame.size.get(), names: Vec::new(), env_slots: Vec::new() });
                self.compiled_exprs.insert(addr(expr), c.clone());
                c
            }
        };
        let base = self.toplevel_frame(c.size, env);
        let r = self.run(&c.code, base);
        self.stack.truncate(base);
        r
    }

    /// Evaluate the bindings of a `let` item of a structure; return the
    /// extended environment.
    pub fn eval_let(&mut self, rec_: bool, bindings: &'static [Binding], env: &Rc<Env>) -> Res<Rc<Env>> {
        let c = match self.compiled_lets.get(&addr(bindings)) {
            Some(c) => c.clone(),
            None => {
                let sc = toplevel_scope();
                let (code, inner) = self.compile_bindings(rec_, bindings, &sc, None);
                let mut names = Vec::new();
                let mut env_slots = Vec::new();
                let mut s = &inner;
                while !Rc::ptr_eq(s, &sc) {
                    if s.kind == ScopeKind::Var {
                        names.push((s.name.clone().unwrap(), s.slot));
                    } else {
                        env_slots.push(s.slot); // modules: see bind_pattern
                    }
                    s = s.next.as_ref().unwrap();
                }
                let c = Rc::new(Compiled { code, size: sc.frame.size.get(), names, env_slots });
                self.compiled_lets.insert(addr(bindings), c.clone());
                c
            }
        };
        let base = self.toplevel_frame(c.size, env);
        let r = self.run(&c.code, base);
        let mut vars = Table::new();
        if r.is_ok() {
            for &slot in &c.env_slots {
                let e = self.value_env(self.stack[base + slot]).clone();
                vars.update(&e.vars.borrow());
            }
            for (name, slot) in &c.names {
                vars.set(key(Ns::Value, name), Entry::Value(self.stack[base + slot]));
            }
        }
        self.stack.truncate(base);
        r?;
        Ok(new_env(new_vars(vars), Some(env.clone())))
    }

    // -- Format strings --

    /// When the expected type of a string literal is a format type, the
    /// type checker turns it into a format value `Format (fmt, "...")`
    /// (CamlinternalFormatBasics), where `fmt` is computed by
    /// CamlinternalFormat.fmt_ebb_of_string. Without types, we do this when
    /// a string is matched against the constructor Format, which is how
    /// the functions using formats (Printf.fprintf, (^^),
    /// string_of_format...) take them apart. (Once per string.)
    fn string_to_format(&mut self, s: Value, format: &Constructor) -> Res<Value> {
        if let Some(&v) = self.formats.get(&s.0) {
            return Ok(v);
        }
        let Some(fmt_ebb_of_string) = self.fmt_ebb_of_string else {
            fatal("format string without CamlinternalFormat")
        };
        // fmt_ebb_of_string ~legacy_behavior:false s (-strict-formats is the
        // default), which returns Fmt_EBB fmt
        let no = self.make_block(0, &[Value::FALSE]);
        let labels: [Name; 2] = [b"?legacy_behavior".as_slice().into(), b"".as_slice().into()];
        let ebb = self.apply(fmt_ebb_of_string, &[no, s], Some(&labels))?;
        let fmt = self.field(ebb, 0);
        let result = self.make_block(format.tag as u8, &[fmt, s]);
        self.formats.insert(s.0, result);
        Ok(result)
    }

    // -- Patterns --

    pub fn matches(&mut self, m: &Matcher, v: Value, f: usize, env: &Rc<Env>, t: Option<&Rc<TypeInfo>>) -> Res<bool> {
        Ok(match m {
            Matcher::Any => true,
            Matcher::Var(slot) => {
                self.set_slot(f, *slot, v);
                true
            }
            Matcher::Construct(c) => return self.match_construct(c, v, f, env, t),
            Matcher::Const(k) => self.match_const(k, v),
            Matcher::Tuple(items) => {
                for (i, item) in items.iter().enumerate() {
                    let x = self.get_field(v, i);
                    if !self.matches(item, x, f, env, None)? {
                        return Ok(false);
                    }
                }
                true
            }
            Matcher::Array(items) => {
                if !self.is_block(v)
                    || (self.tag(v) != 0 && self.tag(v) != tag::DOUBLE_ARRAY)
                    || self.block_size(v) != items.len()
                {
                    return Ok(false);
                }
                for (i, item) in items.iter().enumerate() {
                    let x = self.get_field(v, i);
                    if !self.matches(item, x, f, env, None)? {
                        return Ok(false);
                    }
                }
                true
            }
            Matcher::Record(r) => return self.match_record_pattern(r, v, f, env, t),
            Matcher::Alias(inner, slot) => {
                if !self.matches(inner, v, f, env, None)? {
                    return Ok(false);
                }
                self.set_slot(f, *slot, v);
                true
            }
            // Both sides bind the same variables (in the same slots), so
            // bindings left over by a failed attempt on the left are
            // overwritten on the right.
            Matcher::Or(l, r) => self.matches(l, v, f, env, None)? || self.matches(r, v, f, env, None)?,
            Matcher::Range(low, high) => v.is_int() && *low <= v.int() && v.int() <= *high,
            Matcher::Variant(hash, arg) => match arg {
                None => v.is_int() && v == *hash,
                Some(a) => {
                    self.is_block(v) && self.field(v, 0) == *hash && {
                        let x = self.field(v, 1);
                        self.matches(a, x, f, env, None)?
                    }
                }
            },
            Matcher::Lazy(inner) => {
                let x = self.lazy_force(v)?;
                self.matches(inner, x, f, env, None)?
            }
            Matcher::LocalOpen(mexpr, inner) => {
                let module = self.eval_module_expr(mexpr, env, None)?;
                let Some(vars) = module.vars().cloned() else { fatal("open of a functor") };
                let e = new_env(vars, Some(env.clone()));
                self.matches(inner, v, f, &e, None)?
            }
            Matcher::Type(path) => {
                let Some(t) = env_lookup_in(env, Ns::Type, path).type_info() else {
                    fatal(format!("#{}: not a polymorphic variant type", show(path)))
                };
                let tag = if v.is_int() { v } else { self.field(v, 0) };
                type_has_tag(&t, tag)
            }
        })
    }

    fn match_const(&self, k: &Constant, v: Value) -> bool {
        use crate::custom::CustomOps;
        let heap = &self.rt.heap;
        let custom = |ops: CustomOps| v.is_block() && heap.tag(v) == tag::CUSTOM && heap.custom_ops(v) == ops;
        match k {
            Constant::Int(i) => v.is_int() && v.int() == *i,
            Constant::Float(d) => self.is_float(v) && heap.double(v) == *d,
            Constant::String(s) => self.is_string(v) && heap.bytes(v) == &**s,
            Constant::Int32(i) => custom(CustomOps::Int32) && heap.int32_val(v) as i64 == *i as i32 as i64,
            Constant::Int64(i) => custom(CustomOps::Int64) && heap.int64_val(v) == *i,
            Constant::Nativeint(i) => custom(CustomOps::Nativeint) && heap.nativeint_val(v) == *i,
        }
    }

    /// Match the fields of a record pattern against a block of the given
    /// record type. A constructor there has the type of the field.
    fn match_record(&mut self, fields: &[FieldMatcher], v: Value, f: usize, env: &Rc<Env>, record: &RecordType) -> Res<bool> {
        for fm in fields {
            let x = if record.unboxed { v } else { self.get_field(v, record.index(&fm.name)) };
            let t = if fm.typed { record.field_type(&fm.name) } else { None };
            if !self.matches(&fm.matcher, x, f, env, t.as_ref())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn match_record_pattern(
        &mut self,
        r: &RecordPattern,
        v: Value,
        f: usize,
        env: &Rc<Env>,
        t: Option<&Rc<TypeInfo>>,
    ) -> Res<bool> {
        let size = if self.is_block(v) { self.block_size(v) as i64 } else { -1 };
        let has_fields = |rt: &RecordType| r.names.iter().all(|n| rt.has_field(short_name(n)));
        if size >= 0 {
            if let Some(rt) = self.record_type_of(v) {
                if has_fields(&rt) {
                    return self.match_record(&r.fields, v, f, env, &rt);
                }
            }
        }
        // The type of the value, if known (`C {f = ...}`, from the declared
        // type of the argument of C), e.g. Val_prim {prim_name = ...} in
        // 5.6's typecore.ml, where another record with a prim_name field,
        // and as many fields, is in scope (Typedtree.primitive_description)
        if let Some(rt) = t.and_then(|t| t.record.get()) {
            if size >= 0 && has_fields(rt) && (rt.unboxed || rt.size() as i64 == size) {
                let rt = rt.clone();
                return self.match_record(&r.fields, v, f, env, &rt);
            }
        }
        let rt = record_type(env, &r.names, false, size);
        self.match_record(&r.fields, v, f, env, &rt)
    }

    fn match_construct(
        &mut self,
        m: &ConstructMatcher,
        v: Value,
        f: usize,
        env: &Rc<Env>,
        t: Option<&Rc<TypeInfo>>,
    ) -> Res<bool> {
        let mut hint = m.siblings.clone();
        if let Some(annot) = &m.annot {
            if let Some(h) = annotation_hint(annot, env) {
                hint = Some(h);
            }
        } else if hint.is_none() {
            if let Some(t) = t {
                if t.n_constructors() > 0 {
                    hint = Some(constructor_names(t));
                }
            }
        }
        let c = node_constructor(&m.resolved, hint.as_ref(), env, m.where_.as_ref());
        let mut v = v;
        if self.is_string(v) && &*c.name == b"Format" && c.arity == 2 {
            v = self.string_to_format(v, &c)?;
        }
        if c.unboxed {
            if let (Some(record), Some(fields)) = (&c.record, &m.record) {
                return self.match_record(fields, v, f, env, record);
            }
            return match &m.whole {
                Some(w) => self.matches(w, v, f, env, None),
                None => Ok(true),
            };
        }
        let offset = match c.slot {
            None => {
                if c.arity == 0 {
                    return Ok(v.is_int() && v.int() == c.tag);
                }
                if !self.is_block(v) || self.tag(v) as i64 != c.tag {
                    return Ok(false);
                }
                0
            }
            Some(slot) => {
                if c.arity == 0 {
                    return Ok(v == slot);
                }
                if !self.is_block(v) || self.tag(v) != 0 || self.field(v, 0) != slot {
                    return Ok(false);
                }
                1
            }
        };
        if !m.has_arg {
            return Ok(true);
        }
        if let Some(record) = &c.record {
            if let Some(fields) = &m.record {
                if record.size() != self.block_size(v) {
                    fatal_at(
                        m.loc.as_ref(),
                        format!(
                            "constructor {}: its inline record has {} fields, not {} (wrong constructor?)",
                            show(&c.name),
                            record.size(),
                            self.block_size(v)
                        ),
                    );
                }
                return self.match_record(fields, v, f, env, record);
            }
            // C r: r is the block itself
            return self.matches(m.whole.as_ref().unwrap(), v, f, env, None);
        }
        if c.arity == 1 {
            let x = self.get_field(v, offset);
            let at = if m.whole_typed { argument_type(&c, 0) } else { None };
            return self.matches(m.whole.as_ref().unwrap(), x, f, env, at.as_ref());
        }
        if m.arg_is_any {
            return Ok(true); // C _ for any number of args
        }
        let Some(items) = m.items.as_ref().filter(|items| items.len() == c.arity as usize) else {
            fatal(format!("constructor {} expects {} arguments", show(&c.name), c.arity))
        };
        for (i, (item, typed)) in items.iter().enumerate() {
            let at = if *typed { argument_type(&c, i) } else { None };
            let x = self.get_field(v, offset + i);
            if !self.matches(item, x, f, env, at.as_ref())? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The calls of OCaml functions nest on the stack of the thread: when it is
/// nearly used up (its size, minus this margin), they raise
/// Stack_overflow.
pub const STACK_MARGIN: usize = 16 << 20;

/// (for modules.rs)
pub fn is_module_value(_: &Module) -> bool {
    true
}
