# camlpyrun — plan

A source-level OCaml interpreter in Python, for bootstrapping OCaml (in the
spirit of camlboot). Priorities: simplest thing that works, readable, easy to
audit, progress in small tested steps.

## Goal and what we trust

**Goal:** `python3 -m camlpyrun` runs the OCaml compiler's own source code to
compile the stdlib and the compiler, producing an `ocamlc` built without any
existing OCaml binary. That `ocamlc` then rebuilds itself and the result is
checked to be byte-identical to `boot/ocamlc`.

**Trusted:** Python, the C parts of the OCaml sources (`ocamlrun` and
`ocamlyacc`, built from source with a C compiler after `./configure`) and
this interpreter, which should be small enough to audit in an afternoon or
two. Plus one small hand-written file, `bootstrap/ocamllex/lexer.ml` (see
step 19), whose influence is checked away by a fixpoint.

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
  eval.py       environments, constructors (disambiguation), modules
  compiler.py   expressions and patterns compiled to Python closures
  prims.py      the table of primitives: name -> Python function
  translprim.py the primitives the compiler translates ("%addint"...)
  runtime/      the primitives of the C runtime: one module per file of
                ocaml/runtime/*.c (io.py for io.c...), one function per
                primitive, named as in C (caml_ml_output...)
  prelude.py    temporary mini-prelude (unit tests)
  driver.py     load files in order, set Sys.argv, run
  server.py,    the fork server (initialise a program once, run it
  client.py     many times)
tests/
run_tests.py
```

## Steps

### Phase A: a small ML language (hand-written mini-prelude)

1. **Scaffolding:** CLI that reads a `.ml` file, test runner.
2. **Lexer:** all tokens (nested comments, `{|quoted|}` strings, escapes,
   `0x`/`0o`/`0b`, `_` in numbers, `~label:`/`?opt:`). *Milestone: tokenizes
   every file of the compiler sources.*
3. **Core expressions:** constants, `let`, `let rec` (functions), `fun`,
   application, `if`, `;`, arithmetic/comparison; a temporary Python
   mini-prelude (`print_int`, `print_string`, ...). Parser follows the
   precedence table of the OCaml manual. Tail calls don't grow the stack;
   evaluation order matches ocamlc.
4. **Data and matching:** tuples, lists, `option`, `match`/`function`,
   `as`, or-patterns, `when`, constant and range patterns, `Match_failure`
   locations (as reported by ocamlc), polymorphic comparison on blocks.
5. **Type declarations:** variants, records, inline records, GADT syntax;
   tag computation (constant and non-constant constructors numbered
   separately), field indices, `{r with ...}`, field access, polymorphic
   variants (`caml_hash_variant`). Type expressions and annotations are
   parsed and dropped; attributes are skipped.
6. **Exceptions:** `exception`, `raise`, `try ... with`, `match ... with
   exception`, `let exception`, extensible types (`type t += ...`),
   predefined exceptions with their runtime ids; Python's RecursionError is
   Stack_overflow; uncaught exceptions are reported as by the runtime.
7. **Imperative:** `ref`, `while`/`for`, mutable fields and `<-`, arrays
   (`[| |]`, `.()`, float arrays with tag 254), `.[]`, user indexing
   operators (`.%()`), bytes, `assert`, `lazy` (as in CamlinternalLazy),
   recursive values (`let rec l = 1 :: l`). Strings and bytes are both
   bytearray. Dotted names (`Array.get`) are plain names until step 9.
8. **Labelled and optional arguments:** closures record parameter labels;
   arguments are matched at run time as the type checker does
   (`collect_apply_args`), with the closure's parameters standing for the
   function's type: reordering, partial application in any order,
   eliminated optional arguments, labels omitted in total applications,
   defaults computed when the function is fully applied. Arguments are
   evaluated right to left in parameter order, as in ocamlc.

### Phase B: modules

9. Structures, `open`, `include`, `module M = ...`, paths, `let module`,
   `let open`, local opens (`M.(e)`, `M.[...]`, `M.{...}`). Exceptions are
   named after their module path as in ocamlc. Out-of-scope constructors
   and fields are found in a registry of all declared types (see Known
   risks).
10. Signatures and module types (`module M : S`, `module type S`, which
    restrict the components of a module: this matters for `open` and
    `include`), functors (exception names like `Foo.F(X).E`), first-class
    modules, `module rec`.
11. Multiple files: `foo.ml` becomes `Foo`, loaded in a given link order
    (`python3 -m camlpyrun a.ml b.ml ...`); `foo.mli` restricts the unit.

### Phase C: the real stdlib

12. `external` declarations linked to `prims.py` (arity from the arrows of
    the type; labelled externals; unimplemented primitives fail when
    called), `%loc_*` (`__LOC__`...), evaluation order of `|>` and `@@`.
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
    ocamllex's own lexer (lex/lexer.ml) is normally generated by
    boot/ocamllex (a binary): instead, a hand-written lexer runs ocamllex
    on lex/lexer.mll (stage A), then the result does it again (stage B);
    A and B must be equal (`bootstrap/ocamllex.py`). lex/parser.ml comes
    from ocamlyacc (C).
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
- **Type-directed disambiguation** of constructors/fields. The compiler is
  built with warnings 40-42 disabled, so it may use constructors and fields
  that are out of scope, or ambiguous between several types in scope; the
  type checker then picks them by type. `tools/ambiguous_names.ml` counts,
  in the sources of the bytecode compiler, 135 constructor names and 143
  field names declared by several types with different representations.
  What we do: out-of-scope names are looked up in a registry of all
  declared types (accepted if all candidates agree); record expressions
  and patterns pick a type with the right fields. What we don't do yet:
  constructors or fields that are in scope but belong to another type than
  the one the type checker would pick. To be measured when loading the
  compiler; options then: values carrying their constructor's name for
  matching, or a small table of hints. Related: fields of inline records
  (`C of { x : int }`) are put in scope like ordinary record fields.
- **Generated `parsing/parser.ml`** (Menhir output, checked in) is trusted
  as-is; out of scope, stated openly.

## Target and development setup

- Target: **OCaml 5.5.2**. Sources are cloned (not committed) into `ocaml/`:
  `git clone --depth 1 --branch 5.5.2 https://github.com/ocaml/ocaml.git ocaml`
- A local opam switch (`opam switch create . ocaml-base-compiler.5.5.2`,
  in `_opam/`) is used **only as a test oracle** during development (e.g.
  `tools/compare_lexer.py`). It is never part of the bootstrap chain.
- `python3 run_tests.py` runs the unit tests and the program tests.
- `python3 tools/expected.py tests/NNN_foo.ml` writes `NNN_foo.expected` by
  compiling and running the test with the real ocamlc (read it before
  committing); `python3 tools/expected.py --check` re-checks all of them.

## Status

- [x] Step 1: scaffolding
- [x] Step 2: lexer. Agrees with the real lexer on all 2924 `.ml`/`.mli`
  files of the 5.5.2 tree except 2 testsuite files exercising Unicode
  normalisation/validation (deliberately not implemented).
- [x] Step 3: core expressions. About 5 us per OCaml function call on
  CPython 3.14, i.e. the naive speed; optimisation comes later.
- [x] Step 4: data and matching. Match_failure is still a Python-level
  error, it becomes a real OCaml exception in step 6.
- [x] Step 5: type declarations. Module types (`module type S = ...`,
  `(module S)`) wait for step 10.
- [x] Step 6: exceptions. Exception names are qualified by the compilation
  unit (`Foo.E`); qualification by inner modules comes with step 9.
- [x] Step 7: imperative features. `%lazy_force` is implemented in Python;
  with the real stdlib (step 13) it should go through CamlinternalLazy.
- [x] Step 8: labels. Known approximations: (1) the evaluation order of
  labelled arguments follows the parameters of the closure being applied
  only if the function is a variable, and arguments for the closure it
  returns are evaluated in source order; (2) a closure's parameters stand
  for the function's type, so a function whose type has more arrows than
  its syntax (e.g. `let f = g` where g has labels) behaves according to
  the closure eventually reached, which agrees in well-typed programs
  except in rare cases. Primitives don't accept labels yet (step 12,
  `external` with labelled types).
- [x] Step 9: modules (structures).
- [x] Step 10: signatures (coercion keeps only the listed components),
  module types (`with module`, `module type of` a path), functors
  (applicative and generative, curried, functor types), first-class
  modules, recursive modules (placeholders filled in after evaluation).
  Classes and objects are not supported.
- [x] Step 11: compilation units (`driver.py`). Multi-file tests are
  directories `tests/NAME/` with a `files` list.
- [x] Step 12: `external`. The stdlib uses about 120 `%` primitives and
  about 300 `caml_` ones; they get implemented as step 13 needs them.
- [x] Step 13: the real standard library (`driver.Stdlib`): only the units
  a program uses are linked, as by ocamlc; the build's preprocessing is
  reproduced; all 66 units load (1.1 s). Program tests now run with it
  (`--prelude` keeps the Python prelude, used by unit tests).
- [x] Step 14: format strings are converted when matched against the
  constructor `Format` (calling CamlinternalFormat.fmt_ebb_of_string, as
  the type checker does). Printf, Format, Scanf work.
- [x] Step 15: `caml_hash` (runtime/hash.py), exact; exception ids allocated as in
  OCaml (checked through Hashtbl.hash).
- [x] Step 16: Marshal (`runtime/extern.py`, `runtime/intern.py`): byte-
  exact output. Compression is ignored, as by a runtime without zstd
  (the compiler asks for it when writing .cmi files).
- [x] Step 17: float records (tag 254; "all fields float" is decided on
  the field types as written: `float`, `Float.t`, `Stdlib.Float.t`),
  `[@@unboxed]` records and constructors.
- [x] Step 19: ocamllex bootstrapped from source (`bootstrap/ocamllex.py`,
  ~35 s): the fixpoint is reached, and the result is identical to the real
  ocamllex's output on lex/lexer.mll and on parsing/lexer.mll (the
  compiler's lexer, ~110 s). Ports of caml_lex_engine, caml_new_lex_engine
  and caml_parse_engine (`runtime/lexing.py`, `runtime/parsing.py`).
- [x] Step 20: ocamlc runs in the interpreter (`bootstrap/ocamlc.py`:
  `prepare`, then `hello`, ~3 minutes): it compiles camlinternalFormatBasics,
  stdlib, std_exit and a hello world, links them, and ocamlrun (built from
  C) runs the result. Compared with the real ocamlc 5.5.2: .cmi files are
  byte-identical to what it writes without zstd; .cmo files differ only by
  the CRCs of interfaces (which digest the .cmi files, compressed or not);
  in the executable, the CODE, DATA, PRIM and SYMB sections are identical,
  CRCS differs for the same reason, and the launcher header contains the
  configured installation path of ocamlrun.
  **Decided:** the real compiler and ocamlrun use zstd when available
  (configure), which changes CRCs embedded in .cmo files and executables;
  we configure without zstd (`./configure --without-zstd`, also for the
  reference build in ocaml_ref/), so outputs can be byte-identical: with
  this, every file of the hello world build (.cmi, .cmo and the
  executable) is byte-identical to what the real ocamlc writes.
- [x] Speed, part 1: each source file is parsed once; a fork server
  (`--serve SOCKET`, `camlpyrun/server.py`, Unix only, the plain command
  remains the portable path) initialises ocamlc's units once and forks a
  child per compilation (`python3 -m camlpyrun.client SOCKET ARG...`).
  The fixed cost of an ocamlc invocation goes from ~8 s to ~1 s.
- [x] Speed, part 2 (quick wins in the evaluator, measured with
  `tools/bench_ocamlc.py`: compiling stdlib.mli 18.4 s -> 7.5 s, stdlib.ml
  34.9 s -> 13.5 s): dispatch on the node type by decreasing frequency
  instead of a `match` statement (Apply was the last case); `&&`, `|>`...
  recognised by name before evaluating the operator; constructor
  resolution remembered on each node (valid while the constructor in scope
  and the candidates are the same); lookups beyond the frame of a
  structure item cached on it (the frames it chains to no longer change;
  the units placeholder of declare_interfaces forwards to the real
  module); fast paths for a closure or primitive applied to exactly its
  arguments without labels.
- [x] Speed, part 3: expressions and patterns are compiled to Python
  closures (`camlpyrun/compiler.py`): each node is examined once; tail
  calls return a TailCall that `run` loops on; local variables are slots
  of frames (Python lists, one per call), allocated when compiling; the
  environment (modules, constructors, components of structures) is in a
  slot too, and lookups in it are cached by environment (they do not
  change once made). Loop bodies that create closures get a frame per
  iteration. `tools/bench_ocamlc.py`: stdlib.mli 7.5 -> 3.2 s, stdlib.ml
  13.5 -> 6.1 s (from the start of the speed work: 18.4 and 34.9 s).
  A clean stage 1 build (step 21) takes 22 minutes instead of ~50 (stdlib
  4, compiler 17), and is still byte-identical; stage 2 still reproduces
  boot/ocamlc and boot/ocamllex.
- [x] `bootstrap/verify.py`: the whole chain on the commit checked out in
  ocaml/ (configure, bootstrap ocamllex, prepare, stage 1, stage 2), with
  a result: verified, mismatch, or unverified (camlpyrun could not get
  through the sources). OCaml 5.5.2: verified, 25 minutes.
- [x] Status page (`.github/workflows/bootstrap-status.yml`,
  `tools/bootstrap_status.py`, `site/index.html`): every hour, look at the
  last commit that changed boot/ocamlc on a branch of OCaml (OCAML_REF:
  5.5 for now; trunk, 5.7 development, needs work, e.g. new syntax in its
  stdlib); if it was not
  checked yet, check it with verify.py; publish the result on GitHub
  Pages (branch gh-pages, one force-pushed commit; history.json keeps the
  results, badge.json is a shields.io endpoint).
- PyPy (tried with PyPy 3.11, December 2026): the tests pass (after
  raising the stack size limit of the process, which PyPy reads at
  startup), but it is not an option for the bootstrap. In PyPy, floats
  have no identity (equal floats are `is`), so Marshal shares floats that
  the real runtime writes twice: stdlib__Float.cmo and stdlib__Complex.cmo
  differ (OCaml's `==` on floats differs too). It is also not faster in
  this setting: each compilation runs in a fresh forked child for a few
  seconds, mostly JIT warm-up and garbage collection of the inherited
  heap (short compilations 2x slower, the largest, typecore.ml, 1.35x
  faster; the stdlib part of stage 1 took 21 minutes instead of 4).
  Making floats boxed objects would fix the first point at a cost for
  CPython.
- [x] Step 21: `bootstrap/stage1.py` builds the standard
  library and ocamlc with the real Makefile in bootstrap/_build/stage1 (a
  clone of ocaml/), boot/ocamlc and boot/ocamllex being scripts that run
  the interpreted ocamlc (through a server, make -j8) and the bootstrapped
  ocamllex. `stage1.py reference` makes the same build with the real
  boot/ocamlc, at the same path (compiled files contain it), to compare.
  Found so far:
  - Type-directed disambiguation in code paths the hello world did not
    run. To find all the places where the heuristics are wrong, an
    oracle (development only): `tools/oracle_constructors.ml` lists, from
    the .cmt files of the reference build, the type of every use of a
    constructor; with CAMLPYRUN_ORACLE, the interpreter checks each
    resolution against it and logs the hints that would fix it. New
    heuristics: type annotations (`(e : t)`, `let x : t = ...`,
    `(p : t)`), siblings in tuple patterns, exceptions vs. variant
    constructors (handlers only have exceptions; an exception does not
    hide a variant constructor that fits the siblings), stricter arity.
    The hint table has the rest (2 entries so far).
  - An exception hidden by a later type constructor of the same name
    (Ctype.Unify) must still be exported by the interface.
  - Static constants: as ocamlc compiles constant tuples, constructors,
    records, polymorphic variants, `~l:e` for `?l`, __LOC__..., they must
    be the same value each time they are evaluated, or Marshal (.cmi,
    debug info) shares less than with the real compiler.
  - .cmt files contain Sys.argv: the program name must be that of the
    real build (../boot/ocamlc).
  - Evaluation order: `match (e1, ..., en) with` (without exception
    cases) evaluates the components left to right.
  Result (clean build, `make -j8`, ~50 minutes: stdlib ~9, compiler ~40):
  all 990 compiled files (.cmi, .cmo, .cma, .cmt, .cmti, and ocamlc) are
  byte-identical to those of the reference build; the stage 1 ocamlc
  compiles and links programs. No oracle is needed: the hint table has
  2 entries.
- [x] Step 22: `bootstrap/stage2.py` copies the stage 1 tree, makes the
  stage 1 ocamlc and ocamllex its boot/ocamlc and boot/ocamllex, and runs
  `make coreboot` (the first part of `make bootstrap`: rebuild with the
  bootstrap configuration, promote, rebuild, `make compare`): "Fixpoint
  reached, bootstrap succeeded", and the resulting boot/ocamlc and
  boot/ocamllex are byte-identical to those of the OCaml repository
  (~35 s). The bootstrap binaries of OCaml 5.5.2 are reproduced from its
  sources without any OCaml binary: what is trusted is Python, the C
  compiler (runtime/ocamlrun, yacc/ocamlyacc), and the sources, including
  the parser generated by Menhir (boot/menhir/parser.ml, checked-in
  generated code, not bootstrapped here).
  Type-directed disambiguation, without types, is now resolved by: the
  record type remembered in record blocks (`Block.rtype`), the declared
  types of record fields and constructor arguments, sibling constructors
  of a match, arity, block sizes, the file where a name is used and the
  units it mentions, and a hint table for what remains
  (`bootstrap/ocamlc_hints.txt`, one entry so far). The real compiler
  counts ~2500 uses of disambiguation in ocamlc's sources (warnings
  40-42), so patching the sources instead is not realistic.
- [x] Syntax of the compiler sources: all 511 .ml/.mli files of the
  compiler (utils/ parsing/ typing/ lambda/ bytecomp/ file_formats/
  driver/ lex/ boot/menhir/ middle_end/ tools/) and the standard library
  parse. Added: binding operators (`let*`, `and*`), labelled tuples (labels
  dropped: the sources use them in type order), constructor applications
  as constructor arguments in patterns, `p as x :: l`, local opens in
  patterns, `let ( .%() )`, `#t` patterns (tags of polymorphic variant
  types are recorded), and `!r.f` is `(!r).f`.

## Decisions (formerly open questions)

All three recommendations below were adopted (2026-11-30).

### 1. Where do the `.expected` files come from?

Each program test is `tests/NNN_name.ml` plus its expected output. Options:

- **(a) Generated with the real OCaml** (the opam switch): run
  `ocaml tests/NNN_name.ml` and save its output. Quick and correct by
  construction. It also catches things that are easy to get wrong by hand:
  float printing, `Printf` details, and especially **evaluation order**
  (`ocamlc` evaluates function arguments, tuple components, etc. right to
  left; a test like `f (print 1) (print 2)` checks that). It also guarantees
  that every test is a well-typed OCaml program, which matters because our
  interpreter does not type-check and would happily run ill-typed tests.
- **(b) Written by hand.** The test suite then owes nothing to an existing
  OCaml. Slower, error-prone, and misses the cases above.
- **(c) Hybrid (recommended):** generate with OCaml, read the output before
  committing it, and commit the `.expected` files. Running the tests never
  needs OCaml; only adding or regenerating tests does. A script
  (`tools/check_expected.py`) re-checks all committed files against OCaml.

None of these weakens the bootstrap: test expectations never enter the
bootstrap chain, and the final check is the byte-for-byte comparison with
`boot/ocamlc`.

### 2. Which Python(s)?

**Speed.** A tree-walking interpreter on CPython running the whole compiler
may take hours, possibly more; we will only know at step 20. PyPy is often
several times faster on this kind of code.

**Trust.** CPython is built from C source with a C compiler, which gives a
clean story. PyPy is normally built by translating its RPython source with
an existing Python (often PyPy itself), so it adds more binaries to trust.
On the other hand, getting identical output under both CPython and PyPy is
a cheap "diverse double compiling"-style check.

**Minimum version.** The choice interacts with PyPy, whose language level
lags behind CPython (3.11 at the time of my knowledge):

- *3.10*: `match` statements (handy for dispatching on AST nodes), runs on
  any recent PyPy, still shipped by some LTS distributions.
- *3.11*: noticeably faster CPython, still PyPy-compatible, and plain
  Python-to-Python calls no longer use the C stack, which makes deep
  recursion (see Known risks) easier. Calls that go through C (builtins
  calling back into Python, `__call__`) still do.
- *3.12+*: no feature we need, and rules out PyPy for now.

**Recommendation:** standard library only, no third-party packages;
CPython 3.11 as the minimum and the reference; keep the code PyPy-compatible
and use PyPy when speed matters; handle deep recursion with a large thread
stack, which works on both. Ideally the final bootstrap run is done on both.

### 3. Must stage 1 already be byte-identical? (new)

Step 21 produces `ocamlc.stage1` by running the compiler in our interpreter;
step 22 lets stage 1 rebuild itself and compares that with `boot/ocamlc`.

The compiler draws fresh identifiers from global counters, so if our
evaluation order differed from `ocamlc`'s, stage 1 could differ from
`boot/ocamlc` while still being a correct compiler; stage 2 would then still
match. So there are two possible success criteria:

- **Stage 2 matches** (the classic fixpoint): required.
- **Stage 1 already matches**: stronger, and catches interpreter bugs much
  earlier and more precisely, but requires matching `ocamlc`'s evaluation
  order everywhere.

**Recommendation:** aim for stage 1 matching (match right-to-left evaluation
order from the start, it costs little if done early), but treat stage 2 as
the official criterion.
