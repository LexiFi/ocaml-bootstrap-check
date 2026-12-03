"""Step 21: build the compiler with the interpreted ocamlc (stage 1).

    python3 bootstrap/stage1.py [-j N] [TARGET...]

builds, in bootstrap/_build/stage1 (a clone of ocaml/, configured as
ocaml/ is), the given targets of the OCaml Makefile (default: coldstart,
i.e. the standard library, then ocamlc and ocamllex), with boot/ocamlc and
boot/ocamllex (binaries) replaced by scripts running the interpreted
ocamlc (bootstrap/bin/ocamlc, through a server, see camlpyrun/server.py)
and the bootstrapped ocamllex (bootstrap/bin/ocamllex). They are run
directly, not by boot/ocamlrun, but with the same program name (written
in .cmt files). Then compares
the compiled files with those of the reference build, if present.

    python3 bootstrap/stage1.py reference

makes the reference build (for development: an oracle): the same
targets, built by the real compiler (boot/ocamlc) in the same directory
(the compiled files contain its path), then moved to
bootstrap/_build/reference.

    python3 bootstrap/stage1.py compare

only compares.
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
REF = os.path.join(ROOT, "bootstrap", "_build", "reference")
TARGETS = ["coldstart", "ocamlc", "ocamllex"]
BIN = os.path.join(ROOT, "bootstrap", "bin")
CONFIGURE = ["--disable-native-compiler", "--disable-ocamldoc",
             "--disable-debugger", "--without-zstd"]
sys.path.insert(0, os.path.join(ROOT, "bootstrap"))

import bootversion  # noqa: E402
import ocamlc  # noqa: E402


def run(cmd, **kwargs):
    print("+ " + " ".join(cmd), flush=True)
    return subprocess.run(cmd, **kwargs).returncode


def setup(boot=False):
    """The source tree, configured, without the boot compiler (unless
    `boot`)."""
    if os.path.exists(os.path.join(STAGE1, "Makefile.config")):
        return 0
    if os.path.exists(STAGE1):
        shutil.rmtree(STAGE1)
    # The files of the commit checked out in ocaml/ (whatever its build
    # products, and also for a partial clone)
    os.makedirs(STAGE1)
    archive = subprocess.Popen(["git", "-C", OCAML, "archive", "HEAD"],
                               stdout=subprocess.PIPE)
    extract = subprocess.run(["tar", "-x", "-C", STAGE1],
                             stdin=archive.stdout)
    archive.stdout.close()
    if archive.wait() != 0 or extract.returncode != 0:
        return 1
    if not boot:
        for tool in ("ocamlc", "ocamllex"):
            path = os.path.join(STAGE1, "boot", tool)
            with open(path, "w") as f:
                f.write('#!/bin/sh\nexec %s %s --argv0 "$0" "$@"\n' % (
                    sys.executable, os.path.join(BIN, tool)))
            os.chmod(path, 0o755)
    status = run(["./configure", "-q"] + CONFIGURE, cwd=STAGE1,
                 stdout=subprocess.DEVNULL)
    if status == 0 and not boot:
        # The version inside the boot compiler, if it is not that of the
        # sources (see bootversion.py)
        version = bootversion.version_of(os.path.join(OCAML, "boot",
                                                      "ocamlc"))
        if version is not None and version != source_version():
            print("boot/ocamlc has the version %s, the sources %s: "
                  "stdlib/sys.ml with %s" % (version, source_version(),
                                             version), flush=True)
            bootversion.set_sys_ml(os.path.join(STAGE1, "stdlib", "sys.ml"),
                                   version)
    return status


def source_version():
    with open(os.path.join(OCAML, "VERSION")) as f:
        return f.readline().strip()


def reference(jobs):
    """The reference build (see the module's docstring)."""
    if os.path.exists(REF):
        print("%s exists" % REF)
        return 0
    aside = STAGE1 + ".aside"
    if os.path.exists(STAGE1):
        os.rename(STAGE1, aside)
    try:
        status = setup(boot=True)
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
    if setup() != 0:
        return 1
    make = ["make", "-j%d" % jobs,
            "BOOT_OCAMLC=$(ROOTDIR)/boot/ocamlc",
            "BOOT_OCAMLLEX=$(ROOTDIR)/boot/ocamllex"]
    start = time.time()
    with (ocamlc.Server() if ocamlc.can_serve() else ocamlc.NoServer()) \
            as server:
        env = dict(os.environ)
        if hasattr(server, "socket"):
            env["CAMLPYRUN_OCAMLC_SOCKET"] = server.socket
        for target in targets:
            status = run(make + [target], cwd=STAGE1, env=env)
            print("[%s: status %d, %.0f s so far]"
                  % (target, status, time.time() - start), flush=True)
            if status != 0:
                return status
    return 0


def compare():
    """Compare the compiled files with those of ocaml_ref/."""
    if not os.path.exists(REF):
        print("no reference build in %s" % REF)
        return 0
    same, different, missing = 0, [], 0
    for directory, _, files in os.walk(STAGE1):
        if "/.git" in directory:
            continue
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
    args = argv[1:]
    if args == ["compare"]:
        return compare()
    if args == ["reference"]:
        return reference(8)
    jobs = 8
    if args[:1] == ["-j"]:
        jobs, args = int(args[1]), args[2:]
    status = build(jobs, args or TARGETS)
    compare()
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv))
