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
//!   bigarray.rs bigarrays, for Random (runtime/bigarray.c, prng.c)
//!   stubs.rs    the GC, domains, backtraces...: not much of them
//!   printf.rs   C's printf, for one integer or float conversion (glibc's)
//!   ints.rs     int_of_string, Printf's %d... (runtime/ints.c)
//!   floats.rs   float_of_string, Printf's %f %e %g %h (runtime/floats.c)
//!
//! The interpreter (camlpyrun's design, as byterun ports it):
//!
//!   lexer.rs    the OCaml lexer (byterun/lexer.c)
//!   ast.rs      the syntax tree (byterun/ast.h, camlpyrun/syntax.py)
//!   parser.rs   the OCaml parser (byterun/parser.c)
//!   interp.rs   the interpreter's state, values (byterun/values.c)
//!   env.rs      environments, types, constructors (byterun/env.c)
//!   disambiguate.rs  which constructor or field a name is (byterun/disambiguate.c)
//!   modules.rs  modules, functors, signatures (byterun/modules.c)
//!   translprim.rs    the % primitives (byterun/translprim.c)
//!   compile.rs  expressions compiled to closures (byterun/compile.c)
//!   deps.rs     the units a unit uses (byterun/deps.c)
//!   driver.rs   loading units, the standard library (byterun/driver.c)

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
