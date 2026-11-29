"""Runtime values.

Values are represented the way OCaml represents them in memory, so that
later on Marshal and Hashtbl.hash can behave exactly like the real thing:

  OCaml                      Python
  int, char, bool, unit      int (63-bit range; false = 0, true = 1, () = 0)
  constant constructors      int
  float                      float
  string                     bytes
  functions                  Closure or Prim

Blocks (tuples, records, non-constant constructors) come in later steps.
"""

import math


class OCamlError(Exception):
    """A runtime error that is not (yet) an OCaml exception."""


# -- Integers -----------------------------------------------------------------

def wrap(n, nbits=63):
    """Wrap the Python int `n` to a signed `nbits`-bit integer."""
    half = 1 << (nbits - 1)
    return ((n + half) & ((1 << nbits) - 1)) - half


MAX_INT = (1 << 62) - 1
MIN_INT = -(1 << 62)


def parse_intnat(s, nbits=63):
    """Parse an integer like the runtime's parse_intnat (runtime/ints.c):
    optional sign, optional 0x/0o/0b/0u prefix, digits and underscores.
    Decimal numbers must fit in a signed `nbits`-bit integer; the others in
    an unsigned one. Returns None on failure."""
    i, sign = 0, 1
    if s[i:i + 1] == "-":
        sign, i = -1, 1
    elif s[i:i + 1] == "+":
        i = 1
    base, signed = 10, True
    if s[i:i + 1] == "0" and s[i + 1:i + 2] in ("x", "X", "o", "O", "b", "B",
                                                "u", "U"):
        base = {"x": 16, "o": 8, "b": 2, "u": 10}[s[i + 1].lower()]
        signed = False
        i += 2
    digits = s[i:]
    # The first character must be a digit; then digits or underscores.
    if not digits or digits[0] == "_":
        return None
    res = 0
    for c in digits:
        if c == "_":
            continue
        d = int(c, 36) if c.isascii() and c.isalnum() else 99
        if d >= base:
            return None
        res = res * base + d
        if res >= 1 << 64:          # overflow of a 64-bit unsigned int
            return None
    if signed:
        if res > (1 << (nbits - 1)) or (sign > 0 and res == 1 << (nbits - 1)):
            return None
    elif nbits < 64 and res >= 1 << nbits:
        return None
    return wrap(sign * res, nbits)


def int_of_literal(lit):
    """The value of an integer literal, as the compiler computes it
    (Misc.Int_literal_converter.int): `max_int + 1` is accepted."""
    if lit.startswith("-"):
        return parse_intnat(lit)
    n = parse_intnat("-" + lit)
    return None if n is None else wrap(-n)


def float_of_literal(lit):
    s = lit.replace("_", "")
    if s[:2].lower() == "0x" or s[:3].lower() == "-0x":
        return float.fromhex(s)
    return float(s)


# -- Strings and floats -------------------------------------------------------

def format_float_g12(x):
    """string_of_float: "%.12g", plus a "." if it looks like an int."""
    s = "%.12g" % x
    if all(c in "-0123456789" for c in s):
        s += "."
    return s


# -- Functions -------------------------------------------------------------

class Closure:
    """A function value: parameter patterns, body and captured environment."""
    __slots__ = ("params", "body", "env")

    def __init__(self, params, body, env):
        self.params = params
        self.body = body
        self.env = env


class Prim:
    """A primitive function implemented in Python, possibly partially
    applied: `args` are the arguments received so far."""
    __slots__ = ("name", "arity", "fn", "args")

    def __init__(self, name, arity, fn, args=()):
        self.name = name
        self.arity = arity
        self.fn = fn
        self.args = args


# -- Comparison -----------------------------------------------------------

UNORDERED = object()


def compare(a, b, total):
    """Polymorphic comparison, as caml_compare: returns -1, 0 or 1. When
    `total` is false (for =, <, ...), comparisons involving nan return
    UNORDERED; when true (for `compare`), nan is equal to itself and smaller
    than any other float."""
    if type(a) is float and type(b) is float:
        if a < b:
            return -1
        if a > b:
            return 1
        if a == b:
            return 0
        if not total:
            return UNORDERED
        # At least one nan
        a_nan, b_nan = math.isnan(a), math.isnan(b)
        if a_nan and b_nan:
            return 0
        return -1 if a_nan else 1
    if type(a) is int and type(b) is int or type(a) is bytes and type(b) is bytes:
        return -1 if a < b else (1 if a > b else 0)
    if isinstance(a, (Closure, Prim)) or isinstance(b, (Closure, Prim)):
        raise OCamlError("compare: functional value")
    raise OCamlError("compare: unsupported values %r, %r" % (a, b))
