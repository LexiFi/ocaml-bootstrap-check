"""runtime/extern.c: output_value (Marshal.to_channel...), a port. The
output must be byte-for-byte that of the runtime (the compiler writes .cmi
and .cmo files with it). The Compression flag is ignored, as by a runtime
built without zstd."""

import struct

from ..prims import alias, failure, invalid_argument, primitive
from ..values import (DOUBLE_ARRAY_TAG, FORCING_TAG, FORWARD_TAG, LAZY_TAG,
                      Block, BoxedInt, Int32, Int64)
from .intext import (CODE_BLOCK32, CODE_BLOCK64, CODE_CUSTOM_FIXED,
                     CODE_DOUBLE_ARRAY8_LITTLE, CODE_DOUBLE_ARRAY32_LITTLE,
                     CODE_DOUBLE_ARRAY64_LITTLE, CODE_DOUBLE_LITTLE,
                     CODE_INT8, CODE_INT16, CODE_INT32, CODE_INT64,
                     CODE_SHARED8, CODE_SHARED16, CODE_SHARED32,
                     CODE_SHARED64, CODE_STRING8, CODE_STRING32,
                     CODE_STRING64, COMPAT_32, MAGIC_BIG, MAGIC_SMALL,
                     NO_SHARING, NOT_MARKABLE, PREFIX_SMALL_BLOCK,
                     PREFIX_SMALL_INT, PREFIX_SMALL_STRING)
from .io import caml_ml_output


def serialize_custom(v):
    """(identifier, data, size_32, size_64) of a custom value (see
    runtime/ints.c: the identifiers are those of the custom operations of
    int32, int64 and nativeint)."""
    if type(v) is Int32:
        return "_i", struct.pack(">i", v.value), 4, 4
    if type(v) is Int64:
        return "_j", struct.pack(">q", v.value), 8, 8
    n = v.value                                         # Nativeint
    if -(1 << 31) <= n < (1 << 31):
        return "_n", b"\x01" + struct.pack(">i", n), 4, 8
    return "_n", b"\x02" + struct.pack(">q", n), 4, 8


def extern(v, flags):
    """The marshalled representation of `v` (header and data)."""
    out = bytearray()
    sharing = not flags & NO_SHARING
    # id of an object -> its number (the objects are those of v, alive,
    # so their ids are unique)
    positions = {}
    obj_counter = 0
    size_32 = size_64 = 0

    def code8(code, n):
        out.append(code)
        out.append(n & 0xFF)

    def code16(code, n):
        out.append(code)
        out.extend((n & 0xFFFF).to_bytes(2, "big"))

    def code32(code, n):
        out.append(code)
        out.extend((n & 0xFFFFFFFF).to_bytes(4, "big"))

    def code64(code, n):
        out.append(code)
        out.extend((n & 0xFFFFFFFFFFFFFFFF).to_bytes(8, "big"))

    def header(size, tag):
        if tag < 16 and size < 8:
            out.append(PREFIX_SMALL_BLOCK + tag + (size << 4))
        else:
            hd = (size << 10) | NOT_MARKABLE | tag
            if hd < 1 << 32:
                code32(CODE_BLOCK32, hd)
            else:
                code64(CODE_BLOCK64, hd)

    def record(obj):
        nonlocal obj_counter
        if sharing:
            positions[id(obj)] = obj_counter
            obj_counter += 1

    stack = [v]                 # values still to write, last first
    while stack:
        v = stack.pop()
        t = type(v)
        if t is int:
            if 0 <= v < 0x40:
                out.append(PREFIX_SMALL_INT + v)
            elif -(1 << 7) <= v < (1 << 7):
                code8(CODE_INT8, v)
            elif -(1 << 15) <= v < (1 << 15):
                code16(CODE_INT16, v)
            elif v < -(1 << 30) or v >= (1 << 30):
                if flags & COMPAT_32:
                    raise failure("output_value: integer cannot be read "
                                  "back on 32-bit platform")
                code64(CODE_INT64, v)
            else:
                code32(CODE_INT32, v)
            continue
        if t is Block and v.tag == FORWARD_TAG:
            f = v.fields[0]
            if not (type(f) is float or type(f) is Block and f.tag in (
                    FORWARD_TAG, LAZY_TAG, FORCING_TAG)):
                stack.append(f)         # short-circuit the forward block
                continue
        if t is Block and not v.fields:
            header(0, v.tag)            # atoms are not shared
            continue
        if sharing and id(v) in positions:
            d = obj_counter - positions[id(v)]
            if d < 0x100:
                code8(CODE_SHARED8, d)
            elif d < 0x10000:
                code16(CODE_SHARED16, d)
            elif d >= 1 << 32:
                code64(CODE_SHARED64, d)
            else:
                code32(CODE_SHARED32, d)
            continue
        if t is bytearray:
            n = len(v)
            if n < 0x20:
                out.append(PREFIX_SMALL_STRING + n)
            elif n < 0x100:
                code8(CODE_STRING8, n)
            elif n < 1 << 32:
                code32(CODE_STRING32, n)
            else:
                code64(CODE_STRING64, n)
            out.extend(v)
            size_32 += 1 + (n + 4) // 4
            size_64 += 1 + (n + 8) // 8
            record(v)
        elif t is float:
            out.append(CODE_DOUBLE_LITTLE)
            out.extend(struct.pack("<d", v))
            size_32 += 1 + 2
            size_64 += 1 + 1
            record(v)
        elif t is Block and v.tag == DOUBLE_ARRAY_TAG:
            n = len(v.fields)
            if n < 0x100:
                code8(CODE_DOUBLE_ARRAY8_LITTLE, n)
            elif n < 1 << 32:
                code32(CODE_DOUBLE_ARRAY32_LITTLE, n)
            else:
                code64(CODE_DOUBLE_ARRAY64_LITTLE, n)
            out.extend(struct.pack("<%dd" % n, *v.fields))
            size_32 += 1 + n * 2
            size_64 += 1 + n
            record(v)
        elif isinstance(v, BoxedInt):
            ident, data, sz_32, sz_64 = serialize_custom(v)
            out.append(CODE_CUSTOM_FIXED)
            out.extend(ident.encode() + b"\0")
            out.extend(data)
            size_32 += 2 + ((sz_32 + 3) >> 2)
            size_64 += 2 + ((sz_64 + 7) >> 3)
            record(v)
        elif t is Block:
            n = len(v.fields)
            header(n, v.tag)
            size_32 += 1 + n
            size_64 += 1 + n
            record(v)
            stack.extend(reversed(v.fields))
        else:
            raise invalid_argument("output_value: functional value")
    if len(out) >= 1 << 32 or size_32 >= 1 << 32 or size_64 >= 1 << 32:
        if flags & COMPAT_32:
            raise failure("output_value: object too big to be read back on "
                          "32-bit platform")
        head = struct.pack(">IIQQQ", MAGIC_BIG, 0, len(out), obj_counter,
                           size_64)
    else:
        head = struct.pack(">IIIII", MAGIC_SMALL, len(out), obj_counter,
                           size_32, size_64)
    return bytes(head) + bytes(out)


def flag_bits(flags):
    """The OCaml list of extern flags, as bits."""
    bits = 0
    while flags != 0:
        bits |= 1 << flags.fields[0]
        flags = flags.fields[1]
    return bits


@primitive
def caml_output_value(ch, v, flags):
    data = bytearray(extern(v, flag_bits(flags)))
    return caml_ml_output(ch, data, 0, len(data))


@primitive
def caml_output_value_to_bytes(v, flags):
    return bytearray(extern(v, flag_bits(flags)))


alias("caml_output_value_to_string", caml_output_value_to_bytes)


@primitive
def caml_output_value_to_buffer(buf, ofs, length, v, flags):
    data = extern(v, flag_bits(flags))
    if len(data) > length:
        raise failure("Marshal.to_buffer: buffer overflow")
    buf[ofs:ofs + len(data)] = data
    return len(data)
