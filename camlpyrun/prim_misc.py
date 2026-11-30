"""Other primitives: Obj, lazy values, atomics, domains, named values,
floats, strings and bytes, arrays."""

import math

from . import prims
from .prims import primitive
from .values import (DOUBLE_ARRAY_TAG, EMPTY_ARRAY, FORCING_TAG, FORWARD_TAG,
                     LAZY_TAG, Block, BoxedInt, Closure, Functor, Int32, Int64,
                     Module, Nativeint, Prim,
                     make_array, wrap)


def bool_value(b):
    return 1 if b else 0


# -- Obj ----------------------------------------------------------------------

INT_TAG = 1000
CLOSURE_TAG = 247
STRING_TAG = 252
DOUBLE_TAG = 253
CUSTOM_TAG = 255


def tag_of(v):
    """The tag of the value `v`, as Obj.tag would return it."""
    t = type(v)
    if t is int:
        return INT_TAG
    if t is Block:
        return v.tag
    if t is bytearray:
        return STRING_TAG
    if t is float:
        return DOUBLE_TAG
    if t in (Closure, Prim):
        return CLOSURE_TAG
    if isinstance(v, BoxedInt):
        return CUSTOM_TAG
    if t in (Module, Functor):
        return 0
    raise prims.OCamlError("Obj.tag: unknown value %r" % (v,))


primitive("caml_obj_tag")(tag_of)
primitive("%obj_is_int", 1)(lambda v: bool_value(type(v) is int))
primitive("%obj_field", 2)(lambda b, i: b.fields[i])
primitive("caml_obj_raw_field", 2)(lambda b, i: b.fields[i])


@primitive("%obj_size")
def obj_size(v):
    if type(v) is Block:
        return len(v.fields)
    if type(v) is bytearray:
        return len(v) // 8 + 1          # words, with the padding
    if type(v) is float:
        return 1
    raise prims.OCamlError("Obj.size: unsupported value")


@primitive("%obj_set_field")
def obj_set_field(b, i, v):
    b.fields[i] = v
    return 0


@primitive("caml_obj_block")
def obj_block(tag, size):
    if tag == DOUBLE_ARRAY_TAG:
        return Block(tag, [0.0] * size)
    return Block(tag, [0] * size)


@primitive("caml_obj_with_tag")
def obj_with_tag(tag, v):
    return Block(tag, list(v.fields))


@primitive("caml_obj_dup")
def obj_dup(v):
    if type(v) is Block:
        return EMPTY_ARRAY if v is EMPTY_ARRAY else Block(v.tag, list(v.fields))
    if type(v) is bytearray:
        return bytearray(v)
    return v


@primitive("caml_obj_make_forward")
def obj_make_forward(b, v):
    b.tag = FORWARD_TAG
    b.fields = [v]
    return 0


# -- Lazy values (CamlinternalLazy) -------------------------------------------

@primitive("caml_lazy_update_to_forcing")
def lazy_update_to_forcing(v):
    if type(v) is Block and v.tag == LAZY_TAG:
        v.tag = FORCING_TAG
        return 0
    return 1


@primitive("caml_lazy_reset_to_lazy")
def lazy_reset_to_lazy(v):
    v.tag = LAZY_TAG
    return 0


@primitive("caml_lazy_update_to_forward")
def lazy_update_to_forward(v):
    v.tag = FORWARD_TAG
    return 0


# -- Atomics, domains, mutexes ------------------------------------------------
#
# There is only one domain and one thread: atomic operations are plain
# operations, mutexes always succeed.

primitive("caml_atomic_make_contended", 1)(lambda v: Block(0, [v]))
primitive("caml_atomic_make", 1)(lambda v: Block(0, [v]))
primitive("%atomic_load", 1)(lambda r: r.fields[0])


@primitive("%atomic_exchange")
def atomic_exchange(r, v):
    old, r.fields[0] = r.fields[0], v
    return old


@primitive("%atomic_cas")
def atomic_cas(r, old, new):
    if prims.physical_equal(r.fields[0], old):
        r.fields[0] = new
        return 1
    return 0


@primitive("%atomic_fetch_add")
def atomic_fetch_add(r, n):
    old = r.fields[0]
    r.fields[0] = wrap(old + n)
    return old


# [%atomic.loc r.f] is Block(0, [r, index of f])

@primitive("%atomic_load_loc")
def atomic_load_loc(loc):
    block, i = loc.fields
    return block.fields[i]


@primitive("%atomic_exchange_loc")
def atomic_exchange_loc(loc, v):
    block, i = loc.fields
    old, block.fields[i] = block.fields[i], v
    return old


@primitive("%atomic_cas_loc")
def atomic_cas_loc(loc, old, new):
    block, i = loc.fields
    if prims.physical_equal(block.fields[i], old):
        block.fields[i] = new
        return 1
    return 0


@primitive("%atomic_fetch_add_loc")
def atomic_fetch_add_loc(loc, n):
    block, i = loc.fields
    old = block.fields[i]
    block.fields[i] = wrap(old + n)
    return old


dls_state = [EMPTY_ARRAY]


@primitive("%dls_get")
def dls_get(_):
    return dls_state[0]


@primitive("caml_domain_dls_set")
def domain_dls_set(state):
    dls_state[0] = state
    return 0


@primitive("caml_domain_dls_compare_and_set")
def domain_dls_compare_and_set(old, new):
    if dls_state[0] is old:
        dls_state[0] = new
        return 1
    return 0


primitive("caml_ml_domain_id", 1)(lambda _: 0)
primitive("caml_ml_domain_index", 1)(lambda _: 0)
primitive("caml_recommended_domain_count", 1)(lambda _: 1)
primitive("caml_ml_domain_cpu_relax", 1)(lambda _: 0)
primitive("caml_domain_spawn", 2)(lambda f, term: (_ for _ in ()).throw(
    prims.OCamlError("domains are not supported")))
primitive("caml_ml_mutex_new", 1)(lambda _: Block(0, [0]))
primitive("caml_ml_mutex_lock", 1)(lambda m: 0)
primitive("caml_ml_mutex_unlock", 1)(lambda m: 0)
primitive("caml_ml_mutex_try_lock", 1)(lambda m: 1)
primitive("caml_ml_condition_new", 1)(lambda _: Block(0, [0]))
primitive("caml_ml_condition_signal", 1)(lambda c: 0)
primitive("caml_ml_condition_broadcast", 1)(lambda c: 0)
primitive("%poll", 1)(lambda _: 0)

# -- Named values and callbacks -------------------------------------------------

named_values = {}


@primitive("caml_register_named_value")
def register_named_value(name, v):
    named_values[bytes(name).decode("latin-1")] = v
    return 0


# -- Floats -----------------------------------------------------------------------

def c_math(f):
    """A C math function: out-of-domain arguments give nan, overflows inf,
    instead of Python exceptions."""
    def call(*args):
        try:
            return f(*args)
        except ValueError:
            return math.nan
        except OverflowError:
            return math.inf
    return call


for _name, _f in [
        ("exp", math.exp), ("expm1", math.expm1), ("acos", math.acos),
        ("asin", math.asin), ("atan", math.atan), ("cos", math.cos),
        ("cosh", math.cosh), ("acosh", math.acosh), ("log", math.log),
        ("log10", math.log10), ("log1p", math.log1p), ("sin", math.sin),
        ("sinh", math.sinh), ("asinh", math.asinh), ("sqrt", math.sqrt),
        ("tan", math.tan), ("tanh", math.tanh), ("atanh", math.atanh),
        ("ceil", lambda x: float(math.ceil(x)) if math.isfinite(x) else x),
        ("floor", lambda x: float(math.floor(x)) if math.isfinite(x) else x),
        ("trunc", lambda x: float(math.trunc(x)) if math.isfinite(x) else x),
        ("exp2", lambda x: 2.0 ** x), ("log2", math.log2),
        ("cbrt", lambda x: math.copysign(abs(x) ** (1 / 3), x)),
        ("erf", math.erf), ("erfc", math.erfc)]:
    primitive("caml_%s_float" % _name, 1)(c_math(_f))


@primitive("caml_power_float")
def power_float(x, y):
    try:
        return math.pow(x, y)
    except ZeroDivisionError:
        return math.inf
    except ValueError:
        if x == 0.0 and y < 0:
            return math.copysign(math.inf, x) if y == int(y) and \
                int(y) % 2 else math.inf
        return math.nan
    except OverflowError:
        return math.inf


primitive("caml_atan2_float", 2)(c_math(math.atan2))
primitive("caml_hypot_float", 2)(c_math(math.hypot))
primitive("caml_fmod_float", 2)(c_math(math.fmod))
primitive("caml_copysign_float", 2)(math.copysign)
primitive("caml_ldexp_float", 2)(c_math(math.ldexp))
primitive("caml_nextafter_float", 2)(math.nextafter)
primitive("caml_signbit_float", 1)(
    lambda x: bool_value(math.copysign(1.0, x) < 0))
primitive("%absfloat", 1)(abs)


@primitive("caml_frexp_float")
def frexp_float(x):
    m, e = math.frexp(x)
    return Block(0, [m, e])


@primitive("caml_modf_float")
def modf_float(x):
    f, i = math.modf(x)
    return Block(0, [f, i])


@primitive("caml_round_float")
def round_float(x):
    """C's round: halfway cases away from zero."""
    if not math.isfinite(x):
        return x
    return math.copysign(math.floor(abs(x) + 0.5), x)


@primitive("caml_classify_float")
def classify_float(x):
    # FP_normal | FP_subnormal | FP_zero | FP_infinite | FP_nan
    if math.isnan(x):
        return 4
    if math.isinf(x):
        return 3
    if x == 0.0:
        return 2
    return 1 if abs(x) < 2.2250738585072014e-308 else 0


@primitive("caml_float_compare")
def float_compare(a, b):
    from .values import compare
    return compare(a, b, True)


# -- Strings and bytes --------------------------------------------------------

@primitive("caml_blit_bytes")
def blit_bytes(src, srcoff, dst, dstoff, length):
    dst[dstoff:dstoff + length] = src[srcoff:srcoff + length]
    return 0


primitive("caml_blit_string")(blit_bytes)


@primitive("caml_fill_bytes")
def fill_bytes(s, ofs, length, c):
    s[ofs:ofs + length] = bytes([c]) * length
    return 0


for _prefix in ("caml_string_", "caml_bytes_"):
    primitive(_prefix + "equal", 2)(lambda a, b: bool_value(a == b))
    primitive(_prefix + "notequal", 2)(lambda a, b: bool_value(a != b))
    primitive(_prefix + "compare", 2)(
        lambda a, b: -1 if a < b else (1 if a > b else 0))
    primitive(_prefix + "lessthan", 2)(lambda a, b: bool_value(a < b))
    primitive(_prefix + "lessequal", 2)(lambda a, b: bool_value(a <= b))
    primitive(_prefix + "greaterthan", 2)(lambda a, b: bool_value(a > b))
    primitive(_prefix + "greaterequal", 2)(lambda a, b: bool_value(a >= b))

primitive("%bytes_to_string", 1)(lambda b: b)       # no copy, as in OCaml
primitive("%bytes_of_string", 1)(lambda s: s)
primitive("%string_unsafe_get", 2)(lambda s, i: s[i])
primitive("%bytes_unsafe_get", 2)(lambda s, i: s[i])


@primitive("%bytes_unsafe_set")
def bytes_unsafe_set(s, i, c):
    s[i] = c & 0xFF
    return 0


# -- Arrays -----------------------------------------------------------------------

primitive("%array_unsafe_get", 2)(lambda a, i: a.fields[i])


@primitive("%array_unsafe_set")
def array_unsafe_set(a, i, v):
    a.fields[i] = v
    return 0


def same_kind(a, values):
    """An array of `values`, of the same kind (float array or not) as the
    array `a`."""
    if not values:
        return EMPTY_ARRAY
    return Block(a.tag if a is not EMPTY_ARRAY else 0, values)


@primitive("caml_array_sub")
def array_sub(a, ofs, length):
    return same_kind(a, a.fields[ofs:ofs + length])


@primitive("caml_array_append")
def array_append(a, b):
    kind = a if a.fields else b
    return same_kind(kind, a.fields + b.fields)


@primitive("caml_array_concat")
def array_concat(arrays):
    values, kind = [], EMPTY_ARRAY
    while arrays != 0:
        a = arrays.fields[0]
        if a.fields:
            kind = a
        values += a.fields
        arrays = arrays.fields[1]
    return same_kind(kind, values)


@primitive("caml_array_blit")
def array_blit(src, srcoff, dst, dstoff, length):
    dst.fields[dstoff:dstoff + length] = src.fields[srcoff:srcoff + length]
    return 0


@primitive("caml_array_fill")
def array_fill(a, ofs, length, v):
    a.fields[ofs:ofs + length] = [v] * length
    return 0


@primitive("caml_floatarray_create")
def floatarray_create(n):
    return Block(DOUBLE_ARRAY_TAG, [0.0] * n) if n else EMPTY_ARRAY


primitive("caml_make_float_vect")(floatarray_create)
primitive("%floatarray_length", 1)(lambda a: len(a.fields))
primitive("%floatarray_unsafe_get", 2)(lambda a, i: a.fields[i])
primitive("%floatarray_unsafe_set", 3)(array_unsafe_set)
primitive("%floatarray_safe_get", 2)(prims.array_get)
primitive("%floatarray_safe_set", 3)(prims.array_set)
primitive("caml_floatarray_get", 2)(prims.array_get)
primitive("caml_floatarray_set", 3)(prims.array_set)
primitive("caml_floatarray_unsafe_get", 2)(lambda a, i: a.fields[i])
primitive("caml_floatarray_unsafe_set", 3)(array_unsafe_set)
primitive("caml_floatarray_blit", 5)(array_blit)
primitive("caml_floatarray_sub", 3)(array_sub)
primitive("caml_floatarray_append", 2)(array_append)
primitive("caml_floatarray_fill", 4)(array_fill)
primitive("caml_floatarray_make", 2)(
    lambda n, v: Block(DOUBLE_ARRAY_TAG, [v] * n) if n else EMPTY_ARRAY)
primitive("caml_array_make", 2)(prims.make_vect)
primitive("caml_array_get", 2)(prims.array_get)
primitive("caml_array_set", 3)(prims.array_set)


@primitive("caml_array_of_list")
def array_of_list(l):
    values = []
    while l != 0:
        values.append(l.fields[0])
        l = l.fields[1]
    return make_array(values)


# -- Backtraces ---------------------------------------------------------------
#
# Backtraces are not recorded (as if OCAMLRUNPARAM=b were never set).

primitive("caml_record_backtrace", 1)(lambda b: 0)
primitive("caml_backtrace_status", 1)(lambda _: 0)
primitive("caml_get_exception_raw_backtrace", 1)(lambda _: EMPTY_ARRAY)
primitive("caml_get_current_callstack", 1)(lambda n: EMPTY_ARRAY)
primitive("caml_convert_raw_backtrace", 1)(lambda bt: EMPTY_ARRAY)
primitive("caml_raw_backtrace_length", 1)(lambda bt: 0)
primitive("caml_raw_backtrace_next_slot", 1)(lambda slot: 0)
primitive("caml_restore_raw_backtrace", 2)(lambda exn, bt: 0)
primitive("caml_ml_debug_info_status", 1)(lambda _: 0)


# -- Binary access to strings and bytes (little-endian, as on x86) ------------

def make_binary_access(size, signed_box):
    def get(s, i):
        if not 0 <= i <= len(s) - size:
            raise prims.invalid_argument("index out of bounds")
        n = int.from_bytes(s[i:i + size], "little", signed=signed_box is not None)
        return n if signed_box is None else signed_box(n)

    def set_(s, i, v):
        if not 0 <= i <= len(s) - size:
            raise prims.invalid_argument("index out of bounds")
        n = v if signed_box is None else v.value
        s[i:i + size] = (n & ((1 << (8 * size)) - 1)).to_bytes(size, "little")
        return 0
    return get, set_


for _size, _box in ((2, None), (4, Int32), (8, Int64)):
    _get, _set = make_binary_access(_size, _box)
    _bits = 8 * _size
    for _p in ("%caml_bytes_get", "%caml_string_get", "caml_bytes_get",
               "caml_string_get"):
        primitive("%s%d" % (_p, _bits), 2)(_get)
        primitive("%s%du" % (_p, _bits), 2)(_get)
    for _p in ("%caml_bytes_set", "caml_bytes_set"):
        primitive("%s%d" % (_p, _bits), 3)(_set)
        primitive("%s%du" % (_p, _bits), 3)(_set)

primitive("%bswap16", 1)(lambda n: ((n & 0xFF) << 8) | ((n >> 8) & 0xFF))
primitive("%bswap_int32", 1)(lambda n: Int32(int.from_bytes(
    (n.value & 0xFFFFFFFF).to_bytes(4, "little"), "big")))
primitive("%bswap_int64", 1)(lambda n: Int64(int.from_bytes(
    (n.value & ((1 << 64) - 1)).to_bytes(8, "little"), "big")))
primitive("%bswap_native", 1)(lambda n: Nativeint(int.from_bytes(
    (n.value & ((1 << 64) - 1)).to_bytes(8, "little"), "big")))
