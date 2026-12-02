"""Compare byterun's lexer (lexdump) with camlpyrun's on all the .ml and .mli
files under the given directories: for each file, the same tokens (kind,
value, line, columns, file), or both reject it.

    make lexdump && python3 compare_lexer.py ../ocaml ../tests
"""

import multiprocessing
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(ROOT, "tools"))
sys.path.insert(0, ROOT)

import compare_lexer  # noqa: E402  (tools/compare_lexer.py: describe...)
from camlpyrun import lexer  # noqa: E402

LEXDUMP = os.path.join(HERE, "lexdump")

def full(t, path):
    line_col, rest = compare_lexer.describe(t).split(" ", 1)
    return "%s-%d %s %s" % (line_col, t.end_col, "-" if t.file == path else t.file, rest)

def python(path):
    try:
        return "\n".join(full(t, path) for t in compare_lexer.tokenize_file(path)) + "\n"
    except lexer.LexError:
        return None

def c(path):
    p = subprocess.run([LEXDUMP, "--positions", path], capture_output=True)
    if p.returncode != 0:
        return None
    return p.stdout.decode("latin-1")

def compare(path):
    a, b = python(path), c(path)
    if a == b:
        return None
    if a is None:
        return "%s: camlpyrun rejects, byterun accepts" % path
    if b is None:
        return "%s: byterun rejects, camlpyrun accepts" % path
    for i, (x, y) in enumerate(zip(a.split("\n"), b.split("\n"))):
        if x != y:
            return "%s: token %d\n  camlpyrun: %s\n  byterun:   %s" % (path, i, x, y)
    return "%s: lengths differ" % path

def main():
    files = []
    for root in sys.argv[1:]:
        for d, _, names in os.walk(root):
            files += [os.path.join(d, n) for n in names if n.endswith((".ml", ".mli"))]
    files.sort()
    with multiprocessing.Pool(12) as pool:
        results = pool.map(compare, files, chunksize=16)
    bad = [r for r in results if r]
    for r in bad[:30]:
        print(r)
    print("%d files, %d disagree" % (len(files), len(bad)))


if __name__ == "__main__":
    main()
