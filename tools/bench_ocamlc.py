"""Time the interpreted ocamlc on a few compilations of the standard
library's first units, through a server (see bootstrap/ocamlc.py), and
check that it writes the same files as the real ocamlc.

    python3 tools/bench_ocamlc.py [mli|ml|fmt ...]     (default: mli ml)

Needs `python3 bootstrap/ocamlc.py hello` (for the sources and the .cmi
files they need) and the reference build in ocaml_ref/: OCaml's sources
of the same version, built with `./configure --without-zstd` (a
development aid, outside the checking chain). Set CAMLPYRUN_PROFILE=FILE
to profile the compilations (the last one wins).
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

HELLO = os.path.join(ROOT, "bootstrap", "_build", "hello")
REF = os.path.join(ROOT, "ocaml_ref")
N = ["-nostdlib", "-nopervasives"]
STEPS = {   # name -> (arguments, file written)
    "mli": (N + ["-no-alias-deps", "-w", "-49", "-c", "stdlib.mli"],
            "stdlib.cmi"),
    "ml": (N + ["-no-alias-deps", "-w", "-49", "-c", "stdlib.ml"],
           "stdlib.cmo"),
    "fmt": (N + ["-c", "camlinternalFormatBasics.ml"],
            "camlinternalFormatBasics.cmo"),
}


def main(names):
    work = tempfile.mkdtemp(prefix="camlpyrun-bench-")
    reference = os.path.join(work, "reference")
    test = os.path.join(work, "test")
    for d in (reference, test):
        shutil.copytree(HELLO, d)
    # The real ocamlc, for reference (it also writes the .cmi files the
    # compilations need)
    real = [os.path.join(REF, "runtime", "ocamlrun"),
            os.path.join(REF, "ocamlc")]
    for args in (N + ["-c", "camlinternalFormatBasics.mli"],
                 N + ["-c", "camlinternalFormatBasics.ml"],
                 STEPS["mli"][0], STEPS["ml"][0]):
        subprocess.run(real + args, cwd=reference, check=True)
        subprocess.run(real + args, cwd=test, check=True)
    status = 0
    start = time.time()
    with ocamlc.Server() as server:
        print("server ready: %.1f s" % (time.time() - start), flush=True)
        for name in names:
            args, output = STEPS[name]
            os.remove(os.path.join(test, output))
            start = time.time()
            r = subprocess.run(server.command + args, cwd=test,
                               env=dict(os.environ, PYTHONPATH=ROOT))
            same = r.returncode == 0 and filecmp.cmp(
                os.path.join(test, output), os.path.join(reference, output),
                shallow=False)
            print("%s: %.1f s, %s" % (name, time.time() - start,
                                      "same" if same else "DIFFERENT"),
                  flush=True)
            status = status or not same
    shutil.rmtree(work)
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:] or ["mli", "ml"]))
