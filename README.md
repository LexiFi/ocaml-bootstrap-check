# camlpyrun

An interpreter of OCaml written in Python, simple enough to read, to
bootstrap the OCaml compiler without trusting an existing OCaml binary.

It runs the compiler's own sources to build the standard library and the
compiler (stage 1), which then bootstraps itself with OCaml's Makefile
(stage 2). For OCaml's trunk and its branches 5.1 to 5.6, the result,
`boot/ocamlc` and `boot/ocamllex`, is byte-identical to the bootstrap
binaries checked into OCaml's repository: they are reproduced from the
sources, without ever running them. What is trusted: Python (CPython
3.11 or later), the C compiler (for the runtime, `ocamlrun`), and the
sources.

## Reading the code

The interpreter is in `camlpyrun/`. Its package docstring,
[`camlpyrun/__init__.py`](camlpyrun/__init__.py), gives a reading order:
each module starts with a docstring that says what it does and how it
fits with the others. Run a program with `python3 -m camlpyrun FILE.ml`.

## Verifying OCaml's bootstrap binaries

    git clone https://github.com/ocaml/ocaml.git ocaml
    git -C ocaml checkout 5.5.2
    python3 bootstrap/verify.py --json result.json

(about 25 minutes with 8 cores) builds the C runtime and tools, rebuilds
`boot/ocamlc` and `boot/ocamllex` from the sources, and compares them with
those of the commit. The result is `verified`, `mismatch`, or
`unverified` if camlpyrun could not get through the sources. For a
branch, check the last commit that changed `boot/ocamlc` (on trunk, the
sources usually change after it, until the next bootstrap).

With `--interpreter byterun`, the interpreter is byterun, a translation of
camlpyrun to C linked with OCaml's runtime (see
[`byterun/README.md`](byterun/README.md)): the C compiler is then the
only tool to trust, and the check takes 2 to 3 minutes. Compiling
`parsing/parser.ml` needs about 6 GB of memory.

With `--interpreter rustrun`, the interpreter is rustrun, a translation
of byterun to safe Rust, with a runtime of its own (see
[`rustrun/README.md`](rustrun/README.md)): the tools to trust are then
the Rust compiler and the C compiler (for `ocamlrun`, which runs stage
2), and the interpreter is memory-safe. The check takes about 4 minutes
(cargo must be installed).

## Status page

[![OCaml bootstrap](https://img.shields.io/endpoint?url=https://nojb.github.io/ocaml-bootstrap-check/badge.json)](https://nojb.github.io/ocaml-bootstrap-check/)

<https://nojb.github.io/ocaml-bootstrap-check/>

The workflow `.github/workflows/bootstrap-status.yml` checks, every hour,
whether the last commit that changed `boot/ocamlc` on each branch of OCaml
(trunk and the 5.x branches from 5.1, one job per branch to check) is verified,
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

    python3 run_tests.py

The expected outputs of the program tests (`tests/*.expected`) come from
the real OCaml.

## Development: the reference build

Some development tools compare camlpyrun with the real OCaml compiler:
`tools/bench_ocamlc.py`, the oracle for disambiguation hints
(`tools/oracle_constructors.ml`), and `bootstrap/stage1.py` when
debugging. They use a normal build of OCaml in `ocaml_ref/` (ignored by
git), which is never part of a check:

    git clone --depth 1 --branch 5.5.2 https://github.com/ocaml/ocaml.git ocaml_ref
    (cd ocaml_ref && ./configure --without-zstd && make)

(Without zstd, as the bootstrap configures OCaml, so that the outputs can be
compared byte for byte.)
