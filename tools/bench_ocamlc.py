"""Development aids for the interpreted ocamlc (see bootstrap/ocamlc.py),
outside the checking chain. Both need the sources (bootstrap/configure.py,
ocamlc.py prepare) and the reference build (`bootstrap/stage1.py
reference`), whose ocamlc and ocamlrun they use.

    python3 tools/bench_ocamlc.py hello

compiles hello world with the interpreted ocamlc, from the standard
library's first units, and runs it;

    python3 tools/bench_ocamlc.py [mli|ml|fmt ...]     (default: mli ml)

times the interpreted ocamlc on a few of those compilations, and checks
that it writes the same files as the real ocamlc.
"""

import filecmp
import os
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "bootstrap"))
import ocamlc  # noqa: E402
from common import BUILD, SRC  # noqa: E402

HELLO = os.path.join(BUILD, "hello")
REF = os.path.join(BUILD, "reference")
OCAMLRUN = os.path.join(REF, "runtime", "ocamlrun")
N = ["-nostdlib", "-nopervasives"]
STEPS = {   # name -> (arguments, file written)
    "mli": (N + ["-no-alias-deps", "-w", "-49", "-c", "stdlib.mli"],
            "stdlib.cmi"),
    "ml": (N + ["-no-alias-deps", "-w", "-49", "-c", "stdlib.ml"],
           "stdlib.cmo"),
    "fmt": (N + ["-c", "camlinternalFormatBasics.ml"],
            "camlinternalFormatBasics.cmo"),
}


def expand_module_aliases(text):
    """What stdlib/expand_module_aliases.awk does to stdlib.ml{,i}: after
    the line (*MODULE_ALIASES*), `module List = List` becomes `module List
    = Stdlib__List` (without the line directive and the documentation
    comments that it adds)."""
    out = []
    aliases = False
    for line in text.split("\n"):
        words = line.split()
        if not aliases:
            aliases = "(*MODULE_ALIASES*)" in line
            if aliases:
                continue
        elif words[:1] == ["module"]:
            line = "module %s = Stdlib__%s" % (words[1], words[3])
        out.append(line)
    return "\n".join(out)


def sources():
    """The sources of hello world and of the units it needs, preprocessed
    as by stdlib/Makefile, in HELLO."""
    if not os.path.exists(REF):
        raise SystemExit("no reference build: "
                         "python3 bootstrap/stage1.py reference")
    os.makedirs(HELLO, exist_ok=True)

    def put(name, text):
        with open(os.path.join(HELLO, name), "w", encoding="latin-1") as f:
            f.write(text)

    def get(name):
        with open(os.path.join(SRC, "stdlib", name), encoding="latin-1") as f:
            return f.read()
    for name in ("camlinternalFormatBasics.ml", "camlinternalFormatBasics.mli",
                 "std_exit.ml"):
        put(name, get(name))
    for name in ("stdlib.ml", "stdlib.mli"):
        put(name, expand_module_aliases(get(name)))
    put("hello.ml", 'let () = print_endline "Hello, world!"\n')
    # (the header of executables)
    shutil.copy(os.path.join(REF, "stdlib", "runtime-launch-info"), HELLO)


def hello():
    """Compile and run hello world with the interpreted ocamlc."""
    sources()
    steps = [
        N + ["-c", "camlinternalFormatBasics.mli"],
        N + ["-c", "camlinternalFormatBasics.ml"],
        STEPS["mli"][0],
        STEPS["ml"][0],
        ["-nostdlib", "-I", ".", "-c", "std_exit.ml"],
        ["-nostdlib", "-I", ".", "-c", "hello.ml"],
        N + ["-I", ".", "camlinternalFormatBasics.cmo", "stdlib.cmo",
             "hello.cmo", "std_exit.cmo", "-o", "hello"],
    ]
    for args in steps:
        print("+ ocamlc " + " ".join(args), flush=True)
        start = time.time()
        if subprocess.run(ocamlc.ocamlc_command() + args,
                          cwd=HELLO).returncode != 0:
            return 1
        print("  (%.1f s)" % (time.time() - start), flush=True)
    return subprocess.run([OCAMLRUN, "./hello"], cwd=HELLO).returncode


def bench(names):
    sources()
    work = tempfile.mkdtemp(prefix="ocamlc-bench-")
    reference = os.path.join(work, "reference")
    test = os.path.join(work, "test")
    for d in (reference, test):
        shutil.copytree(HELLO, d)
    # The real ocamlc, for reference (it also writes the .cmi files the
    # compilations need)
    real = [OCAMLRUN, os.path.join(REF, "ocamlc")]
    for args in (N + ["-c", "camlinternalFormatBasics.mli"],
                 N + ["-c", "camlinternalFormatBasics.ml"],
                 STEPS["mli"][0], STEPS["ml"][0]):
        subprocess.run(real + args, cwd=reference, check=True)
        subprocess.run(real + args, cwd=test, check=True)
    status = 0
    for name in names:
        args, output = STEPS[name]
        os.remove(os.path.join(test, output))
        start = time.time()
        r = subprocess.run(ocamlc.ocamlc_command() + args, cwd=test)
        same = r.returncode == 0 and filecmp.cmp(
            os.path.join(test, output), os.path.join(reference, output),
            shallow=False)
        print("%s: %.1f s, %s" % (name, time.time() - start,
                                  "same" if same else "DIFFERENT"),
              flush=True)
        status = status or not same
    shutil.rmtree(work)
    return status


def main(args):
    if args == ["hello"]:
        return hello()
    if not all(name in STEPS for name in args):
        print(__doc__)
        return 2
    return bench(args or ["mli", "ml"])


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
