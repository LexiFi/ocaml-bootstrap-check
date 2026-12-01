"""Primitives: the functions that OCaml code cannot define itself.

PRIMITIVES maps a primitive name, as used in `external` declarations, to
(arity, Python function). There are two kinds:

  - the primitives of the runtime, written in C ("caml_int_of_string"...):
    in runtime/, one file per file of the C runtime (ocaml/runtime/*.c),
    each primitive a Python function with the name of the C function;
  - the primitives that the compiler translates itself ("%addint"...,
    lambda/translprim.ml): in translprim.py.

This module has the table and what the primitives share.
"""

import sys

from .values import (Block, OCamlError, OCamlException, PREDEFINED_SLOTS,
                     Prim, exception_slot, ocaml_string)

PRIMITIVES = {}


def primitive(fn=None, *, arity=None):
    """Decorator registering a Python function as the primitive of the
    same name (its arity is that of the function, unless given):
    `@primitive` or `@primitive(arity=n)`."""
    if fn is None:
        return lambda fn: primitive(fn, arity=arity)
    alias(fn.__name__, fn, arity)
    return fn


def alias(name, fn, arity=None):
    """Register `fn` as the primitive `name` (e.g. a second name of the
    same function)."""
    PRIMITIVES[name] = (fn.__code__.co_argcount if arity is None else arity,
                        fn)
    return fn


def make_prim(name):
    arity, fn = PRIMITIVES[name]
    return Prim(name, arity, fn)


def lookup_primitive(name, arity):
    """The primitive `name` of an `external` declaration whose type has
    `arity` arrows. A primitive that is not implemented only raises an
    error when called, so that declaring it is harmless."""
    if name not in PRIMITIVES:
        def missing(*args):
            raise OCamlError("primitive %s is not implemented" % name)
        return Prim(name, arity, missing)
    table_arity, fn = PRIMITIVES[name]
    if table_arity != arity:
        # Only an error if called: e.g. bigarray.ml declares primitives
        # with dummy types, just so that they are linked.
        def wrong_arity(*args):
            raise OCamlError("primitive %s has arity %d, not %d"
                             % (name, table_arity, arity))
        return Prim(name, arity, wrong_arity)
    return Prim(name, arity, fn)


# -- Shared by the primitives -----------------------------------------------

# Standard output. Flushed by the driver at exit.
stdout = sys.stdout.buffer

# Applying an OCaml function value to a list of arguments: set by
# compiler.py (to avoid a circular import); used by primitives that call
# OCaml code.
apply = None

# CamlinternalLazy.force_lazy_block and CamlinternalFormat.
# fmt_ebb_of_string, once loaded (set by the driver).
force_lazy_block = None
fmt_ebb_of_string = None

# CamlinternalLazy.Undefined
UNDEFINED_SLOT = exception_slot("CamlinternalLazy.Undefined")


def bool_value(b):
    return 1 if b else 0


# For debugging (CAMLPYRUN_TRACE=1): for each exception value raised, the
# last function applications at the time it was first raised.
RAISE_CONTEXT = {}


def raise_exception(exn):
    from . import eval as evaluator
    if evaluator.RECENT_CALLS is not None and id(exn) not in RAISE_CONTEXT:
        RAISE_CONTEXT[id(exn)] = (exn, list(evaluator.RECENT_CALLS))
    raise OCamlException(exn)


def invalid_argument(message):
    """The exception Invalid_argument message (to raise)."""
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Invalid_argument"],
                                    ocaml_string(message)]))


def failure(message):
    """The exception Failure message (to raise)."""
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Failure"],
                                    ocaml_string(message)]))


# The primitives, which register themselves here.
from . import translprim, runtime  # noqa: E402,F401
