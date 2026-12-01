"""runtime/alloc.c"""

from ..prims import primitive
from ..values import Block


@primitive
def caml_atomic_make_contended(v):
    return Block(0, [v])
