"""runtime/bigarray.c: just enough of bigarrays (Random keeps its state in
one)."""

from ..prims import invalid_argument, primitive
from ..values import Int32, Int64, Nativeint, wrap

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


def get_element(ba, *indices):
    """Bigarray.Genarray.get, for 1, 2 or 3 dimensions (also for the
    %caml_ba_ref_N primitives, translprim.py)."""
    return ba.get(indices)


def set_element(ba, *args):
    """Bigarray.Genarray.set (the last argument is the value)."""
    return ba.set(args[:-1], args[-1])


@primitive
def caml_ba_create(kind, layout, dims):
    return Bigarray(kind, layout, list(dims.fields))


@primitive
def caml_ba_get_1(ba, i):
    return ba.get((i,))


@primitive
def caml_ba_get_2(ba, i, j):
    return ba.get((i, j))


@primitive
def caml_ba_get_3(ba, i, j, k):
    return ba.get((i, j, k))


@primitive
def caml_ba_set_1(ba, i, v):
    return ba.set((i,), v)


@primitive
def caml_ba_set_2(ba, i, j, v):
    return ba.set((i, j), v)


@primitive
def caml_ba_set_3(ba, i, j, k, v):
    return ba.set((i, j, k), v)


@primitive
def caml_ba_get_generic(ba, indices):
    return ba.get(indices.fields)


@primitive
def caml_ba_set_generic(ba, indices, v):
    return ba.set(indices.fields, v)


@primitive
def caml_ba_dim(ba, i):
    return ba.dims[i]


@primitive
def caml_ba_num_dims(ba):
    return len(ba.dims)


@primitive
def caml_ba_kind(ba):
    return ba.kind


@primitive
def caml_ba_layout(ba):
    return ba.layout


@primitive
def caml_ba_fill(ba, v):
    first = [ba.layout] * len(ba.dims)
    ba.set(first, v)                        # converts v as the kind says
    x = ba.data[ba.offset(first)]
    for i in range(ba.start, ba.start + ba.size()):
        ba.data[i] = x
    return 0


@primitive
def caml_ba_blit(src, dst):
    n = src.size()
    if dst.size() != n:
        raise invalid_argument("Bigarray.blit: dimension mismatch")
    dst.data[dst.start:dst.start + n] = src.data[src.start:src.start + n]
    return 0


@primitive
def caml_ba_sub(ba, ofs, length):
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
