"""runtime/gc_ctrl.c"""

from ..prims import primitive
from ..values import ocaml_string


@primitive
def caml_runtime_variant(_):
    return ocaml_string("")


@primitive
def caml_runtime_parameters(_):
    return ocaml_string("")
