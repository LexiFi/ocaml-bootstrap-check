"""The stage 1 compiler bootstraps the compiler, as the OCaml build does it
(make bootstrap).

    python3 bootstrap/stage2.py [-j N]

Exit status: 0 if the build succeeded (verify.py then compares).

In bootstrap/_build/stage2, a copy of bootstrap/_build/stage1 (see
stage1.py: ocamlc and ocamllex built by the interpreted ocamlc), with the
stage 1 ocamlc and ocamllex as boot/ocamlc and boot/ocamllex (they run on
boot/ocamlrun, built from C), runs `make coreboot`, the first part of
`make bootstrap`: the compiler rebuilds itself (with the fixed
configuration of bootstrap compilers) and the library, is promoted to
boot/ (without debug information), rebuilds itself again, and the
Makefile checks that this is a fixpoint (`make compare`). If the
resulting boot/ocamlc and boot/ocamllex are identical to those of
ocaml/boot/ (verify.py compares them), the bootstrap binaries of the
OCaml repository are reproduced from the sources, without using them.
"""

import argparse
import os
import shutil
import sys
import time

from common import JOBS, STAGE1, STAGE2, run


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("-j", type=int, default=JOBS, dest="jobs")
    args = parser.parse_args(argv[1:])
    if not os.path.exists(os.path.join(STAGE1, "lex", "ocamllex")):
        print("build stage 1 first: python3 bootstrap/stage1.py")
        return 1
    if os.path.exists(STAGE2):
        shutil.rmtree(STAGE2)
    shutil.copytree(STAGE1, STAGE2, symlinks=True)
    for tool, built in (("ocamlc", "ocamlc"), ("ocamllex", "lex/ocamllex")):
        # (instead of the scripts of stage 1)
        shutil.copy(os.path.join(STAGE1, built),
                    os.path.join(STAGE2, "boot", tool))
    start = time.time()
    status = run(["make", "-j%d" % args.jobs, "coreboot"], cwd=STAGE2)
    print("(%.0f s)" % (time.time() - start))
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
