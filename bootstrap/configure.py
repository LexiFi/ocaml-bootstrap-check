"""The OCaml sources to build, configured: the files of the commit checked
out in ocaml/ (whatever else is there, and also for a partial clone),
configured as common.CONFIGURE says, in two copies:

  bootstrap/_build/src     the sources the interpreted ocamlc and ocamllex
                           run from, with the C programs that the next
                           steps need, runtime/primitives (the list of
                           primitives) and yacc/ocamlyacc, and then what
                           the build generates (ocamlc.py prepare);
  bootstrap/_build/stage1  where they build the compiler (stage1.py).

    python3 bootstrap/configure.py [-j N]
"""

import argparse
import os
import shutil
import subprocess
import sys

from common import CONFIGURE, JOBS, OCAML, SRC, STAGE1, run


def configured_tree(directory):
    """The files of the commit of ocaml/ in `directory` (made afresh),
    configured; the exit status of configure."""
    if os.path.exists(directory):
        shutil.rmtree(directory)
    os.makedirs(directory)
    archive = subprocess.Popen(["git", "-C", OCAML, "archive", "HEAD"],
                               stdout=subprocess.PIPE)
    tar = subprocess.run(["tar", "-x", "-C", directory], stdin=archive.stdout)
    archive.stdout.close()
    if archive.wait() != 0 or tar.returncode != 0:
        raise SystemExit("cannot extract the sources of %s" % OCAML)
    return run(["./configure", "-q"] + CONFIGURE, cwd=directory,
               stdout=subprocess.DEVNULL)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("-j", type=int, default=JOBS, dest="jobs")
    args = parser.parse_args(argv[1:])
    if configured_tree(SRC) != 0:
        return 1
    if os.path.exists(STAGE1):
        shutil.rmtree(STAGE1)
    # (copied with the dates, so that make sees a configured tree)
    shutil.copytree(SRC, STAGE1, symlinks=True)
    return run(["make", "-j%d" % args.jobs, "runtime/primitives",
                "yacc/ocamlyacc"], cwd=SRC)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
