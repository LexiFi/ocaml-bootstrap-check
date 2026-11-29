"""Command-line entry point: python3 -m camlpyrun FILE.ml"""

import sys


def run_file(path):
    """Interpret the OCaml source file at `path`.

    For now this only reads the file: lexing, parsing and evaluation are
    added in the next steps (see PLAN.md).
    """
    with open(path, "rb") as f:
        source = f.read()
    return source


def main(argv):
    if len(argv) != 2:
        print("usage: python3 -m camlpyrun FILE.ml", file=sys.stderr)
        return 2
    run_file(argv[1])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
