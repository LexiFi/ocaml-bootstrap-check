"""The program tests of camlpyrun (tests/, see ../run_tests.py), run with
rustrun instead: each must exit with status 0 and print exactly the
expected output (that of the real OCaml).

    cargo build --release && python3 run_tests.py [SUBSTRING]
"""

import difflib
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

from run_tests import program_tests  # noqa: E402

RUSTRUN = os.path.join(HERE, "target", "release", "rustrun")


def run_test(directory, files, expected_path):
    """None if the test passes, or a message explaining the failure."""
    with open(expected_path, "rb") as f:
        expected = f.read()
    try:
        proc = subprocess.run([RUSTRUN] + files, cwd=directory,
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
