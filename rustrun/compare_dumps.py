"""Compare rustrun's lexer or parser with byterun's (which agree with
camlpyrun's, see byterun/compare_lexer.py and compare_parser.py): on every
.ml and .mli file under the given directories, the same output of lexdump
(tokens, with positions) or astdump (syntax trees), or the same error.

    (cd ../byterun && make lexdump astdump)
    cargo build --release
    python3 compare_dumps.py lexdump ../ocaml ../tests
    python3 compare_dumps.py astdump ../ocaml ../tests
"""

import multiprocessing
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = sys.argv[1] if len(sys.argv) > 1 else "lexdump"
ARGS = ["--positions"] if TOOL == "lexdump" else []
BYTERUN = os.path.join(HERE, "..", "byterun", TOOL)
RUSTRUN = os.path.join(HERE, "target", "release", TOOL)


def run(program, path):
    p = subprocess.run([program] + ARGS + [path], capture_output=True)
    if p.returncode != 0:
        return None, p.stderr.decode("latin-1").strip()
    return p.stdout.decode("latin-1"), None


def compare(path):
    (a, ea), (b, eb) = run(BYTERUN, path), run(RUSTRUN, path)
    if a == b:
        if a is None and ea != eb:
            return "%s: different errors\n  byterun: %s\n  rustrun: %s" % (path, ea, eb)
        return "both reject" if a is None else None
    if a is None:
        return "%s: byterun rejects (%s), rustrun accepts" % (path, ea)
    if b is None:
        return "%s: rustrun rejects (%s), byterun accepts" % (path, eb)
    for i, (x, y) in enumerate(zip(a.split("\n"), b.split("\n"))):
        if x != y:
            k = next((j for j, (u, v) in enumerate(zip(x, y)) if u != v), min(len(x), len(y)))
            return "%s: line %d, at %d\n  byterun: ...%s\n  rustrun: ...%s" % (
                path, i, k, x[max(0, k - 150):k + 100], y[max(0, k - 150):k + 100])
    return "%s: lengths differ" % path


def main():
    files = []
    for root in sys.argv[2:]:
        for d, _, names in os.walk(root):
            files += [os.path.join(d, n) for n in names if n.endswith((".ml", ".mli"))]
    files.sort()
    with multiprocessing.Pool(os.cpu_count()) as pool:
        results = pool.map(compare, files, chunksize=8)
    bad = [r for r in results if r and r != "both reject"]
    for r in bad[:30]:
        print(r)
    print("%d files, %d disagree (%d rejected by both)" % (len(files), len(bad), results.count("both reject")))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
