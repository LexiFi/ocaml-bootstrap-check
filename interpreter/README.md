# The interpreter

An interpreter of OCaml in Rust, to bootstrap the OCaml compiler
(see `../README.md`): it runs the compiler's sources, without types, and
compiles the compiler as the compiled compiler would. (Not with the same
bytes for its own `.cmi` and `.cmo` files, which hold values whose
representation is the interpreter's, but with the same meaning: the
compiler built in stage 1 then rebuilds itself, see `../bootstrap/`.)

It does not link OCaml's C runtime: the runtime is its own, a port
of the C (`runtime/` in the OCaml sources). Values
have OCaml's representation (but for constructors and records, see below),
in a heap of its own: blocks with a header,
in a byte vector that only grows, and a value is either a tagged integer
or the address of a block (`src/runtime/mlvalues.rs`, `src/runtime/alloc.rs`). So the
runtime's algorithms, which walk blocks, can follow the C line by line,
and produce the same results: the same hashes, the same order in
comparisons, the same marshalled bytes (for constructors and records,
those of their representation by name). The interpreter's own data (syntax
tree, compiled code, environments) is ordinary typed Rust; heap values
refer to it by number (a closure's code, an environment, a module).

The crate depends on the standard library only, and has no `unsafe` code
(`#![deny(unsafe_code)]`) but in `src/runtime/ffi.rs`: the functions of
the C library that OCaml's runtime calls, and whose results must be the
same (`printf`'s conversions of numbers, `strtod`, the mathematical
functions), are glibc's, which `ocamlrun` uses too. Nothing is freed (there is no garbage
collector): each compilation is a process of its own.

## The runtime

The core of the runtime, ports of the C that give OCaml's results (on
numbers and strings, as the compiler sees them; and on the values the
compiler marshals in the executables it links, which the real `ocamlrun`
reads):

| File | Port of | |
|---|---|---|
| `src/runtime/compare.rs` | `runtime/compare.c` | `compare`, `=`, `<`... |
| `src/runtime/hash.rs` | `runtime/hash.c` | `Hashtbl.hash`, `String.hash`, polymorphic variants |
| `src/runtime/extern.rs` | `runtime/extern.c` | `output_value` (Marshal) |
| `src/runtime/intern.rs` | `runtime/intern.c` | `input_value` |
| `src/runtime/custom.rs` | `runtime/ints.c` | `Int32`, `Int64`, `Nativeint` |
| `src/runtime/ints.rs` | `runtime/ints.c` | `int_of_string`, `Printf`'s `%d`, `%x`... |
| `src/runtime/floats.rs` | `runtime/floats.c` | `float_of_string`, `Printf`'s `%f`, `%e`, `%g`, `%h`, `frexp`... |
| `src/runtime/printf.rs` | `caml_alloc_sprintf` | one conversion of `printf`, its format checked |
| `src/runtime/ffi.rs` | glibc | `snprintf`, `strtod`, `cbrt`, `erf`... |

The mathematical functions are bound by their names for `_Float64`
(`cbrtf64`...: glibc 2.27 and later), the same functions: Rust's
`compiler_builtins` defines some of the usual names itself (`cbrt`,
correctly rounded where glibc's is not always), and the linker would
take those.

Compressed marshalled data is not supported, as by an OCaml built without
zstd (which the bootstrap configures).

Around this core, the rest of the runtime's primitives, each a function
`fn(&mut Runtime, &[Value]) -> Res<Value>` in a table by name
(`src/runtime/mod.rs`, `primitive`):

| File | Port of | |
|---|---|---|
| `src/runtime/prims.rs` | `compare.c`, `extern.c`, `ints.c`, `floats.c`... | the primitives of the core |
| `src/runtime/str.rs` | `str.c` | strings and bytes |
| `src/runtime/array.rs` | `array.c` | arrays, float arrays, recursive definitions' dummies |
| `src/runtime/obj.rs` | `obj.c`, `lazy.c`, `weak.c`, `atomic.c` | `Obj`, lazy values, weak arrays and ephemerons (never cleared) |
| `src/runtime/io.rs` | `io.c` | channels, with the C's buffers |
| `src/runtime/sys.rs` | `sys.c`, `signals.c` | files, `Sys`, the environment |
| `src/runtime/lexing.rs` | `lexing.c` | the engines of `ocamllex`'s lexers |
| `src/runtime/parsing.rs` | `parsing.c` | the pushdown automaton of `ocamlyacc`'s parsers |
| `src/runtime/md5.rs` | `md5.c`, `blake2.c` | `Digest` |
| `src/runtime/bigarray.rs` | `bigarray.c`, `prng.c` | `Bigarray`, `Random`'s generator |
| `src/runtime/stubs.rs` | | the garbage collector, domains, mutexes, backtraces... as one domain without a GC has them |

`cargo run --bin primitives` lists them: those the sources of the
compiler and its standard library call (`caml_ml_gc_ramp_up`, which calls
an OCaml function, belongs to the interpreter). Not supported: effects,
the bytecode toplevel, Dynlink, `Condition.wait`, marshalling closures,
bigarrays or compressed data, and comparing or hashing bigarrays.

## The interpreter

It runs the source, without types: constructors and records are
represented by name, so that what a name refers to needs no type. A
constructor is a block `[name; arg]` with a tag
of its own (one argument: the tuple of the arguments, if several), and
`[name]` if constant, whatever its type, exceptions included
(`Runtime::constructor_name` in `src/runtime/mod.rs`); those named as the
constructors of the predefined types (`true`, `[]`, `::`, `None`...) are
as in OCaml. A record is a block of its fields in the order of their
labels, then a descriptor of the labels (`Runtime::descriptor`). The
runtime's functions that read or make constructors or records (the parser
engine, `open_flag`, `Marshal`'s flags...) find them by name, and
`input_value` takes the shared names and descriptors for those it reads.

Exceptions are identified by their names too: two exceptions of the same
name are the same (`Typecore.Error` and `Env.Error`...), and an alias
`exception E = F` is another exception. Telling them apart would need
types (is `Error x` an exception or `result`'s `Error`?). The compiler does
not mind but on the paths of errors, which a successful compilation does
not take: when the interpreted compiler reports an error, the message may
be wrong. This cannot make a check succeed wrongly.

| File | |
|---|---|
| `src/lexer.rs` | the OCaml lexer: tokens, positions, line directives |
| `src/ast.rs` | the syntax tree (typed: expressions, patterns, modules...) |
| `src/parser.rs` | the OCaml parser |
| `src/interp.rs` | the interpreter's state, predefined exceptions, closures |
| `src/env.rs` | environments, types, record types |
| `src/modules.rs` | structures, functors, signatures, first-class modules |
| `src/translprim.rs` | the `%` primitives, as the compiler translates them |
| `src/compile.rs` | expressions and patterns compiled to trees of code; frames, flat closures, tail calls |
| `src/eval.rs` | running that code: calls, labels, partial applications, matching |
| `src/deps.rs` | the units of the standard library a program uses |
| `src/driver.rs` | loading units and their interfaces, the standard library |
| `src/bin/interpreter.rs` | the command line |

    cargo build --release
    target/release/interpreter [--stdlib DIR] [--argv0 NAME] FILE.ml... [-- ARG...]

runs the program made of the given units, in this order, with the
standard library of `../ocaml/stdlib` by default.

The interpreter runs in a thread with a stack of 1 GB; calls check its
depth (through the address of a local variable) and raise
`Stack_overflow` 16 MB before its end. The syntax trees are leaked, to
live as long as the program: the compiled code refers to them.

## Tests

    python3 ../run_tests.py [SUBSTRING]

runs the program tests (`../tests/`), with the standard library of
`../ocaml`: all 46 pass.

    cargo test --release

compares the interpreter's results with the real OCaml's on the values of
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
BLAKE2, `Random`'s generator and the float functions (5,072 results,
all identical). `tests/oracle_engines.ml` generates a lexer and a parser
with `ocamllex` and `ocamlyacc` (`tests/engines/`), runs OCaml's engines
on them step by step, the lexer on 23 inputs and the parser on 15 token
sequences (errors and recoveries, stacks that grow), and records each
step: the interpreter's engines take the same steps. `tests/primitives.rs` also
writes, reads and seeks in a file through channels. And

    cargo run --release --bin marshal_roundtrip FILE...

reads every value marshalled in `.cmi` files and bytecode executables
(DATA, CRCS, SYMB), writes it back, and checks that the bytes are the
same. On the 327 `.cmi` files of a stage 1 (OCaml 5.5.2), and on
`boot/ocamlc` and `boot/ocamllex`, all 985 values come back identical, in
a fifth of a second.

`src/bin/lexdump.rs` and `src/bin/astdump.rs` print the tokens (with
their positions) and the syntax trees of files, for debugging. The parser
supports only what the compiler uses (no classes...); it is recursive, and
`astdump` runs it on a stack of 1 GB, enough for 100,000 nested
parentheses. `tests/syntax.rs` checks a few trees, and
parses the standard library.

## Stage 1

    cargo build --release
    python3 ../bootstrap/stage1.py

builds the standard library, ocamlc and ocamllex with the interpreted
ocamlc, run by the interpreter (OCaml 5.5.2: about 2 minutes with 16 jobs).
Each run of ocamlc initialises the compiler afresh, in about half a
second. The compiled files are not those of a build by the real
`boot/ocamlc`: the `.cmi` and `.cmo` files hold values with the
interpreter's representation of constructors. Only the stage 1 ocamlc and
ocamllex are used afterwards: stage 2 rebuilds the library with them
first (`../bootstrap/stage2.py`).
