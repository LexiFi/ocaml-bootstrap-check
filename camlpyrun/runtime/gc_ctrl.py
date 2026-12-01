"""runtime/gc_ctrl.c"""

from ..prims import alias, primitive
from ..values import Block, ocaml_string


@primitive
def caml_runtime_variant(_):
    return ocaml_string("")


@primitive
def caml_runtime_parameters(_):
    return ocaml_string("")


@primitive
def caml_gc_quick_stat(_):
    """Gc.stat: the measures of a GC that the interpreter does not have
    (zero). Called by ocamlc < 5.5 even without -dprofile (Profile)."""
    return Block(0, [0.0, 0.0, 0.0] + [0] * 14)


alias("caml_gc_stat", caml_gc_quick_stat)
