"""runtime/md5.c: MD5 digests (Digest)."""

import hashlib

from ..prims import alias, primitive
from ..values import predefined_exception
from .io import caml_ml_input


@primitive
def caml_md5_string(s, ofs, length):
    return bytearray(hashlib.md5(s[ofs:ofs + length]).digest())


alias("caml_md5_bytes", caml_md5_string)


@primitive
def caml_md5_chan(ch, length):
    h = hashlib.md5()
    buf = bytearray(65536)
    while length != 0:
        n = caml_ml_input(ch, buf, 0, len(buf) if length < 0
                          else min(len(buf), length))
        if n == 0:
            if length > 0:
                raise predefined_exception("End_of_file")
            break
        h.update(buf[:n])
        if length > 0:
            length -= n
    return bytearray(h.digest())
