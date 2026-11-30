"""Test runner.

First runs the unit tests (tests/test_*.py). Then the program tests, each
with its expected standard output in tests/NAME.expected:

  - a single file tests/NAME.ml;
  - or a directory tests/NAME/ of several files, whose file `files` lists
    the .ml files in link order (a .mli next to a .ml is its interface).

A test passes when running `python3 -m camlpyrun FILE.ml...` in the
directory of the test exits with status 0 and prints exactly the expected
output.

Usage: python3 run_tests.py [SUBSTRING]   (only run tests whose name contains it)
"""

import difflib
import os
import subprocess
import sys
import unittest

ROOT = os.path.dirname(os.path.abspath(__file__))
TESTS = os.path.join(ROOT, "tests")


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
    """Return None if the test passes, or a message explaining the failure."""
    if not os.path.exists(expected_path):
        return "missing " + os.path.relpath(expected_path, ROOT)
    with open(expected_path, "rb") as f:
        expected = f.read()
    # Run in the directory of the test, on base names, as tools/expected.py
    # does with ocamlc: file names in error locations (e.g. Match_failure)
    # are then the same.
    env = dict(os.environ, PYTHONPATH=ROOT)
    proc = subprocess.run(
        [sys.executable, "-m", "camlpyrun"] + files,
        cwd=directory, env=env, capture_output=True, timeout=60,
    )
    if proc.returncode != 0:
        return "exit status %d\n%s" % (
            proc.returncode, proc.stderr.decode(errors="replace"))
    if proc.stdout != expected:
        diff = difflib.unified_diff(
            expected.decode(errors="replace").splitlines(keepends=True),
            proc.stdout.decode(errors="replace").splitlines(keepends=True),
            "expected", "actual")
        return "wrong output\n" + "".join(diff)
    return None


def run_unit_tests():
    """Run tests/test_*.py; return the number of failures."""
    suite = unittest.defaultTestLoader.discover(TESTS, top_level_dir=ROOT)
    result = unittest.TextTestRunner(verbosity=0).run(suite)
    return len(result.failures) + len(result.errors)


def main(argv):
    pattern = argv[1] if len(argv) > 1 else ""
    unit_failures = run_unit_tests() if not pattern else 0
    tests = program_tests(pattern)
    failures = 0
    for name, directory, files, expected in tests:
        error = run_test(directory, files, expected)
        if error is None:
            print("ok    " + name)
        else:
            failures += 1
            print("FAIL  " + name)
            print("      " + error.rstrip().replace("\n", "\n      "))
    print("%d passed, %d failed%s" % (
        len(tests) - failures, failures,
        "; %d unit tests FAILED" % unit_failures if unit_failures else ""))
    return 1 if failures or unit_failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
