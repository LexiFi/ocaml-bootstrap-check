//! The interpreter's state, and the values it makes that are not plain
//! data.
//!
//! Values are OCaml's own, in the runtime's heap (see mlvalues.rs):
//!
//!   OCaml                      here
//!   int, char, bool, unit      tagged integers
//!   constant constructors      tagged integers, numbered in order from 0
//!   float                      a Double_tag block
//!   string, bytes              a String_tag block
//!   tuples, records, arrays,   a block: tag 0, but for constructors
//!     non-constant               (numbered in order, from 0, apart from
//!     constructors               the constant ones)
//!   float arrays, records      a Double_array_tag block (see get_field)
//!     of floats only
//!   empty arrays               Atom(0)
//!   polymorphic variants       hash_variant(name), or [hash; arg]
//!   lazy values                [closure] with Lazy_tag, then Forward_tag
//!   int32, int64, nativeint    the runtime's custom blocks
//!   exceptions                 see below
//!   functions                  Closure_tag blocks (see below)
//!   modules (first-class)      an Abstract_tag block (see module_value)
//!
//! Exceptions (and constructors of extensible types) are identified by a
//! "slot": a block with Object_tag holding the name of the exception and a
//! unique id. A constant exception is its slot; an exception with
//! arguments is [slot; arg1; ...; argn]. Matching compares slots
//! physically.
//!
//! A function value is a Closure_tag block, so that compare and Marshal
//! reject it as OCaml does ("functional value"):
//!
//!   field 0  the number of the function in `functions`, as an integer: a
//!            compiled function (FunCode, see compile.rs), a primitive
//!            (PrimDesc, see translprim.rs), or PARTIAL
//!   field 1  the closure information, which says that the captured values
//!            start after the last field: the runtime looks at no other
//!            field as a value (Hashtbl.hash)
//!   then     for code: the values it captured, those of the variables of
//!            the enclosing functions that it uses (see compile.rs);
//!            for a primitive: a block of the arguments received so far
//!            (or ()), and their number;
//!            for a partially applied function (PARTIAL): the closure, a
//!            block of the arguments of its parameters so far, and the
//!            number in `pendings` of those for the function it returns
//!
//! What the interpreter keeps outside of the heap (environments, modules)
//! is in tables here, and the heap refers to it by number: the frames of
//! functions, which are OCaml values, hold environments that way. Nothing
//! is ever freed.

use std::collections::HashMap;
use std::fmt::Display;
use std::rc::Rc;

use crate::ast::{Bytes, Loc, Name};
use crate::env::{Constructor, Env, RecordType};
pub use crate::lexer::show;
use crate::modules::Module;
use crate::runtime::Runtime;
use crate::runtime::fail::Fail;
use crate::runtime::mlvalues::{Value, closinfo, tag};

pub use crate::compile::{Compiled, FunCode, Shared};
pub use crate::disambiguate::{Disambiguation, Resolved};
pub use crate::translprim::PrimDesc;

// -- Errors ----------------------------------------------------------------------

/// An error that stops the program, without being an OCaml exception:
/// something the interpreter does not support, or that cannot happen in a
/// well-typed program. Prints "Fatal error: ..." and exits (2).
pub fn fatal(msg: impl Display) -> ! {
    eprintln!("Fatal error: {msg}");
    std::process::exit(2)
}

/// The same with a location: "file:line:col: " first.
pub fn fatal_at(loc: Option<&Loc>, msg: impl Display) -> ! {
    match loc {
        Some(l) => fatal(format!("{}:{}:{}: {msg}", show(&l.file), l.line, l.col)),
        None => fatal(msg),
    }
}

// -- Exceptions ------------------------------------------------------------------

/// The predefined exceptions, in the order of runtime/caml/fail.h; the
/// compiler gives them the ids -1, -2... Those of all the versions: Todo
/// is new in OCaml 5.6 (older sources do not see it, unless they define
/// their own Todo, which then hides it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Predefined {
    OutOfMemory,
    SysError,
    Failure,
    InvalidArgument,
    EndOfFile,
    DivisionByZero,
    NotFound,
    MatchFailure,
    StackOverflow,
    SysBlockedIo,
    AssertFailure,
    UndefinedRecursiveModule,
    Todo,
}

pub const N_PREDEFINED: usize = 13;

/// Their names and arities.
pub const PREDEFINED: [(&str, i64); N_PREDEFINED] = [
    ("Out_of_memory", 0),
    ("Sys_error", 1),
    ("Failure", 1),
    ("Invalid_argument", 1),
    ("End_of_file", 0),
    ("Division_by_zero", 0),
    ("Not_found", 0),
    ("Match_failure", 1),
    ("Stack_overflow", 0),
    ("Sys_blocked_io", 0),
    ("Assert_failure", 1),
    ("Undefined_recursive_module", 1),
    ("Todo", 1),
];

// -- Functions -------------------------------------------------------------------

/// The first field after the closure information.
pub const CLOSURE_FIELDS: usize = 2;

/// What field 0 of a function value refers to.
pub enum Function {
    Code(Rc<FunCode>),
    Prim(Rc<PrimDesc>),
    Partial,
}

/// The number of PARTIAL in `functions`.
pub const PARTIAL: usize = 0;

/// The arguments of a partial application for the function its closure
/// returns (see compile.rs, saturate): their labels and values.
pub struct Pending {
    pub labels: Vec<Name>,
    pub values: Vec<Value>,
}

/// A tail call (see compile.rs): the function, its closure, and its
/// arguments.
pub struct Tail {
    pub code: Option<Rc<FunCode>>,
    pub closure: Value,
    pub args: Vec<Value>,
}

// -- Abstract pairs: modules, __LOC__, primitives at use ---------------------------

/// Abstract blocks [kind; payload], the kind a magic number telling them
/// apart.
#[derive(Clone, Copy)]
enum Opaque {
    Module = 0x6d6f64,
    LocPrim = 0x6c6f63,
    PrimAtUse = 0x707261,
}

// -- The state ---------------------------------------------------------------------

pub struct Interp {
    pub rt: Runtime,
    /// The frames of the functions being run (see compile.rs)
    pub stack: Vec<Value>,
    pub functions: Vec<Function>,
    /// Environments stored in frames, by number (see env_value)
    pub envs: Vec<Rc<Env>>,
    /// First-class modules: by number, and the value of each (by address)
    pub modules: Vec<Rc<Module>>,
    pub module_values: HashMap<usize, Value>,
    pub pendings: Vec<Pending>,
    /// The kinds of %loc_ externals
    pub loc_kinds: Vec<Bytes>,
    pub predefined: [(Value, Value); N_PREDEFINED],
    /// A parameter of a partially applied closure without an argument yet
    pub missing: Value,
    /// What the code of a tail call returns (see compile.rs)
    pub tail_call: Value,
    pub tail: Tail,
    /// Where the stack of the thread ends, with a margin: beyond, OCaml's
    /// Stack_overflow is raised (see set_stack_limit)
    pub stack_limit: usize,
    /// The record types of descriptors (see record_type_of), by the
    /// address of the descriptor and the offset of the fields
    pub record_types: HashMap<(u64, usize), Rc<RecordType>>,
    /// The constructors by name (see env.rs, Constructor): by name, the
    /// string of the name and the value of the constant constructor
    pub by_name: HashMap<Name, (Value, Value)>,
    /// CamlinternalLazy.force_lazy_block and
    /// CamlinternalFormat.fmt_ebb_of_string, once loaded
    pub force_lazy_block: Option<Value>,
    pub fmt_ebb_of_string: Option<Value>,
    pub caches: NodeCaches,
    /// What the disambiguation of constructors and fields knows
    pub names: Disambiguation,
    /// The source files parsed so far (see driver.rs)
    pub parsed: HashMap<Bytes, Rc<crate::driver::Parsed>>,
}

/// The caches of the compiler, by the address of a node of the syntax
/// tree (see compile.rs), and of the values made once: %loc_ values (by
/// kind and location) and formats (by the address of their string).
#[derive(Default)]
pub struct NodeCaches {
    pub shared: HashMap<usize, Rc<Shared>>,
    pub constants: HashMap<usize, Value>,
    pub some_constants: HashMap<usize, Value>,
    pub resolutions: HashMap<usize, Rc<Resolved>>,
    pub binds_memo: HashMap<usize, bool>,
    pub compiled_exprs: HashMap<usize, Rc<Compiled>>,
    pub compiled_lets: HashMap<usize, Rc<Compiled>>,
    pub location_values: HashMap<Vec<u8>, Value>,
    pub formats: HashMap<u64, Value>,
}

/// A block of size 1 with Abstract_tag: a value that is none of the
/// program's.
fn sentinel(rt: &mut Runtime) -> Value {
    rt.heap.alloc(1, tag::ABSTRACT)
}

impl Interp {
    pub fn new(rt: Runtime) -> Interp {
        let mut rt = rt;
        // The predefined exceptions (those of caml_global_data,
        // runtime/startup_aux.c, and Todo), by name like the other
        // constructors (see env.rs, Constructor): the string of each name,
        // and its value if constant
        let mut predefined = [(Value::UNIT, Value::UNIT); N_PREDEFINED];
        let mut by_name = HashMap::new();
        for (i, (name, _)) in PREDEFINED.iter().enumerate() {
            let s = rt.string(name.as_bytes());
            let constant = rt.block(tag::BY_NAME, &[s]);
            predefined[i] = (s, constant);
            by_name.insert(Name::from(name.as_bytes()), (s, constant));
        }
        let missing = sentinel(&mut rt);
        let tail_call = sentinel(&mut rt);
        Interp {
            rt,
            stack: Vec::with_capacity(1 << 16),
            functions: vec![Function::Partial],
            envs: Vec::new(),
            modules: Vec::new(),
            module_values: HashMap::new(),
            pendings: Vec::new(),
            loc_kinds: Vec::new(),
            predefined,
            missing,
            tail_call,
            tail: Tail { code: None, closure: Value::UNIT, args: Vec::new() },
            stack_limit: 0,
            record_types: HashMap::new(),
            by_name,
            force_lazy_block: None,
            fmt_ebb_of_string: None,
            caches: NodeCaches::default(),
            names: Disambiguation::default(),
            parsed: HashMap::new(),
        }
    }

    // -- Blocks ----------------------------------------------------------------

    /// A block with fields (tuples, records,
    /// constructors, arrays, exception slots, lazy values...), not a
    /// string, a float, a function, a custom block.
    pub fn is_block(&self, v: Value) -> bool {
        if !v.is_block() {
            return false;
        }
        let t = self.rt.heap.tag(v);
        t == tag::DOUBLE_ARRAY || (t < tag::NO_SCAN && t != tag::CLOSURE && t != tag::INFIX)
    }

    pub fn is_float(&self, v: Value) -> bool {
        v.is_block() && self.rt.heap.tag(v) == tag::DOUBLE
    }

    pub fn is_string(&self, v: Value) -> bool {
        v.is_block() && self.rt.heap.tag(v) == tag::STRING
    }

    pub fn tag(&self, v: Value) -> u8 {
        self.rt.heap.tag(v)
    }

    pub fn block_size(&self, v: Value) -> usize {
        self.rt.heap.wosize(v)
    }

    /// Field i of any block, float arrays included (whose fields are
    /// unboxed: they are boxed, as Array.get does).
    pub fn get_field(&mut self, b: Value, i: usize) -> Value {
        if self.rt.heap.tag(b) == tag::DOUBLE_ARRAY {
            let d = self.rt.heap.double_field(b, i);
            return self.rt.heap.copy_double(d);
        }
        self.rt.heap.field(b, i)
    }

    /// Field i, of a block that is not a float array.
    pub fn field(&self, b: Value, i: usize) -> Value {
        self.rt.heap.field(b, i)
    }

    /// Fields are assigned directly: there is no collection.
    pub fn set_field(&mut self, b: Value, i: usize, v: Value) {
        if self.rt.heap.tag(b) == tag::DOUBLE_ARRAY {
            let d = self.rt.heap.double(v);
            self.rt.heap.set_double_field(b, i, d);
        } else {
            self.rt.heap.set_field(b, i, v);
        }
    }

    /// A new block with the given tag and fields; tag 0 and size 0 is the
    /// empty array (an atom).
    pub fn make_block(&mut self, t: u8, fields: &[Value]) -> Value {
        if fields.is_empty() {
            return self.rt.heap.atom(t);
        }
        let b = self.rt.heap.alloc(fields.len(), t);
        for (i, &f) in fields.iter().enumerate() {
            self.set_field(b, i, f);
        }
        b
    }

    /// An array of the given values. As in the runtime (caml_make_array),
    /// an array whose first element is a float is a float array.
    pub fn make_array(&mut self, values: &[Value]) -> Value {
        if !values.is_empty() && self.is_float(values[0]) {
            return self.make_block(tag::DOUBLE_ARRAY, values);
        }
        self.make_block(0, values)
    }

    pub fn string(&mut self, s: &[u8]) -> Value {
        self.rt.string(s)
    }

    /// A constructor by name: the string of its name, and its value if it
    /// is constant (one per name).
    pub fn by_name_values(&mut self, c: &Constructor) -> (Value, Value) {
        if let Some(v) = c.by_name_values.get() {
            return v;
        }
        let v = match self.by_name.get(&c.name) {
            Some(&v) => v,
            None => {
                let s = self.rt.string(&c.name);
                let constant = self.rt.block(tag::BY_NAME, &[s]);
                self.by_name.insert(c.name.clone(), (s, constant));
                (s, constant)
            }
        };
        c.by_name_values.set(Some(v));
        v
    }

    /// Is v a constructor by name, of the name `name` (a string)? Values
    /// read by input_value have their own copies of the names.
    pub fn has_name(&self, v: Value, name: Value) -> bool {
        if !v.is_block() || self.rt.heap.tag(v) != tag::BY_NAME {
            return false;
        }
        let n = self.rt.heap.field(v, 0);
        n == name || self.rt.heap.bytes(n) == self.rt.heap.bytes(name)
    }

    /// Physical equality (==), with the constant constructors by name read
    /// by input_value equal to those made here (as integers would be).
    pub fn physically_equal(&self, a: Value, b: Value) -> bool {
        if a == b {
            return true;
        }
        let heap = &self.rt.heap;
        let constant = |v: Value| v.is_block() && heap.tag(v) == tag::BY_NAME && heap.wosize(v) == 1;
        constant(a) && constant(b) && heap.bytes(heap.field(a, 0)) == heap.bytes(heap.field(b, 0))
    }

    /// The record type of a record (or of the inline record of a
    /// constructor), from its descriptor (see Runtime::descriptor): the
    /// type declared last with these labels, or one made of the labels.
    pub fn record_type_of(&mut self, b: Value) -> Option<Rc<RecordType>> {
        let d = self.rt.record_descriptor(b)?;
        let offset = if self.rt.heap.tag(b) == tag::BY_NAME { 1 } else { 0 };
        if let Some(r) = self.record_types.get(&(d.0, offset)) {
            return Some(r.clone());
        }
        let heap = &self.rt.heap;
        let labels: Vec<Name> = (0..heap.wosize(d)).map(|i| Name::from(heap.bytes(heap.field(d, i)))).collect();
        let declared = self.names.declared.borrow().records.get(&(labels.clone(), offset)).cloned();
        let r = declared.unwrap_or_else(|| Rc::new(RecordType::of_labels(labels, offset)));
        self.record_types.insert((d.0, offset), r.clone());
        Some(r)
    }

    /// The descriptor of the records of a record type.
    pub fn descriptor(&mut self, r: &RecordType) -> Value {
        if let Some(d) = r.descriptor.get() {
            return d;
        }
        let labels: Vec<&[u8]> = r.names.iter().map(|n| &n[..]).collect();
        let d = self.rt.descriptor(&labels);
        r.descriptor.set(Some(d));
        d
    }

    // -- Exceptions --------------------------------------------------------------

    /// The predefined exception e, without argument.
    pub fn predefined_constant(&self, e: Predefined) -> Value {
        self.predefined[e as usize].1
    }

    /// The predefined exception e with the argument arg.
    pub fn predefined_value(&mut self, e: Predefined, arg: Value) -> Value {
        let name = self.predefined[e as usize].0;
        self.make_block(tag::BY_NAME, &[name, arg])
    }

    /// The exception e with one argument, to raise.
    pub fn predefined_exn(&mut self, e: Predefined, arg: Value) -> Fail {
        Fail::Raise(self.predefined_value(e, arg))
    }

    /// Match_failure or Assert_failure at `loc` (file, line, column).
    pub fn location_exn(&mut self, e: Predefined, loc: Option<&Loc>) -> Fail {
        let (file, line, col) = match loc {
            Some(l) => (l.file.to_vec(), l.line, l.col),
            None => (Vec::new(), 0, 0),
        };
        let f = self.string(&file);
        let arg = self.make_block(0, &[f, Value::of_int(line), Value::of_int(col)]);
        self.predefined_exn(e, arg)
    }

    /// The OCaml exception of a failure, as a handler sees it: the runtime's
    /// errors are the predefined exceptions. None if no handler can catch
    /// it (exit).
    pub fn exception_value(&mut self, fail: Fail) -> Result<Value, Fail> {
        use Predefined::*;
        let with_string = |it: &mut Interp, e: Predefined, s: &str| {
            let v = it.string(s.as_bytes());
            it.predefined_value(e, v)
        };
        Ok(match fail {
            Fail::Raise(v) => v,
            Fail::Failure(s) => with_string(self, Failure, &s),
            Fail::InvalidArgument(s) => with_string(self, InvalidArgument, &s),
            Fail::SysError(s) => with_string(self, SysError, &s),
            Fail::OutOfMemory => self.predefined_constant(OutOfMemory),
            Fail::StackOverflow => self.predefined_constant(StackOverflow),
            Fail::NotFound => self.predefined_constant(NotFound),
            Fail::EndOfFile => self.predefined_constant(EndOfFile),
            Fail::DivisionByZero => self.predefined_constant(DivisionByZero),
            Fail::SysBlockedIo => self.predefined_constant(SysBlockedIo),
            exit @ Fail::Exit(_) => return Err(exit),
        })
    }

    /// The text of an exception, as the runtime prints an uncaught one
    /// (caml_format_exception, runtime/printexc.c).
    pub fn format_exception(&self, exn: Value) -> Vec<u8> {
        let heap = &self.rt.heap;
        let mut buf = Vec::new();
        // (exceptions are by name: [name; arg1; ...; argn], or [name])
        let name = heap.bytes(heap.field(exn, 0));
        if heap.wosize(exn) > 1 {
            buf.extend_from_slice(name);
            // Exceptions in the style of Match_failure and Assert_failure
            let special = [Predefined::MatchFailure, Predefined::AssertFailure, Predefined::UndefinedRecursiveModule]
                .iter()
                .any(|&e| PREDEFINED[e as usize].0.as_bytes() == name);
            // (the arguments of an exception are in a tuple: see env.rs,
            // Constructor)
            let _ = special;
            let (bucket, start) = if heap.wosize(exn) == 2
                && heap.field(exn, 1).is_block()
                && heap.tag(heap.field(exn, 1)) == 0
            {
                (heap.field(exn, 1), 0)
            } else {
                (exn, 1)
            };
            buf.push(b'(');
            for i in start..heap.wosize(bucket) {
                if i > start {
                    buf.extend_from_slice(b", ");
                }
                let v = heap.field(bucket, i);
                if v.is_int() {
                    buf.extend_from_slice(v.int().to_string().as_bytes());
                } else if heap.tag(v) == tag::STRING {
                    buf.push(b'"');
                    buf.extend_from_slice(heap.bytes(v));
                    buf.push(b'"');
                } else {
                    buf.push(b'_');
                }
            }
            buf.push(b')');
        } else {
            buf.extend_from_slice(name);
        }
        buf
    }

    // -- Functions ---------------------------------------------------------------

    /// A function value of `n` fields after the closure information (to
    /// fill: () until then).
    pub fn make_function(&mut self, function: usize, n: usize) -> Value {
        let size = CLOSURE_FIELDS + n;
        let v = self.rt.heap.alloc(size, tag::CLOSURE);
        self.rt.heap.set_field(v, 0, Value::of_int(function as i64));
        self.rt.heap.set_raw_field(v, 1, closinfo::make(0, size as u64));
        v
    }

    pub fn is_function(&self, v: Value) -> bool {
        v.is_block() && self.rt.heap.tag(v) == tag::CLOSURE
    }

    /// The number of the function of a function value.
    pub fn closure_function(&self, v: Value) -> usize {
        self.rt.heap.field(v, 0).int() as usize
    }

    pub fn add_function(&mut self, f: Function) -> usize {
        self.functions.push(f);
        self.functions.len() - 1
    }

    // -- Environments in frames ----------------------------------------------------

    /// An environment as a value: its number.
    pub fn env_value(&mut self, env: &Rc<Env>) -> Value {
        let mut id = env.id.get();
        if id == 0 {
            self.envs.push(env.clone());
            id = self.envs.len();
            env.id.set(id);
        }
        Value::of_int(id as i64)
    }

    pub fn value_env(&self, v: Value) -> &Rc<Env> {
        &self.envs[v.int() as usize - 1]
    }

    // -- Modules, and __LOC__ ------------------------------------------------------

    fn abstract_pair(&mut self, kind: Opaque, payload: u64) -> Value {
        let v = self.rt.heap.alloc(2, tag::ABSTRACT);
        self.rt.heap.set_raw_field(v, 0, kind as u64);
        self.rt.heap.set_raw_field(v, 1, payload);
        v
    }

    /// The payload of v, if it is an abstract pair of this kind.
    fn payload(&self, v: Value, kind: Opaque) -> Option<u64> {
        let is = v.is_block()
            && self.rt.heap.tag(v) == tag::ABSTRACT
            && self.rt.heap.wosize(v) == 2
            && self.rt.heap.raw_field(v, 0) == kind as u64;
        is.then(|| self.rt.heap.raw_field(v, 1))
    }

    /// A module as an OCaml value (a first-class module): one per module,
    /// for physical equality.
    pub fn module_value(&mut self, m: &Rc<Module>) -> Value {
        let key = Rc::as_ptr(m) as usize;
        if let Some(&v) = self.module_values.get(&key) {
            return v;
        }
        self.modules.push(m.clone());
        let v = self.abstract_pair(Opaque::Module, (self.modules.len() - 1) as u64);
        self.module_values.insert(key, v);
        v
    }

    pub fn value_module(&self, v: Value) -> Rc<Module> {
        let Some(i) = self.payload(v, Opaque::Module) else { fatal("a module was expected") };
        self.modules[i as usize].clone()
    }

    /// The value of an `external` with a %loc_ primitive and no parameter
    /// (__FILE__, __LINE__, __LOC__, __MODULE__, __POS__): it stands for
    /// the location of each of its uses. `kind` is e.g. "LOC".
    pub fn loc_prim(&mut self, kind: &[u8]) -> Value {
        self.loc_kinds.push(kind.into());
        self.abstract_pair(Opaque::LocPrim, (self.loc_kinds.len() - 1) as u64)
    }

    pub fn loc_prim_kind(&self, v: Value) -> Option<Bytes> {
        self.payload(v, Opaque::LocPrim).map(|i| self.loc_kinds[i as usize].clone())
    }

    /// The value of another external without parameters (e.g. `external
    /// argv : string array = "%sys_argv"`): ocamlc compiles each use as a
    /// call of the primitive with (), and so do we, the primitive `prim`
    /// (a function value) standing for it.
    pub fn prim_at_use(&mut self, prim: Value) -> Value {
        self.abstract_pair(Opaque::PrimAtUse, prim.0)
    }

    /// The primitive of `v`, if it is one of those.
    pub fn prim_at_use_function(&self, v: Value) -> Option<Value> {
        self.payload(v, Opaque::PrimAtUse).map(Value)
    }
}
