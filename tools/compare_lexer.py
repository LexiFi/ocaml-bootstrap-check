"""Compare camlpyrun's lexer with the real OCaml lexer on many files.

Development tool, not part of the bootstrap. Needs tools/dump_tokens.byte:

    python3 tools/gen_dump_tokens.py ocaml/boot/menhir/parser.mli > tools/dump_tokens.ml
    (cd tools && ocamlc -I +compiler-libs ocamlcommon.cma dump_tokens.ml -o dump_tokens.byte)

Usage: python3 tools/compare_lexer.py DIR_OR_FILE...

A file agrees when both lexers produce the same tokens, or when both reject
it. Prints the first difference for each file that disagrees.
"""

import multiprocessing
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from camlpyrun import lexer  # noqa: E402

DUMPER = os.path.join(ROOT, "tools", "dump_tokens.byte")


def ours(path):
    try:
        return [lexer.describe(t) for t in lexer.tokenize_file(path)], None
    except lexer.LexError as e:
        return None, str(e)
    except RecursionError:
        return None, "recursion"


def theirs(path):
    proc = subprocess.run([DUMPER, path], capture_output=True)
    if proc.returncode != 0:
        return None
    return proc.stdout.decode("latin-1").splitlines()


def compare(path):
    """Return None if the lexers agree on `path`, else a message."""
    expected = theirs(path)
    actual, error = ours(path)
    if expected is None and actual is None:
        return None
    if expected is None:
        return "%s: OCaml rejects it, we accept it" % path
    if actual is None:
        return "%s: we reject it (%s), OCaml accepts it" % (path, error)
    for i, (e, a) in enumerate(zip(expected, actual)):
        if e != a:
            return "%s: token %d\n  ocaml: %s\n  ours:  %s" % (path, i, e, a)
    if len(expected) != len(actual):
        return "%s: %d tokens vs %d" % (path, len(expected), len(actual))
    return None


def collect(args):
    for arg in args:
        if os.path.isfile(arg):
            yield arg
        for dirpath, _, names in os.walk(arg):
            for name in sorted(names):
                if name.endswith((".ml", ".mli")):
                    yield os.path.join(dirpath, name)


def main(argv):
    files = sorted(collect(argv[1:]))
    with multiprocessing.Pool() as pool:
        results = pool.map(compare, files, chunksize=8)
    failures = [r for r in results if r is not None]
    for r in failures:
        print(r)
    print("%d files, %d disagree" % (len(files), len(failures)))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
