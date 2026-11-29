"""Abstract syntax tree.

Loosely follows the compiler's Parsetree (parsing/parsetree.mli), but only
keeps what evaluation needs: types are parsed and dropped, attributes are
dropped, and syntactic sugar is expanded by the parser (e.g. `a + b` becomes
an application of the identifier `+`, `[a; b]` becomes `a :: b :: []`, and
`function cases` becomes `fun x -> match x with cases`).

Some nodes carry a location `loc` = (file, line, column), used for the
exceptions Match_failure and Assert_failure. As in the compiler, the location
of an expression or pattern in parentheses (or begin ... end) is extended to
include the outermost parentheses.
"""

from dataclasses import dataclass


# -- Expressions ---------------------------------------------------------

@dataclass(slots=True)
class Const:
    """A constant: int (Python int), float (Python float), char (Python int,
    its code) or string (Python bytes)."""
    value: object


@dataclass(slots=True)
class Var:
    """A value identifier, e.g. `x` or `( + )`."""
    name: str


@dataclass(slots=True)
class Construct:
    """A constructor, possibly applied: `None`, `Some e`, `()`, `true`,
    `x :: l`. For a constructor with several arguments, `arg` is a Tuple."""
    name: str
    arg: object         # expression or None


@dataclass(slots=True)
class Tuple:
    """`e1, ..., en`, n >= 2."""
    items: list


@dataclass(slots=True)
class Apply:
    """Function application `func arg1 ... argn`, n >= 1."""
    func: object
    args: list


@dataclass(slots=True)
class Fun:
    """`fun p1 ... pn -> body`, n >= 1."""
    params: list        # patterns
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
    """`match scrutinee with cases`."""
    scrutinee: object
    cases: list
    loc: object = None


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


@dataclass(slots=True)
class PConstruct:
    """A constructor pattern, possibly with an argument: `()`, `Some p`,
    `p1 :: p2`. For a constructor with several arguments, `arg` is a
    PTuple."""
    name: str
    arg: object         # pattern or None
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


# -- Structure items --------------------------------------------------------

@dataclass(slots=True)
class SLet:
    """Top-level `let [rec] b1 and ... and bn`."""
    rec: bool
    bindings: list


@dataclass(slots=True)
class SEval:
    """A top-level expression."""
    expr: object
