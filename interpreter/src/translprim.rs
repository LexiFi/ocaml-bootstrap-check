//! The primitives that the compiler translates itself ("%addint",
//! "%field0"...: lambda/translprim.ml, then bytecode instructions), as
//! opposed to the functions of the runtime. Where the bytecode compiler
//! turns one into a call to the runtime (%array_safe_get is
//! caml_array_get, %int32_add is caml_int32_add...), so do we; the others
//! are written here, as the bytecode interpreter (runtime/interp.c) does
//! them.
//!
//! %sequand and %sequor are special-cased by the evaluator when fully
//! applied (the second argument is evaluated only if needed), and so are
//! %apply and %revapply (for their evaluation order): see compile.rs.
//!
//! Also here: primitives as function values, calling them, and
//! %lazy_force.

use std::rc::Rc;

use crate::ast::Name;
use crate::interp::{CLOSURE_FIELDS, Function, Interp, Predefined, fatal};
use crate::lexer::show;
use crate::runtime::fail::{Fail, Res, bound_error};
use crate::runtime::ints::int_of_float;
use crate::runtime::mlvalues::{Value, tag};
use crate::runtime::{Prim, primitive};

/// The primitives the evaluator treats specially when fully applied (see
/// compile.rs, compile_apply).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Special {
    Ordinary,
    SeqAnd,
    SeqOr,
    Apply,
    RevApply,
}

/// A primitive written here.
pub type InterpPrim = fn(&mut Interp, &[Value]) -> Res<Value>;

pub enum PrimKind {
    /// a % primitive written here
    Interp(InterpPrim),
    /// or one of the runtime
    Runtime(Prim),
    /// if it can't be called: why
    Error(String),
}

/// A primitive, as a function value (see interp.rs).
pub struct PrimDesc {
    pub name: Name,
    pub arity: usize,
    pub special: Special,
    pub kind: PrimKind,
}

// -- Integers ------------------------------------------------------------------------

fn of_int(n: i64) -> Res<Value> {
    Ok(Value::of_int(n))
}

/// Division rounding toward zero, and remainder with the sign of the
/// dividend, as in C.
fn divint(_: &mut Interp, a: &[Value]) -> Res<Value> {
    if a[1].int() == 0 {
        return Err(Fail::DivisionByZero);
    }
    of_int(a[0].int().wrapping_div(a[1].int()))
}

fn modint(_: &mut Interp, a: &[Value]) -> Res<Value> {
    if a[1].int() == 0 {
        return Err(Fail::DivisionByZero);
    }
    of_int(a[0].int().wrapping_rem(a[1].int()))
}

// -- Floats --------------------------------------------------------------------------

fn float_op(it: &mut Interp, a: &[Value], op: fn(f64, f64) -> f64) -> Res<Value> {
    let (x, y) = (it.rt.double(a[0]), it.rt.double(a[1]));
    Ok(it.rt.box_double(op(x, y)))
}

fn float_fn(it: &mut Interp, a: &[Value], op: fn(f64) -> f64) -> Res<Value> {
    let x = it.rt.double(a[0]);
    Ok(it.rt.box_double(op(x)))
}

// -- Blocks, strings ------------------------------------------------------------------

fn check_index(size: usize, i: Value) -> Res<()> {
    if i.int() < 0 || i.int() as u64 >= size as u64 { bound_error() } else { Ok(()) }
}

fn string_unsafe_get(it: &mut Interp, a: &[Value]) -> Res<Value> {
    of_int(it.rt.heap.bytes(a[0])[a[1].int() as usize] as i64)
}

fn bytes_unsafe_set(it: &mut Interp, a: &[Value]) -> Res<Value> {
    it.rt.heap.bytes_mut(a[0])[a[1].int() as usize] = a[2].int() as u8;
    Ok(Value::UNIT)
}

fn get_field(it: &mut Interp, a: &[Value]) -> Res<Value> {
    Ok(it.get_field(a[0], a[1].int() as usize))
}

fn set_field(it: &mut Interp, a: &[Value]) -> Res<Value> {
    it.set_field(a[0], a[1].int() as usize, a[2]);
    Ok(Value::UNIT)
}

fn incr_by(it: &mut Interp, r: Value, d: i64) -> Res<Value> {
    let x = it.field(r, 0);
    it.rt.heap.set_field(r, 0, Value::of_int(x.int().wrapping_add(d)));
    Ok(Value::UNIT)
}

// -- Exceptions ------------------------------------------------------------------------

fn raise(_: &mut Interp, a: &[Value]) -> Res<Value> {
    Err(Fail::Raise(a[0]))
}

/// Fun.todo () (%todo, OCaml >= 5.6): raises Todo (file, line) of the
/// call. The location is not known here ("", line 0); the compiler does
/// not call it.
fn todo(it: &mut Interp, _: &[Value]) -> Res<Value> {
    let file = it.string(b"");
    let arg = it.make_block(0, &[file, Value::of_int(0)]);
    Err(it.predefined_exn(Predefined::Todo, arg))
}

// -- Atomics (one domain: plain operations) ----------------------------------------------

/// [%atomic.loc r.f] is [r; index of f]: the block and the index.
fn loc(it: &Interp, l: Value) -> (Value, usize) {
    (it.field(l, 0), it.field(l, 1).int() as usize)
}

fn atomic_exchange_at(it: &mut Interp, b: Value, i: usize, v: Value) -> Res<Value> {
    let old = it.field(b, i);
    it.rt.heap.set_field(b, i, v);
    Ok(old)
}

fn atomic_cas_at(it: &mut Interp, b: Value, i: usize, old: Value, new: Value) -> Res<Value> {
    if it.field(b, i) != old {
        return Ok(Value::FALSE);
    }
    it.rt.heap.set_field(b, i, new);
    Ok(Value::TRUE)
}

fn atomic_fetch_add_at(it: &mut Interp, b: Value, i: usize, d: Value) -> Res<Value> {
    let old = it.field(b, i);
    it.rt.heap.set_field(b, i, Value::of_int(old.int().wrapping_add(d.int())));
    Ok(old)
}

// -- The table ----------------------------------------------------------------------------

/// How a % primitive is implemented: here, or by the runtime's function
/// that the bytecode compiler calls for it.
enum Impl {
    Here(InterpPrim),
    Runtime(&'static str),
}

use Impl::*;

/// The primitives the evaluator treats specially when fully applied.
fn special(name: &[u8]) -> Special {
    match name {
        b"%sequand" => Special::SeqAnd,
        b"%sequor" => Special::SeqOr,
        b"%apply" => Special::Apply,
        b"%revapply" => Special::RevApply,
        _ => Special::Ordinary,
    }
}

/// Each % primitive: its arity and its implementation.
fn translated(name: &[u8]) -> Option<(usize, Impl)> {
    let (arity, imp): (usize, Impl) = match name {
        // Integers (tagged arithmetic wraps around, as in OCaml)
        b"%addint" => (2, Here(|_, a| of_int(a[0].int().wrapping_add(a[1].int())))),
        b"%subint" => (2, Here(|_, a| of_int(a[0].int().wrapping_sub(a[1].int())))),
        b"%mulint" => (2, Here(|_, a| of_int(a[0].int().wrapping_mul(a[1].int())))),
        b"%divint" => (2, Here(divint)),
        b"%modint" => (2, Here(modint)),
        b"%negint" => (1, Here(|_, a| of_int(a[0].int().wrapping_neg()))),
        b"%andint" => (2, Here(|_, a| Ok(Value(a[0].0 & a[1].0)))),
        b"%orint" => (2, Here(|_, a| Ok(Value(a[0].0 | a[1].0)))),
        b"%xorint" => (2, Here(|_, a| Ok(Value((a[0].0 ^ a[1].0) | 1)))),
        // Shifts, on the tagged values, as interp.c does
        b"%lslint" => {
            (2, Here(|_, a| Ok(Value(((a[0].0 as i64 - 1).wrapping_shl(a[1].int() as u32).wrapping_add(1)) as u64))))
        }
        b"%lsrint" => (2, Here(|_, a| Ok(Value(a[0].0.wrapping_shr(a[1].int() as u32) | 1)))),
        b"%asrint" => (2, Here(|_, a| Ok(Value((a[0].0 as i64).wrapping_shr(a[1].int() as u32) as u64 | 1)))),
        b"%succint" => (1, Here(|_, a| of_int(a[0].int().wrapping_add(1)))),
        b"%predint" => (1, Here(|_, a| of_int(a[0].int().wrapping_sub(1)))),
        // Floats
        b"%addfloat" => (2, Here(|it, a| float_op(it, a, |x, y| x + y))),
        b"%subfloat" => (2, Here(|it, a| float_op(it, a, |x, y| x - y))),
        b"%mulfloat" => (2, Here(|it, a| float_op(it, a, |x, y| x * y))),
        b"%divfloat" => (2, Here(|it, a| float_op(it, a, |x, y| x / y))),
        b"%negfloat" => (1, Here(|it, a| float_fn(it, a, |x| -x))),
        b"%absfloat" => (1, Here(|it, a| float_fn(it, a, f64::abs))),
        b"%floatofint" => (1, Here(|it, a| Ok(it.rt.box_double(a[0].int() as f64)))),
        b"%intoffloat" => (1, Here(|it, a| of_int(int_of_float(it.rt.double(a[0]))))),
        // Comparisons
        b"%equal" => (2, Runtime("caml_equal")),
        b"%notequal" => (2, Runtime("caml_notequal")),
        b"%lessthan" => (2, Runtime("caml_lessthan")),
        b"%lessequal" => (2, Runtime("caml_lessequal")),
        b"%greaterthan" => (2, Runtime("caml_greaterthan")),
        b"%greaterequal" => (2, Runtime("caml_greaterequal")),
        b"%compare" => (2, Runtime("caml_compare")),
        b"%eq" => (2, Here(|_, a| Ok(Value::of_bool(a[0] == a[1])))),
        b"%noteq" => (2, Here(|_, a| Ok(Value::of_bool(a[0] != a[1])))),
        // Booleans
        b"%boolnot" => (1, Here(|_, a| Ok(Value::of_bool(a[0] == Value::FALSE)))),
        b"%sequand" => (2, Here(|_, a| Ok(Value::of_bool(a[0] != Value::FALSE && a[1] != Value::FALSE)))),
        b"%sequor" => (2, Here(|_, a| Ok(Value::of_bool(a[0] != Value::FALSE || a[1] != Value::FALSE)))),
        // Blocks
        b"%field0" => (1, Here(|it, a| Ok(it.get_field(a[0], 0)))),
        b"%field1" => (1, Here(|it, a| Ok(it.get_field(a[0], 1)))),
        // (ref, a record by name: [v; descriptor of contents], see
        // Runtime::descriptor; and Atomic.make, in versions where it is
        // not a record, where the descriptor does not matter)
        b"%makemutable" => (1, Here(|it, a| Ok(it.rt.record(&[(b"contents", a[0])])))),
        b"%setfield0" => (
            2,
            Here(|it, a| {
                it.set_field(a[0], 0, a[1]);
                Ok(Value::UNIT)
            }),
        ),
        b"%incr" => (1, Here(|it, a| incr_by(it, a[0], 1))),
        b"%decr" => (1, Here(|it, a| incr_by(it, a[0], -1))),
        b"%obj_is_int" => (1, Here(|_, a| Ok(Value::of_bool(a[0].is_int())))),
        b"%obj_field" => (2, Here(get_field)),
        b"%obj_size" => (1, Here(|it, a| of_int(it.block_size(a[0]) as i64))),
        b"%obj_set_field" => (3, Here(set_field)),
        // Arrays
        b"%array_length" | b"%floatarray_length" => (1, Here(|it, a| of_int(it.block_size(a[0]) as i64))),
        b"%array_safe_get" => (2, Runtime("caml_array_get")),
        b"%array_safe_set" => (3, Runtime("caml_array_set")),
        b"%array_unsafe_get" | b"%floatarray_unsafe_get" => (2, Here(get_field)),
        b"%array_unsafe_set" | b"%floatarray_unsafe_set" => (3, Here(set_field)),
        b"%floatarray_safe_get" => (2, Runtime("caml_floatarray_get")),
        b"%floatarray_safe_set" => (3, Runtime("caml_floatarray_set")),
        // Strings and bytes
        b"%string_length" | b"%bytes_length" => (1, Here(|it, a| of_int(it.rt.heap.string_length(a[0]) as i64))),
        b"%string_safe_get" => (2, Runtime("caml_string_get")),
        b"%string_unsafe_get" | b"%bytes_unsafe_get" => (2, Here(string_unsafe_get)),
        b"%bytes_safe_get" => (2, Runtime("caml_bytes_get")),
        b"%bytes_safe_set" => (3, Runtime("caml_bytes_set")),
        b"%bytes_unsafe_set" => (3, Here(bytes_unsafe_set)),
        // (no copy, as in OCaml)
        b"%bytes_to_string" | b"%bytes_of_string" => (1, Here(|_, a| Ok(a[0]))),
        // Binary access to strings and bytes
        b"%caml_string_get16" | b"%caml_string_get16u" => (2, Runtime("caml_string_get16")),
        b"%caml_string_get32" | b"%caml_string_get32u" => (2, Runtime("caml_string_get32")),
        b"%caml_string_get64" | b"%caml_string_get64u" => (2, Runtime("caml_string_get64")),
        b"%caml_bytes_get16" | b"%caml_bytes_get16u" => (2, Runtime("caml_bytes_get16")),
        b"%caml_bytes_get32" | b"%caml_bytes_get32u" => (2, Runtime("caml_bytes_get32")),
        b"%caml_bytes_get64" | b"%caml_bytes_get64u" => (2, Runtime("caml_bytes_get64")),
        b"%caml_bytes_set16" | b"%caml_bytes_set16u" => (3, Runtime("caml_bytes_set16")),
        b"%caml_bytes_set32" | b"%caml_bytes_set32u" => (3, Runtime("caml_bytes_set32")),
        b"%caml_bytes_set64" | b"%caml_bytes_set64u" => (3, Runtime("caml_bytes_set64")),
        b"%bswap16" => (1, Runtime("caml_bswap16")),
        b"%bswap_int32" => (1, Runtime("caml_int32_bswap")),
        b"%bswap_int64" => (1, Runtime("caml_int64_bswap")),
        b"%bswap_native" => (1, Runtime("caml_nativeint_bswap")),
        // Bigarrays
        b"%caml_ba_ref_1" | b"%caml_ba_unsafe_ref_1" => (2, Runtime("caml_ba_get_1")),
        b"%caml_ba_ref_2" | b"%caml_ba_unsafe_ref_2" => (3, Runtime("caml_ba_get_2")),
        b"%caml_ba_ref_3" | b"%caml_ba_unsafe_ref_3" => (4, Runtime("caml_ba_get_3")),
        b"%caml_ba_set_1" | b"%caml_ba_unsafe_set_1" => (3, Runtime("caml_ba_set_1")),
        b"%caml_ba_set_2" | b"%caml_ba_unsafe_set_2" => (4, Runtime("caml_ba_set_2")),
        b"%caml_ba_set_3" | b"%caml_ba_unsafe_set_3" => (5, Runtime("caml_ba_set_3")),
        b"%caml_ba_dim_1" => (1, Runtime("caml_ba_dim_1")),
        b"%caml_ba_dim_2" => (1, Runtime("caml_ba_dim_2")),
        b"%caml_ba_dim_3" => (1, Runtime("caml_ba_dim_3")),
        // Lazy values
        b"%lazy_force" => (1, Here(|it, a| it.lazy_force(a[0]))),
        // Exceptions
        b"%raise" | b"%reraise" | b"%raise_notrace" => (1, Here(raise)),
        b"%raise_with_backtrace" => (2, Here(raise)),
        b"%todo" => (1, Here(todo)),
        // Application
        b"%apply" => (2, Here(|it, a| it.apply(a[0], &a[1..2], None))),
        b"%revapply" => (2, Here(|it, a| it.apply(a[1], &a[0..1], None))),
        // Atomics, domains
        b"%atomic_load" => (1, Here(|it, a| Ok(it.field(a[0], 0)))),
        b"%atomic_exchange" => (2, Here(|it, a| atomic_exchange_at(it, a[0], 0, a[1]))),
        b"%atomic_cas" => (3, Here(|it, a| atomic_cas_at(it, a[0], 0, a[1], a[2]))),
        b"%atomic_fetch_add" => (2, Here(|it, a| atomic_fetch_add_at(it, a[0], 0, a[1]))),
        b"%atomic_load_loc" => (
            1,
            Here(|it, a| {
                let (b, i) = loc(it, a[0]);
                Ok(it.field(b, i))
            }),
        ),
        b"%atomic_exchange_loc" => (
            2,
            Here(|it, a| {
                let (b, i) = loc(it, a[0]);
                atomic_exchange_at(it, b, i, a[1])
            }),
        ),
        b"%atomic_cas_loc" => (
            3,
            Here(|it, a| {
                let (b, i) = loc(it, a[0]);
                atomic_cas_at(it, b, i, a[1], a[2])
            }),
        ),
        b"%atomic_fetch_add_loc" => (
            2,
            Here(|it, a| {
                let (b, i) = loc(it, a[0]);
                atomic_fetch_add_at(it, b, i, a[1])
            }),
        ),
        // (OCaml >= 5.6: Atomic.Array; the location of a.(i))
        b"%atomic_unsafe_index" => (2, Here(|it, a| Ok(it.make_block(0, &a[..2])))),
        b"%check_array_bound" => (
            2,
            Here(|it, a| {
                check_index(it.block_size(a[0]), a[1])?;
                Ok(Value::UNIT)
            }),
        ),
        b"%dls_get" => (1, Runtime("caml_domain_dls_get")),
        b"%poll" => (1, Here(|_, _| Ok(Value::UNIT))),
        // The system (a 64-bit Unix, bytecode)
        b"%sys_argv" => (1, Runtime("caml_sys_argv")),
        b"%standard_library_default" => (1, Runtime("caml_sys_const_standard_library_default")),
        b"%word_size" => (1, Here(|_, _| of_int(64))),
        b"%int_size" => (1, Here(|_, _| of_int(63))),
        b"%max_wosize" => (1, Here(|_, _| of_int((1 << 54) - 1))),
        b"%big_endian" | b"%ostype_win32" | b"%ostype_cygwin" => (1, Here(|_, _| of_int(0))),
        b"%ostype_unix" => (1, Here(|_, _| of_int(1))),
        // (Sys.backend_type: Bytecode, a constructor by name)
        b"%backend_type" => (1, Here(|it, _| Ok(it.rt.constant("Bytecode")))),
        // Misc
        b"%identity" | b"%opaque" => (1, Here(|_, a| Ok(a[0]))),
        b"%ignore" => (1, Here(|_, _| Ok(Value::UNIT))),
        _ => return None,
    };
    Some((arity, imp))
}

/// int32, int64, nativeint: %int32_add, %int64_of_int32... are the
/// runtime's caml_int32_add, caml_int64_of_int32... (the bytecode compiler
/// calls them). The runtime function for %T_op or a conversion, and its
/// arity.
fn boxed_primitive(name: &[u8]) -> Option<(String, usize)> {
    // Conversions between them: the runtime has each in one direction.
    const CONVERSIONS: [(&str, &str); 12] = [
        ("%int64_of_int32", "caml_int64_of_int32"),
        ("%int32_to_int64", "caml_int64_of_int32"),
        ("%int64_to_int32", "caml_int64_to_int32"),
        ("%int32_of_int64", "caml_int64_to_int32"),
        ("%int64_of_nativeint", "caml_int64_of_nativeint"),
        ("%nativeint_to_int64", "caml_int64_of_nativeint"),
        ("%int64_to_nativeint", "caml_int64_to_nativeint"),
        ("%nativeint_of_int64", "caml_int64_to_nativeint"),
        ("%nativeint_of_int32", "caml_nativeint_of_int32"),
        ("%int32_to_nativeint", "caml_nativeint_of_int32"),
        ("%nativeint_to_int32", "caml_nativeint_to_int32"),
        ("%int32_of_nativeint", "caml_nativeint_to_int32"),
    ];
    const BOXED: [(&str, &str, usize); 16] = [
        ("add", "add", 2),
        ("sub", "sub", 2),
        ("mul", "mul", 2),
        ("div", "div", 2),
        ("mod", "mod", 2),
        ("neg", "neg", 1),
        ("and", "and", 2),
        ("or", "or", 2),
        ("xor", "xor", 2),
        ("lsl", "shift_left", 2),
        ("lsr", "shift_right_unsigned", 2),
        ("asr", "shift_right", 2),
        ("of_int", "of_int", 1),
        ("to_int", "to_int", 1),
        ("of_float", "of_float", 1),
        ("to_float", "to_float", 1),
    ];
    for (n, r) in CONVERSIONS {
        if name == n.as_bytes() {
            return Some((r.to_string(), 1));
        }
    }
    let name = std::str::from_utf8(name).ok()?;
    for t in ["int32", "int64", "nativeint"] {
        let Some(rest) = name.strip_prefix('%').and_then(|n| n.strip_prefix(t)).and_then(|n| n.strip_prefix('_'))
        else {
            continue;
        };
        for (suffix, runtime, arity) in BOXED {
            if rest == suffix {
                return Some((format!("caml_{t}_{runtime}"), arity));
            }
        }
    }
    None
}

/// The % primitive `name`: its arity and implementation; None if not
/// implemented.
fn translated_primitive(name: &[u8]) -> Option<(usize, PrimKind)> {
    if let Some((arity, imp)) = translated(name) {
        let kind = match imp {
            Here(f) => PrimKind::Interp(f),
            Runtime(r) => PrimKind::Runtime(primitive(r)?),
        };
        return Some((arity, kind));
    }
    let (runtime, arity) = boxed_primitive(name)?;
    Some((arity, PrimKind::Runtime(primitive(&runtime)?)))
}

// -- Primitives as functions, and calling them -----------------------------------------

impl Interp {
    /// The primitive `name` of an `external` declaration whose type has
    /// `arity` arrows, as a function value. A primitive that is not
    /// implemented only raises an error when called, so that declaring it
    /// is harmless.
    pub fn lookup_primitive(&mut self, name: &[u8], arity: usize) -> Value {
        let not_implemented = || PrimKind::Error(format!("primitive {} is not implemented", show(name)));
        let (kind, special) = if name.first() == Some(&b'%') {
            match translated_primitive(name) {
                None => (not_implemented(), Special::Ordinary),
                // Only an error if called: e.g. bigarray.ml declares
                // primitives with dummy types, just so that they are linked
                Some((a, _)) if a != arity => {
                    (PrimKind::Error(format!("primitive {} has another arity", show(name))), Special::Ordinary)
                }
                Some((_, kind)) => (kind, special(name)),
            }
        } else {
            match std::str::from_utf8(name).ok().and_then(primitive) {
                Some(p) => (PrimKind::Runtime(p), Special::Ordinary),
                None => (not_implemented(), Special::Ordinary),
            }
        };
        let p = PrimDesc { name: name.into(), arity, special, kind };
        self.prim_function(Rc::new(p))
    }

    /// The function value of a primitive, without arguments yet.
    pub fn prim_function(&mut self, p: Rc<PrimDesc>) -> Value {
        let id = self.add_function(Function::Prim(p));
        let f = self.make_function(id, 2);
        self.rt.heap.set_field(f, CLOSURE_FIELDS + 1, Value::of_int(0));
        f
    }

    /// Call a primitive with its `arity` arguments.
    pub fn call_prim(&mut self, p: &PrimDesc, args: &[Value]) -> Res<Value> {
        match &p.kind {
            PrimKind::Interp(f) => f(self, &args[..p.arity]),
            PrimKind::Runtime(f) => f(&mut self.rt, &args[..p.arity]),
            PrimKind::Error(e) => fatal(e),
        }
    }

    /// %lazy_force: a Forward block is the value; a Lazy (or Forcing)
    /// block is forced by CamlinternalLazy.force_lazy_block (which deps.rs
    /// links when a program uses `lazy`, as ocamlc does).
    pub fn lazy_force(&mut self, v: Value) -> Res<Value> {
        if !v.is_block() {
            return Ok(v);
        }
        let t = self.tag(v);
        if t == tag::FORWARD {
            return Ok(self.field(v, 0));
        }
        if t != tag::LAZY && t != tag::FORCING {
            return Ok(v);
        }
        let Some(force) = self.force_lazy_block else { fatal("lazy value forced without CamlinternalLazy") };
        self.apply(force, &[v], None)
    }
}
