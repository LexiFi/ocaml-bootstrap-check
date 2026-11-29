"""Produce or check tests/*.expected using the real OCaml.

Development tool, not part of the bootstrap: needs the opam switch in _opam/.
Each test is compiled with ocamlc and run; its standard output is the
expected output.

    python3 tools/expected.py tests/NNN_foo.ml ...   write NNN_foo.expected
    python3 tools/expected.py --check                check all committed files
"""

import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TESTS = os.path.join(ROOT, "tests")


def ocaml_output(ml_path):
    """Compile `ml_path` with the real ocamlc, run it, return its stdout."""
    with tempfile.TemporaryDirectory() as tmp:
        exe = os.path.join(tmp, "a.out")
        # Compile a copy, so that no .cmi/.cmo lands in tests/.
        src = os.path.join(tmp, os.path.basename(ml_path))
        with open(ml_path, "rb") as f, open(src, "wb") as g:
            g.write(f.read())
        # Compile the base name, as run_tests.py runs our interpreter on
        # it: file names in error locations are then the same.
        subprocess.run(["opam", "exec", "--switch=" + ROOT, "--",
                        "ocamlc", "-w", "-a", os.path.basename(src),
                        "-o", exe],
                       check=True, cwd=tmp)
        return subprocess.run([exe], capture_output=True, cwd=tmp).stdout


def main(argv):
    if argv[1:] == ["--check"]:
        bad = 0
        for name in sorted(os.listdir(TESTS)):
            if not name.endswith(".ml"):
                continue
            ml = os.path.join(TESTS, name)
            with open(ml[:-3] + ".expected", "rb") as f:
                if f.read() != ocaml_output(ml):
                    print("differs from OCaml: " + name)
                    bad += 1
        print("%d file(s) differ" % bad)
        return 1 if bad else 0
    for ml in argv[1:]:
        out = ocaml_output(ml)
        with open(ml[:-3] + ".expected", "wb") as f:
            f.write(out)
        print("wrote %s.expected (%d bytes)" % (ml[:-3], len(out)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
