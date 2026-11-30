"""Bigarrays (just enough of runtime/bigarray.c: Random keeps its state in
one), the LXM generator of Random (runtime/prng.c), and digests."""

import hashlib

from .prims import invalid_argument, primitive
from .values import Int32, Int64, Nativeint, wrap

M64 = (1 << 64) - 1

# Constructors of Bigarray.kind, in order.
(FLOAT32, FLOAT64, INT8_SIGNED, INT8_UNSIGNED, INT16_SIGNED, INT16_UNSIGNED,
 INT32, INT64, INT, NATIVEINT, COMPLEX32, COMPLEX64, CHAR, FLOAT16) = range(14)


class Bigarray:
    """A bigarray: kind, layout (0: C, 1: Fortran), dimensions, and its
    elements (as raw numbers, boxed when read according to the kind): a
    bytearray for characters and bytes, a list otherwise. A sub-array shares
    the data of its parent, from `start`."""
    __slots__ = ("kind", "layout", "dims", "data", "start")

    def __init__(self, kind, layout, dims, data=None, start=0):
        self.kind = kind
        self.layout = layout
        self.dims = dims
        self.start = start
        if data is None:
            size = 1
            for d in dims:
                size *= d
            if kind in (CHAR, INT8_UNSIGNED):
                data = bytearray(size)
            else:
                zero = 0.0 if kind in (FLOAT16, FLOAT32, FLOAT64) else 0
                data = [zero] * size
        self.data = data

    def size(self):
        size = 1
        for d in self.dims:
            size *= d
        return size

    def offset(self, indices):
        """The position of an element, checking bounds."""
        pos = 0
        for i, d in zip(indices, self.dims):
            i -= self.layout            # Fortran layout starts at 1
            if not 0 <= i < d:
                raise invalid_argument("index out of bounds")
            pos = pos * d + i
        return self.start + pos

    def get(self, indices):
        v = self.data[self.offset(indices)]
        if self.kind == INT64:
            return Int64(v)
        if self.kind == INT32:
            return Int32(v)
        if self.kind == NATIVEINT:
            return Nativeint(v)
        return v

    def set(self, indices, v):
        if self.kind in (INT32, INT64, NATIVEINT):
            v = v.value
        elif self.kind in (INT8_UNSIGNED, CHAR):
            v &= 0xFF
        elif self.kind == INT8_SIGNED:
            v = wrap(v, 8)
        elif self.kind == INT16_UNSIGNED:
            v &= 0xFFFF
        elif self.kind == INT16_SIGNED:
            v = wrap(v, 16)
        self.data[self.offset(indices)] = v
        return 0


@primitive("caml_ba_create")
def ba_create(kind, layout, dims):
    return Bigarray(kind, layout, list(dims.fields))


for _n in (1, 2, 3):
    for _prefix in ("%caml_ba_", "%caml_ba_unsafe_", "caml_ba_"):
        get_name = _prefix + ("get_%d" if _prefix == "caml_ba_" else
                              "ref_%d") % _n
        set_name = _prefix + "set_%d" % _n
        primitive(get_name, 1 + _n)(lambda ba, *ix: ba.get(ix))
        primitive(set_name, 2 + _n)(lambda ba, *args: ba.set(args[:-1],
                                                               args[-1]))
    primitive("%%caml_ba_dim_%d" % _n, 1)(lambda ba, n=_n: ba.dims[n - 1])
primitive("caml_ba_dim", 2)(lambda ba, i: ba.dims[i])
primitive("caml_ba_num_dims", 1)(lambda ba: len(ba.dims))
primitive("caml_ba_kind", 1)(lambda ba: ba.kind)
primitive("caml_ba_layout", 1)(lambda ba: ba.layout)
primitive("caml_ba_get_generic", 2)(lambda ba, ix: ba.get(ix.fields))
primitive("caml_ba_set_generic", 3)(lambda ba, ix, v: ba.set(ix.fields, v))


@primitive("caml_ba_fill")
def ba_fill(ba, v):
    first = [ba.layout] * len(ba.dims)
    ba.set(first, v)                        # converts v as the kind says
    x = ba.data[ba.offset(first)]
    for i in range(ba.start, ba.start + ba.size()):
        ba.data[i] = x
    return 0


@primitive("caml_ba_blit")
def ba_blit(src, dst):
    n = src.size()
    if dst.size() != n:
        raise invalid_argument("Bigarray.blit: dimension mismatch")
    dst.data[dst.start:dst.start + n] = src.data[src.start:src.start + n]
    return 0


@primitive("caml_ba_sub")
def ba_sub(ba, ofs, length):
    """A view of length `length` along the first (C layout) or last
    (Fortran) dimension, sharing the data."""
    ofs -= ba.layout
    if ofs < 0 or length < 0 or ofs + length > (
            ba.dims[0] if ba.layout == 0 else ba.dims[-1]):
        raise invalid_argument("Bigarray.sub: bad sub-array")
    stride = ba.size() // (ba.dims[0] if ba.layout == 0 else ba.dims[-1])
    dims = ([length] + ba.dims[1:] if ba.layout == 0
            else ba.dims[:-1] + [length])
    return Bigarray(ba.kind, ba.layout, dims, ba.data,
                    ba.start + ofs * stride)


@primitive("caml_ml_output_bigarray")
def output_bigarray(ch, ba, ofs, length):
    from .prim_io import output
    data = bytearray(ba.data[ba.start + ofs:ba.start + ofs + length])
    return output(ch, data, 0, length)


@primitive("caml_ml_input_bigarray")
def input_bigarray(ch, ba, ofs, length):
    from .prim_io import input as channel_input
    buf = bytearray(length)
    n = channel_input(ch, buf, 0, length)
    ba.data[ba.start + ofs:ba.start + ofs + n] = buf[:n]
    return n


# -- Random (LXM, runtime/prng.c) -------------------------------------------

LXM_M = 0xd1342543de82ef95


def rotl(x, k):
    return ((x << k) | (x >> (64 - k))) & M64


@primitive("caml_lxm_next")
def lxm_next(state):
    """The state is a bigarray of 4 int64: a (additive parameter), s (LCG
    state), x[0], x[1] (XBG state)."""
    d = state.data
    a, s, x0, x1 = (v & M64 for v in d)
    z = (s + x0) & M64
    z = ((z ^ (z >> 32)) * 0xdaba0b6eb09322e3) & M64
    z = ((z ^ (z >> 32)) * 0xdaba0b6eb09322e3) & M64
    z = z ^ (z >> 32)
    s = (s * LXM_M + a) & M64
    q0, q1 = x0, x1
    q1 ^= q0
    q0 = rotl(q0, 24)
    q0 = q0 ^ q1 ^ ((q1 << 16) & M64)
    q1 = rotl(q1, 37)
    d[1], d[2], d[3] = wrap(s, 64), wrap(q0, 64), wrap(q1, 64)
    return Int64(z)


# -- Digests ----------------------------------------------------------------

@primitive("caml_md5_string")
def md5_string(s, ofs, length):
    return bytearray(hashlib.md5(s[ofs:ofs + length]).digest())


primitive("caml_md5_bytes")(md5_string)


@primitive("caml_md5_chan")
def md5_chan(ch, length):
    from .prim_io import input as channel_input
    h = hashlib.md5()
    buf = bytearray(65536)
    while length != 0:
        n = channel_input(ch, buf, 0, len(buf) if length < 0
                          else min(len(buf), length))
        if n == 0:
            if length > 0:
                from .values import predefined_exception
                raise predefined_exception("End_of_file")
            break
        h.update(buf[:n])
        if length > 0:
            length -= n
    return bytearray(h.digest())


@primitive("caml_blake2_create")
def blake2_create(hashlen, key):
    return hashlib.blake2b(digest_size=hashlen, key=bytes(key))


@primitive("caml_blake2_update")
def blake2_update(state, buf, ofs, length):
    state.update(buf[ofs:ofs + length])
    return 0


@primitive("caml_blake2_final")
def blake2_final(state, hashlen):
    return bytearray(state.digest())


@primitive("caml_blake2_string")
def blake2_string(hashlen, key, s, ofs, length):
    return bytearray(hashlib.blake2b(s[ofs:ofs + length], digest_size=hashlen,
                                     key=bytes(key)).digest())


primitive("caml_blake2_bytes")(blake2_string)
