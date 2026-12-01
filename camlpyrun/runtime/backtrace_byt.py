"""runtime/backtrace_byt.c (see backtrace.py)."""

from ..prims import primitive
from ..values import EMPTY_ARRAY


@primitive
def caml_get_current_callstack(max_frames):
    return EMPTY_ARRAY
