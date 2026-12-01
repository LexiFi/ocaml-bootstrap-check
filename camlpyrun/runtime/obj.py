"""runtime/obj.c: Obj, and lazy values (CamlinternalLazy)."""

from ..prims import OCamlError, primitive
from ..values import (DOUBLE_ARRAY_TAG, EMPTY_ARRAY, FORCING_TAG, FORWARD_TAG,
                      LAZY_TAG, Block, BoxedInt, Closure, Functor, Module,
                      Prim)

INT_TAG = 1000
CLOSURE_TAG = 247
STRING_TAG = 252
DOUBLE_TAG = 253
CUSTOM_TAG = 255


@primitive
def caml_obj_tag(v):
    """The tag of the value `v`, as Obj.tag would return it."""
    t = type(v)
    if t is int:
        return INT_TAG
    if t is Block:
        return v.tag
    if t is bytearray:
        return STRING_TAG
    if t is float:
        return DOUBLE_TAG
    if t in (Closure, Prim):
        return CLOSURE_TAG
    if isinstance(v, BoxedInt):
        return CUSTOM_TAG
    if t in (Module, Functor):
        return 0
    raise OCamlError("Obj.tag: unknown value %r" % (v,))


@primitive
def caml_obj_raw_field(b, i):
    return b.fields[i]


@primitive
def caml_obj_block(tag, size):
    if tag == DOUBLE_ARRAY_TAG:
        return Block(tag, [0.0] * size)
    return Block(tag, [0] * size)


@primitive
def caml_obj_with_tag(tag, v):
    return Block(tag, list(v.fields))


@primitive
def caml_obj_dup(v):
    if type(v) is Block:
        return EMPTY_ARRAY if v is EMPTY_ARRAY else Block(v.tag, list(v.fields))
    if type(v) is bytearray:
        return bytearray(v)
    return v


@primitive
def caml_lazy_update_to_forcing(v):
    if type(v) is Block and v.tag == LAZY_TAG:
        v.tag = FORCING_TAG
        return 0
    return 1


@primitive
def caml_lazy_reset_to_lazy(v):
    v.tag = LAZY_TAG
    return 0


@primitive
def caml_lazy_update_to_forward(v):
    v.tag = FORWARD_TAG
    return 0
