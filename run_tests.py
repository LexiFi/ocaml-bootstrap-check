"""Test runner.

First runs the unit tests (tests/test_*.py). Then the program tests: each test is a file tests/NAME.ml with its expected standard output in
tests/NAME.expected. The test passes when running

    python3 -m camlpyrun tests/NAME.ml

(run in the tests/ directory) exits with status 0 and prints exactly the
expected output.

Usage: python3 run_tests.py [SUBSTRING]   (only run tests whose name contains it)
"""

import difflib
import os
import subprocess
import sys
import unittest

ROOT = os.path.dirname(os.path.abspath(__file__))
TESTS = os.path.join(ROOT, "tests")


def run_test(ml_path):
    """Return None if the test passes, or a message explaining the failure."""
    expected_path = ml_path[:-len(".ml")] + ".expected"
    if not os.path.exists(expected_path):
        return "missing " + os.path.relpath(expected_path, ROOT)
    with open(expected_path, "rb") as f:
        expected = f.read()
    # Run in the directory of the test, on its base name, as
    # tools/expected.py does with ocamlc: file names in error locations
    # (e.g. Match_failure) are then the same.
    env = dict(os.environ, PYTHONPATH=ROOT)
    proc = subprocess.run(
        [sys.executable, "-m", "camlpyrun", os.path.basename(ml_path)],
        cwd=os.path.dirname(ml_path), env=env, capture_output=True,
        timeout=60,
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
    names = sorted(n for n in os.listdir(TESTS)
                   if n.endswith(".ml") and pattern in n)
    failures = 0
    for name in names:
        error = run_test(os.path.join(TESTS, name))
        if error is None:
            print("ok    " + name)
        else:
            failures += 1
            print("FAIL  " + name)
            print("      " + error.rstrip().replace("\n", "\n      "))
    print("%d passed, %d failed" % (len(names) - failures, failures))
    return 1 if failures or unit_failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
