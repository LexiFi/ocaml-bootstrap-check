//! Expressions and patterns compiled to trees of code.
//!
//! `compile(expr, sc, tail)` turns an expression into a `Code`, which
//! computes the value of the expression in a frame (`run`). The syntax
//! tree is examined once, not each time the expression is evaluated.
//! Patterns are compiled the same way (`compile_pattern`) into matchers.
//! The code is run by eval.rs.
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
use crate::runtime::hash::hash_variant;
use crate::interp::*;
use crate::translprim::Special;
use crate::runtime::mlvalues::{Value, tag};

pub(crate) const NONE: Value = Value::of_int(0);

pub(crate) fn addr<T: ?Sized>(x: &T) -> usize {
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
    pub(crate) fn get(&self) -> SharedState {
        self.0.get()
    }

    pub(crate) fn is(&self, v: Value) -> bool {
        matches!(self.0.get(), SharedState::Value(x) if x == v)
    }

    /// Remember whether the expression is a constant, once evaluated.
    pub(crate) fn set(&self, is_constant: bool, v: Value) {
        self.0.set(if is_constant { SharedState::Value(v) } else { SharedState::Not });
    }

    pub(crate) fn unknown(&self) -> bool {
        matches!(self.0.get(), SharedState::Unknown)
    }
}

/// How to tell whether the value of an expression is a constant (see
/// is_static).
pub enum Static {
    Const,
    /// A constructor or polymorphic variant (constant without argument)
    Construct { no_arg: bool, shared: Rc<Shared> },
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
    pub size: Cell<usize>,
    captured: RefCell<Vec<(Rc<FrameScope>, usize)>>,
    closed: Cell<bool>,
}

fn module_expr_code(sc: &Rc<Scope>, mexpr: &'static ModExpr) -> ModuleExprCode {
    ModuleExprCode { mexpr, menv: module_env(sc, mexpr) }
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
pub enum ScopeKind {
    Var,
    Open,
    Env,
}

pub struct Scope {
    pub frame: Rc<FrameScope>,
    pub kind: ScopeKind,
    pub name: Option<Name>,
    pub slot: usize,
    env_frame: Rc<FrameScope>,
    env_slot: usize,
    pub next: Option<Rc<Scope>>,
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
pub(crate) fn toplevel_scope() -> Rc<Scope> {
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
    pub captured: bool,
    pub index: usize,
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
pub struct LocalEntry {
    pub key: Key,
    pub get: Getter,
    pub hiding: Vec<Getter>,
}

pub struct ModuleEnv {
    pub env: Getter,
    pub entries: Vec<LocalEntry>,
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

// -- Compiled code ----------------------------------------------------------------------------

/// A function, compiled: its parameters, the code of its body (in tail
/// position), the size of its frames, and how to bind its parameters: if
/// they are all variables without default value (no `binders`), to slots
/// 1, 2...; else with `binders`. Its closures
/// capture `captured.len()` values (see FrameScope): `captured`, from the
/// frame where they are made.
///
/// `plain_arity`: its number of parameters if none is labelled. The common
/// case, a closure not partially applied, without labels, given exactly
/// its arguments, is then `plain_arity == Some(n)` (see the fast paths of
/// call, apply and apply_values).
pub struct FunCode {
    pub params: Vec<&'static Param>,
    pub plain_arity: Option<usize>,
    pub body: Code,
    pub size: usize,
    pub binders: Vec<Binder>,
    pub captured: Vec<Getter>,
}

/// How to bind a parameter that is not a simple variable: the code of its
/// default value, its matcher, its pattern, where the environment is, and
/// its post (see bind_pattern).
pub struct Binder {
    pub default: Option<Code>,
    pub matcher: Matcher,
    pub pat: &'static Pat,
    pub env: Getter,
    pub post: Option<Post>,
}

/// What to do after a pattern that binds modules (`(module M)`) matched:
/// put them in a new environment, in slot `env_slot`.
pub struct Post {
    pub env_slot: usize,
    pub keys: Vec<Key>,
    pub slots: Vec<usize>,
}

pub enum Code {
    Const(Value),
    VarLocal(Getter),
    /// A variable of the environment, or `M.x`
    VarEnv(Box<VarCode>),
    VarHidden(Box<VarCode>),
    Apply(Box<ApplyCode>),
    Special(Box<ApplyCode>),
    Labelled(Box<ApplyCode>),
    Fun(usize, Rc<FunCode>),
    Construct(Box<ConstructCode>),
    Deferred(Box<DeferredCode>),
    Tuple(Box<TupleCode>),
    Record(Box<RecordCode>),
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
    Match(Box<MatchCode>),
    MatchTuple(Box<MatchCode>),
    MatchExn(Box<MatchCode>),
    Try(Box<(Code, Cases)>),
    LetEnv(Box<LetEnvCode>),
    Pack(Box<ModuleExprCode>),
}

/// A variable that is not local, or may be hidden: for what is looked up
/// in an environment, the last environment (by number) and value
/// (environments do not change once made, and code usually runs in the
/// same environment, e.g. that of the structure where a function is
/// defined).
pub struct VarCode {
    pub name: Name,
    pub key: Key,
    pub path: Option<Path>,
    pub loc: Option<Loc>,
    pub env: Getter,
    pub last: Cell<Option<(Value, Value)>>,
    /// a local variable, and the opened modules that may hide it
    pub local: Getter,
    pub hiding: Vec<Getter>,
}

pub struct ApplyCode {
    pub func: Code,
    pub args: Vec<Code>,
    /// the arguments
    pub exprs: &'static [Expr],
    pub labels: Option<&'static [Name]>,
    pub is_var: bool,
    pub tail: bool,
    /// e1 && e2 and the like (see run_special): e2 in tail position, if
    /// this is
    pub a1_tail: Option<Code>,
    pub revapply: Special,
}

/// For a record expression or a constructor with an inline record: the
/// code of the fields (and whether they take the type of the field, see
/// hinted), and of the base.
pub struct FieldInit {
    pub name: Name,
    pub code: Code,
    pub typed: bool,
    pub is_static: Static,
}

/// For a record type, the fields in the order of evaluation: their indices
/// in the block, and in `fields`.
pub struct RecordOrder {
    pub record: Rc<RecordType>,
    pub indices: Vec<usize>,
    pub which: Vec<usize>,
}

pub struct RecordBuilder {
    pub fields: Vec<FieldInit>,
    pub base: Option<Code>,
    pub orders: RefCell<Vec<Rc<RecordOrder>>>,
}

pub struct RecordCode {
    pub build: RecordBuilder,
    pub names: Vec<Name>,
    pub env: Getter,
    pub shared: Rc<Shared>,
}

pub struct TupleCode {
    pub codes: Vec<Code>,
    pub statics: Vec<Static>,
    pub shared: Rc<Shared>,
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
    pub resolved: Rc<Resolved>,
    pub where_: Option<Loc>,
    pub annot: Option<Path>,
    pub env: Getter,
    pub shared: Rc<Shared>,
    pub arg: Option<ConstructArg>,
    /// for an unboxed constructor in tail position: its argument, in tail
    /// position
    pub tail_arg: Option<Code>,
}

/// The code of e, compiled when first used (for code that is seldom
/// needed: compiling it each time would make compilation exponential in
/// the nesting of constructors). As compilation allocates slots in the
/// frame, which must be done before the frame is created, this is only for
/// code that binds no variable.
pub struct DeferredCode {
    pub e: &'static Expr,
    pub sc: Rc<Scope>,
    pub tail: bool,
    pub compiled: RefCell<Option<Rc<Code>>>,
}

pub struct VariantCode {
    pub hash: Value,
    pub arg: Code,
    pub arg_static: Static,
    pub shared: Rc<Shared>,
}

/// `x.f` where x is a parameter `(x : M.t)`: f is a field of M.t (as the
/// type checker would pick, e.g. for a record read from a .cmi, which does
/// not remember its type): `annot`, and the position of the field in the
/// environment last looked up.
pub struct FieldCode {
    pub record: Code,
    pub name: Name,
    pub short: Name,
    pub where_: Option<Loc>,
    pub env: Getter,
    pub annot: Option<Path>,
    pub annotated: Cell<Option<(Value, Option<usize>)>>,
}

pub struct SetFieldCode {
    pub record: Code,
    pub value: Code,
    pub name: Name,
    pub env: Getter,
}

pub struct ForCode {
    pub start: Code,
    pub stop: Code,
    pub upward: bool,
    pub body: Code,
    pub slot: Option<usize>,
}

/// `let rec`: the right-hand sides see the variables. For values other than
/// functions (e.g. `let rec l = 1 :: l`), as in OCaml, a dummy block is
/// bound first, then updated in place with the contents of the actual
/// value. The closures of the functions are made next (they capture the
/// dummies), then capture their values again, now that the closures of
/// the others exist; and again at the end if a value was not a block
/// (which cannot be updated in place, e.g. an integer).
pub struct LetRecCode {
    pub functions: Vec<(usize, usize, Rc<FunCode>)>,
    pub others: Vec<(usize, Code)>,
}

/// The size of the dummy blocks of `let rec`: the value must not be larger
/// (it is checked).
pub(crate) const DUMMY_SIZE: usize = 256;

/// Other bindings: each value is matched with its pattern.
pub struct PatternBinding {
    pub value: Code,
    pub matcher: Matcher,
    pub post: Option<Post>,
    pub failure_loc: Option<Loc>,
}

pub struct LetPatternsCode {
    pub env: Getter,
    pub bindings: Vec<PatternBinding>,
}

/// The cases of a match: `select_case` evaluates the first case whose
/// pattern matches (and whose guard is true).
pub struct CompiledCase {
    pub matcher: Matcher,
    pub post: Option<Post>,
    pub guard: Option<Code>,
    pub body: Code,
}

pub struct Cases {
    pub env: Getter,
    pub cases: Vec<CompiledCase>,
}

pub struct MatchCode {
    pub scrutinee: Option<Code>,
    /// match (e1, ..., en)
    pub items: Vec<Code>,
    pub cases: Cases,
    pub exn_cases: Option<Cases>,
    pub loc: Option<Loc>,
}

/// A module expression, with the environment it is evaluated in.
pub struct ModuleExprCode {
    pub mexpr: &'static ModExpr,
    pub menv: ModuleEnv,
}

/// `let module`, `let open` and `let exception`: the body runs in the
/// environment `env` extended, which is put in `slot`.
pub struct LetEnvCode {
    pub binding: LetEnv,
    pub env: Getter,
    pub slot: usize,
    pub body: Code,
}

pub enum LetEnv {
    Module(Key, ModuleExprCode),
    Open(ModuleExprCode),
    Exception(&'static ConstructorDecl),
}

/// Expressions and `let` items of structures, compiled once (by node): the
/// code, the size of its frame, and for a `let`, where its variables are;
/// and the slots of the environments of the modules it binds (see
/// bind_pattern).
pub struct Compiled {
    pub code: Code,
    pub size: usize,
    pub names: Vec<(Name, usize)>,
    pub env_slots: Vec<usize>,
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
    Type(Path),
}

/// The fields of a record pattern, with their matchers (and whether they
/// take the type of the field).
pub struct FieldMatcher {
    pub name: Name,
    pub matcher: Matcher,
    pub typed: bool,
}

pub struct ConstructMatcher {
    pub resolved: Rc<Resolved>,
    pub loc: Option<Loc>,
    pub where_: Option<Loc>,
    pub annot: Option<Path>,
    pub siblings: Option<Rc<Hint>>,
    pub has_arg: bool,
    /// the argument (a Matcher::Tuple for C (p1, ..., pn), whose items
    /// are then the n arguments; a Matcher::Record for an inline record)
    pub whole: Option<Matcher>,
    pub whole_typed: bool,
    /// for a tuple: whether each item is typed
    pub items_typed: Vec<bool>,
}

impl ConstructMatcher {
    pub(crate) fn record(&self) -> Option<&[FieldMatcher]> {
        match &self.whole {
            Some(Matcher::Record(r)) => Some(&r.fields),
            _ => None,
        }
    }
}

pub struct RecordPattern {
    pub fields: Vec<FieldMatcher>,
    pub names: Vec<Name>,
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
        self.caches.shared.entry(addr(node)).or_insert_with(|| Rc::new(Shared(Cell::new(SharedState::Unknown)))).clone()
    }

    fn resolved_of<T>(&mut self, node: &T, name: &Name, arity: i64, applied_in: Option<&Name>) -> Rc<Resolved> {
        self.caches.resolutions.entry(addr(node)).or_insert_with(|| Rc::new(Resolved::new(name, arity, applied_in))).clone()
    }

    /// How to tell whether the value of e is a constant.
    pub(crate) fn static_of(&mut self, e: &Expr) -> Static {
        match e {
            Expr::Const(_) => Static::Const,
            Expr::Construct { arg, .. } | Expr::Variant { arg, .. } => {
                Static::Construct { no_arg: arg.is_none(), shared: self.shared_of(e) }
            }
            Expr::Tuple(_) | Expr::Record { .. } => Static::Shared(self.shared_of(e)),
            _ => Static::Never,
        }
    }

    /// The OCaml value of a constant of the syntax tree, made once (it is
    /// physically the same each time, as in OCaml).
    fn constant_value(&mut self, e: &Expr, k: &Constant) -> Value {
        if let Some(&v) = self.caches.constants.get(&addr(e)) {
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
        self.caches.constants.insert(addr(e), v);
        v
    }

    /// Does a piece of syntax bind variables (let, match, fun...), or
    /// allocate slots of the frame? (A first-class module is assumed to.)
    fn binds_variables(&mut self, e: &Expr) -> bool {
        if let Some(&b) = self.caches.binds_memo.get(&addr(e)) {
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
        self.caches.binds_memo.insert(addr(e), b);
        b
    }

    fn compile_let_env(&mut self, binding: LetEnv, body: &'static Expr, sc: &Rc<Scope>, tail: bool) -> Code {
        let env = env_getter(sc);
        let slot = alloc_slot(&sc.frame);
        let opens = matches!(binding, LetEnv::Open(_));
        let body = self.compile(body, &with_env(sc, slot, opens), tail);
        Code::LetEnv(Box::new(LetEnvCode { binding, env, slot, body }))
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
                Code::Sequence(Box::new((bind, body)))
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
                let m = module_expr_code(sc, mexpr);
                self.compile_let_env(LetEnv::Module(key(Ns::Module, name), m), body, sc, tail)
            }
            Expr::Pack(mexpr) => Code::Pack(Box::new(module_expr_code(sc, mexpr))),
            Expr::LetOpen { mexpr, body } => {
                let m = module_expr_code(sc, mexpr);
                self.compile_let_env(LetEnv::Open(m), body, sc, tail)
            }
            Expr::LetException { decl, body } => self.compile_let_env(LetEnv::Exception(decl), body, sc, tail),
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
            body,
            size: frame.size.get(),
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
            plain_arity: None,
            body,
            size: n + 1,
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
        let resolved = if path.is_some() { None } else { resolve(sc, name) };
        let Some((binding, opens)) = resolved else { return Code::VarEnv(Box::new(c)) };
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
        if let Expr::Var { name, .. } = func
            && args.len() == 2 && is_special_name(name) {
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
        Code::Record(Box::new(r))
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
        if let Expr::Var { name: x, path: None, .. } = expr
            && !name.contains(&b'.')
                && let Some((binding, opens)) = resolve(sc, x)
                    && opens.is_empty() {
                        annot = binding.annot.clone();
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
    pub(crate) fn compile_bindings(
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
        if bindings.len() == 1
            && let PatDesc::PVar { name, .. } = &bindings[0].pat.desc {
                let slot = alloc_slot(&frame);
                let inner = bind(sc, name, slot, None);
                return (Code::LetVar(slot, Box::new(values.pop().unwrap())), inner);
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
                _ => b.pat.loc.clone(),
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
                    Siblings::Exception => Some(self.names.exception.clone()),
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
                    items_typed: vec![],
                };
                if let Some(a) = arg {
                    // (compiled once: its variables have one slot each)
                    m.whole = Some(self.compile_pattern(a, ps));
                    m.whole_typed = typed_pattern(a);
                    if let PatDesc::PTuple(items) = &a.desc {
                        m.items_typed = items.iter().map(typed_pattern).collect();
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
            PatDesc::PType(path) => Matcher::Type(path.clone()),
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
