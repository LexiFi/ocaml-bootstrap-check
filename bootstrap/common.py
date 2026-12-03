"""What the scripts of the bootstrap share: the directories, the OCaml
interpreter (interpreter/, built by `cargo build --release` there:
verify.py does it), the configuration of OCaml, and small helpers.

The OCaml sources to check are in ocaml/, a git checkout, which is only
read: the build happens in copies of its commit, in bootstrap/_build/
(see configure.py).
"""

import datetime
import os
import subprocess

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OCAML = os.path.join(ROOT, "ocaml")
BUILD = os.path.join(ROOT, "bootstrap", "_build")
# The sources, configured, with what the build generates (configure.py,
# ocamlc.py prepare): the interpreted ocamlc and ocamllex run from them
SRC = os.path.join(BUILD, "src")
STAGE1 = os.path.join(BUILD, "stage1")
STAGE2 = os.path.join(BUILD, "stage2")

# interpreter [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]
INTERPRETER = os.path.join(ROOT, "interpreter", "target", "release",
                           "interpreter")

# How OCaml is configured: bytecode only, and without zstd, which the
# bootstrap compilers do not use (their marshalled data is not compressed)
CONFIGURE = ["--disable-native-compiler", "--disable-ocamldoc",
             "--disable-debugger", "--without-zstd"]

JOBS = os.cpu_count() or 1

TOOLS = ("ocamlc", "ocamllex")


def run(cmd, cwd=None, **kwargs):
    """Run a command, printed first; its exit status."""
    print("+ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, cwd=cwd, **kwargs).returncode


def git(repo, *args):
    return subprocess.run(["git", "-C", repo] + list(args), check=True,
                          capture_output=True, text=True).stdout.strip()


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ")


def source_version():
    """The version of the sources (ocaml/VERSION, first line)."""
    return git(OCAML, "show", "HEAD:VERSION").split("\n")[0].strip()
