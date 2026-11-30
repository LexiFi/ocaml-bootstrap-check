"""Marshal: output_value and input_value, a port of runtime/extern.c and
runtime/intern.c. The output must be byte-for-byte that of the runtime
(the compiler writes .cmi and .cmo files with it).

The format: a header (magic number, length of the data, number of objects,
sizes on 32-bit and 64-bit platforms), then the value, depth first, fields
in order. A block, string, float or custom value seen before (same object)
is written as a reference back to it (sharing), unless No_sharing is given.
The Compression flag is ignored when writing, as by a runtime built without
zstd; compressed data can be read (with Python's zstd module), in which
shared references are absolute object numbers rather than relative.
"""

import struct

from .prims import primitive
from .values import (DOUBLE_ARRAY_TAG, EMPTY_ARRAY, FORCING_TAG, FORWARD_TAG,
                     LAZY_TAG, Block, BoxedInt, Int32, Int64, Nativeint,
                     OCamlException, PREDEFINED_SLOTS, ocaml_string,
                     predefined_exception)

MAGIC_SMALL = 0x8495A6BE
MAGIC_BIG = 0x8495A6BF
MAGIC_COMPRESSED = 0x8495A6BD

PREFIX_SMALL_BLOCK = 0x80
PREFIX_SMALL_INT = 0x40
PREFIX_SMALL_STRING = 0x20
CODE_INT8, CODE_INT16, CODE_INT32, CODE_INT64 = 0x0, 0x1, 0x2, 0x3
CODE_SHARED8, CODE_SHARED16, CODE_SHARED32, CODE_SHARED64 = 0x4, 0x5, 0x6, 0x14
CODE_BLOCK32, CODE_BLOCK64 = 0x8, 0x13
CODE_STRING8, CODE_STRING32, CODE_STRING64 = 0x9, 0xA, 0x15
CODE_DOUBLE_BIG, CODE_DOUBLE_LITTLE = 0xB, 0xC
CODE_DOUBLE_ARRAY8_BIG, CODE_DOUBLE_ARRAY8_LITTLE = 0xD, 0xE
CODE_DOUBLE_ARRAY32_BIG, CODE_DOUBLE_ARRAY32_LITTLE = 0xF, 0x7
CODE_DOUBLE_ARRAY64_BIG, CODE_DOUBLE_ARRAY64_LITTLE = 0x16, 0x17
CODE_CUSTOM_LEN, CODE_CUSTOM_FIXED = 0x18, 0x19

NOT_MARKABLE = 3 << 8       # color of the headers written

# Constructors of Marshal.extern_flags (and Compression, in the compiler's
# Compression module)
NO_SHARING, CLOSURES, COMPAT_32, COMPRESSED = 1, 2, 4, 8


def failure(message):
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Failure"],
                                    ocaml_string(message)]))


def invalid_argument(message):
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Invalid_argument"],
                                    ocaml_string(message)]))


# -- Output ---------------------------------------------------------------------

def serialize_custom(v):
    """(identifier, data, size_32, size_64) of a custom value."""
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
    positions = {}              # id of an object -> its number
    keep = []                   # (keeps objects alive, so ids stay unique)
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
            keep.append(obj)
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


@primitive("caml_output_value")
def output_value(ch, v, flags):
    from .prim_io import output
    data = bytearray(extern(v, flag_bits(flags)))
    return output(ch, data, 0, len(data))


@primitive("caml_output_value_to_bytes")
def output_value_to_bytes(v, flags):
    return bytearray(extern(v, flag_bits(flags)))


primitive("caml_output_value_to_string")(output_value_to_bytes)


@primitive("caml_output_value_to_buffer")
def output_value_to_buffer(buf, ofs, length, v, flags):
    data = extern(v, flag_bits(flags))
    if len(data) > length:
        raise failure("Marshal.to_buffer: buffer overflow")
    buf[ofs:ofs + len(data)] = data
    return len(data)


# -- Input -----------------------------------------------------------------------

def read_vlq(data, i):
    n = 0
    while True:
        c = data[i]
        i += 1
        n = (n << 7) | (c & 0x7F)
        if c < 0x80:
            return n, i


def header_info(data, ofs):
    """(header length, data length, compressed?) of the marshalled value
    at `ofs` (the header must be there)."""
    magic = struct.unpack_from(">I", data, ofs)[0]
    if magic == MAGIC_SMALL:
        return 20, struct.unpack_from(">I", data, ofs + 4)[0], False
    if magic == MAGIC_BIG:
        return 32, struct.unpack_from(">Q", data, ofs + 8)[0], False
    if magic == MAGIC_COMPRESSED:
        return data[ofs + 4], read_vlq(data, ofs + 5)[0], True
    raise failure("input_value: bad object")


def payload(data, ofs, hlen, dlen, compressed):
    """The (uncompressed) data of a marshalled value."""
    data = bytes(data[ofs + hlen:ofs + hlen + dlen])
    if compressed:
        import compression.zstd
        data = compression.zstd.decompress(data)
    return bytearray(data)


ATOMS = {0: EMPTY_ARRAY}


def atom(tag):
    if tag not in ATOMS:
        ATOMS[tag] = Block(tag, [])
    return ATOMS[tag]


def intern(data, pos, absolute=False):
    """Read the value whose marshalled data (without header) starts at
    data[pos]. `absolute`: shared references are absolute (compressed
    data)."""
    objects = []

    def read(n):
        nonlocal pos
        chunk = data[pos:pos + n]
        pos += n
        return chunk

    def signed(n):
        return int.from_bytes(read(n), "big", signed=True)

    def unsigned(n):
        return int.from_bytes(read(n), "big")

    def read_custom(ident):
        if ident == b"_i":
            return Int32(signed(4))
        if ident == b"_j":
            return Int64(signed(8))
        if ident == b"_n":
            return Nativeint(signed(4) if read(1)[0] == 1 else signed(8))
        raise failure("input_value: unknown custom block identifier")

    # Each item of the stack: [block, index of the next field to fill]
    result = [None]
    stack = [[result, 0, 1]]      # (list of fields, next index, count)
    while stack:
        top = stack[-1]
        fields, i, count = top
        if i >= count:
            stack.pop()
            continue
        top[1] += 1
        code = data[pos]
        pos += 1
        if code >= PREFIX_SMALL_BLOCK:
            tag, size = code & 0xF, (code >> 4) & 0x7
            v = block_value(tag, size, objects, stack)
        elif code >= PREFIX_SMALL_INT:
            v = code & 0x3F
        elif code >= PREFIX_SMALL_STRING:
            v = bytearray(read(code & 0x1F))
            objects.append(v)
        elif code == CODE_INT8:
            v = signed(1)
        elif code == CODE_INT16:
            v = signed(2)
        elif code == CODE_INT32:
            v = signed(4)
        elif code == CODE_INT64:
            v = signed(8)
        elif code in (CODE_SHARED8, CODE_SHARED16, CODE_SHARED32,
                      CODE_SHARED64):
            n = {CODE_SHARED8: 1, CODE_SHARED16: 2, CODE_SHARED32: 4,
                 CODE_SHARED64: 8}[code]
            d = unsigned(n)
            v = objects[d if absolute else len(objects) - d]
        elif code in (CODE_BLOCK32, CODE_BLOCK64):
            hd = unsigned(4 if code == CODE_BLOCK32 else 8)
            v = block_value(hd & 0xFF, hd >> 10, objects, stack)
        elif code in (CODE_STRING8, CODE_STRING32, CODE_STRING64):
            n = unsigned({CODE_STRING8: 1, CODE_STRING32: 4,
                          CODE_STRING64: 8}[code])
            v = bytearray(read(n))
            objects.append(v)
        elif code in (CODE_DOUBLE_LITTLE, CODE_DOUBLE_BIG):
            v = struct.unpack("<d" if code == CODE_DOUBLE_LITTLE else ">d",
                              read(8))[0]
            objects.append(v)
        elif code in (CODE_DOUBLE_ARRAY8_LITTLE, CODE_DOUBLE_ARRAY8_BIG,
                      CODE_DOUBLE_ARRAY32_LITTLE, CODE_DOUBLE_ARRAY32_BIG,
                      CODE_DOUBLE_ARRAY64_LITTLE, CODE_DOUBLE_ARRAY64_BIG):
            n = unsigned(1 if code in (CODE_DOUBLE_ARRAY8_LITTLE,
                                       CODE_DOUBLE_ARRAY8_BIG)
                         else 4 if code in (CODE_DOUBLE_ARRAY32_LITTLE,
                                            CODE_DOUBLE_ARRAY32_BIG)
                         else 8)
            little = code in (CODE_DOUBLE_ARRAY8_LITTLE,
                              CODE_DOUBLE_ARRAY32_LITTLE,
                              CODE_DOUBLE_ARRAY64_LITTLE)
            floats = struct.unpack(("<" if little else ">") + "%dd" % n,
                                   read(8 * n))
            v = Block(DOUBLE_ARRAY_TAG, list(floats)) if n else EMPTY_ARRAY
            objects.append(v)
        elif code in (CODE_CUSTOM_FIXED, CODE_CUSTOM_LEN):
            end = data.index(b"\0", pos)
            ident = bytes(data[pos:end])
            pos = end + 1
            if code == CODE_CUSTOM_LEN:
                read(12)                    # sizes on 32 and 64 bits
            v = read_custom(ident)
            objects.append(v)
        else:
            raise failure("input_value: ill-formed message")
        fields[i] = v
    return result[0], pos


def block_value(tag, size, objects, stack):
    """A block read from the input: its fields are filled in later."""
    if size == 0:
        return atom(tag)
    v = Block(tag, [None] * size)
    objects.append(v)
    stack.append([v.fields, 0, size])
    return v


@primitive("caml_input_value_from_bytes")
def input_value_from_bytes(s, ofs):
    hlen, dlen, compressed = header_info(s, ofs)
    return intern(payload(s, ofs, hlen, dlen, compressed), 0, compressed)[0]


@primitive("caml_marshal_data_size")
def marshal_data_size(buf, ofs):
    hlen, dlen, _ = header_info(buf, ofs)
    return hlen - 16 + dlen         # Marshal.header_size is 16


@primitive("caml_input_value")
def input_value(ch):
    from .prim_io import input as channel_input
    def read_exactly(n):
        buf = bytearray(n)
        got = 0
        while got < n:
            r = channel_input(ch, buf, got, n - got)
            if r == 0:
                if got == 0:
                    raise predefined_exception("End_of_file")
                raise failure("input_value: truncated object")
            got += r
        return buf
    head = read_exactly(5)
    magic = struct.unpack_from(">I", head, 0)[0]
    if magic == MAGIC_COMPRESSED:
        head += read_exactly(head[4] - 5)
    else:
        head += read_exactly((32 if magic == MAGIC_BIG else 20) - 5)
    hlen, dlen, compressed = header_info(head, 0)
    data = head + read_exactly(dlen)
    return intern(payload(data, 0, hlen, dlen, compressed), 0, compressed)[0]


primitive("caml_input_value_to_outside_heap")(input_value)


# No compression (as a runtime built without zstd)
primitive("caml_zstd_initialize", 1)(lambda _: 0)
