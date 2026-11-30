"""Primitives converting numbers to and from strings (runtime/ints.c,
runtime/floats.c). The formats are those of C's printf, which Python's `%`
operator mostly follows; the differences are handled here."""

import math
import re

from .prims import primitive
from .values import (Int32, Int64, Nativeint, OCamlException, PREDEFINED_SLOTS,
                     Block, ocaml_string, parse_intnat, wrap)


def failure(message):
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Failure"],
                                    ocaml_string(message)]))


# -- Integers --------------------------------------------------------------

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
        n &= (1 << max(bits, 64 if bits == 63 else bits)) - 1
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
    width = int(width or 0)
    if "-" in flags:
        return s.ljust(width)
    return s.rjust(width, "0" if "0" in flags else " ")


@primitive("caml_format_int")
def format_int(fmt, n):
    return format_integer(fmt, n, 63)


@primitive("caml_int32_format")
def int32_format(fmt, n):
    return format_integer(fmt, n.value, 32)


@primitive("caml_int64_format")
def int64_format(fmt, n):
    return format_integer(fmt, n.value, 64)


@primitive("caml_nativeint_format")
def nativeint_format(fmt, n):
    return format_integer(fmt, n.value, 64)


def parse_or_fail(s, bits, message):
    n = parse_intnat(bytes(s).decode("latin-1"), bits)
    if n is None:
        raise failure(message)
    return n


@primitive("caml_int_of_string")
def int_of_string(s):
    return parse_or_fail(s, 63, "int_of_string")


@primitive("caml_int32_of_string")
def int32_of_string(s):
    return Int32(parse_or_fail(s, 32, "Int32.of_string"))


@primitive("caml_int64_of_string")
def int64_of_string(s):
    return Int64(parse_or_fail(s, 64, "Int64.of_string"))


@primitive("caml_nativeint_of_string")
def nativeint_of_string(s):
    return Nativeint(parse_or_fail(s, 64, "Nativeint.of_string"))


# -- Floats ---------------------------------------------------------------

RE_FLOAT_FORMAT = re.compile(r"%([-+ #0]*)(\d*)(?:\.(\d*))?([eEfFgGaA])$")


@primitive("caml_format_float")
def format_float(fmt, x):
    """caml_format_float: C's printf on a double."""
    m = RE_FLOAT_FORMAT.match(bytes(fmt).decode("latin-1"))
    if m is None:
        raise failure("format_float: bad format")
    flags, width, precision, conv = m.groups()
    if math.isnan(x) or math.isinf(x):
        # glibc prints the sign of nans too ("-nan")
        s = "nan" if math.isnan(x) else "inf"
        if math.copysign(1.0, x) < 0:
            s = "-" + s
        elif "+" in flags:
            s = "+" + s
        elif " " in flags:
            s = " " + s
        if conv in "EFGA":
            s = s.upper()
        return ocaml_string(pad(s, flags.replace("0", ""), width))
    if conv in "aA":
        raise failure("format_float: %a is not supported")
    spec = "%" + flags + width
    if precision is not None:
        spec += "." + precision
    return ocaml_string((spec + conv) % x)


RE_DECIMAL_FLOAT = re.compile(
    r"[ \t\n\v\f\r]*[+-]?(\d+\.?\d*([eE][+-]?\d+)?|\.\d+([eE][+-]?\d+)?"
    r"|(?i:inf|infinity|nan))$")
RE_HEX_FLOAT = re.compile(
    r"[ \t\n\v\f\r]*[+-]?0[xX]([0-9a-fA-F]+\.?[0-9a-fA-F]*|\.[0-9a-fA-F]+)"
    r"([pP][+-]?\d+)?$")


@primitive("caml_float_of_string")
def float_of_string(s):
    """caml_float_of_string: underscores are ignored, then the string must
    be a float for C's strtod (leading blanks are allowed, trailing ones
    are not), or a hexadecimal float."""
    text = bytes(s).decode("latin-1").replace("_", "")
    if RE_HEX_FLOAT.match(text):
        t = text.strip()
        if "p" not in t.lower():
            t += "p0"
        return float.fromhex(t)
    if RE_DECIMAL_FLOAT.match(text):
        return float(text)
    raise failure("float_of_string")


@primitive("caml_int64_bits_of_float")
def int64_bits_of_float(x):
    import struct
    return Int64(struct.unpack("<q", struct.pack("<d", x))[0])


@primitive("caml_int64_float_of_bits")
def int64_float_of_bits(n):
    import struct
    return struct.unpack("<d", struct.pack("<q", n.value))[0]


@primitive("caml_int32_bits_of_float")
def int32_bits_of_float(x):
    import struct
    return Int32(struct.unpack("<i", struct.pack("<f", x))[0])


@primitive("caml_int32_float_of_bits")
def int32_float_of_bits(n):
    import struct
    return struct.unpack("<f", struct.pack("<i", n.value))[0]


def float_to_int(x, bits):
    """C's conversion of a double to an integer type (truncation); out of
    range values give an unspecified result, here the wrapped value."""
    if math.isnan(x) or math.isinf(x):
        return wrap(-(1 << (bits - 1)), bits) if bits != 63 else 0
    return wrap(int(x), bits)


for _cls, _name in ((Int32, "int32"), (Int64, "int64"),
                    (Nativeint, "nativeint")):
    primitive("caml_%s_of_float" % _name, 1)(
        lambda x, cls=_cls: cls(float_to_int(x, cls.BITS)))
    primitive("caml_%s_to_float" % _name, 1)(lambda n: float(n.value))


@primitive("caml_hexstring_of_float")
def hexstring_of_float(x, prec, style):
    """A direct port of caml_hexstring_of_float (runtime/floats.c): %h."""
    import struct
    bits = struct.unpack("<Q", struct.pack("<d", x))[0]
    sign, exp, m = bits >> 63, (bits >> 52) & 0x7FF, bits & ((1 << 52) - 1)
    out = "-" if sign else {43: "+", 32: " "}.get(style, "")
    if exp == 0x7FF:
        return ocaml_string(out + ("infinity" if m == 0 else "nan"))
    out += "0x"
    if exp == 0:
        if m != 0:
            exp = -1022                         # denormal
    else:
        exp -= 1023
        m |= 1 << 52
    if 0 <= prec < 13:
        # round the mantissa to prec digits, to nearest, ties to even
        unit = 1 << (52 - prec * 4)
        half, mask = unit >> 1, unit - 1
        frac = m & mask
        m &= ~mask
        if frac > half or (frac == half and m & unit):
            m += unit
    digits = "0123456789abcdef"
    out += digits[m >> 52]
    m = (m << 4) & ((1 << 56) - 1)
    if (prec > 0) if prec >= 0 else m != 0:
        out += "."
        while (prec > 0) if prec >= 0 else m != 0:
            out += digits[m >> 52]
            m = (m << 4) & ((1 << 56) - 1)
            prec -= 1
    return ocaml_string("%sp%+d" % (out, exp))
