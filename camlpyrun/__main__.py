"""Command-line entry point:

    python3 -m camlpyrun [--stdlib DIR] [--hints FILE] [--argv0 NAME]
                         FILE.ml... [-- ARG...]

Runs the program made of the given .ml files, in link order (see
driver.py), with the standard library from the OCaml sources in DIR
(default: ocaml/stdlib in this repository). The ARGs are the program's
command-line arguments (Sys.argv; --argv0: the program name). --hints: see
disambiguate.load_hints.

    python3 -m camlpyrun --serve SOCKET [OPTIONS] FILE.ml...

Prepares the program, then runs it for each client (see server.py).

Needs CPython: OCaml's physical equality, and the sharing in the output of
Marshal, need floats with an identity, as in CPython (in PyPy, two equal
floats are the same object)."""

import os
import signal
import sys
import threading

from .disambiguate import load_hints, set_oracle
from .driver import Stdlib, execute, run_files

# See with_big_stack.
STACK_SIZE = 1 << 30            # 1 GiB (virtual memory, only used if needed)
RECURSION_LIMIT = 1_000_000


def main(argv):
    args = argv[1:]
    stdlib_dir, serve_socket, argv0 = None, None, None
    while args and args[0].startswith("--"):
        option = args.pop(0)
        if option == "--serve" and args:
            serve_socket = args.pop(0)
        elif option == "--stdlib" and args:
            stdlib_dir = args.pop(0)
        elif option == "--hints" and args:
            load_hints(args.pop(0))
        elif option == "--argv0" and args:
            argv0 = args.pop(0)
        else:
            args = []
    if os.environ.get("CAMLPYRUN_ORACLE"):
        # (development: see disambiguate.ORACLE)
        set_oracle(os.environ["CAMLPYRUN_ORACLE"],
                   os.environ.get("CAMLPYRUN_ORACLE_LOG", "oracle.log"))
    program_args = []
    if "--" in args:
        i = args.index("--")
        args, program_args = args[:i], args[i + 1:]
    if not args:
        print("usage: python3 -m camlpyrun [--stdlib DIR] "
              "FILE.ml... [-- ARG...]", file=sys.stderr)
        return 2
    stdlib = Stdlib(stdlib_dir) if stdlib_dir else Stdlib()
    if serve_socket is not None:
        from .server import serve
        return with_big_stack(lambda: serve(serve_socket, args, stdlib))
    return with_big_stack(
        lambda: execute(lambda: run_files(args, stdlib, program_args, argv0)))


def with_big_stack(fn):
    """Run fn() in a thread with a big stack and a high recursion limit;
    return its result. OCaml programs recurse deeply (e.g. List.map on a
    long list), and every OCaml call takes several Python frames."""
    # Like an OCaml program, die silently when writing to a closed pipe
    # (Python ignores SIGPIPE by default).
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    sys.setrecursionlimit(RECURSION_LIMIT)
    threading.stack_size(STACK_SIZE)
    result = []
    thread = threading.Thread(target=lambda: result.append(fn()))
    thread.start()
    thread.join()
    return result[0] if result else 3


if __name__ == "__main__":
    sys.exit(main(sys.argv))
