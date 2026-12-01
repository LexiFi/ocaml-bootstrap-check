"""runtime/array.c: arrays (Blocks of tag 0) and float arrays (tag 254;
the empty array is EMPTY_ARRAY)."""

from ..prims import alias, invalid_argument, primitive
from ..values import DOUBLE_ARRAY_TAG, EMPTY_ARRAY, Block, make_array


def check_index(a, i):
    if not 0 <= i < len(a.fields):
        raise invalid_argument("index out of bounds")


@primitive
def caml_array_get(a, i):
    check_index(a, i)
    return a.fields[i]


@primitive
def caml_array_set(a, i, v):
    check_index(a, i)
    a.fields[i] = v
    return 0


alias("caml_floatarray_get", caml_array_get)
alias("caml_floatarray_set", caml_array_set)


@primitive
def caml_floatarray_unsafe_get(a, i):
    return a.fields[i]


@primitive
def caml_floatarray_unsafe_set(a, i, v):
    a.fields[i] = v
    return 0


@primitive
def caml_make_vect(n, v):
    """Array.make"""
    if n < 0:
        raise invalid_argument("Array.make")
    return make_array([v] * n)


alias("caml_array_make", caml_make_vect)


@primitive
def caml_uniform_array_make(n, v):
    """An array that is never a float array (OCaml >= 5.6: Atomic.Array)"""
    if n < 0:
        raise invalid_argument("Array.make")
    return Block(0, [v] * n) if n else EMPTY_ARRAY


@primitive
def caml_floatarray_create(n):
    return Block(DOUBLE_ARRAY_TAG, [0.0] * n) if n else EMPTY_ARRAY


alias("caml_make_float_vect", caml_floatarray_create)


@primitive
def caml_floatarray_make(n, v):
    return Block(DOUBLE_ARRAY_TAG, [v] * n) if n else EMPTY_ARRAY


def same_kind(a, values):
    """An array of `values`, of the same kind (float array or not) as the
    array `a`."""
    if not values:
        return EMPTY_ARRAY
    return Block(a.tag if a is not EMPTY_ARRAY else 0, values)


@primitive
def caml_array_sub(a, ofs, length):
    return same_kind(a, a.fields[ofs:ofs + length])


alias("caml_floatarray_sub", caml_array_sub)


@primitive
def caml_array_append(a, b):
    kind = a if a.fields else b
    return same_kind(kind, a.fields + b.fields)


alias("caml_floatarray_append", caml_array_append)


@primitive
def caml_array_concat(arrays):
    values, kind = [], EMPTY_ARRAY
    while arrays != 0:
        a = arrays.fields[0]
        if a.fields:
            kind = a
        values += a.fields
        arrays = arrays.fields[1]
    return same_kind(kind, values)


@primitive
def caml_array_blit(src, srcoff, dst, dstoff, length):
    dst.fields[dstoff:dstoff + length] = src.fields[srcoff:srcoff + length]
    return 0


alias("caml_floatarray_blit", caml_array_blit)


@primitive
def caml_array_fill(a, ofs, length, v):
    a.fields[ofs:ofs + length] = [v] * length
    return 0


alias("caml_floatarray_fill", caml_array_fill)
