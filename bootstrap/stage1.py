"""Build the compiler with the interpreted ocamlc (stage 1).

    python3 bootstrap/stage1.py [-j N] [TARGET...]

builds, in bootstrap/_build/stage1 (the configured sources, see
configure.py), the given targets of the OCaml Makefile (default:
coldstart, i.e. the standard library, then ocamlc and ocamllex), with
boot/ocamlc and boot/ocamllex (binaries) replaced by scripts running the
interpreted ocamlc and the bootstrapped ocamllex (`ocamlc.py run`,
`ocamllex.py run`). They are run directly, not by boot/ocamlrun, but with
the same program name. The compiled files are not those the real
boot/ocamlc would make: the interpreter represents constructors and
records by name (see interpreter/README.md), and so do the .cmi and .cmo
files it writes. Only the binaries ocamlc and ocamllex are used afterwards
(stage2.py).

If the version inside ocaml/boot/ocamlc is not that of the sources (see
bootversion.py), stdlib/sys.ml is made with it, and the version is written
to bootstrap/_build/stage1/VERSION_FROM_BINARY.
"""

import argparse
import os
import sys
import time

import bootversion
from common import JOBS, ROOT, SRC, STAGE1, run, source_version

TARGETS = ["coldstart", "ocamlc", "ocamllex"]
VERSION_FROM_BINARY = os.path.join(STAGE1, "VERSION_FROM_BINARY")


def setup():
    """The scripts standing for boot/ocamlc and boot/ocamllex (rewritten
    only if they change, so that make does not rebuild everything), and
    stdlib/sys.ml with the version of the boot compiler."""
    if not os.path.exists(os.path.join(STAGE1, "Makefile.config")):
        raise SystemExit("configure first: python3 bootstrap/configure.py")
    for tool in ("ocamlc", "ocamllex"):
        path = os.path.join(STAGE1, "boot", tool)
        script = ('#!/bin/sh\nexec %s %s run --argv0 "$0" -- "$@"\n' % (
            sys.executable, os.path.join(ROOT, "bootstrap", tool + ".py"))
        ).encode()
        with open(path, "rb") as f:
            if f.read() == script:
                continue
        with open(path, "wb") as f:
            f.write(script)
        os.chmod(path, 0o755)
    version = bootversion.version_of(os.path.join(SRC, "boot", "ocamlc"))
    if version is not None and version != source_version():
        print("boot/ocamlc has the version %s, the sources %s: "
              "stdlib/sys.ml with %s" % (version, source_version(), version),
              flush=True)
        bootversion.set_sys_ml(os.path.join(STAGE1, "stdlib", "sys.ml"),
                               version)
        with open(VERSION_FROM_BINARY, "w") as f:
            f.write(version)


def build(jobs, targets):
    setup()
    make = ["make", "-j%d" % jobs,
            "BOOT_OCAMLC=$(ROOTDIR)/boot/ocamlc",
            "BOOT_OCAMLLEX=$(ROOTDIR)/boot/ocamllex"]
    start = time.time()
    for target in targets:
        status = run(make + [target], cwd=STAGE1)
        print("[%s: status %d, %.0f s so far]"
              % (target, status, time.time() - start), flush=True)
        if status != 0:
            return status
    return 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("-j", type=int, default=JOBS, dest="jobs")
    parser.add_argument("targets", nargs="*",
                        help="targets of the OCaml Makefile")
    args = parser.parse_args(argv[1:])
    return build(args.jobs, args.targets or TARGETS)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
