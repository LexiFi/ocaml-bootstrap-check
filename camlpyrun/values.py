"""Runtime values.

Values are represented the way OCaml represents them in memory, so that
Marshal, Obj, compare and Hashtbl.hash behave exactly like the real thing
(the compiler marshals its output, and iterates over hash tables):

  OCaml                      Python
  int, char, bool, unit      int (63-bit range; false = 0, true = 1, () = 0)
  constant constructors      int (numbered in order, from 0)
  float                      float
  string, bytes              bytearray (both: Bytes.unsafe_to_string shares)
  tuples, records, arrays,   Block(tag, fields): tag 0, but for constructors
    non-constant               (numbered in order, from 0, apart from the
    constructors               constant ones)
  float arrays, records      Block(DOUBLE_ARRAY_TAG, [floats])
    of floats only
  empty arrays               EMPTY_ARRAY (a single block, as in OCaml)
  polymorphic variants       hash_variant(name), or Block(0, [hash, arg])
  lazy values                Block(LAZY_TAG, [closure]), then
                               Block(FORWARD_TAG, [value]) or the value
  int32, int64, nativeint    Int32, Int64, Nativeint (custom blocks in OCaml)
  exceptions                 see below
  functions                  Closure, Prim (see below)
  modules (first-class)      Module, Functor (see below)
  channels, bigarrays        runtime/io.Channel, runtime/bigarray.Bigarray

For instance the list [1; 2] is Block(0, [1, Block(0, [2, 0])]) and
`Some (1, 2)` is Block(0, [Block(0, [1, 2])]). A block built by a record
expression also knows its record type (Block.rtype), outside of the value.

Exceptions (and constructors of extensible types in general) are identified
by a "slot": a block with tag OBJECT_TAG holding the name of the exception
and a unique id. A constant exception is its slot; an exception with
arguments is Block(0, [slot, arg1, ..., argn]). Matching compares slots
physically.
"""

import math


class OCamlError(Exception):
    """An error that stops the program, without being an OCaml exception:
    something the interpreter does not support, or that cannot happen in
    a well-typed program (e.g. a constructor that does not exist)."""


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


def hash_variant(name):
    """The value of the polymorphic variant tag `name`, as computed by
    caml_hash_variant (runtime/hash.c)."""
    h = 0
    for c in name.encode("latin-1"):
        h = wrap(223 * h + c)
    h &= 0x7FFFFFFF
    # sign extension of bit 30 (bit 31 of the tagged value), for
    # compatibility between 32-bit and 64-bit platforms
    return h - (1 << 31) if h >= (1 << 30) else h



# -- Boxed integers -----------------------------------------------------------

class BoxedInt:
    """An int32, int64 or nativeint (a custom block in OCaml). Immutable."""
    __slots__ = ("value",)
    BITS = None

    def __init__(self, value):
        self.value = wrap(value, self.BITS)

    def __repr__(self):
        return "%s(%d)" % (type(self).__name__, self.value)

    def __eq__(self, other):
        return type(self) is type(other) and self.value == other.value

    def __hash__(self):
        return hash(self.value)


class Int32(BoxedInt):
    __slots__ = ()
    BITS = 32


class Int64(BoxedInt):
    __slots__ = ()
    BITS = 64


class Nativeint(BoxedInt):
    __slots__ = ()
    BITS = 64               # we behave like a 64-bit platform


# -- Blocks -------------------------------------------------------------------

class Block:
    """A heap block: a tag (0..245) and a list of fields.

    `rtype`: for a block built by a record expression, its record type
    (env.RecordType). Not part of the OCaml value (Marshal, compare and
    hash ignore it): it only helps find which field a field name refers to
    (the type checker uses the type of the record for that)."""
    __slots__ = ("tag", "fields", "rtype")

    def __init__(self, tag, fields):
        self.tag = tag
        self.fields = fields
        self.rtype = None

    def __repr__(self):
        return "Block(%d, %r)" % (self.tag, self.fields)


# Tags of special blocks (runtime/caml/mlvalues.h). Blocks of the values
# that are not Blocks here have them for Obj.tag (runtime/obj.py) and
# Hashtbl.hash (runtime/hash.py).
FORCING_TAG = 244       # a lazy value being forced
CONT_TAG = 245          # a continuation (effects)
LAZY_TAG = 246          # a lazy value not forced yet: [closure]
CLOSURE_TAG = 247       # a function (Closure, Prim)
OBJECT_TAG = 248        # objects and exception slots
FORWARD_TAG = 250       # a forced lazy value: [value]
ABSTRACT_TAG = 251
STRING_TAG = 252        # strings and bytes (bytearray)
DOUBLE_TAG = 253        # a float
DOUBLE_ARRAY_TAG = 254  # float arrays (and records of floats)
CUSTOM_TAG = 255        # int32, int64, nativeint, channels, bigarrays...
INT_TAG = 1000          # not a tag: what Obj.tag says of an int

# The empty array (an "atom": all empty arrays are physically equal).
EMPTY_ARRAY = Block(0, [])


def make_array(values):
    """An array of the given values. As in the runtime (caml_make_array),
    an array whose first element is a float is a float array."""
    if not values:
        return EMPTY_ARRAY
    if type(values[0]) is float:
        return Block(DOUBLE_ARRAY_TAG, values)
    return Block(0, values)


# -- Exceptions ---------------------------------------------------------------

class OCamlException(Exception):
    """An OCaml exception being raised; `value` is the exception value."""

    def __init__(self, value):
        Exception.__init__(self)
        self.value = value


# Ids of extension constructors, as allocated by caml_fresh_oo_id.
next_oo_id = 0


def fresh_oo_id():
    global next_oo_id
    next_oo_id += 1
    return next_oo_id - 1


def ocaml_string(s):
    """An OCaml string from a Python str (each char standing for a byte)."""
    return bytearray(s.encode("latin-1"))


def exception_slot(name):
    """A new exception slot (see the module docstring)."""
    return Block(OBJECT_TAG, [ocaml_string(name), fresh_oo_id()])


# The predefined exceptions, in the order of runtime/caml/fail.h; the
# compiler gives them the ids -1, -2, ... (Symtable.init). Those of all
# the versions: Todo is new in OCaml 5.6 (older sources do not see it,
# unless they define their own Todo, which then hides it).
PREDEFINED_EXCEPTIONS = [
    ("Out_of_memory", 0), ("Sys_error", 1), ("Failure", 1),
    ("Invalid_argument", 1), ("End_of_file", 0), ("Division_by_zero", 0),
    ("Not_found", 0), ("Match_failure", 1), ("Stack_overflow", 0),
    ("Sys_blocked_io", 0), ("Assert_failure", 1),
    ("Undefined_recursive_module", 1), ("Todo", 1),
]
PREDEFINED_SLOTS = {
    name: Block(OBJECT_TAG, [ocaml_string(name), -i - 1])
    for i, (name, _) in enumerate(PREDEFINED_EXCEPTIONS)
}


def predefined_exception(name, *args):
    """An OCamlException for a predefined exception: e.g.
    predefined_exception("Failure", ocaml_string("message")) (see
    prims.failure)."""
    slot = PREDEFINED_SLOTS[name]
    return OCamlException(Block(0, [slot] + list(args)) if args else slot)


def location_exception(name, loc):
    """Match_failure or Assert_failure at `loc` = (file, line, column)."""
    file, line, col = loc
    return predefined_exception(
        name, Block(0, [ocaml_string(file), line, col]))


def format_exception(exn):
    """Format an exception value as the runtime does for uncaught
    exceptions (caml_format_exception in runtime/printexc.c)."""
    if exn.tag != 0:
        return exn.fields[0].decode("latin-1")
    slot = exn.fields[0]
    name = slot.fields[0].decode("latin-1")
    special = slot in (PREDEFINED_SLOTS["Match_failure"],
                       PREDEFINED_SLOTS["Assert_failure"],
                       PREDEFINED_SLOTS["Undefined_recursive_module"])
    if (len(exn.fields) == 2 and type(exn.fields[1]) is Block
            and exn.fields[1].tag == 0 and special):
        args = exn.fields[1].fields
    else:
        args = exn.fields[1:]
    shown = []
    for v in args:
        if type(v) is int:
            shown.append(str(v))
        elif type(v) is bytearray:
            shown.append('"%s"' % v.decode("latin-1"))
        else:
            shown.append("_")
    return "%s(%s)" % (name, ", ".join(shown))


# -- Modules ------------------------------------------------------------------

class Module:
    """A module (structure) value: its components, in a dict with the same
    keys as environment frames (see env.py): "x" for a value, "module M",
    "constructor C", "field f"..."""
    __slots__ = ("vars",)

    def __init__(self, vars):
        self.vars = vars


class Signature:
    """What matters at run time of a module type `sig ... end`: the
    components a module of that type has (coercing a module to it hides the
    others). `vars` maps component keys (as in Module.vars) to: for a
    submodule, its Signature (or FunctorSig, or None if unrestricted); for a
    module type, its Signature; for other components, None.

    Like a Module, a Signature has `vars`, so that paths like `M.S` can be
    looked up in a signature being evaluated."""
    __slots__ = ("vars",)

    def __init__(self, vars):
        self.vars = vars


class FunctorSig:
    """The module type of a functor: signatures of its parameter and its
    result (each possibly None: unrestricted)."""
    __slots__ = ("param", "result")

    def __init__(self, param, result):
        self.param = param
        self.result = result


class Functor:
    """A functor value: parameter name (None for a generative functor),
    signature of the parameter, body (a module expression), environment.
    `body_path` names exceptions defined in the body (e.g. "Foo.F(X)").
    Coercing a functor to a functor type adds signatures by which its
    argument (`arg_sigs`) and result (`result_sigs`) are coerced."""
    __slots__ = ("param", "param_sig", "body", "env", "body_path",
                 "arg_sigs", "result_sigs")

    def __init__(self, param, param_sig, body, env, body_path,
                 arg_sigs=(), result_sigs=()):
        self.param = param
        self.param_sig = param_sig
        self.body = body
        self.env = env
        self.body_path = body_path
        self.arg_sigs = arg_sigs
        self.result_sigs = result_sigs


# -- Functions ----------------------------------------------------------------

# Marks a parameter of a partially applied closure that has no argument yet.
MISSING = object()


class Closure:
    """A function value: its compiled code (compiler.FunCode: parameters
    and body) and the frame it was created in (see compiler.py).

    A partially applied closure also has `filled`: the argument of each
    parameter so far, or MISSING (arguments can come in any order, thanks to
    labels); and `pending`: arguments, as (label, value), that were given
    but are for the function this one returns. As in OCaml, parameters are
    only bound (and default values of optional parameters computed) once
    all of them have an argument."""
    __slots__ = ("code", "frame", "filled", "pending")

    def __init__(self, code, frame, filled=None, pending=None):
        self.code = code
        self.frame = frame
        self.filled = filled
        self.pending = pending


class Prim:
    """A primitive function implemented in Python, possibly partially
    applied: `args` are the arguments received so far."""
    __slots__ = ("name", "arity", "fn", "args")

    def __init__(self, name, arity, fn, args=()):
        self.name = name
        self.arity = arity
        self.fn = fn
        self.args = args


class LocPrim:
    """The value of an `external` with a %loc_ primitive and no
    parameter (__FILE__, __LINE__, __LOC__, __MODULE__, __POS__): it stands
    for the location of each of its uses. `kind` is e.g. "LOC"."""
    __slots__ = ("kind",)

    def __init__(self, kind):
        self.kind = kind


# -- Comparison ---------------------------------------------------------------

UNORDERED = object()


def compare(a, b, total):
    """Polymorphic comparison, as caml_compare (runtime/compare.c): returns
    -1, 0 or 1. When `total` is false (for =, <, ...), comparisons involving
    nan return UNORDERED; when true (for `compare`), nan is equal to itself
    and smaller than any other float.

    Blocks are compared by tag, then size, then fields from left to right.
    Like the runtime, this uses an explicit stack rather than recursion, so
    that comparing long lists does not overflow the Python stack."""
    stack = [(a, b)]
    while stack:
        a, b = stack.pop()
        ta, tb = type(a), type(b)
        if ta is int:
            if tb is int:
                if a != b:
                    return -1 if a < b else 1
                continue
            return -1               # immediate < block
        if tb is int:
            return 1
        if ta is Block and tb is Block:
            if a is b and total:
                continue
            if a.tag != b.tag:
                return -1 if a.tag < b.tag else 1
            if a.tag == OBJECT_TAG:
                # Objects (and exception slots) are compared by their id.
                ia, ib = a.fields[1], b.fields[1]
                if ia != ib:
                    return -1 if ia < ib else 1
                continue
            if len(a.fields) != len(b.fields):
                return -1 if len(a.fields) < len(b.fields) else 1
            # Push the fields so that the first one is compared first.
            stack.extend(zip(reversed(a.fields), reversed(b.fields)))
            continue
        if ta is float and tb is float:
            c = compare_floats(a, b, total)
            if c != 0:
                return c
            continue
        if ta is bytearray and tb is bytearray:
            if a != b:
                return -1 if a < b else 1
            continue
        if ta is tb and ta in (Int32, Int64, Nativeint):
            if a.value != b.value:
                return -1 if a.value < b.value else 1
            continue
        if ta in (Closure, Prim) or tb in (Closure, Prim):
            raise OCamlError("compare: functional value")
        raise OCamlError("compare: unsupported values %r, %r" % (a, b))
    return 0


def compare_floats(a, b, total):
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
