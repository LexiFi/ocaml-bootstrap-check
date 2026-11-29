"""Abstract syntax tree.

Loosely follows the compiler's Parsetree (parsing/parsetree.mli), but only
keeps what evaluation needs: types are parsed and dropped, attributes are
dropped, and syntactic sugar is expanded by the parser (e.g. `a + b` becomes
an application of the identifier `+`).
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
    """A constructor, possibly applied: `None`, `Some e`, `()`, `true`."""
    name: str
    arg: object         # expression or None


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


@dataclass(slots=True)
class PVar:
    name: str


@dataclass(slots=True)
class PConstruct:
    """A constructor pattern, possibly with an argument: `()`, `Some p`."""
    name: str
    arg: object         # pattern or None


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
