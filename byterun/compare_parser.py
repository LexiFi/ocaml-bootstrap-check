"""Compare byterun's parser (astdump) with camlpyrun's on all the .ml and .mli
files under the given directories: for each file, the same syntax tree
(every field, the hints for disambiguation included), or both reject it.

    make astdump && python3 compare_parser.py ../ocaml ../tests

The trees are printed in one canonical text form (`dump` here, astdump.c
there): a node is Name(field=value,...), with all the fields of its class in
syntax.py but `cache` and `shared` (filled when the program runs); lists
[...], tuples (...), frozensets {...} (sorted), strings "..." (bytes outside
! to ~, and the backslash, as \\xx), byte strings b"...", floats F followed
by their 64 bits in hexadecimal, None, True, False.
"""

import dataclasses
import multiprocessing
import os
import struct
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

from camlpyrun import lexer, parser  # noqa: E402
from camlpyrun.values import BoxedInt  # noqa: E402

ASTDUMP = os.path.join(HERE, "astdump")
SKIPPED_FIELDS = ("cache", "shared")


def escape(s):
    return "".join(c if "!" <= c <= "~" and c != "\\" else "\\%02x" % ord(c)
                   for c in s)


def dump(v, out):
    if v is None:
        out.append("None")
    elif v is True or v is False:
        out.append(str(v))
    elif type(v) is int:
        out.append(str(v))
    elif type(v) is float:
        out.append("F%016x" % struct.unpack("<Q", struct.pack("<d", v))[0])
    elif type(v) is str:
        out.append('"%s"' % escape(v))
    elif type(v) is bytearray:
        out.append('b"%s"' % escape(v.decode("latin-1")))
    elif isinstance(v, BoxedInt):
        out.append("%s(%d)" % (type(v).__name__, v.value))
    elif type(v) in (tuple, list):
        out.append("(" if type(v) is tuple else "[")
        for i, x in enumerate(v):
            if i:
                out.append(",")
            dump(x, out)
        out.append(")" if type(v) is tuple else "]")
    elif type(v) is frozenset:
        out.append("{%s}" % ",".join('"%s"' % escape(x) for x in sorted(v)))
    elif dataclasses.is_dataclass(v):
        out.append(type(v).__name__ + "(")
        first = True
        for f in dataclasses.fields(v):
            if f.name in SKIPPED_FIELDS:
                continue
            if not first:
                out.append(",")
            first = False
            out.append(f.name + "=")
            dump(getattr(v, f.name), out)
        out.append(")")
    else:
        raise TypeError("cannot dump %r" % (v,))


def python(path):
    with open(path, "rb") as f:
        text = f.read().decode("latin-1")
    # (the file name as astdump gets it: bytes, each a character)
    name = os.fsencode(path).decode("latin-1")
    try:
        if path.endswith(".mli"):
            items = parser.parse_interface(text, name)
        else:
            items = parser.parse_implementation(text, name)
    except (lexer.LexError, parser.ParseError, RecursionError):
        return None
    lines = []
    for item in items:
        out = []
        dump(item, out)
        lines.append("".join(out))
    return "\n".join(lines) + "\n" if lines else ""


def python_with_big_stack(path):
    # (deeply nested sources: the parser recurses)
    sys.setrecursionlimit(1000000)
    threading.stack_size(512 * 1024 * 1024)
    result = []
    thread = threading.Thread(target=lambda: result.append(python(path)))
    thread.start()
    thread.join()
    return result[0] if result else None


def c(path):
    p = subprocess.run([ASTDUMP, path], capture_output=True)
    if p.returncode != 0:
        return None
    return p.stdout.decode("latin-1")


def compare(path):
    a, b = python_with_big_stack(path), c(path)
    if a == b:
        return "both reject" if a is None else None
    if a is None:
        return "%s: camlpyrun rejects, byterun accepts" % path
    if b is None:
        return "%s: byterun rejects, camlpyrun accepts" % path
    for i, (x, y) in enumerate(zip(a.split("\n"), b.split("\n"))):
        if x != y:
            k = next((j for j, (u, v) in enumerate(zip(x, y)) if u != v),
                     min(len(x), len(y)))
            return "%s: item %d, at %d\n  camlpyrun: ...%s\n  byterun:   ...%s" \
                % (path, i, k, x[max(0, k - 150):k + 100],
                   y[max(0, k - 150):k + 100])
    return "%s: lengths differ" % path


def main():
    files = []
    for root in sys.argv[1:]:
        for d, _, names in os.walk(root):
            files += [os.path.join(d, n) for n in names
                      if n.endswith((".ml", ".mli"))]
    files.sort()
    with multiprocessing.Pool(12) as pool:
        results = pool.map(compare, files, chunksize=8)
    bad = [r for r in results if r and r != "both reject"]
    for r in bad[:30]:
        print(r)
    print("%d files, %d disagree (%d rejected by both)"
          % (len(files), len(bad), results.count("both reject")))


if __name__ == "__main__":
    main()
