"""runtime/prng.c: the LXM generator of Random."""

from ..prims import primitive
from ..values import Int64, wrap

M64 = (1 << 64) - 1
LXM_M = 0xd1342543de82ef95


def rotl(x, k):
    return ((x << k) | (x >> (64 - k))) & M64


@primitive
def caml_lxm_next(state):
    """The state is a bigarray of 4 int64: a (additive parameter), s (LCG
    state), x[0], x[1] (XBG state)."""
    d = state.data
    a, s, x0, x1 = (v & M64 for v in d)
    z = (s + x0) & M64
    z = ((z ^ (z >> 32)) * 0xdaba0b6eb09322e3) & M64
    z = ((z ^ (z >> 32)) * 0xdaba0b6eb09322e3) & M64
    z = z ^ (z >> 32)
    s = (s * LXM_M + a) & M64
    q0, q1 = x0, x1
    q1 ^= q0
    q0 = rotl(q0, 24)
    q0 = q0 ^ q1 ^ ((q1 << 16) & M64)
    q1 = rotl(q1, 37)
    d[1], d[2], d[3] = wrap(s, 64), wrap(q0, 64), wrap(q1, 64)
    return Int64(z)
