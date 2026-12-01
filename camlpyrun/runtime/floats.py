"""runtime/floats.c: floats (Python floats, which are C doubles)."""

import math
import re
import struct

from ..prims import alias, bool_value, failure, primitive
from ..values import Block, compare, ocaml_string
from .ints import pad


# -- Mathematical functions ------------------------------------------------------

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


def integral(f):
    """ceil, floor, trunc: floats, and infinities and nan unchanged."""
    return lambda x: float(f(x)) if math.isfinite(x) else x


alias("caml_exp_float", c_math(math.exp), 1)
alias("caml_expm1_float", c_math(math.expm1), 1)
alias("caml_exp2_float", c_math(lambda x: 2.0 ** x), 1)
alias("caml_log_float", c_math(math.log), 1)
alias("caml_log10_float", c_math(math.log10), 1)
alias("caml_log1p_float", c_math(math.log1p), 1)
alias("caml_log2_float", c_math(math.log2), 1)
alias("caml_sqrt_float", c_math(math.sqrt), 1)
alias("caml_cbrt_float",
      c_math(lambda x: math.copysign(abs(x) ** (1 / 3), x)), 1)
alias("caml_sin_float", c_math(math.sin), 1)
alias("caml_cos_float", c_math(math.cos), 1)
alias("caml_tan_float", c_math(math.tan), 1)
alias("caml_asin_float", c_math(math.asin), 1)
alias("caml_acos_float", c_math(math.acos), 1)
alias("caml_atan_float", c_math(math.atan), 1)
alias("caml_sinh_float", c_math(math.sinh), 1)
alias("caml_cosh_float", c_math(math.cosh), 1)
alias("caml_tanh_float", c_math(math.tanh), 1)
alias("caml_asinh_float", c_math(math.asinh), 1)
alias("caml_acosh_float", c_math(math.acosh), 1)
alias("caml_atanh_float", c_math(math.atanh), 1)
alias("caml_erf_float", c_math(math.erf), 1)
alias("caml_erfc_float", c_math(math.erfc), 1)
alias("caml_ceil_float", c_math(integral(math.ceil)), 1)
alias("caml_floor_float", c_math(integral(math.floor)), 1)
alias("caml_trunc_float", c_math(integral(math.trunc)), 1)
alias("caml_atan2_float", c_math(math.atan2), 2)
alias("caml_hypot_float", c_math(math.hypot), 2)
alias("caml_fmod_float", c_math(math.fmod), 2)
alias("caml_ldexp_float", c_math(math.ldexp), 2)


@primitive
def caml_power_float(x, y):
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


@primitive
def caml_copysign_float(x, y):
    return math.copysign(x, y)


@primitive
def caml_nextafter_float(x, y):
    return math.nextafter(x, y)


@primitive
def caml_signbit_float(x):
    return bool_value(math.copysign(1.0, x) < 0)


@primitive
def caml_frexp_float(x):
    m, e = math.frexp(x)
    return Block(0, [m, e])


@primitive
def caml_modf_float(x):
    f, i = math.modf(x)
    return Block(0, [f, i])


@primitive
def caml_round_float(x):
    """C's round: halfway cases away from zero."""
    if not math.isfinite(x):
        return x
    return math.copysign(math.floor(abs(x) + 0.5), x)


@primitive
def caml_classify_float(x):
    # FP_normal | FP_subnormal | FP_zero | FP_infinite | FP_nan
    if math.isnan(x):
        return 4
    if math.isinf(x):
        return 3
    if x == 0.0:
        return 2
    return 1 if abs(x) < 2.2250738585072014e-308 else 0


@primitive
def caml_float_compare(a, b):
    return compare(a, b, True)


# -- Floats and strings ------------------------------------------------------------

RE_FLOAT_FORMAT = re.compile(r"%([-+ #0]*)(\d*)(?:\.(\d*))?([eEfFgGaA])$")


@primitive
def caml_format_float(fmt, x):
    """C's printf on a double."""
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


@primitive
def caml_float_of_string(s):
    """Underscores are ignored, then the string must be a float for C's
    strtod (leading blanks are allowed, trailing ones are not), or a
    hexadecimal float."""
    text = bytes(s).decode("latin-1").replace("_", "")
    if RE_HEX_FLOAT.match(text):
        t = text.strip()
        if "p" not in t.lower():
            t += "p0"
        return float.fromhex(t)
    if RE_DECIMAL_FLOAT.match(text):
        return float(text)
    raise failure("float_of_string")


@primitive
def caml_hexstring_of_float(x, prec, style):
    """A direct port of caml_hexstring_of_float: %h."""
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
