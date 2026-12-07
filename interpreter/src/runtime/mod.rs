//! The runtime's state, and the table of the primitives: the C functions
//! that OCaml code calls through `external` (caml_string_get,
//! caml_ml_open_descriptor_in...), here Rust functions with the same name,
//! from the value of each argument to the value of the result.
//!
//! The runtime is the interpreter's own, a port of OCaml's C runtime (runtime/ in
//! the OCaml sources): each file here is named after the C file it ports.
//! Only the primitives that the bootstraps of the supported versions call
//! are there, and a few that the tests use: one that is not is an error
//! only if it is called (see translprim.rs, lookup_primitive). Reading
//! order:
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
//!   obj.rs      Obj, lazy values (obj.c)
//!   io.rs       channels (io.c)
//!   sys.rs      Sys (sys.c)
//!   lexing.rs   ocamllex's automaton (lexing.c)
//!   parsing.rs  ocamlyacc's automaton (parsing.c)
//!   md5.rs      Digest (md5.c, blake2.c)
//!   bigarray.rs bigarrays, for Random and the compiler (bigarray.c, prng.c)
//!   stubs.rs    the GC, domains, backtraces...: almost nothing
//!   printf.rs   C's printf, for one integer or float conversion
//!   ffi.rs      the C library's printf, strtod and ldexp
//!   ints.rs     int_of_string, Printf's %d... (ints.c)
//!   floats.rs   float_of_string, float comparison (floats.c)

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
pub mod prims;
pub mod printf;
pub mod str;
pub mod stubs;
pub mod sys;

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::runtime::alloc::Heap;
use crate::runtime::fail::Res;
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
    /// Hashtbl.randomize (OCaml >= 5.6: caml_runtime_hashtbl_randomize;
    /// OCAMLRUNPARAM's R is not read)
    pub hashtbl_randomized: bool,
    /// Domain.DLS: the domain-local state
    pub dls_root: Value,
    /// The names of constructors and the descriptors of records
    pub interned: Interned,
    /// The positions of given labels (by the address of the array of
    /// labels) in records of a descriptor (by its address)
    label_positions: HashMap<(u64, usize), std::rc::Rc<[usize]>>,
}

/// The values shared by all the constructors of a name and all the records
/// of a set of labels (one each): those made here, and those read by
/// input_value (intern.rs), which takes them instead of its copies.
#[derive(Default)]
pub struct Interned {
    /// By name, the string of the name and the value of the constant
    /// constructor (see Runtime::constructor_name)
    pub names: HashMap<Vec<u8>, (Value, Value)>,
    /// By labels, the descriptor (see Runtime::descriptor)
    pub descriptors: HashMap<Vec<Vec<u8>>, Value>,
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
            hashtbl_randomized: false,
            dls_root: Value::UNIT,
            interned: Interned::default(),
            label_positions: HashMap::new(),
        };
        rt.main_argv = rt.string_array(argv);
        rt
    }

    // -- Constructors ----------------------------------------------------------

    /// The interpreter represents constructors by name, whatever their type:
    /// a constant one is [name] (one block per name), the others [name;
    /// arg], with one argument (the tuple of the arguments, if several),
    /// with tag::BY_NAME. But those named as the constructors of the
    /// predefined types have their representation in OCaml (`false`,
    /// `()`, `[]`, `None`: 0; `true`: 1; `x :: l`: [x; l]; `Some x`: [x]),
    /// whatever their type too: their value, if constant, or the tag of
    /// their block.
    pub fn predefined_constructor(name: &[u8]) -> Option<i64> {
        match name {
            b"false" | b"()" | b"[]" | b"None" | b"::" | b"Some" => Some(0),
            b"true" => Some(1),
            _ => None,
        }
    }

    /// The string of the name of a constructor, and its value if constant
    /// (see predefined_constructor).
    pub fn constructor_name(&mut self, name: &[u8]) -> (Value, Value) {
        if let Some(&v) = self.interned.names.get(name) {
            return v;
        }
        let s = self.string(name);
        let constant = match Runtime::predefined_constructor(name) {
            Some(k) => Value::of_int(k),
            None => self.block(tag::BY_NAME, &[s]),
        };
        self.interned.names.insert(name.to_vec(), (s, constant));
        (s, constant)
    }

    /// The constant constructor `name`.
    pub fn constant(&mut self, name: &str) -> Value {
        self.constructor_name(name.as_bytes()).1
    }

    /// The index in `names` (the constructors of a type, in the order of its
    /// declaration) of the constant constructor v: for the runtime's
    /// functions that read them.
    pub fn constant_index(&self, v: Value, names: &[&str]) -> usize {
        if v.is_block() && self.heap.tag(v) == tag::BY_NAME {
            let name = self.heap.bytes(self.heap.field(v, 0));
            if let Some(i) = names.iter().position(|n| n.as_bytes() == name) {
                return i;
            }
        }
        crate::interp::fatal(format!("not a constant constructor of {}...", names[0]))
    }

    // -- Records -------------------------------------------------------------

    /// The interpreter represents records by name: a record is a block of
    /// its fields in the order of their labels (sorted), then its
    /// descriptor, a block (tag::LABELS) of the labels, one per set of
    /// labels: [v1; ...; vn; desc]. A record needs no type to be built or
    /// read. (An inline record is in the block of its constructor: [name;
    /// v1; ...; vn; desc].) The descriptor of `labels` (sorted).
    pub fn descriptor(&mut self, labels: &[&[u8]]) -> Value {
        let key: Vec<Vec<u8>> = labels.iter().map(|l| l.to_vec()).collect();
        if let Some(&d) = self.interned.descriptors.get(&key) {
            return d;
        }
        let strings: Vec<Value> = labels.iter().map(|l| self.string(l)).collect();
        let d = self.block(tag::LABELS, &strings);
        self.interned.descriptors.insert(key, d);
        d
    }

    /// The descriptor of a record (its last field), if it has one.
    pub fn record_descriptor(&self, v: Value) -> Option<Value> {
        if !v.is_block() || self.heap.tag(v) >= tag::NO_SCAN {
            return None;
        }
        let n = self.heap.wosize(v);
        if n == 0 {
            return None;
        }
        let d = self.heap.field(v, n - 1);
        (d.is_block() && self.heap.tag(d) == tag::LABELS).then_some(d)
    }

    /// The positions of `labels` (in the order of their declaration) in the
    /// record v: for the runtime's functions that read records. A record
    /// without a descriptor is taken to have them in that order.
    pub fn label_positions(&mut self, v: Value, labels: &'static [&'static str]) -> std::rc::Rc<[usize]> {
        let Some(d) = self.record_descriptor(v) else { return (0..labels.len()).collect() };
        let k = (d.0, labels.as_ptr() as usize);
        if let Some(p) = self.label_positions.get(&k) {
            return p.clone();
        }
        let n = self.heap.wosize(d);
        let p: std::rc::Rc<[usize]> = labels
            .iter()
            .map(|l| {
                (0..n)
                    .find(|&i| self.heap.bytes(self.heap.field(d, i)) == l.as_bytes())
                    .unwrap_or_else(|| crate::interp::fatal(format!("record without the field {l}")))
            })
            .collect();
        self.label_positions.insert(k, p.clone());
        p
    }

    /// A record of the given fields (by label, in any order).
    pub fn record(&mut self, fields: &[(&[u8], Value)]) -> Value {
        let mut fields = fields.to_vec();
        fields.sort_by(|a, b| a.0.cmp(b.0));
        let labels: Vec<&[u8]> = fields.iter().map(|f| f.0).collect();
        let d = self.descriptor(&labels);
        let mut values: Vec<Value> = fields.iter().map(|f| f.1).collect();
        values.push(d);
        self.block(0, &values)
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
fn tables() -> impl Iterator<Item = &'static (&'static str, Prim)> {
    use crate::runtime::{array, bigarray, io, lexing, md5, obj, parsing, prims, str, stubs, sys};
    [
        str::PRIMITIVES,
        array::PRIMITIVES,
        io::PRIMITIVES,
        sys::PRIMITIVES,
        lexing::PRIMITIVES,
        parsing::PRIMITIVES,
        md5::PRIMITIVES,
        bigarray::PRIMITIVES,
        prims::PRIMITIVES,
        obj::PRIMITIVES,
        stubs::PRIMITIVES,
    ]
    .into_iter()
    .flatten()
    .flat_map(|table| table.iter())
}

/// The primitive with this name.
pub fn primitive(name: &str) -> Option<Prim> {
    static TABLE: OnceLock<HashMap<&'static str, Prim>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = HashMap::new();
        for &(name, f) in tables() {
            let previous = t.insert(name, f);
            assert!(previous.is_none(), "primitive {name} defined twice");
        }
        t
    });
    table.get(name).copied()
}

/// The names of all the primitives, sorted.
pub fn primitive_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = tables().map(|&(n, _)| n).collect();
    names.sort();
    names
}
