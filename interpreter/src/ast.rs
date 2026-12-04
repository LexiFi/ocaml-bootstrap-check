//! The syntax tree.
//!
//! It loosely follows the compiler's Parsetree (parsing/parsetree.mli), but
//! only keeps what evaluation needs: types are parsed and dropped, attributes
//! are dropped, and syntactic sugar is expanded by the parser (e.g. `a + b`
//! becomes an application of the identifier `+`, `[a; b]` becomes
//! `a :: b :: []`, and `function cases` becomes `fun x -> match x with
//! cases`). The types say which kind of node a field holds: expressions
//! (`Expr`), patterns (`Pat`), module expressions (`ModExpr`) and types
//! (`ModType`), signature and structure items, declarations.
//!
//! Names of constructors and record fields may be qualified by a module
//! path: "M.N.C" (dotted). For value identifiers (Var), the path is
//! separate.
//!
//! Some nodes carry a location (`Loc`), used for the exceptions
//! Match_failure and Assert_failure; identifiers (Var) also have their end
//! column, for __LOC__ and the like. As in the compiler, the location of an
//! expression or pattern in parentheses (or begin ... end) is extended to
//! include the outermost parentheses.
//!
//! The `astdump` binary prints a tree as text, one node per line.

use std::rc::Rc;

pub use crate::lexer::Bytes;

/// A name: of a value, a constructor ("M.N.C", dotted), a field, a
/// module...
pub type Name = Bytes;

/// A path: a tuple of names, ("M", "N").
pub type Path = Rc<[Name]>;

/// A location (file, line, column), and for identifiers (Var) the column
/// after them.
#[derive(Clone, Debug, PartialEq)]
pub struct Loc {
    pub file: Bytes,
    pub line: i64,
    pub col: i64,
    pub end_col: i64,
}

/// A constant: an int (also a char: its code), a float, a string, or a
/// boxed integer.
#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    Int(i64),
    Float(f64),
    String(Bytes),
    Int32(i64),
    Int64(i64),
    Nativeint(i64),
}

// -- Expressions --

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Const(Constant),
    /// `x`, `( + )`, `M.N.x` (then `path` is ("M", "N")); `loc` with the
    /// end column, for __LOC__ and the like.
    Var {
        name: Name,
        path: Option<Path>,
        loc: Option<Loc>,
    },
    /// A constructor, possibly applied (several arguments: a Tuple).
    /// `where_`: its location; `annot`: the path of its type, if given by
    /// an annotation; `applied_in`: the module of the function it is an
    /// argument of (`M.f C`).
    Construct {
        name: Name,
        arg: Option<Box<Expr>>,
        where_: Option<Loc>,
        annot: Option<Path>,
        applied_in: Option<Name>,
    },
    Tuple(Vec<Expr>),
    Variant {
        tag: Name,
        arg: Option<Box<Expr>>,
    },
    Record {
        fields: Vec<(Name, Expr)>,
        base: Option<Box<Expr>>,
    },
    Field {
        expr: Box<Expr>,
        name: Name,
        where_: Option<Loc>,
    },
    SetField {
        expr: Box<Expr>,
        name: Name,
        value: Box<Expr>,
    },
    Array(Vec<Expr>),
    While {
        cond: Box<Expr>,
        body: Box<Expr>,
    },
    /// `var` is None for `_`.
    For {
        var: Option<Name>,
        start: Box<Expr>,
        stop: Box<Expr>,
        upward: bool,
        body: Box<Expr>,
    },
    /// The location of the `assert` keyword, even inside parentheses.
    Assert {
        cond: Box<Expr>,
        keyword_loc: Option<Loc>,
    },
    Lazy(Box<Expr>),
    /// `labels`, if some arguments are labelled: "" (unlabelled), "~l",
    /// "?l" for each.
    Apply {
        func: Box<Expr>,
        args: Vec<Expr>,
        labels: Option<Vec<Name>>,
    },
    Fun {
        params: Vec<Param>,
        body: Box<Expr>,
    },
    Let {
        rec_: bool,
        bindings: Vec<Binding>,
        body: Box<Expr>,
        loc: Option<Loc>,
    },
    /// The cases `| exception p -> e` are in `exn_cases`, with the pattern
    /// `p`.
    Match {
        scrutinee: Box<Expr>,
        cases: Vec<Case>,
        loc: Option<Loc>,
        exn_cases: Option<Vec<Case>>,
    },
    Try {
        body: Box<Expr>,
        cases: Vec<Case>,
    },
    LetModule {
        name: Name,
        mexpr: Box<ModExpr>,
        body: Box<Expr>,
    },
    LetOpen {
        mexpr: Box<ModExpr>,
        body: Box<Expr>,
    },
    Pack(Box<ModExpr>),
    /// `object val x1 = e1 ... end`: the values.
    Object(Vec<Expr>),
    ExtensionConstructor(Name),
    AtomicLoc {
        expr: Box<Expr>,
        field: Name,
    },
    LetException {
        decl: ConstructorDecl,
        body: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_: Box<Expr>,
        else_: Option<Box<Expr>>,
    },
    Sequence(Box<Expr>, Box<Expr>),
}

/// A function parameter: `p` (label ""), `~l:p`, `?l:p` or
/// `?l:(p = default)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub label: Name,
    pub optional: bool,
    pub pat: Pat,
    pub default: Option<Expr>,
}

/// `pat = expr` in a let.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub pat: Pat,
    pub expr: Expr,
}

/// `pat [when guard] -> body`
#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

// -- Patterns --

/// A pattern: what it is, and where (extended to the outermost
/// parentheses around it).
#[derive(Clone, Debug, PartialEq)]
pub struct Pat {
    pub desc: PatDesc,
    pub loc: Option<Loc>,
}

/// The constructors of the other cases of a match, for a constructor
/// pattern at the top of a case (see disambiguate.rs).
#[derive(Clone, Debug, PartialEq)]
pub enum Siblings {
    None,
    /// their names, each once
    Names(Vec<Name>),
    /// in an exception handler
    Exception,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatDesc {
    PAny,
    /// `annot`: the path of its type, given by an annotation `(x : M.t)`.
    PVar {
        name: Name,
        annot: Option<Path>,
    },
    PConst(Constant),
    /// `'a'..'z'`: the codes
    PRange {
        low: i64,
        high: i64,
    },
    PTuple(Vec<Pat>),
    /// `where_`: where the constructor is (the pattern's loc is extended
    /// to its parentheses).
    PConstruct {
        name: Name,
        arg: Option<Box<Pat>>,
        siblings: Siblings,
        annot: Option<Path>,
        where_: Option<Loc>,
    },
    PVariant {
        tag: Name,
        arg: Option<Box<Pat>>,
    },
    PRecord(Vec<(Name, Pat)>),
    PArray(Vec<Pat>),
    PLazy(Box<Pat>),
    PException(Box<Pat>),
    /// `(module M)`; None for `(module _)`
    PUnpack(Option<Name>),
    PLocalOpen {
        mexpr: Box<ModExpr>,
        pat: Box<Pat>,
    },
    /// `#t`
    PType(Path),
    PAlias {
        pat: Box<Pat>,
        name: Name,
    },
    POr(Box<Pat>, Box<Pat>),
}

// -- Type declarations --

/// A constructor and its arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstructorDecl {
    pub name: Name,
    pub args: ConstructorArgs,
}

/// The arguments of a constructor: for each, the path of its type if it
/// is a type name (none for a constant constructor); or the fields of an
/// inline record.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstructorArgs {
    Tuple(Vec<Option<Path>>),
    Record(Vec<FieldDecl>),
}

impl ConstructorDecl {
    /// The number of arguments (of fields, for an inline record).
    pub fn arity(&self) -> i64 {
        match &self.args {
            ConstructorArgs::Tuple(types) => types.len() as i64,
            ConstructorArgs::Record(fields) => fields.len() as i64,
        }
    }

    pub fn record(&self) -> Option<&[FieldDecl]> {
        match &self.args {
            ConstructorArgs::Record(fields) => Some(fields),
            ConstructorArgs::Tuple(_) => None,
        }
    }

    pub fn arg_types(&self) -> Option<Vec<Option<Path>>> {
        match &self.args {
            ConstructorArgs::Tuple(types) => Some(types.clone()),
            ConstructorArgs::Record(_) => None,
        }
    }
}

/// A record field; `is_float`: its type is written float.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDecl {
    pub name: Name,
    pub mutable: bool,
    pub is_float: bool,
    pub type_path: Option<Path>,
}

/// `type name = ...`: its constructors, its fields, and for `#t`
/// patterns, (tags, paths of the included types).
#[derive(Clone, Debug, PartialEq)]
pub struct TypeDecl {
    pub name: Name,
    pub constructors: Option<Vec<ConstructorDecl>>,
    pub fields: Option<Vec<FieldDecl>>,
    pub variant: Option<(Vec<Name>, Vec<Path>)>,
    pub unboxed: bool,
    /// the file declaring it
    pub file: Bytes,
}

// -- Module expressions and types --

#[derive(Clone, Debug, PartialEq)]
pub enum ModExpr {
    MStruct(Vec<StrItem>),
    MPath(Path),
    /// `param` is None for a generative functor `functor () -> body`.
    /// `functor (X : S) -> body`, `(_ : S)`; None for `()`.
    MFunctor {
        param: Option<(Name, Box<ModType>)>,
        body: Box<ModExpr>,
    },
    /// `arg` is None for `func()`
    MApply {
        func: Box<ModExpr>,
        arg: Option<Box<ModExpr>>,
    },
    MConstraint {
        mexpr: Box<ModExpr>,
        mtype: Box<ModType>,
    },
    MUnpack(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModType {
    MTSig(Vec<SigItem>),
    MTPath(Path),
    /// `param` is None for `param_type -> result` and `() -> result` (then
    /// param_type is None too).
    /// As MFunctor; `S -> result` is `(_ : S) -> result`.
    MTFunctor {
        param: Option<(Name, Box<ModType>)>,
        result: Box<ModType>,
    },
    /// `with module M := P` (the `with type` constraints are dropped): the M
    MTWith {
        mtype: Box<ModType>,
        modules: Vec<Path>,
    },
    MTTypeOf(Box<ModExpr>),
    MTAlias(Path),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SigItem {
    SigValue(Name),
    SigType(Vec<TypeDecl>),
    SigException(ConstructorDecl),
    SigTypeExtension(Vec<ConstructorDecl>),
    SigModule { name: Name, mtype: ModType },
    SigModuleType { name: Name, mtype: Option<ModType> },
    SigInclude(ModType),
    SigOpen(Path),
}

#[derive(Clone, Debug, PartialEq)]
pub enum StrItem {
    SType(Vec<TypeDecl>),
    /// `exception C = Path`: alias is the existing constructor.
    SException {
        decl: ConstructorDecl,
        alias: Option<Name>,
    },
    /// `params`: (label, optional) of the parameters given by the type
    SExternal {
        name: Name,
        params: Vec<(Name, bool)>,
        prim: Name,
    },
    SModule {
        name: Name,
        mexpr: ModExpr,
    },
    SModuleType {
        name: Name,
        mtype: Option<ModType>,
    },
    SOpen(ModExpr),
    SInclude(ModExpr),
    STypeExtension(Vec<ConstructorDecl>),
    SLet {
        rec_: bool,
        bindings: Vec<Binding>,
    },
    SEval(Expr),
}
