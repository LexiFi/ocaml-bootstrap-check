# rustrun

An interpreter of OCaml in safe Rust, to bootstrap the OCaml compiler as
camlpyrun and byterun do: memory-safe like camlpyrun, fast like byterun,
and typed.

Unlike byterun, it does not link OCaml's C runtime: the runtime is
rustrun's own, a port of the C (`runtime/` in the OCaml sources). Values
have OCaml's representation, in a heap of its own: blocks with a header,
in a byte vector that only grows, and a value is either a tagged integer
or the address of a block (`src/value.rs`, `src/heap.rs`). So the
runtime's algorithms, which walk blocks, can follow the C line by line,
and produce the same results: the same hashes, the same order in
comparisons, the same marshalled bytes. The interpreter's own data (syntax
tree, compiled code, environments) is ordinary typed Rust; heap values
refer to it by number (a closure's code, an environment, a module).

The crate forbids `unsafe` code (`#![forbid(unsafe_code)]`) and depends on
the standard library only. Nothing is freed, as in byterun: each
compilation is a process of its own.

## Status

The core of the runtime, the parts that must give exactly OCaml's results:

| File | Port of | |
|---|---|---|
| `src/compare.rs` | `runtime/compare.c` | `compare`, `=`, `<`... |
| `src/hash.rs` | `runtime/hash.c` | `Hashtbl.hash`, `String.hash`, polymorphic variants |
| `src/output.rs` | `runtime/extern.c` | `output_value` (Marshal) |
| `src/input.rs` | `runtime/intern.c` | `input_value` |
| `src/custom.rs` | `runtime/ints.c` | `Int32`, `Int64`, `Nativeint` |
| `src/ints.rs` | `runtime/ints.c` | `int_of_string`, `Printf`'s `%d`, `%x`... |
| `src/floats.rs` | `runtime/floats.c` | `float_of_string`, `Printf`'s `%f`, `%e`, `%g`, `%h`, `frexp`... |
| `src/printf.rs` | glibc's `printf` | one conversion, as `caml_alloc_sprintf` formats it |

The runtime formats numbers with C's `printf`, so `src/printf.rs`
re-implements glibc's: floats are converted exactly and rounded half to
even, as glibc does, down to its quirks (`"%#g"` of 999999.5 is
`"1.e+06"`). `strtod` is emulated on top of Rust's parser of decimal
floats, which is correctly rounded as glibc's is.

Compressed marshalled data is not supported, as by an OCaml built without
zstd (which the bootstrap configures).

Around this core, the rest of the runtime's primitives, each a function
`fn(&mut Runtime, &[Value]) -> Res<Value>` in a table by name
(`src/runtime.rs`, `primitive`):

| File | Port of | |
|---|---|---|
| `src/prims.rs` | `compare.c`, `extern.c`, `ints.c`, `floats.c`... | the primitives of the core |
| `src/strings.rs` | `str.c` | strings and bytes |
| `src/arrays.rs` | `array.c` | arrays, float arrays, recursive definitions' dummies |
| `src/obj.rs` | `obj.c`, `lazy.c`, `weak.c`, `atomic.c` | `Obj`, lazy values, weak arrays and ephemerons (never cleared) |
| `src/io.rs` | `io.c` | channels, with the C's buffers |
| `src/sys.rs` | `sys.c`, `signals.c` | files, `Sys`, the environment |
| `src/lexing.rs` | `lexing.c` | the engines of `ocamllex`'s lexers |
| `src/parsing.rs` | `parsing.c` | the pushdown automaton of `ocamlyacc`'s parsers |
| `src/md5.rs` | `md5.c`, `blake2.c` | `Digest` |
| `src/bigarray.rs` | `bigarray.c`, `prng.c` | `Bigarray` (no slices), `Random`'s generator |
| `src/stubs.rs` | | the garbage collector, domains, mutexes, backtraces... as one domain without a GC has them |

`cargo run --bin primitives` lists them: all those of `boot/ocamlc` and
`boot/ocamllex` but `caml_ml_gc_ramp_up`, which calls an OCaml function
and so belongs to the interpreter. Not supported: effects, the bytecode
toplevel, Dynlink, `Condition.wait`, `erf` and `erfc`, and marshalling
bigarrays.

The interpreter follows camlpyrun's design, through byterun's C: a module
here for each module there, the same functions, in the same order.

| File | Port of | |
|---|---|---|
| `src/lexer.rs` | `byterun/lexer.c` | the OCaml lexer: tokens, positions, line directives |
| `src/ast.rs` | `byterun/ast.h` | the syntax tree, as `camlpyrun/syntax.py` (typed: expressions, patterns, modules...) |
| `src/parser.rs` | `byterun/parser.c` | the OCaml parser, with the hints for disambiguation |
| `src/interp.rs` | `byterun/values.c` | the interpreter's state, predefined exceptions, closures |
| `src/env.rs` | `byterun/env.c` | environments, types, constructors, records |
| `src/disambiguate.rs` | `byterun/disambiguate.c` | which constructor or field a name is, without types |
| `src/modules.rs` | `byterun/modules.c` | structures, functors, signatures, first-class modules |
| `src/translprim.rs` | `byterun/translprim.c` | the `%` primitives, as the compiler translates them |
| `src/compile.rs` | `byterun/compile.c` | expressions and patterns compiled to trees of code; flat closures, tail calls |
| `src/deps.rs` | `byterun/deps.c` | the units of the standard library a program uses |
| `src/driver.rs` | `byterun/driver.c` | loading units and their interfaces, the standard library |
| `src/bin/rustrun.rs` | `byterun/main.c` | the command line |

Programs run as with byterun:

    cargo build --release
    target/release/rustrun [--stdlib DIR] [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]

The interpreter runs in a thread with a stack of 1 GB; calls check its
depth (through the address of a local variable) and raise
`Stack_overflow` 16 MB before its end. The syntax trees are leaked, to
live as long as the program: the compiled code refers to them.

## Tests

    python3 run_tests.py [SUBSTRING]

runs the program tests of camlpyrun (`../tests/`, as
`byterun/run_tests.py` does), with the standard library of `../ocaml`:
all 46 pass.

    cargo test --release

compares rustrun's results with the real OCaml's on the values of
`tests/oracle.ml` (82 values, from integers at the bounds of each encoding
to cyclic values, custom blocks and predefined exceptions): four hashes of
each, `output_value` with and without sharing, and `compare`, `=`, `<>`,
`<`, `<=`, `>`, `>=` on every pair. `tests/data/` is written by the real
OCaml (5.5.2):

    ocaml tests/oracle.ml tests/data

`tests/oracle_format.ml` does the same for the formatting and parsing of
numbers: integers of the four types in formats with every flag, width,
precision and length, floats (at the bounds, and random bits) in 45
formats and in hexadecimal, conversions of floats to integers, `frexp`,
`modf`, `Float.succ`, and `int_of_string`, `Int32.of_string`... and
`float_of_string` on 161 strings, ill-formed ones included: 19,455
results, all identical. `tests/oracle_prims.ml` does it for MD5,
BLAKE2, `Random`'s generator and the float functions (4,792 results;
`asinh`, `acosh` and `atanh` are Rust's own and may differ from glibc's in
the last bit). `tests/oracle_engines.ml` generates a lexer and a parser
with `ocamllex` and `ocamlyacc` (`tests/engines/`), runs OCaml's engines
on them step by step, the lexer on 23 inputs and the parser on 15 token
sequences (errors and recoveries, stacks that grow), and records each
step: rustrun's engines take the same steps. `tests/primitives.rs` also
writes, reads and seeks in a file through channels. And

    cargo run --release --bin marshal_roundtrip FILE...

reads every value marshalled in `.cmi` and `.cmo` files and bytecode
executables (DATA, CRCS, SYMB), writes it back, and checks that the bytes
are the same. On the 551 `.cmi` and `.cmo` files of a stage 1, and on
`boot/ocamlc` and `boot/ocamllex`, all 1,657 values come back identical,
in half a second.

The lexer and the parser are compared with byterun's (which agree with
camlpyrun's: `byterun/compare_lexer.py`, `compare_parser.py`):

    (cd ../byterun && make lexdump astdump)
    python3 compare_dumps.py lexdump ../ocaml ../tests ../ocaml_ref
    python3 compare_dumps.py astdump ../ocaml ../tests ../ocaml_ref

On the 5,957 `.ml` and `.mli` files of the OCaml sources (its testsuite
included, a great variety of syntax) and of the tests, the tokens with
their positions and the syntax trees are the same, and so are the errors
on the files both reject (10 for the lexer, 1,156 for the parser, which
supports only what the compiler uses: no classes...). The parser is
recursive, as camlpyrun's: `astdump` runs it on a stack of 1 GB, enough
for 100,000 nested parentheses. `tests/syntax.rs` checks a few trees, and
parses the standard library.

## Stage 1

    cargo build --release
    BOOTSTRAP_INTERPRETER=rustrun python3 bootstrap/stage1.py

(from the root of the repository) builds the standard library, ocamlc
and ocamllex with the interpreted ocamlc, run by rustrun, and compares
the compiled files with those of the reference build: all 1,035 are
identical (OCaml 5.5.2, in 159 s with 8 jobs). rustrun has no server
(byterun's forks, and passes file descriptors over a socket, which safe
Rust with the standard library alone cannot do): each run of ocamlc
initialises the compiler afresh, in about half a second.

## Plan

1. ~~The rest of the runtime that the compiler uses~~ (done, above).
2. ~~The lexer and the parser~~ (done, above).
3. ~~Environments, disambiguation, modules, the compiler to closures: the
   tests of `tests/` (`byterun/run_tests.py`)~~ (done, above).
4. ~~The standard library, then stage 1 identical to the reference
   build~~ (done: below).
5. ~~The bootstrap (`BOOTSTRAP_INTERPRETER=rustrun`), then trunk and 5.1
   to 5.6~~ (done: `python3 bootstrap/verify.py --interpreter rustrun`
   verifies the last bootstrap of trunk and of each branch from 5.1 to
   5.6, in about 4 minutes each).
