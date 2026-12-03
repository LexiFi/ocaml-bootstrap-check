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

#![forbid(unsafe_code)]

pub mod compare;
pub mod custom;
pub mod fail;
pub mod hash;
pub mod heap;
pub mod input;
pub mod output;
pub mod value;
