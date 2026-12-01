"""runtime/callback.c: named values (Callback.register)."""

from ..prims import primitive

# name -> value (e.g. "Printexc.handle_uncaught_exception", see
# __main__.py)
named_values = {}


@primitive
def caml_register_named_value(name, v):
    named_values[bytes(name).decode("latin-1")] = v
    return 0
