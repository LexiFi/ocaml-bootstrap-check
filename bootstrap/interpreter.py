"""The OCaml interpreter the bootstrap runs, in Rust (interpreter/, see its
README), which must have been built (`cargo build --release` in interpreter/:
verify.py does it). It takes

    interpreter [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]
"""

import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INTERPRETER = os.path.join(ROOT, "interpreter", "target", "release", "interpreter")


def command():
    """The command running the interpreter (followed by its options and
    arguments)."""
    return [INTERPRETER]
