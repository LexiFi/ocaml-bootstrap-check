"""Verify OCaml's bootstrap binaries: rebuild boot/ocamlc and boot/ocamllex
from the sources, with camlpyrun (never running them), and compare.

    python3 bootstrap/verify.py [-j N]
                                [--interpreter camlpyrun|byterun|rustrun]
                                [--json FILE] [--log FILE]

ocaml/ must be a git checkout of the commit to check: one where boot/ is
what `make bootstrap` makes from the sources of that commit, i.e. the last
commit that changed boot/ocamlc (on trunk, the sources usually change
after that, until the next bootstrap). The steps, from scratch:

  configure   ocaml/: ./configure (without zstd), and the C programs that
              are needed: runtime/primitives (a list), yacc/ocamlyacc
  byterun     with --interpreter byterun: build byterun (C, byterun/),
              with the runtime library of these sources
  rustrun     with --interpreter rustrun: build rustrun (Rust, rustrun/,
              with cargo: on the PATH, or in ~/.cargo/bin)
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
  unverified  a step failed (e.g. camlpyrun does not handle something
              in these sources): nothing is known about the binaries

The interpreter is camlpyrun by default (see bootstrap/interpreter.py).

The exit status is 0 unless something went wrong in this script itself.
"""

import datetime
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "bootstrap"))

import bootversion  # noqa: E402
import interpreter  # noqa: E402
OCAML = os.path.join(ROOT, "ocaml")
BUILD = os.path.join(ROOT, "bootstrap", "_build")
STAGE2 = os.path.join(BUILD, "stage2")
CONFIGURE = ["--disable-native-compiler", "--disable-ocamldoc",
             "--disable-debugger", "--without-zstd"]
TOOLS = ("ocamlc", "ocamllex")


def git(*args):
    return subprocess.run(["git", "-C", OCAML] + list(args), check=True,
                          capture_output=True, text=True).stdout.strip()


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ")


def steps(jobs):
    """(name, command, directory) of each step."""
    python = sys.executable
    byterun = []
    if interpreter.name() == "rustrun":
        cargo = shutil.which("cargo") or os.path.expanduser(
            "~/.cargo/bin/cargo")
        byterun = [("rustrun", [cargo, "build", "--release", "--quiet"],
                    os.path.join(ROOT, "rustrun"))]
    if interpreter.name() == "byterun":
        byterun = [("byterun", [
            "sh", "-c", "make -j%d runtime/libcamlrun.a runtime/prims.o && "
            "make -C ../byterun clean && make -C ../byterun -j%d byterun"
            % (jobs, jobs)], OCAML)]
    return [
        ("configure", ["sh", "-c", "./configure -q %s && make -j%d "
                       "runtime/primitives yacc/ocamlyacc"
                       % (" ".join(CONFIGURE), jobs)], OCAML),
    ] + byterun + [
        ("ocamllex", [python, "bootstrap/ocamllex.py"], ROOT),
        ("prepare", [python, "bootstrap/ocamlc.py", "prepare"], ROOT),
        ("stage1", [python, "bootstrap/stage1.py", "-j", str(jobs)], ROOT),
        ("stage2", [python, "bootstrap/stage2.py", "-j", str(jobs)], ROOT),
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
                               stderr=subprocess.STDOUT,
                               env=dict(os.environ, PYTHONPATH=ROOT))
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
        "commit": git("rev-parse", "HEAD"),
        "commit_date": git("log", "-1", "--format=%cI"),
        "commit_subject": git("log", "-1", "--format=%s"),
        "boot": {tool: {"blob": git("rev-parse", "HEAD:boot/" + tool)}
                 for tool in TOOLS},
        "camlpyrun_commit": subprocess.run(
            ["git", "-C", ROOT, "rev-parse", "HEAD"], capture_output=True,
            text=True).stdout.strip(),
        "python": sys.version.split()[0],
        "interpreter": interpreter.name(),
        "started": now(),
        "steps": {},
    }
    if git("status", "--porcelain", "--untracked-files=no", "--", "boot"):
        raise SystemExit("ocaml/boot/ has local changes")
    # From scratch (what earlier runs built is for other sources)
    for d in ("ocamllex", "stage1", "stage2"):
        shutil.rmtree(os.path.join(BUILD, d), ignore_errors=True)
    for name, command, cwd in steps(jobs):
        status, duration, tail = run_step(name, command, cwd, log)
        result["steps"][name] = round(duration)
        if name == "stage2" and status in (0, 1):
            break
        if status != 0:
            result.update(state="unverified", failed_step=name,
                          error="\n".join(tail))
            break
    else:
        raise AssertionError("stage2 did not run")
    # The version inside boot/ocamlc, if not that of the sources (stage1.py
    # then builds with it; see bootstrap/bootversion.py)
    version = bootversion.version_of(os.path.join(OCAML, "boot", "ocamlc"))
    if version is not None and version != git("show", "HEAD:VERSION").split(
            "\n")[0].strip():
        result["version_from_binary"] = version
    if "failed_step" not in result:
        identical = True
        for tool in TOOLS:
            ours = sha256(os.path.join(STAGE2, "boot", tool))
            theirs = sha256(os.path.join(OCAML, "boot", tool))
            result["boot"][tool].update(sha256=theirs, rebuilt_sha256=ours,
                                        identical=ours == theirs)
            identical = identical and ours == theirs
        result["state"] = "verified" if identical else "mismatch"
    result["finished"] = now()
    return result


def main(argv):
    args = argv[1:]
    jobs, json_file, log_file = 8, None, os.devnull
    while args:
        option = args.pop(0)
        if option == "-j" and args:
            jobs = int(args.pop(0))
        elif option == "--json" and args:
            json_file = args.pop(0)
        elif option == "--log" and args:
            log_file = args.pop(0)
        elif option == "--interpreter" and args:
            os.environ["BOOTSTRAP_INTERPRETER"] = args.pop(0)
            interpreter.name()          # (checks it)
        else:
            print(__doc__)
            return 2
    with open(log_file, "w") as log:
        result = verify(jobs, log)
    print("==== result: %s" % result["state"])
    if json_file:
        with open(json_file, "w") as f:
            json.dump(result, f, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
