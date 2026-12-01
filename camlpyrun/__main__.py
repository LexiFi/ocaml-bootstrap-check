"""Command-line entry point:

    python3 -m camlpyrun [--stdlib DIR | --prelude] [--hints FILE] [--argv0 NAME]
                         FILE.ml... [-- ARG...]

Runs the program made of the given .ml files, in link order (see
driver.py), with the standard library from the OCaml sources in DIR
(default: ocaml/stdlib in this repository), or with the small Python prelude
of prelude.py instead (--prelude). The ARGs are the program's command-line
arguments (Sys.argv; --argv0: the program name). --hints: see
eval.load_hints.

    python3 -m camlpyrun --serve SOCKET [OPTIONS] FILE.ml...

Prepares the program, then runs it for each client (see server.py)."""

import os
import signal
import sys
import threading
import traceback

from . import prims
from .runtime import callback, sys as runtime_sys
from .driver import Stdlib, run_files
from .compiler import apply
from .eval import load_hints, set_oracle
from .lexer import LexError
from .parser import ParseError
from .values import OCamlError, OCamlException, format_exception

# See with_big_stack.
STACK_SIZE = 1 << 30            # 1 GiB (virtual memory, only used if needed)
RECURSION_LIMIT = 1_000_000


def raise_stack_limit_for_pypy(argv):
    """PyPy limits the depth of recursion according to the stack size
    limit of the process (ulimit -s) when it starts, whatever the stack
    size of threads (see with_big_stack): raise the limit to STACK_SIZE
    and start again (once).

    (PyPy runs the programs, but not exactly as OCaml does: in PyPy,
    floats have no identity (two equal floats are `is`), so OCaml's
    physical equality on floats, and the sharing in Marshal output, are
    not those of the real runtime. The bootstrap needs CPython.)"""
    if sys.implementation.name != "pypy":
        return
    try:
        import resource
    except ImportError:
        return
    soft, hard = resource.getrlimit(resource.RLIMIT_STACK)
    if soft == resource.RLIM_INFINITY or soft >= STACK_SIZE:
        return
    target = STACK_SIZE if hard == resource.RLIM_INFINITY \
        else min(STACK_SIZE, hard)
    if target <= soft:
        return
    resource.setrlimit(resource.RLIMIT_STACK, (target, hard))
    os.execv(sys.executable, [sys.executable, "-m", "camlpyrun"] + argv[1:])


def main(argv):
    raise_stack_limit_for_pypy(argv)
    args = argv[1:]
    stdlib_dir, prelude, serve_socket, argv0 = None, False, None, None
    while args and args[0].startswith("--"):
        option = args.pop(0)
        if option == "--prelude":
            prelude = True
        elif option == "--serve" and args:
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
        # (development: see eval.ORACLE)
        set_oracle(os.environ["CAMLPYRUN_ORACLE"],
                   os.environ.get("CAMLPYRUN_ORACLE_LOG", "oracle.log"))
    program_args = []
    if "--" in args:
        i = args.index("--")
        args, program_args = args[:i], args[i + 1:]
    if not args:
        print("usage: python3 -m camlpyrun [--stdlib DIR | --prelude] "
              "FILE.ml... [-- ARG...]", file=sys.stderr)
        return 2
    stdlib = None if prelude else (
        Stdlib(stdlib_dir) if stdlib_dir else Stdlib())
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


def execute(action):
    """Run action(), which runs OCaml code; return the exit status of the
    program, reporting errors as the OCaml runtime does (and errors of the
    interpreter)."""
    try:
        try:
            action()
            status = 0
        except runtime_sys.ProgramExit as e:
            status = e.code
        except OCamlException as e:
            status = uncaught_exception(e.value)
    except (LexError, ParseError) as e:
        print("Error: %s" % e, file=sys.stderr)
        status = 2
    except OCamlError as e:
        prims.stdout.flush()
        print("Fatal error: %s" % e, file=sys.stderr)
        if os.environ.get("CAMLPYRUN_TRACE"):
            print_ocaml_backtrace(e.__traceback__)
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
        if os.environ.get("CAMLPYRUN_TRACE"):
            print_ocaml_backtrace(sys.exc_info()[2])
        status = 3
    prims.stdout.flush()
    sys.stdout.flush()
    sys.stderr.flush()
    return status


def print_ocaml_backtrace(tb):
    """For debugging: the OCaml function calls being evaluated, found in
    the frames of eval_expr (innermost last)."""
    from . import syntax as S
    calls = []
    while tb is not None:
        expr = tb.tb_frame.f_locals.get("expr")
        if type(expr) is S.Apply and type(expr.func) is S.Var and \
                expr.func.loc is not None:
            f = expr.func
            name = ".".join((f.path or ()) + (f.name,))
            calls.append("  %s (%s:%d)" % (name, f.loc[0], f.loc[1]))
        tb = tb.tb_next
    print("OCaml calls being evaluated (innermost last):", file=sys.stderr)
    for c in calls[-25:]:
        print(c, file=sys.stderr)
    print_recent_calls()


def print_recent_calls(calls=None):
    from .eval import RECENT_CALLS
    print("Last function applications (most recent last):", file=sys.stderr)
    for f, _ in calls if calls is not None else (RECENT_CALLS or ()):
        name = ".".join((f.path or ()) + (f.name,))
        where = "%s:%d" % (f.loc[0], f.loc[1]) if f.loc else "?"
        print("  %s (%s)" % (name, where), file=sys.stderr)


def uncaught_exception(exn):
    """As the runtime (caml_fatal_uncaught_exception): use the handler
    registered by Printexc if there is one; otherwise run the at_exit
    functions, then print the exception. Returns the exit status."""
    prims.stdout.flush()
    if os.environ.get("CAMLPYRUN_TRACE"):
        context = prims.RAISE_CONTEXT.get(id(exn))
        if context is not None:
            print("When the exception was first raised:", file=sys.stderr)
            print_recent_calls(context[1])
        else:
            print_recent_calls()
    try:
        handler = callback.named_values.get(
            "Printexc.handle_uncaught_exception")
        if handler is not None:
            apply(handler, [exn, 0])
        else:
            at_exit = callback.named_values.get("Pervasives.do_at_exit")
            if at_exit is not None:
                apply(at_exit, [0])
            print("Fatal error: exception %s" % format_exception(exn),
                  file=sys.stderr)
    except runtime_sys.ProgramExit as e:
        return e.code
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
