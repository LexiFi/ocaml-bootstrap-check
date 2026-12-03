//! The runtime's state, and the table of the primitives: the C functions
//! that OCaml code calls through `external` (caml_string_get,
//! caml_ml_open_descriptor_in...), here Rust functions with the same name,
//! from the value of each argument to the value of the result.
//!
//! The runtime is the interpreter's own, a port of OCaml's C runtime (runtime/ in
//! the OCaml sources): each file here is named after the C file it ports.
//! Reading order:
//!
//!   mlvalues.rs the encoding of values (runtime/caml/mlvalues.h)
//!   fail.rs     the exceptions the runtime raises (fail.c)
//!   alloc.rs    the heap: blocks, strings, floats (alloc.c, memory.c)
//!   custom.rs   custom blocks: Int32, Int64, Nativeint (custom.c, ints.c)
//!   compare.rs  structural comparison (compare.c)
//!   hash.rs     Hashtbl.hash (hash.c)
//!   extern.rs   output_value (extern.c)
//!   intern.rs   input_value (intern.c)
//!   mod.rs      the runtime's state, the table of primitives (this file)
//!   prims.rs    the primitives on values and numbers
//!   str.rs      strings and bytes (str.c)
//!   array.rs    arrays (array.c)
//!   obj.rs      Obj, lazy values, weak arrays (obj.c, weak.c)
//!   io.rs       channels (io.c)
//!   sys.rs      Sys (sys.c)
//!   lexing.rs   ocamllex's automaton (lexing.c)
//!   parsing.rs  ocamlyacc's automaton (parsing.c)
//!   md5.rs      Digest (md5.c, blake2.c)
//!   bigarray.rs bigarrays, for Random and the compiler (bigarray.c, prng.c)
//!   stubs.rs    the GC, domains, backtraces...: not much of them
//!   printf.rs   C's printf, for one integer or float conversion
//!   ffi.rs      the C library's printf, strtod and mathematical functions
//!   ints.rs     int_of_string, Printf's %d... (ints.c)
//!   floats.rs   float_of_string, Printf's %f %e %g %h (floats.c)

pub mod alloc;
pub mod array;
pub mod bigarray;
pub mod compare;
pub mod custom;
pub mod r#extern;
pub mod fail;
pub mod ffi;
pub mod floats;
pub mod hash;
pub mod intern;
pub mod ints;
pub mod io;
pub mod lexing;
pub mod md5;
pub mod mlvalues;
pub mod obj;
pub mod parsing;
pub mod printf;
pub mod prims;
pub mod str;
pub mod stubs;
pub mod sys;

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use crate::runtime::fail::Res;
use crate::runtime::alloc::Heap;
use crate::runtime::io::Io;
use crate::runtime::mlvalues::{Value, tag};

/// A primitive: its arguments, as many as the `external` says.
pub type Prim = fn(&mut Runtime, &[Value]) -> Res<Value>;

pub struct Runtime {
    pub heap: Heap,
    /// File descriptors and channels
    pub io: Io,
    /// Sys.argv (an array of strings, which Sys.modify_argv replaces),
    /// Sys.executable_name
    pub main_argv: Value,
    pub executable_name: Vec<u8>,
    /// The standard library's directory, as configured
    pub standard_library_default: Vec<u8>,
    /// Callback.register (caml_register_named_value)
    pub named_values: HashMap<Vec<u8>, Value>,
    /// For Sys.time
    pub start: Instant,
    /// Printexc.record_backtrace (it records nothing)
    pub record_backtrace: bool,
    /// Parsing.set_trace
    pub parser_trace: bool,
    /// Sys.enable_runtime_warnings
    pub runtime_warnings: bool,
    /// Hashtbl.randomize (OCaml >= 5.6: caml_runtime_hashtbl_randomize;
    /// OCAMLRUNPARAM's R is not read)
    pub hashtbl_randomized: bool,
    /// Sys.signal: the action of each signal (none is ever handled)
    pub signal_actions: HashMap<i64, Value>,
    /// Domain.DLS: the domain-local state
    pub dls_root: Value,
}

impl Runtime {
    pub fn new(argv: &[Vec<u8>], executable_name: &[u8], standard_library_default: &[u8]) -> Runtime {
        let mut rt = Runtime {
            heap: Heap::new(),
            io: Io::new(),
            main_argv: Value::UNIT,
            executable_name: executable_name.to_vec(),
            standard_library_default: standard_library_default.to_vec(),
            named_values: HashMap::new(),
            start: Instant::now(),
            record_backtrace: false,
            parser_trace: false,
            runtime_warnings: false,
            hashtbl_randomized: false,
            signal_actions: HashMap::new(),
            dls_root: Value::UNIT,
        };
        rt.main_argv = rt.string_array(argv);
        rt
    }

    // -- Values --------------------------------------------------------------

    /// A string, copied into the heap.
    pub fn string(&mut self, s: &[u8]) -> Value {
        self.heap.copy_string(s)
    }

    /// The bytes of a string, copied out of the heap (to keep them while
    /// the heap changes).
    pub fn bytes_of(&self, v: Value) -> Vec<u8> {
        self.heap.bytes(v).to_vec()
    }

    pub fn double(&self, v: Value) -> f64 {
        self.heap.double(v)
    }

    pub fn box_double(&mut self, d: f64) -> Value {
        self.heap.copy_double(d)
    }

    /// A block of tag 0 with these fields (a tuple, a record).
    pub fn tuple(&mut self, fields: &[Value]) -> Value {
        self.block(0, fields)
    }

    pub fn block(&mut self, t: u8, fields: &[Value]) -> Value {
        let v = self.heap.alloc(fields.len(), t);
        for (i, &f) in fields.iter().enumerate() {
            self.heap.set_field(v, i, f);
        }
        v
    }

    /// An OCaml list.
    pub fn list(&mut self, elements: &[Value]) -> Value {
        let mut l = Value::of_int(0);
        for &x in elements.iter().rev() {
            l = self.tuple(&[x, l]);
        }
        l
    }

    /// The elements of an OCaml list.
    pub fn list_elements(&self, mut l: Value) -> Vec<Value> {
        let mut v = Vec::new();
        while l.is_block() {
            v.push(self.heap.field(l, 0));
            l = self.heap.field(l, 1);
        }
        v
    }

    pub fn some(&mut self, v: Value) -> Value {
        self.tuple(&[v])
    }

    /// An array of strings.
    pub fn string_array(&mut self, strings: &[Vec<u8>]) -> Value {
        let elements: Vec<Value> = strings.iter().map(|s| self.heap.copy_string(s)).collect();
        self.tuple(&elements)
    }

    /// Whether v is a block of tag Double_array_tag (an array of floats).
    pub fn is_float_array(&self, v: Value) -> bool {
        v.is_block() && self.heap.tag(v) == tag::DOUBLE_ARRAY
    }
}

// -- The table ------------------------------------------------------------------

/// The tables of the modules, as (name, primitive).
fn tables() -> Vec<&'static [(&'static str, Prim)]> {
    let mut t = vec![
        crate::runtime::str::PRIMITIVES,
        crate::runtime::array::PRIMITIVES,
        crate::runtime::io::PRIMITIVES,
        crate::runtime::sys::PRIMITIVES,
        crate::runtime::lexing::PRIMITIVES,
        crate::runtime::parsing::PRIMITIVES,
        crate::runtime::md5::PRIMITIVES,
        crate::runtime::bigarray::PRIMITIVES,
    ];
    t.extend_from_slice(crate::runtime::prims::PRIMITIVES);
    t.extend_from_slice(crate::runtime::obj::PRIMITIVES);
    t.extend_from_slice(crate::runtime::stubs::PRIMITIVES);
    t
}

/// The primitive with this name.
pub fn primitive(name: &str) -> Option<Prim> {
    static TABLE: OnceLock<HashMap<&'static str, Prim>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = HashMap::new();
        for &(name, f) in tables().iter().copied().flatten() {
            let previous = t.insert(name, f);
            assert!(previous.is_none(), "primitive {name} defined twice");
        }
        t
    });
    table.get(name).copied()
}

/// The names of all the primitives, sorted.
pub fn primitive_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = tables().iter().copied().flatten().map(|&(n, _)| n).collect();
    names.sort();
    names
}
