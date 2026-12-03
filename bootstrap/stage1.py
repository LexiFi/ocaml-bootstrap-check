"""Build the compiler with the interpreted ocamlc (stage 1).

    python3 bootstrap/stage1.py [-j N] [TARGET...]

builds, in bootstrap/_build/stage1 (the configured sources, see
configure.py), the given targets of the OCaml Makefile (default:
coldstart, i.e. the standard library, then ocamlc and ocamllex), with
boot/ocamlc and boot/ocamllex (binaries) replaced by scripts running the
interpreted ocamlc and the bootstrapped ocamllex (`ocamlc.py run`,
`ocamllex.py run`). They are run directly, not by boot/ocamlrun, but with
the same program name (written in .cmt files). Then compares the compiled
files with those of the reference build, if present.

If the version inside ocaml/boot/ocamlc is not that of the sources (see
bootversion.py), stdlib/sys.ml is made with it, and the version is written
to bootstrap/_build/stage1/VERSION_FROM_BINARY.

    python3 bootstrap/stage1.py reference [-j N]

makes the reference build (for development: an oracle): the same
targets, built by the real compiler (boot/ocamlc) in the same directory
(the compiled files contain its path), then moved to
bootstrap/_build/reference.

    python3 bootstrap/stage1.py compare

only compares.
"""

import argparse
import filecmp
import os
import shutil
import sys
import time

import bootversion
from common import BUILD, JOBS, ROOT, SRC, STAGE1, run, source_version
from configure import configured_tree

REF = os.path.join(BUILD, "reference")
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


def reference(jobs):
    """The reference build (see the module's docstring)."""
    if os.path.exists(REF):
        print("%s exists" % REF)
        return 0
    aside = STAGE1 + ".aside"
    if os.path.exists(STAGE1):
        os.rename(STAGE1, aside)
    try:
        status = configured_tree(STAGE1)
        for target in TARGETS:
            if status == 0:
                status = run(["make", "-j%d" % jobs, target], cwd=STAGE1)
        if status == 0:
            os.rename(STAGE1, REF)
        return status
    finally:
        if os.path.exists(STAGE1):
            shutil.rmtree(STAGE1)
        if os.path.exists(aside):
            os.rename(aside, STAGE1)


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


def compare():
    """Compare the compiled files with those of the reference build."""
    if not os.path.exists(REF):
        print("no reference build in %s" % REF)
        return 0
    same, different, missing = 0, [], 0
    for directory, _, files in os.walk(STAGE1):
        for f in files:
            if not f.endswith((".cmi", ".cmo", ".cma", ".cmt", ".cmti")) \
                    and f not in ("ocamlc", "ocamllex"):
                continue
            path = os.path.join(directory, f)
            relative = os.path.relpath(path, STAGE1)
            if relative in ("boot/ocamlc", "boot/ocamllex"):
                continue        # the scripts standing for them
            reference = os.path.join(REF, relative)
            if not os.path.exists(reference):
                missing += 1
            elif filecmp.cmp(path, reference, shallow=False):
                same += 1
            else:
                different.append(relative)
    for f in sorted(different):
        print("DIFFERENT: " + f)
    print("%d identical, %d different, %d not in the reference build"
          % (same, len(different), missing))
    return 1 if different else 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("-j", type=int, default=JOBS, dest="jobs")
    parser.add_argument("targets", nargs="*",
                        help="targets, or `reference`, or `compare`")
    args = parser.parse_args(argv[1:])
    if args.targets == ["compare"]:
        return compare()
    if args.targets == ["reference"]:
        return reference(args.jobs)
    status = build(args.jobs, args.targets or TARGETS)
    compare()
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
