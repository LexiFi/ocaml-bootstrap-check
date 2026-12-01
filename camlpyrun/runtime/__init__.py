"""The primitives of the runtime: one module per file of the C runtime
(ocaml/runtime/*.c), with the same name (io.py for io.c...), and each
primitive a Python function with the name of the C function (caml_...),
registered by the decorator prims.primitive (other names of the same
function: prims.alias). Only what the compiler and its standard library
use is implemented.

The values are those of values.py: ints, floats, bytearrays (strings and
bytes), Blocks...
"""

from . import (alloc, array, backtrace, backtrace_byt, bigarray,  # noqa
               blake2, callback, domain, extern, floats, gc_ctrl, hash,
               intern, io, ints, lexing, md5, obj, parsing, prng, str, sync,
               sys, zstd)
