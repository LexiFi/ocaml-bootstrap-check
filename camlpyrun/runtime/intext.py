"""runtime/caml/intext.h: the format of marshalled data, shared by
extern.py (output_value) and intern.py (input_value).

A header (magic number, length of the data, number of objects, sizes on
32-bit and 64-bit platforms), then the value, depth first, fields in
order. A block, string, float or custom value seen before (same object) is
written as a reference back to it (sharing), unless No_sharing is given.
"""

MAGIC_SMALL = 0x8495A6BE
MAGIC_BIG = 0x8495A6BF
MAGIC_COMPRESSED = 0x8495A6BD

PREFIX_SMALL_BLOCK = 0x80
PREFIX_SMALL_INT = 0x40
PREFIX_SMALL_STRING = 0x20
CODE_INT8, CODE_INT16, CODE_INT32, CODE_INT64 = 0x0, 0x1, 0x2, 0x3
CODE_SHARED8, CODE_SHARED16, CODE_SHARED32, CODE_SHARED64 = 0x4, 0x5, 0x6, 0x14
CODE_BLOCK32, CODE_BLOCK64 = 0x8, 0x13
CODE_STRING8, CODE_STRING32, CODE_STRING64 = 0x9, 0xA, 0x15
CODE_DOUBLE_BIG, CODE_DOUBLE_LITTLE = 0xB, 0xC
CODE_DOUBLE_ARRAY8_BIG, CODE_DOUBLE_ARRAY8_LITTLE = 0xD, 0xE
CODE_DOUBLE_ARRAY32_BIG, CODE_DOUBLE_ARRAY32_LITTLE = 0xF, 0x7
CODE_DOUBLE_ARRAY64_BIG, CODE_DOUBLE_ARRAY64_LITTLE = 0x16, 0x17
CODE_CUSTOM_LEN, CODE_CUSTOM_FIXED = 0x18, 0x19

NOT_MARKABLE = 3 << 8       # color of the headers written

# Constructors of Marshal.extern_flags (and Compression, in the compiler's
# Compression module)
NO_SHARING, CLOSURES, COMPAT_32, COMPRESSED = 1, 2, 4, 8
