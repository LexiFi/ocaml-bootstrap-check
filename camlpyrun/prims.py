"""Primitives: the functions that OCaml code cannot define itself.

PRIMITIVES maps a primitive name to (arity, Python function). The names are
the real ones used in `external` declarations of the stdlib ("%addint",
"caml_int_of_string", ...), so that once `external` is supported (step 12)
the stdlib can be linked against this table directly.
"""

import math
import sys

from .values import (MAX_INT, PREDEFINED_SLOTS, UNORDERED, Block,
                     OCamlException, Prim, compare, exception_slot,
                     format_float_g12, predefined_exception, wrap)

# Standard output. Flushed by the driver at exit.
stdout = sys.stdout.buffer


def bool_value(b):
    return 1 if b else 0


# -- Integers --------------------------------------------------------------

def raise_exception(exn):
    raise OCamlException(exn)


def div_int(a, b):
    """Division rounding toward zero, as in C."""
    if b == 0:
        raise predefined_exception("Division_by_zero")
    q = abs(a) // abs(b)
    return wrap(q if (a < 0) == (b < 0) else -q)


def mod_int(a, b):
    """Remainder with the sign of the dividend, as in C."""
    if b == 0:
        raise predefined_exception("Division_by_zero")
    r = abs(a) % abs(b)
    return r if a >= 0 else -r


def lsr_int(a, b):
    """Logical shift right, on 63 bits."""
    return wrap((a & ((1 << 63) - 1)) >> b)


# -- Comparisons -----------------------------------------------------------

def equal(a, b):
    return bool_value(compare(a, b, False) == 0)


def notequal(a, b):
    return bool_value(compare(a, b, False) != 0)


def lessthan(a, b):
    c = compare(a, b, False)
    return bool_value(c is not UNORDERED and c < 0)


def lessequal(a, b):
    c = compare(a, b, False)
    return bool_value(c is not UNORDERED and c <= 0)


def greaterthan(a, b):
    c = compare(a, b, False)
    return bool_value(c is not UNORDERED and c > 0)


def greaterequal(a, b):
    c = compare(a, b, False)
    return bool_value(c is not UNORDERED and c >= 0)


def physical_equal(a, b):
    if type(a) is int and type(b) is int:
        return bool_value(a == b)
    return bool_value(a is b)


PRIMITIVES = {
    # Integers
    "%addint": (2, lambda a, b: wrap(a + b)),
    "%subint": (2, lambda a, b: wrap(a - b)),
    "%mulint": (2, lambda a, b: wrap(a * b)),
    "%divint": (2, div_int),
    "%modint": (2, mod_int),
    "%negint": (1, lambda a: wrap(-a)),
    "%andint": (2, lambda a, b: a & b),
    "%orint": (2, lambda a, b: a | b),
    "%xorint": (2, lambda a, b: a ^ b),
    "%lslint": (2, lambda a, b: wrap(a << b)),
    "%lsrint": (2, lsr_int),
    "%asrint": (2, lambda a, b: a >> b),
    "%succint": (1, lambda a: wrap(a + 1)),
    "%predint": (1, lambda a: wrap(a - 1)),
    # Floats
    "%addfloat": (2, lambda a, b: a + b),
    "%subfloat": (2, lambda a, b: a - b),
    "%mulfloat": (2, lambda a, b: a * b),
    "%divfloat": (2, lambda a, b: a / b if b != 0 else div_by_zero_float(a, b)),
    "%negfloat": (1, lambda a: -a),
    "%floatofint": (1, float),
    "%intoffloat": (1, lambda a: wrap(int(a))),
    # Comparisons
    "%equal": (2, equal),
    "%notequal": (2, notequal),
    "%lessthan": (2, lessthan),
    "%lessequal": (2, lessequal),
    "%greaterthan": (2, greaterthan),
    "%greaterequal": (2, greaterequal),
    "%compare": (2, lambda a, b: compare(a, b, True)),
    "%eq": (2, physical_equal),
    "%noteq": (2, lambda a, b: 1 - physical_equal(a, b)),
    # Booleans. %sequand and %sequor are special-cased by the evaluator
    # when fully applied, so that the second argument is evaluated lazily.
    "%boolnot": (1, lambda a: 1 - a),
    "%sequand": (2, lambda a, b: a and b),
    "%sequor": (2, lambda a, b: a or b),
    # Blocks
    "%field0": (1, lambda b: b.fields[0]),
    "%field1": (1, lambda b: b.fields[1]),
    # Exceptions
    "%raise": (1, raise_exception),
    "%reraise": (1, raise_exception),
    "%raise_notrace": (1, raise_exception),
    # Misc
    "%identity": (1, lambda a: a),
    "%ignore": (1, lambda a: 0),
}


def div_by_zero_float(a, b):
    """a / 0.0 (or -0.0) with IEEE semantics (Python raises instead)."""
    if a == 0 or math.isnan(a):
        return math.nan
    negative = (a < 0) != (math.copysign(1.0, b) < 0)
    return -math.inf if negative else math.inf


def make_prim(name):
    arity, fn = PRIMITIVES[name]
    return Prim(name, arity, fn)


# -- Temporary mini-prelude -------------------------------------------------
#
# Until the real stdlib can be loaded (step 13), programs run with these
# definitions in scope. Names bound to a "%..." primitive are declared that
# way in stdlib.ml too; the others are temporary Python stand-ins.

def print_bytes(s):
    stdout.write(s)
    return 0


def list_append(l1, l2):
    """l1 @ l2"""
    items = []
    while l1 != 0:
        items.append(l1.fields[0])
        l1 = l1.fields[1]
    for x in reversed(items):
        l2 = Block(0, [x, l2])
    return l2


def print_newline(_):
    stdout.write(b"\n")
    stdout.flush()
    return 0


PRELUDE_PRIMITIVES = {
    "+": "%addint", "-": "%subint", "*": "%mulint", "/": "%divint",
    "mod": "%modint", "~-": "%negint", "~+": "%identity",
    "land": "%andint", "lor": "%orint", "lxor": "%xorint",
    "lsl": "%lslint", "lsr": "%lsrint", "asr": "%asrint",
    "succ": "%succint", "pred": "%predint",
    "+.": "%addfloat", "-.": "%subfloat", "*.": "%mulfloat",
    "/.": "%divfloat", "~-.": "%negfloat", "~+.": "%identity",
    "float_of_int": "%floatofint", "float": "%floatofint",
    "int_of_float": "%intoffloat", "truncate": "%intoffloat",
    "=": "%equal", "<>": "%notequal", "<": "%lessthan", "<=": "%lessequal",
    ">": "%greaterthan", ">=": "%greaterequal", "compare": "%compare",
    "==": "%eq", "!=": "%noteq",
    "not": "%boolnot", "&&": "%sequand", "&": "%sequand",
    "||": "%sequor", "or": "%sequor",
    "ignore": "%ignore", "int_of_char": "%identity",
    "fst": "%field0", "snd": "%field1",
    "raise": "%raise", "raise_notrace": "%raise_notrace",
}

PRELUDE_FUNCTIONS = {
    "^": (2, lambda a, b: a + b),
    "@": (2, list_append),
    "failwith": (1, lambda s: raise_exception(
        Block(0, [PREDEFINED_SLOTS["Failure"], s]))),
    "invalid_arg": (1, lambda s: raise_exception(
        Block(0, [PREDEFINED_SLOTS["Invalid_argument"], s]))),
    "string_of_int": (1, lambda n: b"%d" % n),
    "string_of_float": (1, lambda x: format_float_g12(x).encode()),
    "print_string": (1, print_bytes),
    "print_int": (1, lambda n: print_bytes(b"%d" % n)),
    "print_float": (1, lambda x: print_bytes(format_float_g12(x).encode())),
    "print_char": (1, lambda c: print_bytes(bytes([c]))),
    "print_endline": (1, lambda s: print_bytes(s) or print_newline(0)),
    "print_newline": (1, print_newline),
}


# Stdlib.Exit, defined in OCaml in the real stdlib.
EXIT_SLOT = exception_slot("Stdlib.Exit")


def prelude():
    """The temporary initial environment, as a dict."""
    env = {name: make_prim(p) for name, p in PRELUDE_PRIMITIVES.items()}
    for name, (arity, fn) in PRELUDE_FUNCTIONS.items():
        env[name] = Prim(name, arity, fn)
    env["max_int"] = MAX_INT
    env["min_int"] = wrap(MAX_INT + 1)
    env["nan"] = math.nan
    env["infinity"] = math.inf
    env["neg_infinity"] = -math.inf
    return env

