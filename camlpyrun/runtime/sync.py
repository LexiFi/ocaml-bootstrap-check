"""runtime/sync.c: mutexes and conditions. There is only one thread:
mutexes are always free."""

from ..prims import primitive
from ..values import Block


@primitive
def caml_ml_mutex_new(_):
    return Block(0, [0])


@primitive
def caml_ml_mutex_lock(m):
    return 0


@primitive
def caml_ml_mutex_unlock(m):
    return 0


@primitive
def caml_ml_mutex_try_lock(m):
    return 1


@primitive
def caml_ml_condition_new(_):
    return Block(0, [0])


@primitive
def caml_ml_condition_signal(c):
    return 0


@primitive
def caml_ml_condition_broadcast(c):
    return 0
