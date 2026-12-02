"""The primitives that the compiler translates itself ("%addint", "%field0",
...: lambda/translprim.ml, then bytecode instructions), as opposed to the
functions of the C runtime (runtime/).

%sequand and %sequor are special-cased by the evaluator when fully applied
(the second argument is evaluated only if needed), and so are %apply and
%revapply (for their evaluation order): see compiler.py.
"""

import math

from . import prims
from .prims import alias, bool_value, check_index, raise_exception
from .runtime import bigarray, domain
from .runtime import ints as runtime_ints, str as runtime_str
from .runtime import sys as runtime_sys
from .runtime.array import caml_array_get, caml_array_set
from .values import (FORCING_TAG, FORWARD_TAG, LAZY_TAG, Block, Int32, Int64,
                     Nativeint, OCamlError, OCamlException, Prim, UNORDERED,
                     compare, predefined_exception, wrap)


# -- Integers -----------------------------------------------------------------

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


def div_by_zero_float(a, b):
    """a / 0.0 (or -0.0) with IEEE semantics (Python raises instead)."""
    if a == 0 or math.isnan(a):
        return math.nan
    negative = (a < 0) != (math.copysign(1.0, b) < 0)
    return -math.inf if negative else math.inf


# -- Comparisons --------------------------------------------------------------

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


# -- Blocks, strings, arrays --------------------------------------------------

def set_field0(block, value):
    block.fields[0] = value
    return 0


def incr(block, delta):
    block.fields[0] = wrap(block.fields[0] + delta)
    return 0


def string_get(s, i):
    check_index(s, i)
    return s[i]


def bytes_set(s, i, c):
    check_index(s, i)
    s[i] = c & 0xFF   # (as C: the low 8 bits of an int; e.g. 5.1's Digest)
    return 0


def bytes_unsafe_set(s, i, c):
    s[i] = c & 0xFF
    return 0


def array_unsafe_set(a, i, v):
    a.fields[i] = v
    return 0


def obj_size(v):
    if type(v) is Block:
        return len(v.fields)
    if type(v) is bytearray:
        return len(v) // 8 + 1          # words, with the padding
    if type(v) is float:
        return 1
    raise OCamlError("Obj.size: unsupported value")


def obj_set_field(b, i, v):
    b.fields[i] = v
    return 0


# -- Lazy values --------------------------------------------------------------

def todo(_):
    """Fun.todo () (%todo, OCaml >= 5.6): raises Todo (file, line) of the
    call. The location is not known here ("-", line 0); the compiler does
    not call it."""
    raise predefined_exception("Todo", Block(0, [bytearray(), 0]))


def lazy_force(v):
    """%lazy_force: as compiled by ocamlc, a forward block gives its value,
    and a lazy block is forced by CamlinternalLazy.force_lazy_block. If
    CamlinternalLazy is not loaded (a program that uses `lazy` without
    naming Lazy: ocamlc links it, but deps.py only sees module names), we
    do what it does: a forced value becomes a Forward block; if forcing
    raises an exception, forcing again raises it again; forcing a value
    during its own forcing raises Undefined."""
    if type(v) is not Block:
        return v
    if v.tag == FORWARD_TAG:
        return v.fields[0]
    if prims.force_lazy_block is not None and \
            v.tag in (LAZY_TAG, FORCING_TAG):
        return prims.apply(prims.force_lazy_block, [v])
    if v.tag == FORCING_TAG:
        raise OCamlException(prims.UNDEFINED_SLOT)
    if v.tag != LAZY_TAG:
        return v
    v.tag = FORCING_TAG
    closure = v.fields[0]
    v.fields[0] = 0
    try:
        result = prims.apply(closure, [0])
    except OCamlException as e:
        exn = e.value
        v.fields[0] = Prim("raise", 1, lambda _: raise_exception(exn))
        v.tag = LAZY_TAG
        raise
    v.fields[0] = result
    v.tag = FORWARD_TAG
    return result


# -- Atomics (one domain: plain operations) -----------------------------------

def atomic_exchange(r, v):
    old, r.fields[0] = r.fields[0], v
    return old


def atomic_cas(r, old, new):
    if physical_equal(r.fields[0], old):
        r.fields[0] = new
        return 1
    return 0


def atomic_fetch_add(r, n):
    old = r.fields[0]
    r.fields[0] = wrap(old + n)
    return old


# [%atomic.loc r.f] is Block(0, [r, index of f])

def check_array_bound(a, i):
    check_index(a.fields, i)
    return 0


def atomic_load_loc(loc):
    block, i = loc.fields
    return block.fields[i]


def atomic_exchange_loc(loc, v):
    block, i = loc.fields
    old, block.fields[i] = block.fields[i], v
    return old


def atomic_cas_loc(loc, old, new):
    block, i = loc.fields
    if physical_equal(block.fields[i], old):
        block.fields[i] = new
        return 1
    return 0


def atomic_fetch_add_loc(loc, n):
    block, i = loc.fields
    old = block.fields[i]
    block.fields[i] = wrap(old + n)
    return old


# -- The table ----------------------------------------------------------------

def constant(value):
    """A primitive giving a constant of the platform (a 64-bit Unix,
    bytecode)."""
    return lambda _: value


# name -> (arity, function): registered as primitives (prims.PRIMITIVES)
# at the end of this module
TRANSLATED = {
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
    "%absfloat": (1, abs),
    "%floatofint": (1, float),
    "%intoffloat": (1, lambda a: wrap(runtime_ints.float_to_int(a, 64))),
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
    # Booleans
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
    "%obj_is_int": (1, lambda v: bool_value(type(v) is int)),
    "%obj_field": (2, lambda b, i: b.fields[i]),
    "%obj_size": (1, obj_size),
    "%obj_set_field": (3, obj_set_field),
    # Arrays
    "%array_length": (1, lambda a: len(a.fields)),
    "%array_safe_get": (2, caml_array_get),
    "%array_safe_set": (3, caml_array_set),
    "%array_unsafe_get": (2, lambda a, i: a.fields[i]),
    "%array_unsafe_set": (3, array_unsafe_set),
    "%floatarray_length": (1, lambda a: len(a.fields)),
    "%floatarray_safe_get": (2, caml_array_get),
    "%floatarray_safe_set": (3, caml_array_set),
    "%floatarray_unsafe_get": (2, lambda a, i: a.fields[i]),
    "%floatarray_unsafe_set": (3, array_unsafe_set),
    # Strings and bytes
    "%string_length": (1, len),
    "%string_safe_get": (2, string_get),
    "%string_unsafe_get": (2, lambda s, i: s[i]),
    "%bytes_length": (1, len),
    "%bytes_safe_get": (2, string_get),
    "%bytes_safe_set": (3, bytes_set),
    "%bytes_unsafe_get": (2, lambda s, i: s[i]),
    "%bytes_unsafe_set": (3, bytes_unsafe_set),
    "%bytes_to_string": (1, lambda b: b),           # no copy, as in OCaml
    "%bytes_of_string": (1, lambda s: s),
    # Binary access to strings and bytes (little-endian, as on x86)
    "%caml_string_get16": (2, runtime_str.caml_string_get16),
    "%caml_string_get16u": (2, runtime_str.caml_string_get16),
    "%caml_string_get32": (2, runtime_str.caml_string_get32),
    "%caml_string_get32u": (2, runtime_str.caml_string_get32),
    "%caml_string_get64": (2, runtime_str.caml_string_get64),
    "%caml_string_get64u": (2, runtime_str.caml_string_get64),
    "%caml_bytes_get16": (2, runtime_str.caml_string_get16),
    "%caml_bytes_get16u": (2, runtime_str.caml_string_get16),
    "%caml_bytes_get32": (2, runtime_str.caml_string_get32),
    "%caml_bytes_get32u": (2, runtime_str.caml_string_get32),
    "%caml_bytes_get64": (2, runtime_str.caml_string_get64),
    "%caml_bytes_get64u": (2, runtime_str.caml_string_get64),
    "%caml_bytes_set16": (3, runtime_str.caml_bytes_set16),
    "%caml_bytes_set16u": (3, runtime_str.caml_bytes_set16),
    "%caml_bytes_set32": (3, runtime_str.caml_bytes_set32),
    "%caml_bytes_set32u": (3, runtime_str.caml_bytes_set32),
    "%caml_bytes_set64": (3, runtime_str.caml_bytes_set64),
    "%caml_bytes_set64u": (3, runtime_str.caml_bytes_set64),
    "%bswap16": (1, lambda n: ((n & 0xFF) << 8) | ((n >> 8) & 0xFF)),
    "%bswap_int32": (1, lambda n: Int32(int.from_bytes(
        (n.value & 0xFFFFFFFF).to_bytes(4, "little"), "big"))),
    "%bswap_int64": (1, lambda n: Int64(int.from_bytes(
        (n.value & ((1 << 64) - 1)).to_bytes(8, "little"), "big"))),
    "%bswap_native": (1, lambda n: Nativeint(int.from_bytes(
        (n.value & ((1 << 64) - 1)).to_bytes(8, "little"), "big"))),
    # Bigarrays
    "%caml_ba_ref_1": (2, bigarray.get_element), "%caml_ba_unsafe_ref_1": (2, bigarray.get_element),
    "%caml_ba_ref_2": (3, bigarray.get_element), "%caml_ba_unsafe_ref_2": (3, bigarray.get_element),
    "%caml_ba_ref_3": (4, bigarray.get_element), "%caml_ba_unsafe_ref_3": (4, bigarray.get_element),
    "%caml_ba_set_1": (3, bigarray.set_element), "%caml_ba_unsafe_set_1": (3, bigarray.set_element),
    "%caml_ba_set_2": (4, bigarray.set_element), "%caml_ba_unsafe_set_2": (4, bigarray.set_element),
    "%caml_ba_set_3": (5, bigarray.set_element), "%caml_ba_unsafe_set_3": (5, bigarray.set_element),
    "%caml_ba_dim_1": (1, lambda ba: ba.dims[0]),
    "%caml_ba_dim_2": (1, lambda ba: ba.dims[1]),
    "%caml_ba_dim_3": (1, lambda ba: ba.dims[2]),
    # Lazy values
    "%lazy_force": (1, lazy_force),
    # Exceptions
    "%raise": (1, raise_exception),
    "%todo": (1, todo),
    "%reraise": (1, raise_exception),
    "%raise_notrace": (1, raise_exception),
    "%raise_with_backtrace": (2, lambda exn, bt: raise_exception(exn)),
    # Application
    "%apply": (2, lambda f, x: prims.apply(f, [x])),
    "%revapply": (2, lambda x, f: prims.apply(f, [x])),
    # Atomics, domains
    "%atomic_load": (1, lambda r: r.fields[0]),
    "%atomic_exchange": (2, atomic_exchange),
    "%atomic_cas": (3, atomic_cas),
    "%atomic_fetch_add": (2, atomic_fetch_add),
    "%atomic_load_loc": (1, atomic_load_loc),
    "%atomic_exchange_loc": (2, atomic_exchange_loc),
    "%atomic_cas_loc": (3, atomic_cas_loc),
    "%atomic_fetch_add_loc": (2, atomic_fetch_add_loc),
    # (OCaml >= 5.6: Atomic.Array; the location of a.(i))
    "%atomic_unsafe_index": (2, lambda a, i: Block(0, [a, i])),
    "%check_array_bound": (2, check_array_bound),
    "%dls_get": (1, lambda _: domain.dls_state[0]),
    "%poll": (1, lambda _: 0),
    # The system (see runtime/sys.py)
    "%sys_argv": (1, runtime_sys.caml_sys_argv),
    "%standard_library_default": (
        1, runtime_sys.caml_sys_const_standard_library_default),
    "%word_size": (1, constant(64)),
    "%int_size": (1, constant(63)),
    "%max_wosize": (1, constant((1 << 54) - 1)),
    "%big_endian": (1, constant(0)),
    "%ostype_unix": (1, constant(1)),
    "%ostype_win32": (1, constant(0)),
    "%ostype_cygwin": (1, constant(0)),
    "%backend_type": (1, constant(1)),              # Bytecode
    # Misc
    "%identity": (1, lambda a: a),
    "%opaque": (1, lambda a: a),
    "%ignore": (1, lambda a: 0),
}


# -- int32, int64, nativeint: %int32_add, %int64_of_int32... ------------------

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
    TRANSLATED.update(boxed_int_primitives("%" + _name + "_", _cls))
    for _other, _other_cls in BOXED_INT_TYPES:
        if _other != _name:
            # e.g. %int64_of_int32, %int64_to_int32
            TRANSLATED["%%%s_of_%s" % (_name, _other)] = (
                1, lambda a, cls=_cls: cls(a.value))
            TRANSLATED["%%%s_to_%s" % (_name, _other)] = (
                1, lambda a, cls=_other_cls: cls(a.value))

# Conversions with floats: %int64_of_float... (OCaml >= 5.6; before, the
# C primitives caml_int64_of_float...)
for _name, _ in BOXED_INT_TYPES:
    for _conversion in ("of_float", "to_float"):
        TRANSLATED["%%%s_%s" % (_name, _conversion)] = (1, getattr(
            runtime_ints, "caml_%s_%s" % (_name, _conversion)))

for _name, (_arity, _fn) in TRANSLATED.items():
    alias(_name, _fn, _arity)
