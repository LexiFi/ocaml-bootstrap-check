"""Command-line entry point: python3 -m camlpyrun FILE.ml"""

import os
import sys
import threading
import traceback

from . import prims
from .eval import eval_structure, initial_env
from .lexer import LexError
from .parser import ParseError, parse_implementation
from .values import OCamlError, OCamlException, format_exception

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
    eval_structure(items, initial_env(), unit_name(path))


def unit_name(path):
    """The name of the compilation unit of a source file: foo/bar.ml is
    Bar."""
    name = os.path.basename(path)
    if "." in name:
        name = name[:name.index(".")]
    return name[:1].upper() + name[1:]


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
        except OCamlException as e:
            prims.stdout.flush()
            print("Fatal error: exception %s" % format_exception(e.value),
                  file=sys.stderr)
            status = 2
        except OCamlError as e:
            prims.stdout.flush()
            print("Fatal error: %s" % e, file=sys.stderr)
            status = 2
        except RecursionError:
            prims.stdout.flush()
            print("Fatal error: exception Stack_overflow", file=sys.stderr)
            status = 2
        except Exception:
            # A bug in the interpreter
            prims.stdout.flush()
            print("Internal error:", file=sys.stderr)
            traceback.print_exc()
            status = 3
        prims.stdout.flush()

    sys.setrecursionlimit(RECURSION_LIMIT)
    threading.stack_size(STACK_SIZE)
    thread = threading.Thread(target=run)
    thread.start()
    thread.join()
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
