"""Abstract syntax tree.

Loosely follows the compiler's Parsetree (parsing/parsetree.mli), but only
keeps what evaluation needs: types are parsed and dropped, attributes are
dropped, and syntactic sugar is expanded by the parser (e.g. `a + b` becomes
an application of the identifier `+`, `[a; b]` becomes `a :: b :: []`, and
`function cases` becomes `fun x -> match x with cases`).

Names of constructors and record fields may be qualified by a module path:
"M.N.C" (dotted). For value identifiers (Var), the path is separate.

Some nodes carry a location `loc` = (file, line, column), used for the
exceptions Match_failure and Assert_failure; identifiers (Var) carry (file,
line, start column, end column), for __LOC__ and the like. As in the
compiler, the location of an expression or pattern in parentheses (or begin
... end) is extended to include the outermost parentheses.
"""

from dataclasses import dataclass, field


# -- Expressions ---------------------------------------------------------

@dataclass(slots=True)
class Const:
    """A constant: int (Python int), float (Python float), char (Python int,
    its code) or string (Python bytearray, see values.py)."""
    value: object


@dataclass(slots=True)
class Var:
    """A value identifier, e.g. `x`, `( + )` or `M.N.x` (then `path` is
    ("M", "N")). `loc` is (file, line, start column, end column), for
    __LOC__ and the like."""
    name: str
    path: object = None     # tuple of module names, or None
    loc: object = None


@dataclass(slots=True)
class Construct:
    """A constructor, possibly applied: `None`, `Some e`, `()`, `true`,
    `x :: l`. For a constructor with several arguments, `arg` is a Tuple.
    `where`: its location, for error messages."""
    name: str
    arg: object         # expression or None
    where: object = None
    # the path of its type, if given by an annotation (see parser.annotate)
    annot: object = field(default=None, compare=False, repr=False)
    # constructors it was resolved to (see Env.constructor in eval.py)
    cache: object = field(default=None, compare=False, repr=False)
    # its value, if it is a constant (see eval.is_static), or False
    shared: object = field(default=None, compare=False, repr=False)
    # the unit of the function it is an argument of (`M.f C`), if any
    applied_in: object = field(default=None, compare=False, repr=False)


@dataclass(slots=True)
class Tuple:
    """`e1, ..., en`, n >= 2."""
    items: list
    # its value, if it is a constant (see eval.is_static), or False
    shared: object = field(default=None, compare=False, repr=False)


@dataclass(slots=True)
class Variant:
    """A polymorphic variant, possibly applied: `` `A ``, `` `B e ``."""
    tag: str
    arg: object         # expression or None
    # its value, if it is a constant (see eval.is_static), or False
    shared: object = field(default=None, compare=False, repr=False)


@dataclass(slots=True)
class Record:
    """`{ f1 = e1; ...; fn = en }` or `{ base with f1 = e1; ... }`."""
    fields: list        # of (field name, expression)
    base: object        # expression or None
    # its value, if it is a constant (see eval.is_static), or False
    shared: object = field(default=None, compare=False, repr=False)


@dataclass(slots=True)
class Field:
    """Field access `expr.name` (`where`: location, for errors)."""
    expr: object
    name: str
    where: object = None


@dataclass(slots=True)
class SetField:
    """`expr.name <- value`."""
    expr: object
    name: str
    value: object


@dataclass(slots=True)
class Array:
    """`[| e1; ...; en |]`."""
    items: list


@dataclass(slots=True)
class While:
    """`while cond do body done`."""
    cond: object
    body: object


@dataclass(slots=True)
class For:
    """`for var = start to/downto stop do body done`; var is None for `_`."""
    var: object
    start: object
    stop: object
    upward: bool
    body: object


@dataclass(slots=True)
class Assert:
    """`assert cond`. Assert_failure reports the location of the `assert`
    keyword, even inside parentheses (so this is not called `loc`, which
    parentheses would update)."""
    cond: object
    keyword_loc: object = None


@dataclass(slots=True)
class Lazy:
    """`lazy expr`."""
    expr: object


@dataclass(slots=True)
class Apply:
    """Function application `func arg1 ... argn`, n >= 1. If some
    arguments are labelled, `labels` gives the label of each argument:
    "" (unlabelled), "~l" (`~l:e`) or "?l" (`?l:e`); otherwise it is None."""
    func: object
    args: list
    labels: object = None


@dataclass(slots=True)
class Param:
    """A function parameter: `p` (label ""), `~l:p`, `?l:p` or
    `?l:(p = default)` (optional)."""
    label: str
    optional: bool
    pat: object
    default: object = None      # expression, for optional parameters


@dataclass(slots=True)
class Fun:
    """`fun p1 ... pn -> body`, n >= 1."""
    params: list        # of Param
    body: object


@dataclass(slots=True)
class Binding:
    """`pat = expr` in a let."""
    pat: object
    expr: object


@dataclass(slots=True)
class Let:
    """`let [rec] b1 and ... and bn in body`."""
    rec: bool
    bindings: list
    body: object
    loc: object = None


@dataclass(slots=True)
class Case:
    """`pat [when guard] -> body` in a match; guard is None if absent."""
    pat: object
    guard: object
    body: object


@dataclass(slots=True)
class Match:
    """`match scrutinee with cases`. The cases with an exception pattern
    (`| exception p -> e`) are in `exn_cases`, with the pattern `p`."""
    scrutinee: object
    cases: list
    loc: object = None
    exn_cases: object = None        # list of Case, or None


@dataclass(slots=True)
class Try:
    """`try body with cases`."""
    body: object
    cases: list


@dataclass(slots=True)
class LetModule:
    """`let module Name = mexpr in body`."""
    name: str
    mexpr: object
    body: object


@dataclass(slots=True)
class LetOpen:
    """`let open mexpr in body`, `M.(body)`."""
    mexpr: object
    body: object


@dataclass(slots=True)
class Pack:
    """`(module mexpr)` or `(module mexpr : S)` (then mexpr is an
    MConstraint): a first-class module."""
    mexpr: object


@dataclass(slots=True)
class Object:
    """`object val x1 = e1 ... end`: only objects with instance variables
    and no methods are supported (the only object in the sources of the
    compiler and its standard library is one such, in dynarray.ml)."""
    vals: list      # of expressions


@dataclass(slots=True)
class ExtensionConstructor:
    """`[%extension_constructor C]`: the slot of an extension constructor."""
    name: str


@dataclass(slots=True)
class AtomicLoc:
    """`[%atomic.loc expr.field]`: the pair (block, index of the field)."""
    expr: object
    field: str


@dataclass(slots=True)
class LetException:
    """`let exception C in body`."""
    decl: object        # ConstructorDecl
    body: object


@dataclass(slots=True)
class If:
    """`if cond then then_ [else else_]`; else_ is None if absent."""
    cond: object
    then_: object
    else_: object


@dataclass(slots=True)
class Sequence:
    """`first; second`."""
    first: object
    second: object


# -- Patterns -------------------------------------------------------------

@dataclass(slots=True)
class PAny:
    """`_`"""
    loc: object = None


@dataclass(slots=True)
class PVar:
    name: str
    loc: object = None
    # the path of its type, if given by an annotation `(x : M.t)` (see
    # parser.annotate_pattern): for the fields of a record (compile_field)
    annot: object = field(default=None, compare=False, repr=False)


@dataclass(slots=True)
class PConst:
    """A constant (same representation as in Const)."""
    value: object
    loc: object = None


@dataclass(slots=True)
class PRange:
    """A character range `'a'..'z'` (bounds are char codes)."""
    low: int
    high: int
    loc: object = None


@dataclass(slots=True)
class PTuple:
    items: list
    loc: object = None


# The `siblings` of a constructor pattern in an exception handler: it is an
# exception (or another extension constructor of type exn).
EXCEPTION = "exception"


@dataclass(slots=True)
class PConstruct:
    """A constructor pattern, possibly with an argument: `()`, `Some p`,
    `p1 :: p2`. For a constructor with several arguments, `arg` is a
    PTuple. `siblings`: the names of the constructors at the top of the
    other cases of the match, if it is at the top of a case (they help
    finding the constructor's type, see Env.constructor in eval.py)."""
    name: str
    arg: object         # pattern or None
    loc: object = None
    siblings: object = None     # frozenset of names, EXCEPTION, or None
    # the path of its type, if given by an annotation (see parser.annotate)
    annot: object = field(default=None, compare=False, repr=False)
    # where the constructor is (`loc` is extended to the parentheses
    # around the pattern, if any)
    where: object = field(default=None, compare=False, repr=False)
    # constructors it was resolved to (see Env.constructor in eval.py)
    cache: object = field(default=None, compare=False, repr=False)

    def __post_init__(self):
        if self.where is None:
            self.where = self.loc


@dataclass(slots=True)
class PVariant:
    """`` `A `` or `` `A p ``."""
    tag: str
    arg: object         # pattern or None
    loc: object = None


@dataclass(slots=True)
class PRecord:
    """`{ f1 = p1; ...; fn = pn [; _] }`."""
    fields: list        # of (field name, pattern)
    loc: object = None


@dataclass(slots=True)
class PArray:
    """`[| p1; ...; pn |]`."""
    items: list
    loc: object = None


@dataclass(slots=True)
class PLazy:
    """`lazy p`."""
    pat: object
    loc: object = None


@dataclass(slots=True)
class PException:
    """`exception p`, only allowed at the top of a match case (the parser
    moves such cases to Match.exn_cases)."""
    pat: object
    loc: object = None


@dataclass(slots=True)
class PUnpack:
    """`(module M)` or `(module M : S)` in a pattern: binds module M (name
    None for `(module _)`)."""
    name: object
    loc: object = None


@dataclass(slots=True)
class PLocalOpen:
    """`M.(p)`, `M.{ ... }`, `M.[ ... ]` in a pattern."""
    mexpr: object
    pat: object
    loc: object = None


@dataclass(slots=True)
class PType:
    """`#t`: any tag of the polymorphic variant type t (names: its path)."""
    names: tuple
    loc: object = None


@dataclass(slots=True)
class PAlias:
    """`pat as name`."""
    pat: object
    name: str
    loc: object = None


@dataclass(slots=True)
class POr:
    """`left | right`."""
    left: object
    right: object
    loc: object = None


# -- Type declarations ------------------------------------------------------
#
# Type expressions are parsed and dropped. Of type declarations, only what
# matters at run time is kept: the constructors and record fields.

@dataclass(slots=True)
class ConstructorDecl:
    """A constructor of a variant type. `arity` is its number of arguments
    (0 for a constant constructor); `record` is the list of FieldDecl of an
    inline record argument (`C of { ... }`), or None. `arg_types`: for each
    argument, the path of its type if it is a type name, else None."""
    name: str
    arity: int
    record: object = None
    arg_types: object = None


@dataclass(slots=True)
class FieldDecl:
    """A record field. `is_float`: its type is float (as written: we can't
    expand abbreviations), which matters for the representation."""
    name: str
    mutable: bool
    is_float: bool = False
    type_path: object = None    # the field's type, if a type name: tuple


@dataclass(slots=True)
class TypeDecl:
    """`type name = ...`. `constructors` (for a variant type) and `fields`
    (for a record type) are None for other kinds of types. For `#t`
    patterns, `variant` describes a type that is a polymorphic variant type
    or an abbreviation: (tags, paths of the included types)."""
    name: str
    constructors: object = None     # list of ConstructorDecl, or None
    fields: object = None           # list of FieldDecl, or None
    variant: object = None          # (list of str, list of tuple) or None
    unboxed: bool = False           # [@@unboxed]
    file: object = None             # the file declaring it


# -- Module expressions --------------------------------------------------------

@dataclass(slots=True)
class MStruct:
    """`struct items end`."""
    items: list


@dataclass(slots=True)
class MPath:
    """A module path `M.N`: the tuple of names."""
    names: tuple


@dataclass(slots=True)
class MFunctor:
    """`functor (Param : mtype) -> body`; param is None for a generative
    functor `functor () -> body`."""
    param: object
    mtype: object
    body: object


@dataclass(slots=True)
class MApply:
    """Functor application `func(arg)`; arg is None for `func()`."""
    func: object
    arg: object


@dataclass(slots=True)
class MConstraint:
    """`(mexpr : mtype)`."""
    mexpr: object
    mtype: object


@dataclass(slots=True)
class MUnpack:
    """`(val expr)` or `(val expr : S)`."""
    expr: object


# -- Module types -----------------------------------------------------------
#
# Of module types, only what matters at run time is kept: which components
# a module of that type has (a signature hides the other ones, which
# matters for `open` and `include`).

@dataclass(slots=True)
class MTSig:
    """`sig items end`."""
    items: list


@dataclass(slots=True)
class MTPath:
    """A module type name `S` or `M.S`: the tuple of names."""
    names: tuple


@dataclass(slots=True)
class MTFunctor:
    """`functor (Param : param_type) -> result`, `(Param : ...) -> result`
    or `param_type -> result` (then param is None)."""
    param: object
    param_type: object
    result: object


@dataclass(slots=True)
class MTWith:
    """`mtype with constraints`: only module constraints matter, as
    (path, destructive) for `with module M.N = P` / `with module M := P`."""
    mtype: object
    modules: list


@dataclass(slots=True)
class MTTypeOf:
    """`module type of mexpr`."""
    mexpr: object


@dataclass(slots=True)
class MTAlias:
    """`module N = M` in a signature: N is M (no restriction)."""
    names: tuple


# -- Signature items ------------------------------------------------------------

@dataclass(slots=True)
class SigValue:
    """`val x : t` or `external x : t = ...`."""
    name: str


@dataclass(slots=True)
class SigType:
    """`type ...` (constructors and fields of the types are components)."""
    decls: list


@dataclass(slots=True)
class SigException:
    decl: object


@dataclass(slots=True)
class SigTypeExtension:
    decls: list


@dataclass(slots=True)
class SigModule:
    """`module M : mtype` (also `module rec`)."""
    name: str
    mtype: object


@dataclass(slots=True)
class SigModuleType:
    """`module type S [= mtype]` (mtype None if abstract)."""
    name: str
    mtype: object


@dataclass(slots=True)
class SigInclude:
    mtype: object


@dataclass(slots=True)
class SigOpen:
    names: tuple


# -- Structure items --------------------------------------------------------

@dataclass(slots=True)
class SType:
    """`type t1 = ... and ... and tn = ...`."""
    decls: list


@dataclass(slots=True)
class SException:
    """`exception C ...` or `exception C = Path` (then `alias` is the name
    of the existing constructor)."""
    decl: object        # ConstructorDecl
    alias: object = None


@dataclass(slots=True)
class SExternal:
    """`external name : type = "prim" ...`. `params` describes the
    parameters given by the type: a list of (label, optional)."""
    name: str
    params: list
    prim: str


@dataclass(slots=True)
class SModule:
    """`module Name = mexpr`."""
    name: str
    mexpr: object


@dataclass(slots=True)
class SModuleType:
    """`module type S [= mtype]`."""
    name: str
    mtype: object


@dataclass(slots=True)
class SRecModules:
    """`module rec M1 : S1 = me1 and ...`: list of (name, mtype, mexpr)."""
    bindings: list


@dataclass(slots=True)
class SOpen:
    """`open mexpr`."""
    mexpr: object


@dataclass(slots=True)
class SInclude:
    """`include mexpr`."""
    mexpr: object


@dataclass(slots=True)
class STypeExtension:
    """`type t += C1 | ... | Cn`."""
    decls: list         # of ConstructorDecl


@dataclass(slots=True)
class SLet:
    """Top-level `let [rec] b1 and ... and bn`."""
    rec: bool
    bindings: list


@dataclass(slots=True)
class SEval:
    """A top-level expression."""
    expr: object
