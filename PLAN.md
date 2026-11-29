# camlpyrun — plan

A source-level OCaml interpreter in Python, for bootstrapping OCaml (in the
spirit of camlboot). Priorities: simplest thing that works, readable, easy to
audit, progress in small tested steps.

## Goal and what we trust

**Goal:** `python3 -m camlpyrun` runs the OCaml compiler's own source code to
compile the stdlib and the compiler, producing an `ocamlc` built without any
existing OCaml binary. That `ocamlc` then rebuilds itself and the result is
checked to be byte-identical to `boot/ocamlc`.

**Trusted:** Python, the C runtime (`ocamlrun`, built from its C source) and
this interpreter, which should be small enough to audit in an afternoon or two.

## Design principles

1. **No type checker.** Parse, then evaluate. Signatures and type expressions
   are parsed and mostly ignored (exceptions listed under "fidelity").
2. **Store values the way OCaml does in memory.** Every value is an int, a
   float, a string, or a `Block(tag, fields)`. The compiler writes `.cmi`/`.cmo`
   files with `Marshal`, and `Hashtbl.hash` decides iteration order; both must
   match real OCaml exactly. Constructor tags and record field positions are
   computed from the type declarations in scope.
3. **Run the real stdlib.** Use the actual `stdlib/*.ml` files and implement
   only the `external` C primitives (`caml_*`) in Python.
4. **Readable over clever.** Plain classes, recursive-descent parser,
   tree-walking evaluator. Optimise only when a milestone needs it.
5. **Each step is one commit with tests.** `tests/NNN_name.ml` + `.expected`,
   checked by `run_tests.py`.

## Layout

```
camlpyrun/
  __main__.py   CLI
  lexer.py      tokens
  syntax.py     AST node classes
  parser.py     recursive descent + precedence climbing
  values.py     Block, closures, exceptions, int63 helpers
  eval.py       expressions, patterns, modules
  prims.py      table: "caml_foo" -> Python function
  hash.py       caml_hash, polymorphic variant hash
  marshal.py    output_value / input_value
  driver.py     load files in order, set Sys.argv, run
tests/
run_tests.py
```

## Steps

### Phase A: a small ML language (hand-written mini-prelude)

1. **Scaffolding:** CLI that reads a `.ml` file, test runner.
2. **Lexer:** all tokens (nested comments, `{|quoted|}` strings, escapes,
   `0x`/`0o`/`0b`, `_` in numbers, `~label:`/`?opt:`). *Milestone: tokenizes
   every file of the compiler sources.*
3. **Core expressions:** constants, `let`, `fun`, application, `if`,
   arithmetic/comparison; `print_int`/`print_string` hard-wired. Parser follows
   the precedence table of the OCaml manual.
4. **Data and matching:** tuples, lists, `match`/`function`, `as`,
   or-patterns, `when`, `let rec`, `Match_failure`. Decide deep-recursion
   strategy here (big thread stack + recursion limit).
5. **Type declarations:** variants, records; tag computation (constant and
   non-constant constructors numbered separately), field indices,
   `{r with ...}`, paths.
6. **Exceptions:** `exception`, `raise`, `try ... with`, predefined exceptions.
7. **Imperative:** `ref`, `;`, `while`/`for`, mutable fields, `assert`, `lazy`.
8. **Labelled and optional arguments:** closures record parameter labels;
   reordering, partial application, omitted optionals become `None` on full
   application, `?(x = default)`.

### Phase B: modules

9. Structures, `open`, `include`, `module M = ...`, paths, `let module`,
   `let open`, local opens. Signatures parsed and skipped.
10. Functors, `module type`, first-class modules, `module rec`.
11. Multiple files: `foo.ml` becomes `Foo`, loaded in a given dependency order.

### Phase C: the real stdlib

12. `external` declarations linked to `prims.py`: 63-bit ints, `Bytes` as
    `bytearray`, C-style float formatting, buffered channels.
13. Load the real `stdlib.ml` and modules. *Milestone: earlier tests pass on
    the real stdlib.*
14. **Format strings:** convert string literals to formats at run time via the
    stdlib's `CamlinternalFormat` where a format is expected.

### Phase D: fidelity

15. Exact `caml_hash` and polymorphic variant hashes.
16. Exact `Marshal` / `output_value` (sharing, float arrays, strings).
17. Type-derived representation: float records/arrays, `[@@unboxed]`,
    extensible variants / exceptions. Objects left out.
18. `Sys`, `Filename`, file primitives needed by the compiler driver.

### Phase E: bootstrap

19. Interpret `lex/` (ocamllex) to regenerate `lexer.ml` from `lexer.mll`.
20. Interpreted `ocamlc` compiles and links hello world; runs under `ocamlrun`.
21. Interpreted `ocamlc` compiles the stdlib, then the compiler:
    `ocamlc.stage1`.
22. `ocamlc.stage1` (under `ocamlrun`) rebuilds itself; compare with
    `boot/ocamlc`.

## Known risks

- **Speed.** Fixes, in order: convert the AST to Python closures ahead of time
  (3-10x), then PyPy. The interpreter only runs `ocamlc` once (step 21).
- **Deep recursion.** Run in a thread with a large stack, raise
  `sys.setrecursionlimit`.
- **Type-directed disambiguation** of constructors/fields in compiler sources:
  handle case by case, documented.
- **Generated `parsing/parser.ml`** (Menhir output, checked in) is trusted
  as-is; out of scope, stated openly.

## Target and development setup

- Target: **OCaml 5.5.2**. Sources are cloned (not committed) into `ocaml/`:
  `git clone --depth 1 --branch 5.5.2 https://github.com/ocaml/ocaml.git ocaml`
- A local opam switch (`opam switch create . ocaml-base-compiler.5.5.2`,
  in `_opam/`) is used **only as a test oracle** during development (e.g.
  `tools/compare_lexer.py`). It is never part of the bootstrap chain.
- `python3 run_tests.py` runs the unit tests and the program tests.

## Status

- [x] Step 1: scaffolding
- [x] Step 2: lexer. Agrees with the real lexer on all 2924 `.ml`/`.mli`
  files of the 5.5.2 tree except 2 testsuite files exercising Unicode
  normalisation/validation (deliberately not implemented).

## Open questions

1. `.expected` files produced with a real OCaml, or written by hand?
2. PyPy acceptable as a fallback? Minimum CPython version?
