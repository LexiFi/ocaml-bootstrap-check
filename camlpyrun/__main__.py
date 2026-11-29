"""Command-line entry point: python3 -m camlpyrun FILE.ml"""

import sys
import threading

from . import prims
from .eval import Env, eval_structure
from .lexer import LexError
from .parser import ParseError, parse_implementation
from .values import OCamlError

# OCaml programs recurse deeply (e.g. List.map on a long list), and every
# OCaml call takes several Python frames. We run the interpreter in a thread
# with a big stack and raise Python's recursion limit accordingly.
STACK_SIZE = 1 << 30            # 1 GiB (virtual memory, only used if needed)
RECURSION_LIMIT = 1_000_000


def run_file(path):
    """Interpret the OCaml source file at `path`."""
    with open(path, "rb") as f:
        text = f.read().decode("latin-1")
    items = parse_implementation(text, path)
    eval_structure(items, Env(prims.prelude(), None))


def main(argv):
    if len(argv) != 2:
        print("usage: python3 -m camlpyrun FILE.ml", file=sys.stderr)
        return 2
    status = 0

    def run():
        nonlocal status
        try:
            run_file(argv[1])
        except (LexError, ParseError) as e:
            print("Error: %s" % e, file=sys.stderr)
            status = 2
        except OCamlError as e:
            prims.stdout.flush()
            print("Fatal error: %s" % e, file=sys.stderr)
            status = 2
        except RecursionError:
            prims.stdout.flush()
            print("Fatal error: Stack_overflow", file=sys.stderr)
            status = 2
        prims.stdout.flush()

    sys.setrecursionlimit(RECURSION_LIMIT)
    threading.stack_size(STACK_SIZE)
    thread = threading.Thread(target=run)
    thread.start()
    thread.join()
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
