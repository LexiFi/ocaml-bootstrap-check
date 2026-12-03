//! rustrun: an interpreter of OCaml in safe Rust, to bootstrap the OCaml
//! compiler without trusting an OCaml binary (see README.md).
//!
//! The runtime is rustrun's own, a port of OCaml's C runtime (runtime/ in
//! the OCaml sources), with OCaml's representation of values: blocks with
//! a header, in a heap of words, so that compare, hash and marshalling can
//! follow the C code line by line, and produce the same bytes.
//!
//! Reading order:
//!
//!   value.rs    the encoding of values (runtime/caml/mlvalues.h)
//!   fail.rs     the exceptions the runtime raises (runtime/fail.c)
//!   heap.rs     blocks, strings, floats (runtime/alloc.c, memory.c)
//!   custom.rs   custom blocks: Int32, Int64, Nativeint (runtime/ints.c)
//!   compare.rs  structural comparison (runtime/compare.c)
//!   hash.rs     Hashtbl.hash (runtime/hash.c)
//!   output.rs   output_value (runtime/extern.c)
//!   input.rs    input_value (runtime/intern.c)
//!   runtime.rs  the runtime's state, the table of primitives
//!   prims.rs    the primitives on values and numbers
//!   strings.rs  strings and bytes (runtime/str.c)
//!   arrays.rs   arrays (runtime/array.c)
//!   obj.rs      Obj, lazy values, weak arrays (runtime/obj.c, weak.c)
//!   io.rs       channels (runtime/io.c)
//!   sys.rs      Sys (runtime/sys.c)
//!   lexing.rs   ocamllex's automaton (runtime/lexing.c)
//!   parsing.rs  ocamlyacc's automaton (runtime/parsing.c)
//!   md5.rs      Digest (runtime/md5.c, blake2.c)
//!   bigarray.rs bigarrays, for Random and the compiler (runtime/bigarray.c, prng.c)
//!   stubs.rs    the GC, domains, backtraces...: not much of them
//!   printf.rs   C's printf, for one integer or float conversion (glibc's)
//!   ints.rs     int_of_string, Printf's %d... (runtime/ints.c)
//!   floats.rs   float_of_string, Printf's %f %e %g %h (runtime/floats.c)
//!
//! The interpreter. There is no type checker (the sources are those of a
//! compiler that type-checks them): where OCaml's types decide what the
//! program means, the interpreter works it out otherwise (see
//! disambiguate.rs). From the source text to the whole program:
//!
//!   lexer.rs    the OCaml lexer, as parsing/lexer.mll
//!   ast.rs      the syntax tree (a subset of the compiler's Parsetree)
//!   parser.rs   the OCaml parser, as parsing/parser.mly; it also records
//!               hints about types for disambiguate.rs
//!   interp.rs   the interpreter's state; closures, exceptions, modules as
//!               values
//!   env.rs      environments: namespaces, the declarations of types,
//!               constructors and record fields
//!   disambiguate.rs  choosing a constructor or field without types
//!   modules.rs  structures, modules, functors, signatures
//!   translprim.rs    the primitives the compiler translates itself (%...)
//!   compile.rs  expressions and patterns compiled to trees of code
//!               (frames, flat closures, tail calls, labels, matching)
//!   deps.rs     which modules a source file mentions
//!   driver.rs   loading a program and the units of the standard library
//!               it uses, running it, reporting how it ended
//!   bin/rustrun.rs   the command line

#![forbid(unsafe_code)]

pub mod arrays;
pub mod ast;
pub mod bigarray;
pub mod compare;
pub mod driver;
pub mod compile;
pub mod custom;
pub mod deps;
pub mod disambiguate;
pub mod env;
pub mod fail;
pub mod floats;
pub mod hash;
pub mod heap;
pub mod input;
pub mod interp;
pub mod io;
pub mod lexer;
pub mod lexing;
pub mod md5;
pub mod modules;
pub mod obj;
pub mod ints;
pub mod output;
pub mod parser;
pub mod parsing;
pub mod printf;
pub mod prims;
pub mod runtime;
pub mod strings;
pub mod stubs;
pub mod sys;
pub mod translprim;
pub mod value;
