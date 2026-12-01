"""runtime/intern.c: input_value (Marshal.from_channel...), a port.
Compressed data can be read (with Python's zstd module): in it, shared
references are absolute object numbers rather than relative."""

import struct

from ..prims import alias, failure, primitive
from ..values import (DOUBLE_ARRAY_TAG, EMPTY_ARRAY, Block, Int32, Int64,
                      Nativeint, predefined_exception)
from .intext import (CODE_BLOCK32, CODE_BLOCK64, CODE_CUSTOM_FIXED,
                     CODE_CUSTOM_LEN, CODE_DOUBLE_ARRAY8_BIG,
                     CODE_DOUBLE_ARRAY8_LITTLE, CODE_DOUBLE_ARRAY32_BIG,
                     CODE_DOUBLE_ARRAY32_LITTLE, CODE_DOUBLE_ARRAY64_BIG,
                     CODE_DOUBLE_ARRAY64_LITTLE, CODE_DOUBLE_BIG,
                     CODE_DOUBLE_LITTLE, CODE_INT8, CODE_INT16, CODE_INT32,
                     CODE_INT64, CODE_SHARED8, CODE_SHARED16, CODE_SHARED32,
                     CODE_SHARED64, CODE_STRING8, CODE_STRING32,
                     CODE_STRING64, MAGIC_BIG, MAGIC_COMPRESSED, MAGIC_SMALL,
                     PREFIX_SMALL_BLOCK, PREFIX_SMALL_INT,
                     PREFIX_SMALL_STRING)
from .io import caml_ml_input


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


@primitive
def caml_input_value_from_bytes(s, ofs):
    hlen, dlen, compressed = header_info(s, ofs)
    return intern(payload(s, ofs, hlen, dlen, compressed), 0, compressed)[0]


@primitive
def caml_marshal_data_size(buf, ofs):
    hlen, dlen, _ = header_info(buf, ofs)
    return hlen - 16 + dlen         # Marshal.header_size is 16


@primitive
def caml_input_value(ch):
    def read_exactly(n):
        buf = bytearray(n)
        got = 0
        while got < n:
            r = caml_ml_input(ch, buf, got, n - got)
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


alias("caml_input_value_to_outside_heap", caml_input_value)
