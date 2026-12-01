"""A temporary mini-prelude: before the real standard library could be
loaded, programs ran with these definitions in scope (`--prelude`, used by
the unit tests). Names bound to a "%..." primitive are declared that way
in stdlib.ml too; the others are Python stand-ins."""

import math

from .prims import make_prim, raise_exception, stdout
from .values import (MAX_INT, PREDEFINED_SLOTS, Block, Prim,
                     exception_slot, format_float_g12, ocaml_string, wrap)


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
