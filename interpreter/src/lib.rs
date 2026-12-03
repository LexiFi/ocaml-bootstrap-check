//! An interpreter of OCaml in Rust, to bootstrap the OCaml
//! compiler without trusting an OCaml binary (see README.md).
//!
//! The runtime is its own, a port of OCaml's C runtime (runtime/ in
//! the OCaml sources), with OCaml's representation of values: blocks with
//! a header, in a heap of words, so that compare, hash and marshalling can
//! follow the C code line by line, and produce the same bytes. It is in
//! runtime/, a file for each C file it ports (runtime/mod.rs gives the
//! reading order).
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
//!               (frames, flat closures, tail calls)
//!   eval.rs     running that code (calls, labels, matching)
//!   deps.rs     which modules a source file mentions
//!   driver.rs   loading a program and the units of the standard library
//!               it uses, running it, reporting how it ended
//!   bin/interpreter.rs   the command line

#![deny(unsafe_code)] // but in runtime/ffi.rs: the C library's functions

pub mod ast;
pub mod driver;
pub mod compile;
pub mod deps;
pub mod disambiguate;
pub mod env;
pub mod eval;
pub mod interp;
pub mod lexer;
pub mod modules;
pub mod parser;
pub mod runtime;
pub mod translprim;
