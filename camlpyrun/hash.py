"""Hashing: caml_hash (Hashtbl.hash), a direct port of runtime/hash.c
(MurmurHash3-based). The result must be exactly the runtime's: it decides
the order in which Hashtbl.iter and Hashtbl.fold see the bindings."""

import math
import struct

from .prims import primitive
from .values import (DOUBLE_ARRAY_TAG, FORWARD_TAG, OBJECT_TAG, Block, Int32,
                     Int64, Nativeint)

M32 = 0xFFFFFFFF
HASH_QUEUE_SIZE = 256
MAX_FORWARD_DEREFERENCE = 1000
ABSTRACT_TAG = 251
CONT_TAG = 245


def rotl32(x, n):
    return ((x << n) | (x >> (32 - n))) & M32


def mix(h, d):
    d = (d * 0xcc9e2d51) & M32
    d = rotl32(d, 15)
    d = (d * 0x1b873593) & M32
    h ^= d
    h = rotl32(h, 13)
    return (h * 5 + 0xe6546b64) & M32


def final_mix(h):
    h ^= h >> 16
    h = (h * 0x85ebca6b) & M32
    h ^= h >> 13
    h = (h * 0xc2b2ae35) & M32
    h ^= h >> 16
    return h


def mix_intnat(h, d):
    """caml_hash_mix_intnat on a 64-bit platform; `d` is a signed 64-bit
    integer."""
    return mix(h, ((d >> 32) ^ (d >> 63) ^ d) & M32)


def mix_int64(h, d):
    h = mix(h, d & M32)
    return mix(h, (d >> 32) & M32)


def mix_double(h, x):
    bits = struct.unpack("<Q", struct.pack("<d", x))[0]
    hi, lo = bits >> 32, bits & M32
    if math.isnan(x):
        hi, lo = 0x7FF00000, 0x00000001            # normalize nans
    elif hi == 0x80000000 and lo == 0:
        hi = 0                                      # -0.0 is 0.0
    return mix(mix(h, lo), hi)


def mix_string(h, s):
    n = len(s)
    i = 0
    while i + 4 <= n:
        h = mix(h, s[i] | s[i + 1] << 8 | s[i + 2] << 16 | s[i + 3] << 24)
        i += 4
    rest = n & 3
    if rest:
        w = 0
        if rest == 3:
            w = s[i + 2] << 16
        if rest >= 2:
            w |= s[i + 1] << 8
        w |= s[i]
        h = mix(h, w)
    return h ^ (n & M32)


def custom_hash(v):
    """The hash function of the custom operations of boxed integers."""
    if type(v) is Int32:
        return v.value & M32
    if type(v) is Int64:
        return ((v.value >> 32) ^ v.value) & M32
    n = v.value                                     # Nativeint
    return ((n >> 32) ^ (n >> 63) ^ n) & M32


def header(tag, size):
    """The header of a block, without its color bits (Cleanhd_hd),
    truncated to 32 bits."""
    return ((size << 10) | tag) & M32


@primitive("caml_hash")
def caml_hash(count, limit, seed, obj):
    sz = limit if 0 <= limit <= HASH_QUEUE_SIZE else HASH_QUEUE_SIZE
    num = count
    h = seed & M32
    queue = [obj]
    rd = 0
    while rd < len(queue) and num > 0:
        v = queue[rd]
        rd += 1
        for _ in range(MAX_FORWARD_DEREFERENCE + 1):
            if type(v) is Block and v.tag == FORWARD_TAG:
                v = v.fields[0]
            else:
                break
        else:
            continue
        t = type(v)
        if t is int:
            h = mix_intnat(h, 2 * v + 1)            # the tagged integer
            num -= 1
        elif t is bytearray:
            h = mix_string(h, v)
            num -= 1
        elif t is float:
            h = mix_double(h, v)
            num -= 1
        elif t in (Int32, Int64, Nativeint):
            h = mix(h, custom_hash(v))
            num -= 1
        elif t is Block:
            if v.tag == DOUBLE_ARRAY_TAG:
                for x in v.fields:
                    h = mix_double(h, x)
                    num -= 1
                    if num <= 0:
                        break
            elif v.tag == OBJECT_TAG:
                h = mix_intnat(h, v.fields[1])     # Oid_val: untagged
                num -= 1
            elif v.tag in (ABSTRACT_TAG, CONT_TAG):
                pass
            else:
                h = mix(h, header(v.tag, len(v.fields)))
                for f in v.fields:
                    if len(queue) >= sz:
                        break
                    queue.append(f)
        # Functions and modules: nothing (their code is not addressable).
    return final_mix(h) & 0x3FFFFFFF


@primitive("caml_string_hash")
def string_hash(seed, s):
    return final_mix(mix_string(seed & M32, s)) & 0x3FFFFFFF
