"""runtime/str.c: strings and bytes (bytearrays)."""

from ..prims import alias, bool_value, invalid_argument, primitive
from ..values import Int32, Int64


@primitive
def caml_create_bytes(n):
    if n < 0:
        raise invalid_argument("Bytes.create")
    return bytearray(n)


@primitive
def caml_blit_bytes(src, srcoff, dst, dstoff, length):
    dst[dstoff:dstoff + length] = src[srcoff:srcoff + length]
    return 0


alias("caml_blit_string", caml_blit_bytes)


@primitive
def caml_fill_bytes(s, ofs, length, c):
    s[ofs:ofs + length] = bytes([c]) * length
    return 0


# -- Comparisons --------------------------------------------------------------

@primitive
def caml_string_equal(a, b):
    return bool_value(a == b)


@primitive
def caml_string_notequal(a, b):
    return bool_value(a != b)


@primitive
def caml_string_compare(a, b):
    return -1 if a < b else (1 if a > b else 0)


@primitive
def caml_string_lessthan(a, b):
    return bool_value(a < b)


@primitive
def caml_string_lessequal(a, b):
    return bool_value(a <= b)


@primitive
def caml_string_greaterthan(a, b):
    return bool_value(a > b)


@primitive
def caml_string_greaterequal(a, b):
    return bool_value(a >= b)


alias("caml_bytes_equal", caml_string_equal)
alias("caml_bytes_notequal", caml_string_notequal)
alias("caml_bytes_compare", caml_string_compare)
alias("caml_bytes_lessthan", caml_string_lessthan)
alias("caml_bytes_lessequal", caml_string_lessequal)
alias("caml_bytes_greaterthan", caml_string_greaterthan)
alias("caml_bytes_greaterequal", caml_string_greaterequal)


# -- Binary access (little-endian, as on x86) ---------------------------------

def binary_access(size, box):
    """The functions reading and writing integers of `size` bytes in a
    string or bytes (as Int32 or Int64 if `box` is given, else as an
    int), checking bounds. Also for the %caml_bytes_get16... primitives
    (translprim.py)."""
    def get(s, i):
        if not 0 <= i <= len(s) - size:
            raise invalid_argument("index out of bounds")
        n = int.from_bytes(s[i:i + size], "little", signed=box is not None)
        return n if box is None else box(n)

    def set_(s, i, v):
        if not 0 <= i <= len(s) - size:
            raise invalid_argument("index out of bounds")
        n = v if box is None else v.value
        s[i:i + size] = (n & ((1 << (8 * size)) - 1)).to_bytes(size, "little")
        return 0
    return get, set_


_get16, _set16 = binary_access(2, None)
_get32, _set32 = binary_access(4, Int32)
_get64, _set64 = binary_access(8, Int64)


@primitive
def caml_string_get16(s, i):
    return _get16(s, i)


@primitive
def caml_string_get32(s, i):
    return _get32(s, i)


@primitive
def caml_string_get64(s, i):
    return _get64(s, i)


alias("caml_bytes_get16", caml_string_get16)
alias("caml_bytes_get32", caml_string_get32)
alias("caml_bytes_get64", caml_string_get64)


@primitive
def caml_bytes_set16(s, i, v):
    return _set16(s, i, v)


@primitive
def caml_bytes_set32(s, i, v):
    return _set32(s, i, v)


@primitive
def caml_bytes_set64(s, i, v):
    return _set64(s, i, v)
