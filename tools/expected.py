"""Produce or check tests/*.expected using the real OCaml.

Development tool, not part of the bootstrap: needs the opam switch in _opam/.
Each program test (see run_tests.py) is compiled with ocamlc and run; its
standard output is the expected output.

    python3 tools/expected.py NAME ...     write the .expected of the tests
                                           whose name contains NAME
    python3 tools/expected.py --check      check all committed files
"""

import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from run_tests import program_tests  # noqa: E402


def ocaml_output(directory, files):
    """Compile the test with the real ocamlc, run it, return its stdout."""
    with tempfile.TemporaryDirectory() as tmp:
        # Compile copies, so that no .cmi/.cmo lands in tests/; use base
        # names, as run_tests.py does with the interpreter: file names in
        # error locations are then the same.
        args = []
        for ml in files:
            mli = ml[:-len(".ml")] + ".mli"
            for f in (mli, ml):
                if os.path.exists(os.path.join(directory, f)):
                    shutil.copy(os.path.join(directory, f), tmp)
                    args.append(f)
        exe = os.path.join(tmp, "a.out")
        subprocess.run(["opam", "exec", "--switch=" + ROOT, "--",
                        "ocamlc", "-w", "-a"] + args + ["-o", exe],
                       check=True, cwd=tmp)
        return subprocess.run([exe], capture_output=True, cwd=tmp).stdout


def main(argv):
    if argv[1:] == ["--check"]:
        bad = 0
        for name, directory, files, expected in program_tests():
            with open(expected, "rb") as f:
                if f.read() != ocaml_output(directory, files):
                    print("differs from OCaml: " + name)
                    bad += 1
        print("%d file(s) differ" % bad)
        return 1 if bad else 0
    for pattern in argv[1:]:
        pattern = os.path.basename(pattern.rstrip("/"))
        for name, directory, files, expected in program_tests(pattern):
            out = ocaml_output(directory, files)
            with open(expected, "wb") as f:
                f.write(out)
            print("wrote %s (%d bytes)" % (os.path.relpath(expected, ROOT),
                                           len(out)))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
