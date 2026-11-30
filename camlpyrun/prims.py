"""Primitives: the functions that OCaml code cannot define itself.

PRIMITIVES maps a primitive name to (arity, Python function). The names are
the real ones used in `external` declarations of the stdlib ("%addint",
"caml_int_of_string", ...), so that once `external` is supported (step 12)
the stdlib can be linked against this table directly.
"""

import math
import sys

from .values import (FORCING_TAG, FORWARD_TAG, LAZY_TAG, MAX_INT, MIN_INT,
                     Int32,
                     Int64, Nativeint,
                     PREDEFINED_SLOTS, UNORDERED, Block, OCamlError,
                     OCamlException, Prim,
                     compare, exception_slot, make_array,
                     format_float_g12, ocaml_string, predefined_exception,
                     wrap)

# Standard output. Flushed by the driver at exit.
stdout = sys.stdout.buffer

# Applying an OCaml function value to a list of arguments: set by eval.py
# (to avoid a circular import); used by primitives that call OCaml code.
apply = None


def bool_value(b):
    return 1 if b else 0


# -- Integers --------------------------------------------------------------

# For debugging (CAMLPYRUN_TRACE=1): for each exception value raised, the
# last function applications at the time it was first raised.
RAISE_CONTEXT = {}


def raise_exception(exn):
    from . import eval as evaluator
    if evaluator.RECENT_CALLS is not None and id(exn) not in RAISE_CONTEXT:
        RAISE_CONTEXT[id(exn)] = (exn, list(evaluator.RECENT_CALLS))
    raise OCamlException(exn)


def invalid_argument(message):
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Invalid_argument"],
                                    ocaml_string(message)]))


# -- Blocks, arrays, strings ------------------------------------------------

def set_field0(block, value):
    block.fields[0] = value
    return 0


def incr(block, delta):
    block.fields[0] = wrap(block.fields[0] + delta)
    return 0


def check_index(seq, i):
    if not 0 <= i < len(seq):
        raise invalid_argument("index out of bounds")


def array_get(a, i):
    check_index(a.fields, i)
    return a.fields[i]


def array_set(a, i, v):
    check_index(a.fields, i)
    a.fields[i] = v
    return 0


def make_vect(n, v):
    """caml_make_vect: Array.make"""
    if n < 0:
        raise invalid_argument("Array.make")
    return make_array([v] * n)


def string_get(s, i):
    check_index(s, i)
    return s[i]


def bytes_set(s, i, c):
    check_index(s, i)
    s[i] = c
    return 0


def create_bytes(n):
    if n < 0:
        raise invalid_argument("Bytes.create")
    return bytearray(n)


# -- Lazy values -------------------------------------------------------------

# CamlinternalLazy.Undefined
UNDEFINED_SLOT = exception_slot("CamlinternalLazy.Undefined")


# CamlinternalLazy.force_lazy_block and CamlinternalFormat.
# fmt_ebb_of_string, once loaded (set by the driver).
force_lazy_block = None
fmt_ebb_of_string = None


def lazy_force(v):
    """%lazy_force: as compiled by ocamlc, a forward block gives its value,
    and a lazy block is forced by CamlinternalLazy.force_lazy_block. Without
    the standard library, we do what it does: a forced value becomes a
    Forward block; if forcing raises an exception, forcing again raises it
    again; forcing a value during its own forcing raises Undefined."""
    if type(v) is not Block:
        return v
    if v.tag == FORWARD_TAG:
        return v.fields[0]
    if force_lazy_block is not None and v.tag in (LAZY_TAG, FORCING_TAG):
        return apply(force_lazy_block, [v])
    if v.tag == FORCING_TAG:
        raise OCamlException(UNDEFINED_SLOT)
    if v.tag != LAZY_TAG:
        return v
    v.tag = FORCING_TAG
    closure = v.fields[0]
    v.fields[0] = 0
    try:
        result = apply(closure, [0])
    except OCamlException as e:
        exn = e.value
        v.fields[0] = Prim("raise", 1, lambda _: raise_exception(exn))
        v.tag = LAZY_TAG
        raise
    v.fields[0] = result
    v.tag = FORWARD_TAG
    return result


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
    "%intoffloat": (1, lambda a: wrap(int(a)) if math.isfinite(a)
                    else MIN_INT),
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
    "%makemutable": (1, lambda v: Block(0, [v])),
    "%setfield0": (2, set_field0),
    "%incr": (1, lambda b: incr(b, 1)),
    "%decr": (1, lambda b: incr(b, -1)),
    # Arrays
    "%array_length": (1, lambda a: len(a.fields)),
    "%array_safe_get": (2, array_get),
    "%array_safe_set": (3, array_set),
    "caml_make_vect": (2, make_vect),
    # Strings and bytes
    "%string_length": (1, len),
    "%string_safe_get": (2, string_get),
    "%bytes_length": (1, len),
    "%bytes_safe_get": (2, string_get),
    "%bytes_safe_set": (3, bytes_set),
    "caml_create_bytes": (1, create_bytes),
    # Lazy values
    "%lazy_force": (1, lazy_force),
    # Exceptions
    "%raise": (1, raise_exception),
    "%reraise": (1, raise_exception),
    "%raise_notrace": (1, raise_exception),
    "%raise_with_backtrace": (2, lambda exn, bt: raise_exception(exn)),
    # Application (see also eval.py, for their evaluation order)
    "%apply": (2, lambda f, x: apply(f, [x])),
    "%revapply": (2, lambda x, f: apply(f, [x])),
    # Misc
    "%identity": (1, lambda a: a),
    "%opaque": (1, lambda a: a),
    "%ignore": (1, lambda a: 0),
}


def div_by_zero_float(a, b):
    """a / 0.0 (or -0.0) with IEEE semantics (Python raises instead)."""
    if a == 0 or math.isnan(a):
        return math.nan
    negative = (a < 0) != (math.copysign(1.0, b) < 0)
    return -math.inf if negative else math.inf


# -- int32, int64, nativeint ---------------------------------------------------

def boxed_int_primitives(prefix, cls):
    """The %int32_*, %int64_* or %nativeint_* primitives."""
    def div(a, b):
        if b.value == 0:
            raise predefined_exception("Division_by_zero")
        q = abs(a.value) // abs(b.value)
        return cls(q if (a.value < 0) == (b.value < 0) else -q)

    def mod(a, b):
        if b.value == 0:
            raise predefined_exception("Division_by_zero")
        r = abs(a.value) % abs(b.value)
        return cls(r if a.value >= 0 else -r)

    mask = (1 << cls.BITS) - 1
    return {
        prefix + "add": (2, lambda a, b: cls(a.value + b.value)),
        prefix + "sub": (2, lambda a, b: cls(a.value - b.value)),
        prefix + "mul": (2, lambda a, b: cls(a.value * b.value)),
        prefix + "div": (2, div),
        prefix + "mod": (2, mod),
        prefix + "neg": (1, lambda a: cls(-a.value)),
        prefix + "and": (2, lambda a, b: cls(a.value & b.value)),
        prefix + "or": (2, lambda a, b: cls(a.value | b.value)),
        prefix + "xor": (2, lambda a, b: cls(a.value ^ b.value)),
        prefix + "lsl": (2, lambda a, n: cls(a.value << n)),
        prefix + "lsr": (2, lambda a, n: cls((a.value & mask) >> n)),
        prefix + "asr": (2, lambda a, n: cls(a.value >> n)),
        prefix + "of_int": (1, cls),
        prefix + "to_int": (1, lambda a: wrap(a.value)),
    }


BOXED_INT_TYPES = [("int32", Int32), ("int64", Int64),
                   ("nativeint", Nativeint)]
for _name, _cls in BOXED_INT_TYPES:
    PRIMITIVES.update(boxed_int_primitives("%" + _name + "_", _cls))
    for _other, _other_cls in BOXED_INT_TYPES:
        if _other != _name:
            # e.g. %int64_of_int32, %int64_to_int32
            PRIMITIVES["%%%s_of_%s" % (_name, _other)] = (
                1, lambda a, cls=_cls: cls(a.value))
            PRIMITIVES["%%%s_to_%s" % (_name, _other)] = (
                1, lambda a, cls=_other_cls: cls(a.value))


def primitive(name, arity=None):
    """Decorator registering a Python function as the primitive `name`
    (its arity is that of the function, unless given)."""
    def register(fn):
        PRIMITIVES[name] = (fn.__code__.co_argcount if arity is None
                            else arity, fn)
        return fn
    return register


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
    "ref": "%makemutable", "!": "%field0", ":=": "%setfield0",
    "incr": "%incr", "decr": "%decr",
    "Array.length": "%array_length", "Array.get": "%array_safe_get",
    "Array.set": "%array_safe_set", "Array.make": "caml_make_vect",
    "String.length": "%string_length", "String.get": "%string_safe_get",
    "Bytes.length": "%bytes_length", "Bytes.get": "%bytes_safe_get",
    "Bytes.set": "%bytes_safe_set", "Bytes.create": "caml_create_bytes",
    "Lazy.force": "%lazy_force",
    "|>": "%revapply", "@@": "%apply",
}

PRELUDE_FUNCTIONS = {
    "^": (2, lambda a, b: a + b),
    "@": (2, list_append),
    "Bytes.to_string": (1, bytearray),       # a copy
    "Bytes.of_string": (1, bytearray),       # a copy
    "Bytes.make": (2, lambda n, c: bytearray([c]) * n),
    "failwith": (1, lambda s: raise_exception(
        Block(0, [PREDEFINED_SLOTS["Failure"], s]))),
    "invalid_arg": (1, lambda s: raise_exception(
        Block(0, [PREDEFINED_SLOTS["Invalid_argument"], s]))),
    "string_of_int": (1, lambda n: bytearray(b"%d" % n)),
    "string_of_float": (1, lambda x: ocaml_string(format_float_g12(x))),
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


# The other primitives are in these modules, which register them here.
from . import (hash, marshal, prim_bigarray, prim_engines,  # noqa
               prim_format, prim_io, prim_misc)
