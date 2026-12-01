"""runtime/backtrace.c. Backtraces are not recorded (as if OCAMLRUNPARAM=b
were never set)."""

from ..prims import primitive
from ..values import EMPTY_ARRAY


@primitive
def caml_record_backtrace(flag):
    return 0


@primitive
def caml_backtrace_status(_):
    return 0


@primitive
def caml_get_exception_raw_backtrace(_):
    return EMPTY_ARRAY


@primitive
def caml_convert_raw_backtrace(bt):
    return EMPTY_ARRAY


@primitive
def caml_raw_backtrace_length(bt):
    return 0


@primitive
def caml_raw_backtrace_next_slot(slot):
    return 0


@primitive
def caml_restore_raw_backtrace(exn, bt):
    return 0


@primitive
def caml_ml_debug_info_status(_):
    return 0
