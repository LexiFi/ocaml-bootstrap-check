"""Step 22: the stage 1 compiler bootstraps the compiler, as the OCaml
build does it (make bootstrap), and we compare the result with the
bootstrap compiler of the OCaml repository (boot/ocamlc, boot/ocamllex).

    python3 bootstrap/stage2.py [-j N]

Exit status: 0 if identical, 1 if different, 2 if the build failed.

In bootstrap/_build/stage2, a copy of bootstrap/_build/stage1 (see
stage1.py: ocamlc and ocamllex built by the interpreted ocamlc), with the
stage 1 ocamlc and ocamllex as boot/ocamlc and boot/ocamllex (they run on
boot/ocamlrun, built from C), runs `make coreboot`, the first part of
`make bootstrap`: the compiler rebuilds itself (with the fixed
configuration of bootstrap compilers) and the library, is promoted to
boot/ (without debug information), rebuilds itself again, and the
Makefile checks that this is a fixpoint (`make compare`). Then this
script compares boot/ocamlc and boot/ocamllex with those of ocaml/boot/: if
they are identical, the bootstrap binaries of the OCaml repository are
reproduced from the sources, without using them.
"""

import filecmp
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OCAML = os.path.join(ROOT, "ocaml")
STAGE1 = os.path.join(ROOT, "bootstrap", "_build", "stage1")
STAGE2 = os.path.join(ROOT, "bootstrap", "_build", "stage2")


def run(cmd, **kwargs):
    print("+ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, cwd=STAGE2, **kwargs).returncode


def main(argv):
    jobs = int(argv[2]) if argv[1:2] == ["-j"] else 8
    if not os.path.exists(os.path.join(STAGE1, "lex", "ocamllex")):
        print("build stage 1 first: python3 bootstrap/stage1.py")
        return 2
    if os.path.exists(STAGE2):
        shutil.rmtree(STAGE2)
    shutil.copytree(STAGE1, STAGE2, symlinks=True)
    for tool, built in (("ocamlc", "ocamlc"), ("ocamllex", "lex/ocamllex")):
        # (instead of the scripts of stage 1)
        shutil.copy(os.path.join(STAGE1, built),
                    os.path.join(STAGE2, "boot", tool))
    start = time.time()
    if run(["make", "-j%d" % jobs, "coreboot"]) != 0:
        return 2
    print("(%.0f s)" % (time.time() - start))
    status = 0
    for tool in ("ocamlc", "ocamllex"):
        ours = os.path.join(STAGE2, "boot", tool)
        theirs = os.path.join(OCAML, "boot", tool)
        if filecmp.cmp(ours, theirs, shallow=False):
            print("boot/%s: identical to the one of the OCaml repository"
                  % tool)
        else:
            print("boot/%s: DIFFERENT from the one of the OCaml repository"
                  % tool)
            status = 1
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
