"""Verify OCaml's bootstrap binaries: rebuild boot/ocamlc and boot/ocamllex
from the sources, with an OCaml interpreter written in Rust (interpreter/),
never running them, and compare.

    python3 bootstrap/verify.py [-j N] [--json FILE] [--log FILE]

ocaml/ must be a git checkout of the commit to check: one where boot/ is
what `make bootstrap` makes from the sources of that commit, i.e. the last
commit that changed boot/ocamlc (on trunk, the sources usually change
after that, until the next bootstrap). The steps, from scratch:

  configure   the files of the commit, configured, in bootstrap/_build
              (ocaml/ is only read), and the C programs that are needed:
              runtime/primitives (a list), yacc/ocamlyacc
              (bootstrap/configure.py)
  interpreter build the interpreter (interpreter/, with cargo: on the
              PATH, or in ~/.cargo/bin)
  ocamllex    bootstrap ocamllex from its sources (bootstrap/ocamllex.py)
  prepare     generate the sources that the build generates
              (bootstrap/ocamlc.py prepare)
  stage1      build the stdlib, ocamlc and ocamllex with the interpreted
              ocamlc (bootstrap/stage1.py)
  stage2      with them, `make coreboot`, and compare the resulting
              boot/ocamlc and boot/ocamllex with those of the commit
              (bootstrap/stage2.py)

The result (also written as JSON with --json) is one of:

  verified    the rebuilt binaries are identical to the commit's
  mismatch    they are different
  unverified  a step failed (e.g. the interpreter does not handle something
              in these sources): nothing is known about the binaries

The exit status is 0 unless something went wrong in this script itself.
"""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time

from common import BUILD, JOBS, OCAML, ROOT, STAGE1, STAGE2, TOOLS, git, now


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def committed_sha256(tool):
    """The sha256 of boot/TOOL in the commit of ocaml/."""
    blob = subprocess.run(["git", "-C", OCAML, "show", "HEAD:boot/" + tool],
                          check=True, capture_output=True).stdout
    return hashlib.sha256(blob).hexdigest()


def steps(jobs):
    """(name, command, directory) of each step."""
    python = sys.executable
    cargo = shutil.which("cargo") or os.path.expanduser("~/.cargo/bin/cargo")
    j = ["-j", str(jobs)]
    return [
        ("configure", [python, "bootstrap/configure.py"] + j, ROOT),
        ("interpreter", [cargo, "build", "--release", "--quiet"],
         os.path.join(ROOT, "interpreter")),
        ("ocamllex", [python, "bootstrap/ocamllex.py"], ROOT),
        ("prepare", [python, "bootstrap/ocamlc.py", "prepare"], ROOT),
        ("stage1", [python, "bootstrap/stage1.py"] + j, ROOT),
        ("stage2", [python, "bootstrap/stage2.py"] + j, ROOT),
    ]


def run_step(name, command, cwd, log):
    """Run a step, its output going to the terminal and to the log; return
    its exit status, duration and the last lines of its output."""
    banner = "==== %s: %s" % (name, " ".join(command))
    print(banner, flush=True)
    log.write(banner + "\n")
    log.flush()
    start = time.time()
    process = subprocess.Popen(command, cwd=cwd, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT)
    tail = []
    for line in iter(process.stdout.readline, b""):
        sys.stdout.buffer.write(line)
        sys.stdout.flush()
        log.write(line.decode("utf-8", "replace"))
        tail = (tail + [line.decode("utf-8", "replace").rstrip()])[-40:]
    status = process.wait()
    duration = time.time() - start
    log.write("==== %s: exit status %d (%.0f s)\n" % (name, status, duration))
    log.flush()
    return status, duration, tail


def verify(jobs, log):
    result = {
        "commit": git(OCAML, "rev-parse", "HEAD"),
        "commit_date": git(OCAML, "log", "-1", "--format=%cI"),
        "commit_subject": git(OCAML, "log", "-1", "--format=%s"),
        "boot": {tool: {"blob": git(OCAML, "rev-parse", "HEAD:boot/" + tool)}
                 for tool in TOOLS},
        "checker_commit": git(ROOT, "rev-parse", "HEAD"),
        "python": sys.version.split()[0],
        "started": now(),
        "steps": {},
    }
    # From scratch (what earlier runs built is for other sources)
    for d in ("src", "ocamllex", "stage1", "stage2"):
        shutil.rmtree(os.path.join(BUILD, d), ignore_errors=True)
    for name, command, cwd in steps(jobs):
        status, duration, tail = run_step(name, command, cwd, log)
        result["steps"][name] = round(duration)
        if status != 0:
            result.update(state="unverified", failed_step=name,
                          error="\n".join(tail))
            break
    # The version inside boot/ocamlc, if not that of the sources (stage1.py
    # then builds with it; see bootstrap/bootversion.py)
    version_file = os.path.join(STAGE1, "VERSION_FROM_BINARY")
    if os.path.exists(version_file):
        with open(version_file) as f:
            result["version_from_binary"] = f.read()
    if "failed_step" not in result:
        identical = True
        for tool in TOOLS:
            ours = sha256(os.path.join(STAGE2, "boot", tool))
            theirs = committed_sha256(tool)
            result["boot"][tool].update(sha256=theirs, rebuilt_sha256=ours,
                                        identical=ours == theirs)
            identical = identical and ours == theirs
        result["state"] = "verified" if identical else "mismatch"
    result["finished"] = now()
    return result


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("-j", type=int, default=JOBS, dest="jobs")
    parser.add_argument("--json", help="write the result there")
    parser.add_argument("--log", default=os.devnull,
                        help="write the output of the steps there")
    args = parser.parse_args(argv[1:])
    with open(args.log, "w") as log:
        result = verify(args.jobs, log)
    print("==== result: %s" % result["state"])
    if args.json:
        with open(args.json, "w") as f:
            json.dump(result, f, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
