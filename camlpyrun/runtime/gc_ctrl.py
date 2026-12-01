"""runtime/gc_ctrl.c"""

import os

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


# Hashtbl's randomization (OCaml >= 5.6 keeps it in the runtime): on if
# OCAMLRUNPARAM (or CAMLRUNPARAM) has R, as the runtime parses it, or
# once Hashtbl.randomize () is called.
HASHTBL_RANDOMIZED = [False]


def runtime_parameter_r():
    for var in ("OCAMLRUNPARAM", "CAMLRUNPARAM"):
        params = os.environ.get(var)
        if params is not None:
            for option in params.split(","):
                if option[:1] == "R":
                    return option[1:].lstrip("=") not in ("0",)
            return False
    return False


@primitive
def caml_runtime_hashtbl_is_randomized(_):
    return 1 if HASHTBL_RANDOMIZED[0] or runtime_parameter_r() else 0


@primitive
def caml_runtime_hashtbl_randomize(_):
    HASHTBL_RANDOMIZED[0] = True
    return 0
