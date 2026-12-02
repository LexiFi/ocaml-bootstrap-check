"""The OCaml interpreter the bootstrap runs: camlpyrun (Python, the
default) or byterun (C, byterun/), as the environment variable
BOOTSTRAP_INTERPRETER says. Both take the same options and arguments:

    INTERPRETER [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]
    INTERPRETER [--hints FILE] --serve SOCKET FILE.ml...

and have a client for their server (`client`): see camlpyrun/server.py
and byterun/server.h. Their protocols differ: a client only talks to the
server of the same interpreter.

byterun must have been built (`make -C byterun byterun`, after building
the runtime library of the OCaml sources: verify.py does both).
"""

import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BYTERUN = os.path.join(ROOT, "byterun", "byterun")


def name():
    n = os.environ.get("BOOTSTRAP_INTERPRETER", "camlpyrun")
    if n not in ("camlpyrun", "byterun"):
        raise SystemExit("BOOTSTRAP_INTERPRETER: camlpyrun or byterun, "
                         "not %s" % n)
    return n


def command():
    """The command running the interpreter (followed by its options and
    arguments)."""
    if name() == "byterun":
        return [BYTERUN]
    return [sys.executable, "-m", "camlpyrun"]


def client(socket_path):
    """The command running a program through the interpreter's server on
    socket_path (followed by [--argv0 NAME] and the arguments)."""
    if name() == "byterun":
        return [BYTERUN, "--client", socket_path]
    return [sys.executable, "-m", "camlpyrun.client", socket_path]


def env():
    """The environment to run the interpreter in."""
    return dict(os.environ, PYTHONPATH=ROOT)
