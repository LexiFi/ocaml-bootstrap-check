"""runtime/zstd.c. Marshal does not compress (as a runtime built without
zstd; compressed data can be read, see intern.py)."""

from ..prims import primitive


@primitive
def caml_zstd_initialize(_):
    return 0
