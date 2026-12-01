"""runtime/blake2.c: BLAKE2b digests (Digest.BLAKE2...)."""

import hashlib

from ..prims import alias, primitive


@primitive
def caml_blake2_create(hashlen, key):
    return hashlib.blake2b(digest_size=hashlen, key=bytes(key))


@primitive
def caml_blake2_update(state, buf, ofs, length):
    state.update(buf[ofs:ofs + length])
    return 0


@primitive
def caml_blake2_final(state, hashlen):
    return bytearray(state.digest())


@primitive
def caml_blake2_string(hashlen, key, s, ofs, length):
    return bytearray(hashlib.blake2b(s[ofs:ofs + length], digest_size=hashlen,
                                     key=bytes(key)).digest())


alias("caml_blake2_bytes", caml_blake2_string)
