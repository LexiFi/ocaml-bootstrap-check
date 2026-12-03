//! The runtime's state, and the table of the primitives: the C functions
//! that OCaml code calls through `external` (caml_string_get,
//! caml_ml_open_descriptor_in...), here Rust functions with the same name,
//! from the value of each argument to the value of the result.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use crate::fail::Res;
use crate::heap::Heap;
use crate::io::Io;
use crate::value::{Value, tag};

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
        crate::strings::PRIMITIVES,
        crate::arrays::PRIMITIVES,
        crate::io::PRIMITIVES,
        crate::sys::PRIMITIVES,
        crate::lexing::PRIMITIVES,
        crate::parsing::PRIMITIVES,
        crate::md5::PRIMITIVES,
        crate::bigarray::PRIMITIVES,
    ];
    t.extend_from_slice(crate::prims::PRIMITIVES);
    t.extend_from_slice(crate::obj::PRIMITIVES);
    t.extend_from_slice(crate::stubs::PRIMITIVES);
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
