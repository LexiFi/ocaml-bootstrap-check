"""runtime/ints.c: integers (int, int32, int64, nativeint) to and from
strings, and conversions. The formats are those of C's printf, which
Python's `%` operator mostly follows; the differences are handled here."""

import math
import re
import struct

from ..prims import failure, primitive
from ..values import Int32, Int64, Nativeint, ocaml_string, parse_intnat, wrap

RE_INT_FORMAT = re.compile(r"%([-+ #0]*)(\d*)(?:\.(\d*))?[lnL]?([diuxXo])$")


def format_integer(fmt, n, bits):
    """Format the integer `n` (of a `bits`-bit type) with a C format such
    as "%d", "%08x", "%-5u" (as caml_format_int and the like). The unsigned
    conversions (u, x, X, o) show the two's complement representation of
    the native integer (64 bits for int, as on a 64-bit platform)."""
    m = RE_INT_FORMAT.match(bytes(fmt).decode("latin-1"))
    if m is None:
        raise failure("format_int: bad format")
    flags, width, precision, conv = m.groups()
    if conv in "uxXo":
        n &= (1 << (64 if bits == 63 else bits)) - 1
    if conv == "u":
        conv = "d"
    if conv == "o" and "#" in flags:
        # C's %#o prefixes 0, Python's 0o
        flags = flags.replace("#", "")
        digits = "%o" % n
        if not digits.startswith("0"):
            digits = "0" + digits
        return ocaml_string(pad(digits, flags, width))
    spec = "%" + flags + width
    if precision is not None:
        spec += "." + precision
    return ocaml_string((spec + conv) % n)


def pad(s, flags, width):
    """Pad `s` to `width` as printf does with these flags (also for
    floats.py)."""
    width = int(width or 0)
    if "-" in flags:
        return s.ljust(width)
    return s.rjust(width, "0" if "0" in flags else " ")


@primitive
def caml_format_int(fmt, n):
    return format_integer(fmt, n, 63)


@primitive
def caml_int32_format(fmt, n):
    return format_integer(fmt, n.value, 32)


@primitive
def caml_int64_format(fmt, n):
    return format_integer(fmt, n.value, 64)


@primitive
def caml_nativeint_format(fmt, n):
    return format_integer(fmt, n.value, 64)


def parse_or_fail(s, bits, message):
    n = parse_intnat(bytes(s).decode("latin-1"), bits)
    if n is None:
        raise failure(message)
    return n


@primitive
def caml_int_of_string(s):
    return parse_or_fail(s, 63, "int_of_string")


@primitive
def caml_int32_of_string(s):
    return Int32(parse_or_fail(s, 32, "Int32.of_string"))


@primitive
def caml_int64_of_string(s):
    return Int64(parse_or_fail(s, 64, "Int64.of_string"))


@primitive
def caml_nativeint_of_string(s):
    return Nativeint(parse_or_fail(s, 64, "Nativeint.of_string"))


# -- Conversions with floats --------------------------------------------------

@primitive
def caml_int64_bits_of_float(x):
    return Int64(struct.unpack("<q", struct.pack("<d", x))[0])


@primitive
def caml_int64_float_of_bits(n):
    return struct.unpack("<d", struct.pack("<q", n.value))[0]


@primitive
def caml_int32_bits_of_float(x):
    return Int32(struct.unpack("<i", struct.pack("<f", x))[0])


@primitive
def caml_int32_float_of_bits(n):
    return struct.unpack("<f", struct.pack("<i", n.value))[0]


def float_to_int(x, bits):
    """C's conversion of a double to a signed integer of `bits` bits:
    truncation toward zero. Out of range (and nan), C leaves the result
    undefined; on x86-64 it is the smallest integer, -2^(bits-1), as here.
    (int_of_float converts to 64 bits, then keeps 63: see %intoffloat.)"""
    smallest = -(1 << (bits - 1))
    if math.isfinite(x) and smallest <= int(x) < -smallest:
        return int(x)
    return smallest


@primitive
def caml_int32_of_float(x):
    return Int32(float_to_int(x, Int32.BITS))


@primitive
def caml_int64_of_float(x):
    return Int64(float_to_int(x, Int64.BITS))


@primitive
def caml_nativeint_of_float(x):
    return Nativeint(float_to_int(x, Nativeint.BITS))


@primitive
def caml_int32_to_float(n):
    return float(n.value)


@primitive
def caml_int64_to_float(n):
    return float(n.value)


@primitive
def caml_nativeint_to_float(n):
    return float(n.value)


# -- Bit counts (OCaml >= 5.6: Int.leading_zeros...) ---------------------------
# On the 64-bit representation, as in C: clz of the tagged value (2n+1),
# ctz of n with the top bit set (63 for 0), popcount of the 63 bits of n.

WORD = (1 << 64) - 1


@primitive
def caml_int_clz(n):
    return 64 - ((2 * n + 1) & WORD).bit_length()


@primitive
def caml_int_ctz(n):
    x = (n & WORD) | (1 << 63)
    return (x & -x).bit_length() - 1


@primitive
def caml_int_popcount(n):
    return ((n << 1) & WORD).bit_count()
