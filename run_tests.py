"""The program tests, run with the interpreter (which must have been built: `cargo
build --release` in interpreter/). Each has its expected standard output, that
of the real OCaml (tools/expected.py), in tests/NAME.expected:

  - a single file tests/NAME.ml;
  - or a directory tests/NAME/ of several files, whose file `files` lists
    the .ml files in link order (a .mli next to a .ml is its interface).

A test passes when running `interpreter FILE.ml...` in the directory of the
test exits with status 0 and prints exactly the expected output. (The
tests of the interpreter's lexer and parser: `cargo test` in interpreter/.)

Usage: python3 run_tests.py [SUBSTRING]   (only run tests whose name contains it)
"""

import difflib
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.abspath(__file__))
TESTS = os.path.join(ROOT, "tests")
sys.path.insert(0, os.path.join(ROOT, "bootstrap"))
from common import INTERPRETER  # noqa: E402


def program_tests(pattern=""):
    """The program tests whose name contains `pattern`: a list of
    (name, directory, .ml files in link order, expected output file)."""
    tests = []
    for name in sorted(os.listdir(TESTS)):
        path = os.path.join(TESTS, name)
        if name.endswith(".ml"):
            tests.append((name, TESTS, [name],
                          path[:-len(".ml")] + ".expected"))
        elif os.path.exists(os.path.join(path, "files")):
            with open(os.path.join(path, "files")) as f:
                files = f.read().split()
            tests.append((name + "/", path, files, path + ".expected"))
    return [t for t in tests if pattern in t[0]]


def run_test(directory, files, expected_path):
    """None if the test passes, or a message explaining the failure."""
    with open(expected_path, "rb") as f:
        expected = f.read()
    try:
        proc = subprocess.run([INTERPRETER] + files, cwd=directory,
                              capture_output=True, timeout=60)
    except subprocess.TimeoutExpired:
        return "timeout"
    if proc.returncode != 0:
        return "exit status %d\n%s" % (
            proc.returncode, proc.stderr.decode(errors="replace")[-2000:])
    if proc.stdout != expected:
        diff = difflib.unified_diff(
            expected.decode(errors="replace").splitlines(keepends=True),
            proc.stdout.decode(errors="replace").splitlines(keepends=True),
            "expected", "actual")
        return "wrong output\n" + "".join(list(diff)[:40])
    return None


def main(argv):
    if not os.path.exists(INTERPRETER):
        print("%s: not built (cargo build --release in interpreter/)" % INTERPRETER)
        return 2
    tests = program_tests(argv[1] if len(argv) > 1 else "")
    failures = 0
    for name, directory, files, expected in tests:
        error = run_test(directory, files, expected)
        if error is None:
            print("ok    " + name)
        else:
            failures += 1
            print("FAIL  " + name)
            print("      " + error.rstrip().replace("\n", "\n      "))
    print("%d passed, %d failed" % (len(tests) - failures, failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
