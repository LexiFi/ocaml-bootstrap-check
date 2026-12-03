//! The interpreter's state, and the values it makes that are not plain
//! data: a port of byterun/values.c (itself a translation of
//! camlpyrun/values.py).
//!
//! Values are OCaml's own, in the runtime's heap (see value.rs):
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
//! is ever freed, as in byterun.

use std::collections::HashMap;
use std::fmt::Display;
use std::rc::Rc;

use crate::ast::{Bytes, Loc, Name};
use crate::env::{Env, RecordType};
use crate::fail::Fail;
use crate::modules::Module;
use crate::runtime::Runtime;
use crate::value::{Value, closinfo, tag};

pub use crate::compile::{Compiled, FunCode, Shared};
pub use crate::disambiguate::Resolved;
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

/// Bytes as text (names, paths).
pub fn show(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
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

pub const PREDEFINED_NAMES: [&str; N_PREDEFINED] = [
    "Out_of_memory",
    "Sys_error",
    "Failure",
    "Invalid_argument",
    "End_of_file",
    "Division_by_zero",
    "Not_found",
    "Match_failure",
    "Stack_overflow",
    "Sys_blocked_io",
    "Assert_failure",
    "Undefined_recursive_module",
    "Todo",
];

pub const PREDEFINED_ARITIES: [i64; N_PREDEFINED] = [0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 1, 1];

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

/// Abstract blocks [magic; number], the magic number telling them apart.
const MODULE_MAGIC: u64 = 0x6d6f64;
const LOC_PRIM_MAGIC: u64 = 0x6c6f63;
const PRIM_AT_USE_MAGIC: u64 = 0x707261;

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
    pub predefined: [Value; N_PREDEFINED],
    /// A parameter of a partially applied closure without an argument yet
    pub missing: Value,
    /// What the code of a tail call returns (see compile.rs)
    pub tail_call: Value,
    pub tail: Tail,
    /// Where the stack of the thread ends, with a margin: beyond, OCaml's
    /// Stack_overflow is raised (see set_stack_limit)
    pub stack_limit: usize,
    /// The record type a block was made with by a record expression
    pub record_types: HashMap<u64, Rc<RecordType>>,
    /// CamlinternalLazy.force_lazy_block and
    /// CamlinternalFormat.fmt_ebb_of_string, once loaded
    pub force_lazy_block: Option<Value>,
    pub fmt_ebb_of_string: Option<Value>,
    /// CamlinternalLazy.Undefined, without CamlinternalLazy
    pub undefined: Option<Value>,
    // The caches of the compiler, by the address of a node of the syntax
    // tree (see compile.rs)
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
        // The predefined exceptions: what the runtime has as the first
        // fields of caml_global_data (runtime.c in byterun), and Todo
        let mut predefined = [Value::UNIT; N_PREDEFINED];
        for (i, name) in PREDEFINED_NAMES.iter().enumerate() {
            let s = rt.string(name.as_bytes());
            predefined[i] = rt.block(tag::OBJECT, &[s, Value::of_int(-1 - i as i64)]);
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
            force_lazy_block: None,
            fmt_ebb_of_string: None,
            undefined: None,
            shared: HashMap::new(),
            constants: HashMap::new(),
            some_constants: HashMap::new(),
            resolutions: HashMap::new(),
            binds_memo: HashMap::new(),
            compiled_exprs: HashMap::new(),
            compiled_lets: HashMap::new(),
            location_values: HashMap::new(),
            formats: HashMap::new(),
        }
    }

    // -- Blocks ----------------------------------------------------------------

    /// What camlpyrun calls a Block: a block with fields (tuples, records,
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

    pub fn record_type_of(&self, b: Value) -> Option<Rc<RecordType>> {
        self.record_types.get(&b.0).cloned()
    }

    pub fn set_record_type(&mut self, b: Value, r: &Rc<RecordType>) {
        self.record_types.insert(b.0, r.clone());
    }

    // -- Exceptions --------------------------------------------------------------

    /// A new exception slot.
    pub fn exception_slot(&mut self, name: &[u8]) -> Value {
        let s = self.rt.string(name);
        let id = self.rt.heap.fresh_oo_id();
        self.rt.block(tag::OBJECT, &[s, Value::of_int(id)])
    }

    pub fn predefined_slot(&self, e: Predefined) -> Value {
        self.predefined[e as usize]
    }

    /// The exception e with one argument, to raise.
    pub fn predefined_exn(&mut self, e: Predefined, arg: Value) -> Fail {
        let slot = self.predefined_slot(e);
        Fail::Raise(self.make_block(0, &[slot, arg]))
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
            let slot = it.predefined_slot(e);
            it.make_block(0, &[slot, v])
        };
        Ok(match fail {
            Fail::Raise(v) => v,
            Fail::Failure(s) => with_string(self, Failure, &s),
            Fail::InvalidArgument(s) => with_string(self, InvalidArgument, &s),
            Fail::SysError(s) => with_string(self, SysError, &s),
            Fail::OutOfMemory => self.predefined_slot(OutOfMemory),
            Fail::StackOverflow => self.predefined_slot(StackOverflow),
            Fail::NotFound => self.predefined_slot(NotFound),
            Fail::EndOfFile => self.predefined_slot(EndOfFile),
            Fail::DivisionByZero => self.predefined_slot(DivisionByZero),
            Fail::SysBlockedIo => self.predefined_slot(SysBlockedIo),
            exit @ Fail::Exit(_) => return Err(exit),
        })
    }

    /// The text of an exception, as the runtime prints an uncaught one
    /// (caml_format_exception, runtime/printexc.c).
    pub fn format_exception(&self, exn: Value) -> Vec<u8> {
        let heap = &self.rt.heap;
        let mut buf = Vec::new();
        if heap.tag(exn) == 0 {
            let slot = heap.field(exn, 0);
            buf.extend_from_slice(heap.bytes(heap.field(slot, 0)));
            // Exceptions in the style of Match_failure and Assert_failure
            let special = [Predefined::MatchFailure, Predefined::AssertFailure, Predefined::UndefinedRecursiveModule]
                .iter()
                .any(|&e| self.predefined_slot(e) == slot);
            let (bucket, start) = if heap.wosize(exn) == 2
                && heap.field(exn, 1).is_block()
                && heap.tag(heap.field(exn, 1)) == 0
                && special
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
            buf.extend_from_slice(heap.bytes(heap.field(exn, 0)));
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

    fn abstract_pair(&mut self, magic: u64, x: u64) -> Value {
        let v = self.rt.heap.alloc(2, tag::ABSTRACT);
        self.rt.heap.set_raw_field(v, 0, magic);
        self.rt.heap.set_raw_field(v, 1, x);
        v
    }

    fn has_magic(&self, v: Value, magic: u64) -> bool {
        v.is_block()
            && self.rt.heap.tag(v) == tag::ABSTRACT
            && self.rt.heap.wosize(v) == 2
            && self.rt.heap.raw_field(v, 0) == magic
    }

    /// A module as an OCaml value (a first-class module): one per module,
    /// for physical equality.
    pub fn module_value(&mut self, m: &Rc<Module>) -> Value {
        let key = Rc::as_ptr(m) as usize;
        if let Some(&v) = self.module_values.get(&key) {
            return v;
        }
        self.modules.push(m.clone());
        let v = self.abstract_pair(MODULE_MAGIC, (self.modules.len() - 1) as u64);
        self.module_values.insert(key, v);
        v
    }

    pub fn value_module(&self, v: Value) -> Rc<Module> {
        if !self.has_magic(v, MODULE_MAGIC) {
            fatal("a module was expected");
        }
        self.modules[self.rt.heap.raw_field(v, 1) as usize].clone()
    }

    /// The value of an `external` with a %loc_ primitive and no parameter
    /// (__FILE__, __LINE__, __LOC__, __MODULE__, __POS__): it stands for
    /// the location of each of its uses. `kind` is e.g. "LOC".
    pub fn loc_prim(&mut self, kind: &[u8]) -> Value {
        self.loc_kinds.push(kind.into());
        self.abstract_pair(LOC_PRIM_MAGIC, (self.loc_kinds.len() - 1) as u64)
    }

    pub fn loc_prim_kind(&self, v: Value) -> Option<Bytes> {
        if self.has_magic(v, LOC_PRIM_MAGIC) {
            Some(self.loc_kinds[self.rt.heap.raw_field(v, 1) as usize].clone())
        } else {
            None
        }
    }

    /// The value of another external without parameters (e.g. `external
    /// argv : string array = "%sys_argv"`): ocamlc compiles each use as a
    /// call of the primitive with (), and so do we, the primitive `prim`
    /// (a function value) standing for it.
    pub fn prim_at_use(&mut self, prim: Value) -> Value {
        self.abstract_pair(PRIM_AT_USE_MAGIC, prim.0)
    }

    /// The primitive of `v`, if it is one of those.
    pub fn prim_at_use_function(&self, v: Value) -> Option<Value> {
        if self.has_magic(v, PRIM_AT_USE_MAGIC) { Some(Value(self.rt.heap.raw_field(v, 1))) } else { None }
    }
}
