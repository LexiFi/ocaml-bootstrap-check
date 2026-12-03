# ocaml-bootstrap-check

Rebuild the OCaml compiler's bootstrap binaries from their sources,
without trusting an existing OCaml binary, and compare them with those
checked into OCaml's repository.

`boot/ocamlc` and `boot/ocamllex` are bytecode, made by `make bootstrap`
from the sources of the same repository: rebuilding them needs an OCaml
compiler. Here, an interpreter of OCaml written independently, in Rust
(`interpreter/`), runs the compiler's own sources to build the standard
library and the compiler (stage 1), which then bootstraps itself with
OCaml's Makefile (stage 2). For OCaml's trunk and its branches 5.1 to
5.6, the result is byte-identical to the checked-in binaries: they are
reproduced from the sources, without ever running them.

What is trusted: the Rust compiler (for the interpreter), the C compiler
(for the runtime, `ocamlrun`, which runs stage 2), Python (for the
scripts that drive the build), and the sources. The interpreter is not
meant to be trusted absolutely either: for the binaries to be
compromised, an attacker would have to have compromised both OCaml's
sources and those of an independent interpreter, consistently.

## Reading the code

The interpreter is in `interpreter/` (see
[`interpreter/README.md`](interpreter/README.md)): Rust, the standard
library only, with a runtime of its own, and no `unsafe` code but the
calls to the C library's `printf`, `strtod` and mathematical functions
(`interpreter/src/runtime/ffi.rs`). Its crate documentation, [`interpreter/src/lib.rs`](interpreter/src/lib.rs),
gives a reading order: each module starts with a comment that says what
it does and how it fits with the others. Run a program with

    (cd interpreter && cargo build --release)
    interpreter/target/release/interpreter FILE.ml...

The scripts of the bootstrap are in `bootstrap/`, each with a docstring.

## Verifying OCaml's bootstrap binaries

    git clone https://github.com/ocaml/ocaml.git ocaml
    git -C ocaml checkout 5.5.2
    python3 bootstrap/verify.py --json result.json

(about 4 minutes with 8 cores; cargo must be installed) builds the C
runtime and tools and the interpreter, rebuilds `boot/ocamlc` and `boot/ocamllex`
from the sources, and compares them with those of the commit. The result
is `verified`, `mismatch`, or `unverified` if a step failed (e.g. the interpreter
could not get through the sources). For a branch, check the last commit
that changed `boot/ocamlc` (on trunk, the sources usually change after
it, until the next bootstrap). `ocaml/` is only read: the build happens
in copies of its commit, in `bootstrap/_build/`. The largest file, `parsing/parser.ml`,
needs about 3 GB of memory.

## Status page

[![OCaml bootstrap](https://img.shields.io/endpoint?url=https://nojb.github.io/ocaml-bootstrap-check/badge.json)](https://nojb.github.io/ocaml-bootstrap-check/)

<https://nojb.github.io/ocaml-bootstrap-check/>

The workflow `.github/workflows/bootstrap-status.yml` checks, every hour,
whether the last commit that changed `boot/ocamlc` on each branch of OCaml
(trunk and the release branches from 5.1, one job per branch to check) is verified,
and publishes the results on GitHub Pages (branch `gh-pages`).
`badge.json` is the badge of all the branches together,
`badges/BRANCH.json` that of one branch. To set it up on a fork:

1. push the repository to GitHub;
2. run the workflow once (Actions > Bootstrap status > Run workflow);
3. in Settings > Pages, choose "Deploy from a branch", branch `gh-pages`,
   folder `/`.

The page is `site/index.html`, filled in by `tools/bootstrap_status.py`.
The checks only publish data (`status.json`, `history.json`, badges,
logs), which the page loads; the page is deployed by
`.github/workflows/bootstrap-site.yml` when a push changes it (a minute,
without waiting for a check).

## Tests

    (cd interpreter && cargo build --release && cargo test --release)
    python3 run_tests.py

`run_tests.py` runs the program tests (`tests/`) with the interpreter; their
expected outputs (`tests/*.expected`) come from the real OCaml
(`tools/expected.py`). `cargo test` compares the interpreter's runtime with the
real OCaml's, and checks its parser (see `interpreter/README.md`).

## Development: the reference build

Some development tools compare the interpreter with the real OCaml compiler:
`tools/bench_ocamlc.py`, the oracle for disambiguation hints
(`tools/oracle_constructors.ml`, on the `.cmt` files), and
`bootstrap/stage1.py` (which compares its outputs with it). They use the
reference build: the same sources, configured the same way, built by the
real `boot/ocamlc`, in `bootstrap/_build/reference`. It is never part of a
check:

    python3 bootstrap/configure.py && python3 bootstrap/stage1.py reference

## History

The first interpreter was camlpyrun, in Python, written to be simple to
read; then byterun, its translation to C linked with OCaml's runtime, for
speed; then rustrun, a translation of byterun to safe Rust, with a runtime
of its own, now in `interpreter/`. All three verified the same binaries;
rustrun's lexer and parser were checked against byterun's on the 5,957
`.ml` and `.mli` files of the OCaml sources. The other two were then removed: they are in the
history of this repository, up to commit d4a4d60.

## License

GNU Lesser General Public License version 2.1, with the same linking
exception as OCaml (SPDX: `LGPL-2.1-only WITH
OCaml-LGPL-linking-exception`): see [`LICENSE`](LICENSE).
