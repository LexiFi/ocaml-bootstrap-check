"""The OCaml interpreter the bootstrap runs: rustrun (rustrun/, see its
README), which must have been built (`cargo build --release` in rustrun/:
verify.py does it). It takes

    rustrun [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]
"""

import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RUSTRUN = os.path.join(ROOT, "rustrun", "target", "release", "rustrun")


def command():
    """The command running the interpreter (followed by its options and
    arguments)."""
    return [RUSTRUN]
