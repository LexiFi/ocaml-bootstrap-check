"""Compare camlpyrun's lexer with the real OCaml lexer on many files.

Development tool, not part of the bootstrap. Needs tools/dump_tokens.byte:

    python3 tools/gen_dump_tokens.py ocaml/boot/menhir/parser.mli > tools/dump_tokens.ml
    (cd tools && ocamlc -I +compiler-libs ocamlcommon.cma dump_tokens.ml -o dump_tokens.byte)

Usage: python3 tools/compare_lexer.py DIR_OR_FILE...

A file agrees when both lexers produce the same tokens, or when both reject
it. Prints the first difference for each file that disagrees.

    python3 tools/compare_lexer.py --dump FILE...

prints the tokens of camlpyrun's lexer, one per line (see `describe`).
"""

import multiprocessing
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from camlpyrun import lexer  # noqa: E402

DUMPER = os.path.join(ROOT, "tools", "dump_tokens.byte")


def tokenize_file(path):
    with open(path, "rb") as f:
        return lexer.tokenize(f.read().decode("latin-1"), path)


def escape(s):
    """Escape a str so that it is printable and contains no spaces."""
    return "".join(c if "!" <= c <= "~" and c != "\\" else "\\%02x" % ord(c)
                   for c in s)


def describe(tok):
    """A canonical one-line description of a token: `line:col KIND args`.
    tools/dump_tokens.ml prints the same format using the real OCaml lexer,
    so that the two can be compared."""
    v = tok.value
    if v is None:
        args = []
    elif tok.kind in ("INT", "FLOAT"):
        args = [v[0], v[1] or "-"]
    elif tok.kind == "STRING":
        args = [escape(v[0]), "-" if v[1] is None else "|" + v[1] + "|"]
    elif tok.kind in ("QUOTED_STRING_EXPR", "QUOTED_STRING_ITEM"):
        args = [v[0], escape(v[1]), "|" + v[2] + "|"]
    else:
        args = [escape(v)]
    return " ".join(["%d:%d" % (tok.line, tok.col), tok.kind] + args)


def ours(path):
    try:
        return [describe(t) for t in tokenize_file(path)], None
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


def dump(paths):
    for path in paths:
        try:
            for tok in tokenize_file(path):
                print(describe(tok))
        except lexer.LexError as e:
            print(e, file=sys.stderr)
            return 1
    return 0


def main(argv):
    if argv[1:2] == ["--dump"]:
        return dump(argv[2:])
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
