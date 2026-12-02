"""runtime/domain.c. There is only one domain."""

from ..prims import primitive
from ..values import EMPTY_ARRAY, OCamlError

# The domain-local state (Domain.DLS): see also %dls_get in translprim.py
dls_state = [EMPTY_ARRAY]


@primitive
def caml_domain_dls_set(state):
    dls_state[0] = state
    return 0


@primitive
def caml_domain_dls_compare_and_set(old, new):
    if dls_state[0] is old:
        dls_state[0] = new
        return 1
    return 0


@primitive
def caml_ml_domain_id(_):
    return 0


@primitive
def caml_ml_domain_index(_):
    return 0


@primitive
def caml_recommended_domain_count(_):
    return 1


@primitive
def caml_ml_domain_cpu_relax(_):
    return 0


@primitive
def caml_domain_spawn(f, term_sync):
    raise OCamlError("domains are not supported")
