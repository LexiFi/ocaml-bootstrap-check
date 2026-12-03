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
tree, compiled code, environments) will be ordinary typed Rust.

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

## Tests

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
results, all identical. And

    cargo run --release --bin marshal_roundtrip FILE...

reads every value marshalled in `.cmi` and `.cmo` files and bytecode
executables (DATA, CRCS, SYMB), writes it back, and checks that the bytes
are the same. On the 551 `.cmi` and `.cmo` files of a stage 1, and on
`boot/ocamlc` and `boot/ocamllex`, all 1,657 values come back identical,
in half a second.

## Plan

1. The rest of the runtime that the compiler uses: strings and bytes,
   arrays, channels, `Sys`, the lexing and parsing engines,
   `Obj`, lazy values, MD5. Each tested against the real OCaml, as above.
2. The lexer and the parser, checked against camlpyrun's syntax-tree dumps
   (`byterun/compare_parser.py`).
3. Environments, disambiguation, modules, the compiler to closures: the
   tests of `tests/` (`byterun/run_tests.py`).
4. The standard library, then stage 1 identical to the reference build.
5. The bootstrap (`BOOTSTRAP_INTERPRETER=rustrun`), then trunk and 5.1 to
   5.6.
