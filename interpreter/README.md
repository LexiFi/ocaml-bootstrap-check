# The interpreter

An interpreter of OCaml in Rust that runs the compiler's sources, without
types, for stage 1 of the check (see `../README.md`). It depends on Rust's
standard library only.

    cargo build --release
    target/release/interpreter [--stdlib DIR] FILE.ml... [-- ARG...]

runs the program made of the given units, in this order, with the
standard library of `../ocaml/stdlib` by default (all of its units are
loaded).

## The runtime

The runtime is its own (`src/runtime/`), a port of OCaml's C runtime, file
by file. Values have OCaml's layout: tagged integers, and blocks with a
header in a heap that only grows (nothing is freed: each compilation is a
process of its own). So the runtime's algorithms can follow the C line by
line, and give the same results: hashes, comparisons, marshalled bytes.
The C library functions whose results must be OCaml's (`printf`'s
conversions of numbers, `strtod`, the mathematical functions) are glibc's,
as for `ocamlrun`, called from `src/runtime/ffi.rs`, the only module with
`unsafe` code. Only the primitives the compiler and its standard library
use are implemented (`cargo run --bin primitives` lists them).

## Constructors and records by name

What a constructor or a record label refers to depends on types, so the
interpreter represents them by name instead:

- A constructor is a block `[name; arg]` (several arguments: a tuple),
  or `[name]` if constant, whatever its type; exceptions too. The names
  are interned. The constructors of the predefined types (`true`, `[]`,
  `::`, `None`...) have OCaml's representation.
- A record is a block of its fields, sorted by label, then a shared
  descriptor of the labels.
- Runtime functions that read or make constructors or records (the parser
  engine, `open_flag`...) find them by name.

Exceptions are identified by their short name: `Typecore.Error` and
`Env.Error` are the same, and an alias `exception E = F` is another
exception. The compiler only notices on its error paths, which a
successful compilation does not take: a reported error may be wrong, but
a check cannot succeed wrongly.

The `.cmi` and `.cmo` files written in stage 1 therefore hold values in
this representation; stage 2 rebuilds everything with the compiler built
in stage 1 (`../bootstrap/`).

## Tests

    python3 ../run_tests.py [SUBSTRING]   # programs of ../tests/
    cargo test --release

`cargo test` compares the runtime with the real OCaml on recorded
results (`tests/oracle*.ml`, which write `tests/data/`): hashes,
marshalling and comparisons of many values, the formatting and parsing of
numbers, digests, `Random`, and the lexer and parser engines step by step.
`src/bin/astdump.rs` and `src/bin/lexdump.rs` print syntax trees and
tokens, for debugging and comparing parsers.
