//! The primitives on values and numbers: comparison and hashing
//! (compare.c, hash.c), marshalling to strings (extern.c, intern.c), the
//! boxed integers (ints.c) and floats (floats.c).

use crate::runtime::alloc::Heap;
use crate::runtime::fail::{Fail, Res, failwith};
use crate::runtime::mlvalues::Value;
use crate::runtime::{Prim, Runtime};
use crate::runtime::{compare, r#extern, floats, hash, intern, ints, printf};

fn bool(b: bool) -> Res<Value> {
    Ok(Value::of_bool(b))
}

fn string(rt: &mut Runtime, s: &[u8]) -> Res<Value> {
    Ok(rt.string(s))
}

// -- Comparison, hashing ------------------------------------------------------------

fn cmp<T: PartialOrd>(a: T, b: T) -> Value {
    Value::of_int(compare::cmp(a, b))
}

const COMPARE: &[(&str, Prim)] = &[
    ("caml_compare", |rt, a| Ok(Value::of_int(compare::compare(&rt.heap, a[0], a[1])?))),
    ("caml_equal", |rt, a| bool(compare::equal(&rt.heap, a[0], a[1])?)),
    ("caml_notequal", |rt, a| bool(compare::notequal(&rt.heap, a[0], a[1])?)),
    ("caml_lessthan", |rt, a| bool(compare::lessthan(&rt.heap, a[0], a[1])?)),
    ("caml_lessequal", |rt, a| bool(compare::lessequal(&rt.heap, a[0], a[1])?)),
    ("caml_greaterthan", |rt, a| bool(compare::greaterthan(&rt.heap, a[0], a[1])?)),
    ("caml_greaterequal", |rt, a| bool(compare::greaterequal(&rt.heap, a[0], a[1])?)),
    ("caml_hash", |rt, a| Ok(Value::of_int(hash::hash(&rt.heap, a[0].int(), a[1].int(), a[2].int(), a[3])))),
    // (for the tests)
    ("caml_string_hash", |rt, a| Ok(Value::of_int(hash::string_hash(a[0].int(), rt.heap.bytes(a[1]))))),
];

// -- Marshalling to and from strings ----------------------------------------------

fn output_value_to_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let flags = r#extern::Flags::of_list(rt, a[1]);
    let s = r#extern::output_value_to_bytes(&rt.heap, a[0], flags)?;
    string(rt, &s)
}

fn input_value_from_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let s = rt.bytes_of(a[0]);
    intern::input_val_from_bytes(&mut rt.heap, &s, a[1].int() as usize, Some(&mut rt.interned))
}

/// caml_marshal_data_size(buff, ofs): the size of the data after the 16
/// bytes that Marshal.header_size says the header has.
fn marshal_data_size(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    // (Marshal.data_size checked that there are 16 bytes: the C reads the
    // header's lengths from them, and maybe the next bytes, which it does
    // not check; here they are zeros)
    let mut s = rt.heap.bytes(a[0]).get(a[1].int() as usize..).unwrap_or(&[]).to_vec();
    s.resize(s.len().max(32), 0);
    let h = intern::parse_header(&mut intern::Reader::new(&s), "Marshal.data_size")?;
    let total = (h.header_len as u64).checked_add(h.data_len).filter(|&t| t <= (i64::MAX >> 1) as u64 + 20);
    match total {
        Some(t) => Ok(Value::of_int(t as i64 - 16)),
        None => failwith("Marshal.data_size: object too large to be read back on this platform"),
    }
}

const MARSHAL: &[(&str, Prim)] = &[
    // (for the tests)
    ("caml_output_value_to_bytes", output_value_to_bytes),
    ("caml_output_value_to_string", output_value_to_bytes),
    ("caml_input_value_from_bytes", input_value_from_bytes),
    ("caml_input_value_from_string", input_value_from_bytes),
    ("caml_marshal_data_size", marshal_data_size),
];

// -- Integers -------------------------------------------------------------------------

/// Division_by_zero on a zero divisor (min_int / -1 wraps, as the C makes
/// it).
fn divisor<T: Default + PartialEq>(d: T) -> Res<T> {
    if d == T::default() { Err(Fail::DivisionByZero) } else { Ok(d) }
}

const INTS: &[(&str, Prim)] = &[
    ("caml_format_int", |rt, a| {
        let s = ints::format_int(rt.heap.bytes(a[0]), a[1].int())?;
        string(rt, &s)
    }),
    ("caml_int_of_string", |rt, a| Ok(Value::of_int(ints::int_of_string(rt.heap.bytes(a[0]))?))),
];

/// An operation on a boxed integer (read by `get`, boxed by `copy`).
fn unop<T>(
    rt: &mut Runtime,
    x: Value,
    get: fn(&Heap, Value) -> T,
    copy: fn(&mut Heap, T) -> Value,
    f: impl Fn(T) -> T,
) -> Res<Value> {
    let r = f(get(&rt.heap, x));
    Ok(copy(&mut rt.heap, r))
}

fn binop<T>(
    rt: &mut Runtime,
    a: &[Value],
    get: fn(&Heap, Value) -> T,
    copy: fn(&mut Heap, T) -> Value,
    f: impl Fn(T, T) -> Res<T>,
) -> Res<Value> {
    let r = f(get(&rt.heap, a[0]), get(&rt.heap, a[1]))?;
    Ok(copy(&mut rt.heap, r))
}

/// The primitives of Int32, Int64 and Nativeint: the same operations on
/// each, on custom blocks.
macro_rules! boxed_int {
    ($name:ident, $p:literal, $t:ty, $get:ident, $copy:ident, $of_float:path, $format:path, $of_string:path) => {
        const $name: &[(&str, Prim)] = &[
            (concat!($p, "_neg"), |rt, a| unop(rt, a[0], Heap::$get, Heap::$copy, |x: $t| x.wrapping_neg())),
            (concat!($p, "_add"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x.wrapping_add(y)))),
            (concat!($p, "_sub"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x.wrapping_sub(y)))),
            (concat!($p, "_mul"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x.wrapping_mul(y)))),
            (concat!($p, "_div"), |rt, a| {
                binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x.wrapping_div(divisor(y)?)))
            }),
            (concat!($p, "_mod"), |rt, a| {
                binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x.wrapping_rem(divisor(y)?)))
            }),
            (concat!($p, "_and"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x & y))),
            (concat!($p, "_or"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x | y))),
            (concat!($p, "_xor"), |rt, a| binop(rt, a, Heap::$get, Heap::$copy, |x: $t, y| Ok(x ^ y))),
            // (the count masked, as x86-64's shifts do)
            (concat!($p, "_shift_left"), |rt, a| {
                let n = a[1].int() as u32;
                unop(rt, a[0], Heap::$get, Heap::$copy, |x: $t| x.wrapping_shl(n))
            }),
            (concat!($p, "_shift_right"), |rt, a| {
                let n = a[1].int() as u32;
                unop(rt, a[0], Heap::$get, Heap::$copy, |x: $t| x.wrapping_shr(n))
            }),
            (concat!($p, "_shift_right_unsigned"), |rt, a| {
                let n = a[1].int() as u32;
                unop(rt, a[0], Heap::$get, Heap::$copy, |x: $t| (x as <$t as Unsigned>::U).wrapping_shr(n) as $t)
            }),
            (concat!($p, "_bswap"), |rt, a| unop(rt, a[0], Heap::$get, Heap::$copy, |x: $t| x.swap_bytes())),
            (concat!($p, "_of_int"), |rt, a| Ok(rt.heap.$copy(a[0].int() as $t))),
            (concat!($p, "_to_int"), |rt, a| Ok(Value::of_int(rt.heap.$get(a[0]) as i64))),
            (concat!($p, "_of_float"), |rt, a| {
                let r = $of_float(rt.double(a[0])) as $t;
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_to_float"), |rt, a| {
                let d = rt.heap.$get(a[0]) as f64;
                Ok(rt.box_double(d))
            }),
            (concat!($p, "_compare"), |rt, a| Ok(cmp(rt.heap.$get(a[0]), rt.heap.$get(a[1])))),
            (concat!($p, "_format"), |rt, a| {
                let s = $format(rt.heap.bytes(a[0]), rt.heap.$get(a[1]))?;
                string(rt, &s)
            }),
            (concat!($p, "_of_string"), |rt, a| {
                let n = $of_string(rt.heap.bytes(a[0]))?;
                Ok(rt.heap.$copy(n))
            }),
        ];
    };
}

trait Unsigned {
    type U;
}
impl Unsigned for i32 {
    type U = u32;
}
impl Unsigned for i64 {
    type U = u64;
}

boxed_int!(
    INT32,
    "caml_int32",
    i32,
    int32_val,
    copy_int32,
    ints::int32_of_float,
    ints::int32_format,
    ints::int32_of_string
);
boxed_int!(
    INT64,
    "caml_int64",
    i64,
    int64_val,
    copy_int64,
    ints::int64_of_float,
    ints::int64_format,
    ints::int64_of_string
);
boxed_int!(
    NATIVEINT,
    "caml_nativeint",
    i64,
    nativeint_val,
    copy_nativeint,
    ints::int64_of_float,
    ints::nativeint_format,
    ints::nativeint_of_string
);

const INT_CONVERSIONS: &[(&str, Prim)] = &[("caml_int64_float_of_bits", |rt, a| {
    let d = f64::from_bits(rt.heap.int64_val(a[0]) as u64);
    Ok(rt.box_double(d))
})];

// -- Floats ---------------------------------------------------------------------------

/// A primitive from a float to a float.
macro_rules! float1 {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(f64) -> f64 = $f;
            let r = f(rt.double(a[0]));
            Ok(rt.box_double(r))
        })
    };
}

/// A primitive from two floats to a float.
macro_rules! float2 {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(f64, f64) -> f64 = $f;
            let r = f(rt.double(a[0]), rt.double(a[1]));
            Ok(rt.box_double(r))
        })
    };
}

const FLOATS: &[(&str, Prim)] = &[
    // (for the tests)
    ("caml_format_float", |rt, a| {
        let s = printf::format_float(rt.heap.bytes(a[0]), rt.double(a[1]))?;
        string(rt, &s)
    }),
    ("caml_float_of_string", |rt, a| {
        let d = floats::float_of_string(rt.heap.bytes(a[0]))?;
        Ok(rt.box_double(d))
    }),
    // (Rust's % on floats is C's fmod)
    float2!("caml_power_float", f64::powf),
    float1!("caml_sqrt_float", f64::sqrt),
    float1!("caml_exp_float", f64::exp),
    float1!("caml_exp2_float", f64::exp2),
    float1!("caml_expm1_float", f64::exp_m1),
    float1!("caml_log_float", f64::ln),
    float1!("caml_log10_float", f64::log10),
    float1!("caml_log2_float", f64::log2),
    float2!("caml_hypot_float", f64::hypot),
    float1!("caml_sin_float", f64::sin),
    float1!("caml_cos_float", f64::cos),
    float1!("caml_tan_float", f64::tan),
    float1!("caml_asin_float", f64::asin),
    float1!("caml_acos_float", f64::acos),
    float1!("caml_atan_float", f64::atan),
    float2!("caml_atan2_float", f64::atan2),
    float1!("caml_sinh_float", f64::sinh),
    float1!("caml_cosh_float", f64::cosh),
    float1!("caml_tanh_float", f64::tanh),
    // (the C library's: Rust computes these itself)
    float1!("caml_ceil_float", f64::ceil),
    float1!("caml_floor_float", f64::floor),
    float1!("caml_trunc_float", f64::trunc),
    // (C's round: half away from zero, as Rust's)
    float1!("caml_round_float", f64::round),
];

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[COMPARE, MARSHAL, INTS, INT32, INT64, NATIVEINT, INT_CONVERSIONS, FLOATS];
