# ocaml-bootstrap-check

Rebuild the OCaml compiler's bootstrap binaries (`boot/ocamlc` and
`boot/ocamllex`) from their sources, without running any OCaml binary, and
compare them byte for byte with those checked into OCaml's repository: a
*diverse double-compiling* check against "Trusting Trust" attacks. An
interpreter of OCaml written in Rust runs the compiler's own sources to
build a first compiler (stage 1), which then rebuilds itself with OCaml's
own Makefile (stage 2).

- The blog post [Who compiles the compiler? Verifying the OCaml
  bootstrap](https://www.lexifi.com/blog/ocaml/ocaml-bootstrap-check/)
  explains the approach.
- The status page, <https://lexifi.github.io/ocaml-bootstrap-check/>,
  shows the result for trunk and every release branch since 5.1, checked
  every hour.

## Verifying a commit

    git clone https://github.com/ocaml/ocaml.git ocaml
    git -C ocaml checkout 5.5.2
    python3 bootstrap/verify.py --json result.json

This needs Python 3, a C toolchain and cargo, a few minutes on a multicore
machine, and about 3.5 GB of memory. The result is `verified`, `mismatch`,
or `unverified` (a step failed: nothing is known about the binaries). For a
branch, check the last commit that changed `boot/ocamlc`. `ocaml/` is only
read: the build happens in `bootstrap/_build/`.

## Layout

- `interpreter/`: the interpreter (Rust, standard library only); see
  [`interpreter/README.md`](interpreter/README.md).
- `bootstrap/`: the scripts of the check. `verify.py` runs its steps
  (configure, interpreter, ocamllex, prepare, stage1, stage2), each
  documented in its script; `hints/` has the disambiguation hints of each
  version.
- `site/`, `tools/bootstrap_status.py` and `.github/workflows/`: the status
  page and the hourly check. On a fork, run the "Bootstrap status" workflow
  once, then serve GitHub Pages from the `gh-pages` branch.
- `tests/` and `run_tests.py`: the tests.
- `tools/`: development tools, among them the oracle for disambiguation
  (`oracle_constructors.ml`), which reads the `.cmt` files of a reference
  build made by the real `boot/ocamlc` (`python3 bootstrap/configure.py &&
  python3 bootstrap/stage1.py reference`).

## Tests

    (cd interpreter && cargo build --release && cargo test --release)
    python3 run_tests.py

## License

GNU Lesser General Public License version 2.1, with the same linking
exception as OCaml (SPDX: `LGPL-2.1-only WITH
OCaml-LGPL-linking-exception`): see [`LICENSE`](LICENSE).
